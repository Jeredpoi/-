//! Запись области экрана в MP4 своими силами Windows, как `RegionRecorder` C#-версии: кадры — Windows Graphics
//! Capture, вырезка — копией текстуры на видеокарте, кодирование — H.264 и AAC через Media Foundation.
//! Звук компьютера и микрофон смешиваются на ходу и сразу пишутся в тот же файл, поэтому стоп быстрый.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::journal;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{Error, HRESULT, HSTRING, Interface, Result};

/// Главному окну: запись началась или кончилась (`take`).
pub const WM_REC: u32 = WM_APP + 0x43;

const FPS: i64 = 30;
/// секунда в единицах времени Media Foundation (100 нс)
const SEC: i64 = 10_000_000;
const TICK: i64 = SEC / FPS;
const RATE: i64 = 48_000;
/// звук отстаёт от «сейчас» на 100 мс: к этому времени пришли пакеты всех источников
const LAG: i64 = RATE / 10;

pub const STARTING: u8 = 0;
pub const RUNNING: u8 = 1;
pub const SAVING: u8 = 2;

const DISK_FULL: HRESULT = HRESULT(0x8007_0070_u32 as i32);

/// Область в пикселях экрана.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Area {
    /// Часть области, попавшая на монитор (`m` — его прямоугольник): запись идёт с одного экрана.
    fn on(self, m: RECT) -> Area {
        let (mw, mh) = (m.right - m.left, m.bottom - m.top);
        let cut = |a: i32, len: i32, from: i32, size: i32| {
            let l = (a - from).clamp(0, (size - 16).max(0));
            let r = (a + len - from).min(size);
            // кодировщику нужны чётные размеры
            (from + l, (r - l).max(16) & !1)
        };
        let ((x, w), (y, h)) = (cut(self.x, self.w, m.left, mw), cut(self.y, self.h, m.top, mh));
        Area { x, y, w, h }
    }

    fn monitor(&self) -> Result<(HMONITOR, RECT)> {
        let center = POINT {
            x: self.x + self.w / 2,
            y: self.y + self.h / 2,
        };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let mon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(mon, &mut mi).ok()?;
            Ok((mon, mi.rcMonitor))
        }
    }

    /// То, что запишется на самом деле: рамка рисуется вокруг этого же.
    pub fn fit(self) -> Area {
        self.monitor().map_or(self, |(_, m)| self.on(m))
    }
}

/// Идущая запись: сюда смотрит и отсюда управляет остров.
#[derive(Default)]
pub struct Rec {
    state: AtomicU8,
    stop: AtomicBool,
    pause: AtomicBool,
    sys: AtomicBool,
    mic: AtomicBool,
    /// записано, мс
    ms: AtomicU64,
    /// для теста: оборвать запись, как при сбое
    #[cfg(test)]
    fail: AtomicBool,
    /// файл закрыт (или запись не вышла)
    over: AtomicBool,
}

static ACTIVE: Mutex<Option<Arc<Rec>>> = Mutex::new(None);

/// Программа закрывается: остановить запись и дождаться готового файла, иначе MP4 не откроется.
pub fn finish(limit: Duration) {
    let Some(r) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return;
    };
    r.stop();
    let t = Instant::now();
    while !r.over.load(Relaxed) && t.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(20));
    }
    if !r.over.load(Relaxed) {
        journal::warn("record", "запись не успела закрыться при выходе");
    }
}

impl Rec {
    pub fn state(&self) -> u8 {
        self.state.load(Relaxed)
    }
    pub fn paused(&self) -> bool {
        self.pause.load(Relaxed)
    }
    pub fn set_pause(&self, on: bool) {
        self.pause.store(on, Relaxed);
        journal::info("record", if on { "пауза" } else { "продолжение после паузы" });
    }
    pub fn stop(&self) {
        self.state.store(SAVING, Relaxed);
        self.stop.store(true, Relaxed);
    }
    pub fn sys(&self) -> bool {
        self.sys.load(Relaxed)
    }
    pub fn mic(&self) -> bool {
        self.mic.load(Relaxed)
    }
    pub fn flip_sys(&self) {
        self.sys.fetch_xor(true, Relaxed);
    }
    pub fn flip_mic(&self) {
        self.mic.fetch_xor(true, Relaxed);
    }
    pub fn secs(&self) -> u64 {
        self.ms.load(Relaxed) / 1000
    }
}

pub enum News {
    /// записать эту область: её выделили на снимке
    Want(Area),
    /// область выбрана: место, звук компьютера, микрофон; None — отмена
    Picked(Option<(Area, bool, bool)>),
    Started,
    /// файл готов; если запись оборвалась сама — почему
    Saved(PathBuf, Option<String>),
    Failed(String),
    ObsOn,
    ObsSaved(Option<PathBuf>),
    /// OBS не ответил: почему
    ObsSilent(String),
    /// запись или эфир в OBS начались или кончились
    ObsState,
}

/// Новость — главному окну.
pub fn push(hwnd: HWND, n: News) {
    NEWS.lock().unwrap_or_else(|e| e.into_inner()).push(n);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_REC, WPARAM(0), LPARAM(0));
    }
}

static NEWS: Mutex<Vec<News>> = Mutex::new(Vec::new());

pub fn take() -> Vec<News> {
    std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Начать запись области.
pub fn start(hwnd: HWND, area: Area, sys: bool, mic: bool) -> Arc<Rec> {
    let rec = Arc::new(Rec {
        sys: sys.into(),
        mic: mic.into(),
        ..Default::default()
    });
    *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(rec.clone());
    let (r, hwnd) = (rec.clone(), hwnd.0 as isize);
    std::thread::spawn(move || {
        let say = |n| push(HWND(hwnd as *mut _), n);
        let done = run(area, &r, &videos_dir().join("Isle"), || say(News::Started));
        r.over.store(true, Relaxed);
        say(match done {
            Ok((p, broke)) => News::Saved(p, broke.map(|e| why(&e))),
            Err(e) => {
                journal::error("record", &format!("запись не удалась: {:#x}", e.code().0));
                News::Failed(why(&e))
            }
        });
    });
    rec
}

fn why(e: &Error) -> String {
    match e.code() {
        E_NOTIMPL => "Эта версия Windows не умеет записывать экран".into(),
        E_ABORT => "Ни одного кадра — Windows не дала записать экран".into(),
        MF_E_INVALIDMEDIATYPE | MF_E_TOPO_CODEC_NOT_FOUND => "Кодировщик видео не взял такой размер — выдели область поменьше".into(),
        c if c == E_FAIL => "Папка «Видео» недоступна для записи".into(),
        DISK_FULL => "На диске кончилось место".into(),
        c => format!("Ошибка Windows {:#x}", c.0),
    }
}

/// Время Windows в единицах по 100 нс — в той же шкале, что и отметки кадров.
fn now() -> i64 {
    let (mut t, mut f) = (0i64, 1i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (t as i128 * SEC as i128 / f.max(1) as i128) as i64
}

pub fn videos_dir() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Videos")
}

fn free_name(dir: &Path) -> PathBuf {
    let d = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let stamp = format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", d.wYear, d.wMonth, d.wDay, d.wHour, d.wMinute, d.wSecond);
    let mut path = dir.join(format!("Запись {stamp}.mp4"));
    let mut i = 2;
    while path.exists() {
        path = dir.join(format!("Запись {stamp} ({i}).mp4"));
        i += 1;
    }
    path
}

struct Mf;

impl Mf {
    fn new() -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        }
        Ok(Self)
    }
}

impl Drop for Mf {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

/// Записать область, пока не попросят остановиться; вернуть готовый файл в `dir`.
fn run(area: Area, rec: &Rec, dir: &Path, started: impl FnOnce()) -> Result<(PathBuf, Option<Error>)> {
    let _mf = Mf::new()?;
    std::fs::create_dir_all(dir).map_err(|_| Error::from(E_FAIL))?;
    let tmp = std::env::temp_dir().join(format!("isle-rec-{}-{}.mp4", std::process::id(), now()));
    // файл без закрытия не открывается — такой не храним; закрылся — сохраняем, даже если запись оборвалась
    let broke = film(area, rec, &tmp, started).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    let to = free_name(dir);
    // «Видео» может быть на другом диске: тогда переименовать нельзя, копируем
    if std::fs::rename(&tmp, &to).is_err() {
        if std::fs::copy(&tmp, &to).is_err() {
            let _ = std::fs::remove_file(&to);
            // саму запись не теряем: остаётся во временной папке
            journal::warn("record", "файл не перенёсся в «Видео», остался во временной папке");
            return Ok((tmp, broke));
        }
        let _ = std::fs::remove_file(&tmp);
    }
    Ok((to, broke))
}

/// Место на диске кончается: дописать до упора — значит не суметь закрыть файл и потерять всю запись.
fn tight(tmp: &Path) -> bool {
    const RESERVE: u64 = 200 << 20;
    let Some(dir) = tmp.parent() else { return false };
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir.as_os_str()), Some(&mut free), None, None) };
    ok.is_ok() && free < RESERVE
}

/// Записать и закрыть файл. `Some` — запись оборвалась, но всё снятое до этого в файле.
fn film(area: Area, rec: &Rec, tmp: &Path, started: impl FnOnce()) -> Result<Option<Error>> {
    let screen = Screen::open(area)?;
    let (w, h) = (screen.w, screen.h);
    let mut out = match screen.hardware.then(|| Writer::new(tmp, w, h, Some(&screen.dev))) {
        Some(Ok(o)) => o,
        other => {
            if let Some(Err(e)) = other {
                journal::warn("record", &format!("кодирование на видеокарте не вышло ({:#x}), пишу процессором", e.code().0));
            }
            Writer::new(tmp, w, h, None)?
        }
    };
    let mut mix = Mixer::default();
    mix.follow(rec);
    screen.session.StartCapture()?;
    rec.ms.store(0, Relaxed);
    let _ = rec.state.compare_exchange(STARTING, RUNNING, Relaxed, Relaxed);
    journal::info(
        "record",
        &format!(
            "запись области {w}×{h} ({FPS} к/с){}{}{}",
            if out.gpu { "" } else { ", процессором" },
            if rec.sys() { ", звук ПК" } else { "" },
            if rec.mic() { ", микрофон" } else { "" }
        ),
    );
    started();

    let begun = now();
    let mut next = begun;
    let mut t0 = None;
    // пауза в файле вырезана: отметки времени сдвигаются на её длину
    let (mut skip, mut paused_at) = (0i64, None);
    let mut last = -SEC;
    let mut keep: Option<ID3D11Texture2D> = None;
    let mut looked = begun;
    let mut broke = loop {
        next += TICK;
        let t = now();
        if next > t {
            std::thread::sleep(Duration::from_nanos((next - t) as u64 * 100));
        } else {
            next = t; // не успели — не догоняем
        }
        if rec.stop.load(Relaxed) {
            break None;
        }
        #[cfg(test)]
        if rec.fail.load(Relaxed) {
            break Some(Error::from(E_FAIL));
        }
        let t = now();
        if t - looked > 2 * SEC {
            looked = t;
            if tight(tmp) {
                break Some(Error::from(DISK_FULL));
            }
        }
        let frame = screen.newest();
        mix.follow(rec);
        match (rec.paused(), paused_at) {
            (true, None) => paused_at = Some(t),
            (false, Some(p)) => {
                skip += t - p;
                paused_at = None;
            }
            _ => {}
        }
        if paused_at.is_some() {
            mix.discard();
            continue;
        }
        if let Some((tex, at, _frame)) = frame {
            let rel = at - *t0.get_or_insert(at) - skip;
            // кадр, снятый ещё до продолжения после паузы, пропускаем
            if rel > last {
                let copy = match screen.cut(&tex) {
                    Ok(c) => c,
                    Err(e) => break Some(e),
                };
                if let Err(e) = out.video(&screen, &copy, rel) {
                    if !out.gpu || last >= 0 {
                        break Some(e);
                    }
                    journal::warn("record", &format!("видеокарта не взяла кадр ({:#x}), пишу процессором", e.code().0));
                    drop(out);
                    out = Writer::new(tmp, w, h, None)?;
                    out.video(&screen, &copy, rel)?;
                }
                (last, keep) = (rel, Some(copy));
            }
        }
        let Some(t0) = t0 else {
            mix.discard();
            if t - begun > 5 * SEC {
                return Err(E_ABORT.into());
            }
            continue;
        };
        let rel = t - t0 - skip;
        // экран замер — повторяем последний кадр, чтобы звук не ждал видео
        if rel - last > SEC / 2
            && let Some(k) = &keep
        {
            if let Err(e) = out.video(&screen, k, rel) {
                break Some(e);
            }
            last = rel;
        }
        if let Err(e) = mix.step(rel * RATE / SEC, false, &mut out) {
            break Some(e);
        }
        rec.ms.store((rel / 10_000) as u64, Relaxed);
    };
    if last < 0
        && let Some(e) = broke
    {
        return Err(e); // ни одного кадра — сохранять нечего
    }
    // остановили на паузе — конец там, где она началась
    let Some(t0) = t0 else { return Err(E_ABORT.into()) };
    let end = paused_at.unwrap_or_else(now) - t0 - skip;
    if end - last > TICK * 2
        && let Some(k) = &keep
    {
        broke = broke.or(out.video(&screen, k, end).err());
    }
    broke = broke.or(mix.step(end * RATE / SEC, true, &mut out).err());
    if let Some(e) = &broke {
        journal::warn("record", &format!("оборвалась ({:#x}), сохраняю снятое", e.code().0));
    }
    let t = now();
    if let Err(e) = unsafe { out.sink.Finalize() } {
        return Err(broke.unwrap_or(e));
    }
    journal::info("record", &format!("записано {} с, закрыто за {} мс", end / SEC, (now() - t) / 10_000));
    Ok(broke)
}

// ---------- экран ----------

struct Screen {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    hardware: bool,
    rt: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: std::cell::Cell<(i32, i32)>,
    /// область относительно монитора
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Screen {
    fn open(a: Area) -> Result<Self> {
        if !GraphicsCaptureSession::IsSupported()? {
            return Err(E_NOTIMPL.into());
        }
        unsafe {
            let (mon, m) = a.monitor()?;
            let a = a.on(m);
            let (x, y, w, h) = (a.x - m.left, a.y - m.top, a.w as u32, a.h as u32);

            let (dev, ctx, hardware) = device()?;
            let dxgi: IDXGIDevice = dev.cast()?;
            let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            let make: IGraphicsCaptureItemInterop = windows::core::factory::<GraphicsCaptureItem, _>()?;
            let item: GraphicsCaptureItem = make.CreateForMonitor(mon)?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(true);
            // Windows 11: без жёлтой рамки вокруг экрана; в десятке её убрать нельзя
            let _ = session.SetIsBorderRequired(false);
            Ok(Self {
                dev,
                ctx,
                hardware,
                rt,
                pool,
                session,
                size: (size.Width, size.Height).into(),
                x: x as u32,
                y: y as u32,
                w,
                h,
            })
        }
    }

    /// Самый свежий кадр и когда он снят. Пока кадр не отпустили, Windows не рисует в его текстуру.
    fn newest(&self) -> Option<(ID3D11Texture2D, i64, Direct3D11CaptureFrame)> {
        let mut got = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            let one = || -> Result<(ID3D11Texture2D, i64)> {
                let size = f.ContentSize()?;
                if (size.Width, size.Height) != self.size.get() {
                    // сменили разрешение экрана
                    self.size.set((size.Width, size.Height));
                    self.pool.Recreate(&self.rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
                }
                let a: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
                Ok((unsafe { a.GetInterface()? }, f.SystemRelativeTime()?.duration))
            };
            match one() {
                Ok((t, at)) => got = Some((t, at, f)),
                Err(_) => break,
            }
        }
        got
    }

    fn texture(&self, cpu: bool) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: self.w,
            Height: self.h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if cpu { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: if cpu {
                0
            } else {
                (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32
            },
            CPUAccessFlags: if cpu { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            ..Default::default()
        };
        let mut t = None;
        unsafe { self.dev.CreateTexture2D(&d, None, Some(&mut t))? };
        t.ok_or_else(|| E_POINTER.into())
    }

    /// Вырезать область в новую текстуру.
    fn cut(&self, src: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let t = self.texture(false)?;
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            let b = D3D11_BOX {
                left: self.x,
                top: self.y,
                front: 0,
                right: (self.x + self.w).min(d.Width),
                bottom: (self.y + self.h).min(d.Height),
                back: 1,
            };
            if b.left < b.right && b.top < b.bottom {
                self.ctx.CopySubresourceRegion(&t, 0, 0, 0, 0, src, 0, Some(&b));
            }
        }
        Ok(t)
    }

    /// Пиксели текстуры — для кодировщика на процессоре.
    fn pixels(&self, t: &ID3D11Texture2D) -> Result<Vec<u8>> {
        let s = self.texture(true)?;
        let row = self.w as usize * 4;
        let mut out = Vec::with_capacity(row * self.h as usize);
        unsafe {
            self.ctx.CopyResource(&s, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for y in 0..self.h as usize {
                let p = m.pData.cast::<u8>().add(y * m.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(p, row));
            }
            self.ctx.Unmap(&s, 0);
        }
        Ok(out)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext, bool)> {
    let make = |kind, flags| unsafe {
        let (mut d, mut c) = (None, None);
        D3D11CreateDevice(None, kind, Default::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c))?;
        Ok::<_, Error>((d.ok_or(E_POINTER)?, c.ok_or(E_POINTER)?))
    };
    let bgra = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    let (d, c, hard) = match make(D3D_DRIVER_TYPE_HARDWARE, bgra | D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
        Ok((d, c)) => (d, c, true),
        Err(_) => {
            let (d, c) = make(D3D_DRIVER_TYPE_WARP, bgra)?;
            (d, c, false)
        }
    };
    // кадры и кодировщик работают с видеокартой из разных потоков
    if let Ok(m) = c.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = m.SetMultithreadProtected(true);
        }
    }
    Ok((d, c, hard))
}

// ---------- файл ----------

struct Writer {
    sink: IMFSinkWriter,
    video: u32,
    audio: u32,
    /// кадры идут кодировщику прямо из видеопамяти
    gpu: bool,
}

impl Writer {
    fn new(path: &Path, w: u32, h: u32, dev: Option<&ID3D11Device>) -> Result<Self> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.ok_or(E_POINTER)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            if let Some(d) = dev {
                let (mut token, mut man) = (0, None);
                MFCreateDXGIDeviceManager(&mut token, &mut man)?;
                let man = man.ok_or(E_POINTER)?;
                man.ResetDevice(d, token)?;
                attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &man)?;
            }
            let sink = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attrs)?;

            let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
            let picture = |sub| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS as u32, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                Ok(t)
            };
            let out = picture(&MFVideoFormat_H264)?;
            let bits = (w as f64 * h as f64 * FPS as f64 * 0.14).clamp(2e6, 24e6) as u32;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bits)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let video = sink.AddStream(&out)?;
            let from = picture(&MFVideoFormat_RGB32)?;
            // строки сверху вниз
            from.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
            sink.SetInputMediaType(video, &from, None)?;

            let sound = |sub, bytes: u32, block: u32| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block)?;
                Ok(t)
            };
            let audio = sink.AddStream(&sound(&MFAudioFormat_AAC, 24_000, 1)?)?;
            sink.SetInputMediaType(audio, &sound(&MFAudioFormat_PCM, RATE as u32 * 4, 4)?, None)?;
            sink.BeginWriting()?;
            Ok(Self {
                sink,
                video,
                audio,
                gpu: dev.is_some(),
            })
        }
    }

    fn video(&self, s: &Screen, t: &ID3D11Texture2D, at: i64) -> Result<()> {
        if !self.gpu {
            return self.put(self.video, &s.pixels(t)?, at, TICK);
        }
        unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, t, 0, false)?;
            buf.SetCurrentLength(buf.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            self.send(self.video, &buf, at, TICK)
        }
    }

    fn put(&self, stream: u32, data: &[u8], at: i64, long: i64) -> Result<()> {
        unsafe {
            let buf = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            buf.Unlock()?;
            buf.SetCurrentLength(data.len() as u32)?;
            self.send(stream, &buf, at, long)
        }
    }

    fn send(&self, stream: u32, buf: &IMFMediaBuffer, at: i64, long: i64) -> Result<()> {
        unsafe {
            let s = MFCreateSample()?;
            s.AddBuffer(buf)?;
            s.SetSampleTime(at)?;
            s.SetSampleDuration(long)?;
            self.sink.WriteSample(stream, &s)
        }
    }
}

// ---------- звук ----------

/// Микрофон или то, что играет компьютер: 48 кГц, стерео, 16 бит — пересчёт делает сама Windows.
struct Source {
    /// идентификатор устройства: сменили устройство по умолчанию — переходим на новое
    id: String,
    client: IAudioClient,
    cap: IAudioCaptureClient,
    /// ещё не записанное: левый, правый, левый…
    fifo: VecDeque<i16>,
}

/// Устройство по умолчанию и его идентификатор.
fn endpoint(mic: bool) -> Result<(IMMDevice, String)> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole)?;
        let p = dev.GetId()?;
        let id = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok((dev, id))
    }
}

impl Source {
    fn open(mic: bool) -> Result<Self> {
        unsafe {
            let (dev, id) = endpoint(mic)?;
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            let f = WAVEFORMATEX {
                wFormatTag: 1, // PCM
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if !mic {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5_000_000, 0, &f, None)?;
            let cap = client.GetService()?;
            client.Start()?;
            Ok(Self {
                id,
                client,
                cap,
                fifo: VecDeque::new(),
            })
        }
    }

    /// Забрать пришедшее. `out` — сколько отсчётов уже в файле, `now` — сколько их должно быть к этой секунде.
    fn read(&mut self, out: i64, now: i64, mute: bool) -> Result<()> {
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut fl) = (std::ptr::null_mut(), 0u32, 0u32);
                self.cap.GetBuffer(&mut p, &mut n, &mut fl, None, None)?;
                let end = out + self.fifo.len() as i64 / 2;
                let start = now - n as i64;
                // пока ничего не звучит, Windows не присылает данных — пустоту заполняем тишиной, чтобы звук не съезжал
                if start - end > LAG / 2 {
                    self.fifo.extend(std::iter::repeat_n(0, (start - end) as usize * 2));
                }
                if end - now <= LAG {
                    if mute || p.is_null() || fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        self.fifo.extend(std::iter::repeat_n(0, n as usize * 2));
                    } else {
                        self.fifo.extend(std::slice::from_raw_parts(p.cast::<i16>(), n as usize * 2));
                    }
                }
                self.cap.ReleaseBuffer(n)?;
            }
        }
        Ok(())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[derive(Default)]
struct Mixer {
    sys: Option<Source>,
    mic: Option<Source>,
    quiet: [bool; 2],
    /// когда снова пробовать открыть отвалившееся устройство
    retry: i64,
    /// когда снова сверить устройства с теми, что сейчас по умолчанию
    check: i64,
    /// отсчётов уже в файле
    out: i64,
}

impl Mixer {
    /// Включить то, что попросили; выключенное молчит, но остаётся открытым.
    fn follow(&mut self, rec: &Rec) {
        self.quiet = [!rec.sys(), !rec.mic()];
        // прежнее устройство не отваливается, а просто молчит: смену замечаем сами
        if now() >= self.check {
            self.check = now() + SEC;
            for (slot, mic) in [(&mut self.sys, false), (&mut self.mic, true)] {
                if slot.as_ref().is_some_and(|s| endpoint(mic).is_ok_and(|(_, id)| id != s.id)) {
                    *slot = None;
                }
            }
        }
        let need = [self.sys.is_none() && rec.sys(), self.mic.is_none() && rec.mic()];
        if (need[0] || need[1]) && now() >= self.retry {
            for (slot, mic) in [(&mut self.sys, false), (&mut self.mic, true)] {
                if need[mic as usize] {
                    match Source::open(mic) {
                        Ok(s) => *slot = Some(s),
                        Err(e) => {
                            // наушники выдернули или микрофон занят — пробуем снова, запись не прерываем
                            if self.retry == 0 {
                                let what = if mic { "микрофон" } else { "звук компьютера" };
                                journal::warn("record", &format!("{what} не включился: {:#x}", e.code().0));
                            }
                            self.retry = now() + 2 * SEC;
                        }
                    }
                }
            }
        }
    }

    fn sources(&mut self) -> impl Iterator<Item = (&mut Option<Source>, bool)> {
        let [a, b] = self.quiet;
        [(&mut self.sys, a), (&mut self.mic, b)].into_iter()
    }

    /// Пауза: пришедшее выбрасываем.
    fn discard(&mut self) {
        let out = self.out;
        for (slot, _) in self.sources() {
            if let Some(s) = slot {
                let had = s.fifo.len();
                if s.read(out, out + had as i64 / 2, true).is_err() {
                    *slot = None;
                    continue;
                }
                s.fifo.truncate(had);
            }
        }
    }

    /// Смешать и записать всё до `now` (в отсчётах); `end` — до самого конца.
    fn step(&mut self, now: i64, end: bool, w: &mut Writer) -> Result<()> {
        let out = self.out;
        for (slot, mute) in self.sources() {
            if let Some(s) = slot
                && s.read(out, now, mute).is_err()
            {
                *slot = None;
            }
        }
        let n = if end { now - out } else { now - LAG - out };
        if n <= 0 {
            return Ok(());
        }
        let mut sum = vec![0i32; n as usize * 2];
        for (slot, _) in self.sources() {
            if let Some(s) = slot {
                let k = s.fifo.len().min(sum.len());
                for (a, b) in sum.iter_mut().zip(s.fifo.drain(..k)) {
                    *a += b as i32;
                }
            }
        }
        let bytes: Vec<u8> = sum.iter().flat_map(|v| (*v).clamp(-32768, 32767).to_le_bytes()[..2].to_vec()).collect();
        w.put(w.audio, &bytes, out * SEC / RATE, n * SEC / RATE)?;
        self.out += n;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::var_os("ISLE_SNAPS").map_or_else(std::env::temp_dir, PathBuf::from);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn область_на_стыке_мониторов() {
        let m = |l, t, r, b| RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let cut = |x, y, w, h, m: RECT| {
            let a = Area { x, y, w, h }.on(m);
            (a.x, a.y, a.w, a.h)
        };
        // целиком внутри — как выделили, только чётное
        assert_eq!(cut(100, 50, 641, 480, m(0, 0, 1920, 1080)), (100, 50, 640, 480));
        // выделение начали на левом мониторе, а снимаем правый: ширина только его части
        assert_eq!(cut(1820, 0, 500, 400, m(1920, 0, 3840, 1080)), (1920, 0, 400, 400));
        // и наоборот
        assert_eq!(cut(1520, 900, 500, 400, m(0, 0, 1920, 1080)), (1520, 900, 400, 180));
        // монитор слева от главного
        assert_eq!(cut(-2000, 10, 300, 100, m(-1920, 0, 0, 1080)), (-1920, 10, 220, 100));
        // у самого края — не меньше, чем берёт кодировщик, и не за экраном
        assert_eq!(cut(1915, 0, 5, 5, m(0, 0, 1920, 1080)), (1904, 0, 16, 16));
        // второй раз ничего не меняет
        assert_eq!(cut(1920, 0, 400, 400, m(1920, 0, 3840, 1080)), (1920, 0, 400, 400));
    }

    /// Файл из нарисованных кадров: сверху красное, снизу синее, звук 440 Гц.
    #[test]
    #[ignore = "идёт вместе со снимками"]
    fn snapshots_файл_собирается() {
        let Ok(_mf) = Mf::new() else { return };
        let (w, h) = (320u32, 240u32);
        let path = dir().join("rec-made.mp4");
        let out = Writer::new(&path, w, h, None).expect("файл не открылся");
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| if i / w < h / 2 { [0, 0, 220, 255] } else { [220, 0, 0, 255] })
            .collect();
        for i in 0..30 {
            out.put(out.video, &px, i * TICK, TICK).unwrap();
            let snd: Vec<u8> = (i * 1600..(i + 1) * 1600)
                .flat_map(|n| {
                    let v = ((n as f32 / RATE as f32 * 440.0 * std::f32::consts::TAU).sin() * 9000.0) as i16;
                    [v.to_le_bytes(), v.to_le_bytes()].concat()
                })
                .collect();
            out.put(out.audio, &snd, i * TICK, TICK).unwrap();
        }
        unsafe { out.sink.Finalize().unwrap() };
        assert!(std::fs::metadata(&path).unwrap().len() > 2000);
    }

    /// Настоящий экран машины CI: с паузой посередине.
    /// Запись сломалась посреди дела: снятое осталось и открывается (у MP4 есть оглавление).
    #[test]
    #[ignore = "нужен рабочий стол"]
    fn snapshots_оборванная_запись_цела() {
        let rec = Arc::new(Rec::default());
        let r = rec.clone();
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            while r.ms.load(Relaxed) < 1000 && t.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(5));
            }
            r.fail.store(true, Relaxed);
        });
        let a = Area { x: 100, y: 50, w: 320, h: 240 };
        let out = dir().join("broken");
        let text = match run(a, &rec, &out, || {}) {
            Ok((p, broke)) => {
                let bytes = std::fs::read(&p).unwrap();
                assert!(broke.is_some(), "обрыв замечен");
                assert!(bytes.windows(4).any(|w| w == b"moov"), "файл закрыт как положено");
                format!("сохранено {} байт", bytes.len())
            }
            // на сервере сборки экрана может не быть вовсе — тогда и кадров нет
            Err(e) => format!("не записалось: {:#x}", e.code().0),
        };
        std::fs::write(dir().join("rec-broken.txt"), text).unwrap();
    }

    #[test]
    #[ignore = "нужен рабочий стол"]
    fn snapshots_запись_экрана() {
        let rec = Arc::new(Rec::default());
        let r = rec.clone();
        std::thread::spawn(move || {
            // часы — с первого записанного кадра
            while r.ms.load(Relaxed) == 0 && !r.stop.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            for (ms, on) in [(1500, true), (1000, false)] {
                std::thread::sleep(Duration::from_millis(ms));
                r.set_pause(on);
            }
            std::thread::sleep(Duration::from_millis(1500));
            r.stop();
        });
        let a = Area { x: 100, y: 50, w: 641, h: 401 };
        let (t, mut open) = (std::time::Instant::now(), 0);
        let r = run(a, &rec, &dir(), || open = t.elapsed().as_millis());
        let text = match &r {
            Ok((p, _)) => {
                let n = std::fs::metadata(p).unwrap().len();
                format!(
                    "открыто за {open} мс, записано {} мс, {n} байт, всего {} мс",
                    rec.ms.load(Relaxed),
                    t.elapsed().as_millis()
                )
            }
            Err(e) => format!("не записалось: {:#x} {}", e.code().0, why(e)),
        };
        std::fs::write(dir().join("rec-screen.txt"), text).unwrap();
        if r.is_ok() {
            // 1,5 с до паузы и столько же после; сама пауза в файл не попадает
            let ms = rec.ms.load(Relaxed);
            assert!((2700..3600).contains(&ms), "записано {ms} мс");
        }
    }
}
