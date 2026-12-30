//! Слой выделения области поверх «замороженного» снимка экрана — как `CaptureOverlay` C#-версии.
//! Своё окно на весь виртуальный экран в отдельном потоке, рисует Direct2D (HwndRenderTarget, пиксель в пиксель):
//! затемнение вокруг выделения, рамка с размерами, подсветка окна под курсором. Выделили область — на ней же пометки
//! (`markup.rs`), «Сохранить» отдаёт картинку, и снимок улетает в остров (`flight.rs`).
//! Лупа — в пипетке, пока держат Ctrl и пока край ведут стрелками по пикселю.
//! Мышь: тянуть — область, клик — окно под курсором. Enter — весь экран под курсором, Esc / правая кнопка — отмена.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::markup::{Canvas, Do, Markup, color};
use crate::shots::Shot;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};
use windows_numerics::Matrix3x2;

const TIMER_ESC: usize = 1;
/// Сколько лупа видна после нажатия стрелки.
const LOUPE_KEYS: Duration = Duration::from_millis(1500);
/// Сколько пикселей экрана видно в лупе (нечётное — центр ровно под курсором).
const ZOOM_PX: i32 = 15;

/// Прямоугольник в пикселях относительно левого верхнего угла виртуального экрана.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct R {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl R {
    pub fn w(&self) -> i32 {
        self.r - self.l
    }
    pub fn h(&self) -> i32 {
        self.b - self.t
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    /// Пересечение; пустое — None.
    pub fn clip(&self, o: &R) -> Option<R> {
        let c = R {
            l: self.l.max(o.l),
            t: self.t.max(o.t),
            r: self.r.min(o.r),
            b: self.b.min(o.b),
        };
        (c.w() > 0 && c.h() > 0).then_some(c)
    }
    /// Прямоугольник по двум углам в любом порядке (второй угол включительно — край под курсором попадает в снимок).
    pub fn span(a: (i32, i32), b: (i32, i32)) -> R {
        R {
            l: a.0.min(b.0),
            t: a.1.min(b.1),
            r: a.0.max(b.0) + 1,
            b: a.1.max(b.1) + 1,
        }
    }
    pub fn f(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.l as f32,
            top: self.t as f32,
            right: self.r as f32,
            bottom: self.b as f32,
        }
    }
}

/// Для чего выделяют область: от этого подсказка, а для пипетки — один пиксель по клику.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Region,
    Ocr,
    Qr,
    Pipette,
    Translate,
}

impl Mode {
    fn hint(self) -> &'static str {
        match self {
            Mode::Region => "Выдели область или кликни по окну · Enter — весь экран · Ctrl — лупа · Esc — отмена",
            Mode::Ocr => "Выдели текст для распознавания · Esc — отмена",
            Mode::Translate => "Выдели текст — переведу прямо на экране · Esc — отмена",
            Mode::Qr => "Выдели QR-код · Esc — отмена",
            Mode::Pipette => "Наведи и кликни, чтобы скопировать цвет · Esc — отмена",
        }
    }
}

enum After {
    Nothing,
    /// нарисовать кадр сразу
    Paint,
    /// тянем: мышь нужна и за краем окна
    Capture,
    Release,
    /// выбор сделан; окно остаётся на экране, пока его не подменит окошко полёта
    Close,
}

/// Вместо снимка попросили записать область на видео.
static VIDEO: std::sync::Mutex<Option<crate::recorder::Area>> = std::sync::Mutex::new(None);

pub fn video() -> Option<crate::recorder::Area> {
    VIDEO.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Что выбрали. Слой ещё на экране: снять его — `close`.
pub struct Picked {
    pub shot: Arc<Shot>,
    /// место на экране (пиксели экрана)
    pub at: RECT,
    /// программа, чьё окно под серединой выделения; пусто — рабочий стол
    pub app: String,
    hwnd: HWND,
    prev: HWND,
}

impl Picked {
    pub fn close(&self) {
        close(self.hwnd, self.prev);
    }
}

/// Убрать слой и вернуть фокус туда, где человек работал.
fn close(hwnd: HWND, prev: HWND) {
    unsafe {
        let ours = GetForegroundWindow() == hwnd;
        let _ = DestroyWindow(hwnd);
        if ours && IsWindow(Some(prev)).as_bool() {
            let _ = SetForegroundWindow(prev);
        }
        // Хвост очереди не должен дождаться следующего слоя в этом потоке. Сообщения именно обрабатываем: WM_PAINT соседнего
        // окна (полёт снимка) из очереди не выбросить — без обработки оно приходит снова и снова, и цикл не кончается.
        let mut msg = MSG::default();
        for _ in 0..500 {
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                break;
            }
            DispatchMessageW(&msg);
        }
    }
}

/// Правим готовую картинку: она лежит на затемнённом экране, а сохраняется в своём размере.
struct Edit {
    src: Arc<Shot>,
    /// где она на слое
    at: R,
}

impl Edit {
    /// Место картинки на мониторе: по центру, целиком, над панелью пометок. Мелкую не растягиваем.
    fn place(src: &Shot, mon: &R, scale: f32) -> R {
        let (side, head, foot) = (40.0 * scale, 60.0 * scale, 90.0 * scale);
        let room = ((mon.w() as f32 - 2.0 * side).max(80.0), (mon.h() as f32 - head - foot).max(80.0));
        let k = (room.0 / src.w as f32).min(room.1 / src.h as f32).min(1.0);
        let size = |v: u32| ((v as f32 * k).round() as i32).max(1);
        let (w, h) = (size(src.w), size(src.h));
        let l = mon.l + (mon.w() - w) / 2;
        let t = mon.t + head as i32 + ((room.1 as i32 - h) / 2).max(0);
        R { l, t, r: l + w, b: t + h }
    }

    /// Экран темнее, поверх — картинка (уменьшенная — с усреднением, иначе текст рябит).
    fn paint(&self, back: &mut Shot) {
        for p in back.bgra.as_chunks_mut::<4>().0 {
            for v in &mut p[..3] {
                *v = (*v as u32 * 90 / 255) as u8;
            }
        }
        let (w, h) = (self.at.w() as u32, self.at.h() as u32);
        let span = |i: u32, n: u32, of: u32| {
            let a = (i as u64 * of as u64 / n as u64) as u32;
            let b = ((i as u64 + 1) * of as u64).div_ceil(n as u64) as u32;
            a..b.clamp(a + 1, of)
        };
        for y in 0..h {
            let ys = span(y, h, self.src.h);
            for x in 0..w {
                let (mut sum, mut n) = ([0u32; 3], 0);
                for sy in ys.clone() {
                    for sx in span(x, w, self.src.w) {
                        let i = ((sy * self.src.w + sx) * 4) as usize;
                        for (s, v) in sum.iter_mut().zip(&self.src.bgra[i..i + 3]) {
                            *s += *v as u32;
                        }
                        n += 1;
                    }
                }
                let (dx, dy) = (self.at.l + x as i32, self.at.t + y as i32);
                if dx < 0 || dy < 0 || dx >= back.w as i32 || dy >= back.h as i32 {
                    continue;
                }
                let i = ((dy as u32 * back.w + dx as u32) * 4) as usize;
                for (c, s) in sum.iter().enumerate() {
                    back.bgra[i + c] = (s / n) as u8;
                }
            }
        }
    }

    /// Выбранная часть в точках самой картинки.
    fn part(&self, a: &R) -> R {
        let to = |v: i32, from: i32, n: i32, of: u32| ((v - from) as f64 * of as f64 / n as f64).round() as i32;
        let x = |v| to(v, self.at.l, self.at.w(), self.src.w);
        let y = |v| to(v, self.at.t, self.at.h(), self.src.h);
        let (l, t) = (x(a.l).clamp(0, self.src.w as i32 - 1), y(a.t).clamp(0, self.src.h as i32 - 1));
        R {
            l,
            t,
            r: x(a.r).clamp(l + 1, self.src.w as i32),
            b: y(a.b).clamp(t + 1, self.src.h as i32),
        }
    }

    /// Точка слоя → точка вырезанной части.
    fn matrix(&self, part: &R) -> Matrix3x2 {
        let (kx, ky) = (self.src.w as f32 / self.at.w() as f32, self.src.h as f32 / self.at.h() as f32);
        Matrix3x2 {
            m11: kx,
            m12: 0.0,
            m21: 0.0,
            m22: ky,
            m31: -self.at.l as f32 * kx - part.l as f32,
            m32: -self.at.t as f32 * ky - part.t as f32,
        }
    }
}

/// Чаще этого слой за мышью не перерисовываем.
const FRAME: Duration = Duration::from_millis(3);

/// Плавность слоя для журнала: паузы между кадрами, пока он движется.
#[derive(Default)]
struct Pace {
    n: u32,
    sum: Duration,
    worst: Duration,
}

impl Pace {
    /// Долгая пауза — мышь стояла, это не рывок.
    fn add(&mut self, gap: Duration) {
        if gap < Duration::from_millis(100) {
            (self.n, self.sum, self.worst) = (self.n + 1, self.sum + gap, self.worst.max(gap));
        }
    }
}

struct Overlay {
    hwnd: HWND,
    mode: Mode,
    shot: Shot,
    full: R,
    /// монитор под курсором при открытии (для подсказки и Enter)
    mon: R,
    /// окна сверху вниз по z-порядку — на момент снимка
    wins: Vec<R>,
    scale: f32,
    cv: Canvas,
    bmp: ID2D1Bitmap,
    /// где слой на экране
    origin: (i32, i32),
    cursor: (i32, i32),
    start: Option<(i32, i32)>,
    sel: Option<R>,
    hover: Option<R>,
    /// пометки на выделенной области
    markup: Option<Markup>,
    edit: Option<Edit>,
    result: Option<(Shot, R)>,
    /// последний кадр перед полётом: без панели, рамки и точек
    saving: bool,
    /// Ctrl зажат или только что вели край стрелками
    ctrl: bool,
    keys_at: Option<Instant>,
    esc_was_down: bool,
    esc_armed: bool,
    /// когда нарисован последний кадр и как часто они шли
    drawn: Instant,
    pace: Pace,
}

thread_local! {
    static OV: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

/// Открыть слой и дождаться выбора. Вернёт вырезанную область или None (отмена, ошибка).
pub fn run(mode: Mode) -> Option<Picked> {
    open(mode, None)
}

/// Открыть слой с готовой картинкой: пометки и обрезка. Вернёт её в полном размере.
pub fn edit(src: Arc<Shot>) -> Option<Picked> {
    open(Mode::Region, Some(src))
}

fn open(mode: Mode, src: Option<Arc<Shot>>) -> Option<Picked> {
    let t = std::time::Instant::now();
    unsafe {
        let prev = GetForegroundWindow();
        let full_abs = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        );
        let (vx, vy, vw, vh) = full_abs;
        if vw <= 0 || vh <= 0 {
            return None;
        }
        let mut shot = match grab(vx, vy, vw, vh) {
            Ok(s) => s,
            Err(e) => {
                crate::journal::error("capture", &format!("экран не снят ({})", e.code()));
                return None;
            }
        };
        let full = R { l: 0, t: 0, r: vw, b: vh };
        let owners = windows_at_shot(vx, vy, &full);
        let wins = owners.iter().map(|w| w.0).collect();
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mon = monitor(hmon, (vx, vy), &full);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx.max(96) as f32 / 96.0;

        let edit = src.map(|src| Edit {
            at: Edit::place(&src, &mon, scale),
            src,
        });
        if let Some(e) = &edit {
            e.paint(&mut shot);
        }

        let Ok(hinst) = GetModuleHandleW(None) else { return None };
        let class = w!("IsleCaptureOverlay");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc); // второй раз вернёт 0 — класс уже есть, это не ошибка
        let hwnd = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Isle — снимок"),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            Some(hinst.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                crate::journal::error("capture", &format!("окно слоя не создано ({})", e.code()));
                return None;
            }
        };
        let made = Overlay::on_window(hwnd, mode, shot, (full, mon, (vx, vy)), wins, scale);
        let ov = match made.and_then(|o| o.editing(edit)) {
            Ok(o) => o,
            Err(e) => {
                crate::journal::error("capture", &format!("отрисовка слоя не создана ({})", e.code()));
                let _ = DestroyWindow(hwnd);
                return None;
            }
        };
        OV.with(|o| *o.borrow_mut() = Some(ov));
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), vx, vy, vw, vh, SWP_SHOWWINDOW);
        force_foreground(hwnd);
        SetTimer(Some(hwnd), TIMER_ESC, 30, None);
        crate::journal::info(
            "capture",
            &format!("слой открыт: экран {vw}×{vh}, масштаб {scale}, за {} мс", t.elapsed().as_millis()),
        );

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let ov = OV.with(|o| o.borrow_mut().take());
        if let Some(p) = ov.as_ref().map(|o| &o.pace).filter(|p| p.n > 0) {
            let ms = |d: Duration| d.as_secs_f32() * 1000.0;
            let text = format!("слой: {} кадров, в среднем {:.1} мс, худший {:.0} мс", p.n, ms(p.sum / p.n), ms(p.worst));
            crate::journal::debug("capture", &text);
        }
        let Some((shot, r)) = ov.and_then(|o| o.result) else {
            crate::journal::info("capture", "выделение отменено");
            close(hwnd, prev);
            return None;
        };
        let mid = ((r.l + r.r) / 2, (r.t + r.b) / 2);
        let app = owners
            .iter()
            .find(|w| w.0.contains(mid.0, mid.1))
            .map(|w| crate::clip::app_name(w.1))
            .unwrap_or_default();
        let at = RECT {
            left: r.l + vx,
            top: r.t + vy,
            right: r.r + vx,
            bottom: r.b + vy,
        };
        Some(Picked {
            shot: Arc::new(shot),
            at,
            app,
            hwnd,
            prev,
        })
    }
}

/// Границы монитора в координатах слоя.
fn monitor(m: HMONITOR, (vx, vy): (i32, i32), full: &R) -> R {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
        return *full;
    }
    let m = mi.rcMonitor;
    let r = R {
        l: m.left - vx,
        t: m.top - vy,
        r: m.right - vx,
        b: m.bottom - vy,
    };
    r.clip(full).unwrap_or(*full)
}

/// Весь виртуальный экран (все мониторы).
pub fn screen() -> Option<Shot> {
    let m = |i| unsafe { GetSystemMetrics(i) };
    let (w, h) = (m(SM_CXVIRTUALSCREEN), m(SM_CYVIRTUALSCREEN));
    if w <= 0 || h <= 0 {
        return None;
    }
    grab(m(SM_XVIRTUALSCREEN), m(SM_YVIRTUALSCREEN), w, h)
        .inspect_err(|e| crate::journal::error("capture", &format!("экран не снят ({})", e.code())))
        .ok()
}

/// Снять виртуальный экран целиком (GDI, как в C#): BGRA сверху вниз, альфа — 255
/// (BitBlt при DWM оставляет в ней нули у окон Chromium/Electron).
pub fn grab(x: i32, y: i32, w: i32, h: i32) -> Result<Shot> {
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let res = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).and_then(|hb| {
            let old = SelectObject(mem, hb.into());
            let r = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0)).map(|_| {
                let n = (w * h * 4) as usize;
                let mut bgra = std::slice::from_raw_parts(bits as *const u8, n).to_vec();
                for px in bgra.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
                Shot {
                    w: w as u32,
                    h: h as u32,
                    bgra,
                }
            });
            SelectObject(mem, old);
            let _ = DeleteObject(hb.into());
            r
        });
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        let mut shot = res?;
        crate::hdrshot::repaint(&mut shot, x, y);
        Ok(shot)
    }
}

/// Видимые окна других программ сверху вниз (рамка без тени — как их видно на снимке).
fn windows_at_shot(vx: i32, vy: i32, full: &R) -> Vec<(R, u32)> {
    let mut out = Vec::new();
    let me = std::process::id();
    unsafe {
        let mut h = GetTopWindow(None).ok();
        while let Some(hw) = h {
            if out.len() >= 300 {
                break;
            }
            h = GetWindow(hw, GW_HWNDNEXT).ok();
            if !IsWindowVisible(hw).as_bool() || IsIconic(hw).as_bool() {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hw, Some(&mut pid));
            if pid == me {
                continue;
            }
            let ex = GetWindowLongW(hw, GWL_EXSTYLE) as u32;
            // сквозные наложения (подсказки, чужие «острова») — не окна, по которым кликают
            if ex & WS_EX_TRANSPARENT.0 != 0 && ex & WS_EX_LAYERED.0 != 0 {
                continue;
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(hw, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4).is_ok() && cloaked != 0 {
                continue;
            }
            let mut rc = RECT::default();
            if DwmGetWindowAttribute(hw, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rc as *mut _ as *mut _, size_of::<RECT>() as u32).is_err()
                && GetWindowRect(hw, &mut rc).is_err()
            {
                continue;
            }
            let r = R {
                l: rc.left - vx,
                t: rc.top - vy,
                r: rc.right - vx,
                b: rc.bottom - vy,
            };
            if let Some(c) = r.clip(full)
                && c.w() > 8
                && c.h() > 8
            {
                out.push((c, pid));
            }
        }
    }
    out
}

/// Windows не даёт фоновой программе просто забрать фокус — без него не дошёл бы Esc.
pub fn force_foreground(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let ft = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        // к зависшему окну не цепляемся: повисли бы вместе с ним
        let attached = ft != 0 && ft != me && !IsHungAppWindow(fg).as_bool() && AttachThreadInput(me, ft, true).as_bool();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        if attached {
            let _ = AttachThreadInput(me, ft, false);
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // повторный вход (сообщение пришло, пока слой занят) — обычная обработка
    let got = OV.with(|o| o.try_borrow_mut().ok().and_then(|mut b| b.as_mut().and_then(|ov| ov.on(msg, wp, lp))));
    unsafe {
        match got {
            Some((v, after)) => {
                match after {
                    After::Nothing => {}
                    After::Paint => {
                        let _ = UpdateWindow(hwnd);
                    }
                    After::Capture => {
                        SetCapture(hwnd);
                    }
                    After::Release => {
                        let _ = ReleaseCapture();
                    }
                    After::Close => {
                        let _ = ReleaseCapture();
                        // последний кадр — сразу: ждать WM_PAINT уже некому
                        let _ = UpdateWindow(hwnd);
                        PostQuitMessage(0);
                    }
                }
                LRESULT(v)
            }
            None => match msg {
                // Alt+F4: как отмена
                WM_CLOSE => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            },
        }
    }
}

/// Цвет пикселя как «#RRGGBB».
pub fn hex(b: u8, g: u8, r: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Подсказка, пока делают пометки.
const MARK_HINT: &str = "Рисуй прямо на снимке · точки растягивают область · Enter — сохранить · Esc — отмена";

impl Overlay {
    /// Слой, который рисует в своё окно.
    fn on_window(hwnd: HWND, mode: Mode, shot: Shot, place: (R, R, (i32, i32)), wins: Vec<R>, scale: f32) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let rt = window_target(&factory, hwnd, place.0)?;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            Self::new(&factory, rt, hwnd, mode, shot, place, wins, scale, (pt.x, pt.y))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        factory: &ID2D1Factory1,
        rt: ID2D1RenderTarget,
        hwnd: HWND,
        mode: Mode,
        shot: Shot,
        (full, mon, origin): (R, R, (i32, i32)),
        wins: Vec<R>,
        scale: f32,
        cursor: (i32, i32),
    ) -> Result<Self> {
        let max = unsafe { rt.GetMaximumBitmapSize() };
        if shot.w > max || shot.h > max {
            crate::journal::warn("capture", &format!("экран {}×{} больше предела видеокарты {max}", shot.w, shot.h));
            return Err(E_INVALIDARG.into());
        }
        let cv = Canvas::new(factory, rt, scale)?;
        let mut ov = Overlay {
            hwnd,
            mode,
            bmp: cv.bitmap(shot.w, shot.h, &shot.bgra)?,
            shot,
            full,
            mon,
            wins,
            scale,
            cv,
            origin,
            cursor,
            start: None,
            sel: None,
            hover: None,
            markup: None,
            edit: None,
            result: None,
            saving: false,
            ctrl: false,
            keys_at: None,
            esc_was_down: true,
            esc_armed: false,
            drawn: Instant::now(),
            pace: Pace::default(),
        };
        ov.hover = ov.window_at(cursor.0, cursor.1);
        Ok(ov)
    }

    /// Сразу к пометкам на готовой картинке.
    fn editing(mut self, edit: Option<Edit>) -> Result<Self> {
        if let Some(e) = &edit {
            let mut m = Markup::new(&self.cv, e.at, e.at, self.mon)?;
            m.still = true;
            (self.markup, self.hover) = (Some(m), None);
        }
        self.edit = edit;
        Ok(self)
    }

    /// Видеокарта сбросилась — собрать отрисовку заново, иначе слой остался бы пустым.
    fn revive(&mut self) -> Result<()> {
        let rt = window_target(&self.cv.factory, self.hwnd, self.full)?;
        self.cv = Canvas::new(&self.cv.factory.clone(), rt, self.scale)?;
        self.bmp = self.cv.bitmap(self.shot.w, self.shot.h, &self.shot.bgra)?;
        Ok(())
    }

    fn window_at(&self, x: i32, y: i32) -> Option<R> {
        if self.mode == Mode::Pipette {
            return None;
        }
        self.wins.iter().find(|r| r.contains(x, y)).copied()
    }

    /// Обработать сообщение. None — обычная обработка Windows. Окна здесь не трогаем (кроме перерисовки):
    /// захват мыши и закрытие шлют сообщения сразу — их делает `wndproc` после.
    fn on(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(isize, After)> {
        let pos = || ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
        let done = Some((0, After::Nothing));
        match msg {
            WM_MOUSEMOVE => {
                self.cursor = pos();
                self.ctrl = wp.0 & 0x0008 != 0; // MK_CONTROL
                if let Some(m) = &mut self.markup {
                    m.moved(&self.shot, self.cursor);
                } else if let Some(s) = self.start {
                    let moved = (self.cursor.0 - s.0).abs() > 3 || (self.cursor.1 - s.1).abs() > 3;
                    if moved || self.sel.is_some() {
                        self.sel = R::span(s, self.cursor).clip(&self.full);
                        self.hover = None;
                    }
                } else {
                    self.hover = self.window_at(self.cursor.0, self.cursor.1);
                }
                self.invalidate();
                // WM_PAINT ждёт, пока очередь опустеет, а при резком движении мышь шлёт сообщения без пауз: лупа отставала бы
                let due = self.drawn.elapsed() >= FRAME;
                Some((0, if due { After::Paint } else { After::Nothing }))
            }
            WM_LBUTTONDOWN => {
                self.cursor = pos();
                self.invalidate();
                if let Some(m) = &mut self.markup {
                    let d = m.down(&self.shot, self.cursor);
                    return self.act(d);
                }
                self.start = Some(self.cursor);
                self.sel = None;
                Some((0, After::Capture))
            }
            WM_LBUTTONUP => {
                self.cursor = pos();
                self.invalidate();
                if let Some(m) = &mut self.markup {
                    let d = m.up(&self.cv, self.cursor, false);
                    return match self.act(d) {
                        Some((v, After::Nothing)) => Some((v, After::Release)),
                        r => r,
                    };
                }
                if self.start.take().is_none() {
                    return done;
                }
                if self.mode == Mode::Pipette {
                    return self.pixel_pick();
                }
                // протянули совсем чуть-чуть — считаем кликом по окну под курсором
                let pick = match self.sel.take() {
                    Some(r) if r.w() >= 4 && r.h() >= 4 => Some(r),
                    _ => self.window_at(self.cursor.0, self.cursor.1),
                };
                match self.picked(pick) {
                    Some((v, After::Nothing)) => Some((v, After::Release)),
                    r => r,
                }
            }
            // мышь отобрали (Alt+Tab, другое окно) — заканчиваем начатое, а не тянем дальше без кнопки
            WM_CAPTURECHANGED => {
                if let Some(m) = &mut self.markup {
                    m.up(&self.cv, self.cursor, true);
                }
                (self.start, self.sel) = (None, None);
                self.invalidate();
                done
            }
            // отмена — по отпусканию: иначе отпускание досталось бы окну под слоем и открыло там меню
            WM_RBUTTONUP if self.markup.is_none() => self.cancel(),
            WM_RBUTTONDOWN | WM_RBUTTONUP => done,
            WM_CHAR => {
                if let Some(m) = &mut self.markup {
                    m.char(wp.0 as u16);
                    self.invalidate();
                }
                done
            }
            WM_KEYDOWN => self.key(VIRTUAL_KEY(wp.0 as u16)),
            WM_KEYUP if wp.0 as u16 == VK_CONTROL.0 => {
                self.ctrl = false;
                self.invalidate();
                done
            }
            WM_TIMER => {
                // запасной путь для Esc: если Windows не сделала слой передним окном, клавиша до него не дойдёт
                let (down, front) = unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0, GetForegroundWindow() == self.hwnd) };
                // слой впереди — нажатие придёт само; второй раз его не считаем (Esc в надписи закрывал бы весь снимок)
                let fire = down && !self.esc_was_down && self.esc_armed && !front;
                if self.keys_at.is_some_and(|t| t.elapsed() > LOUPE_KEYS) {
                    self.keys_at = None;
                    self.invalidate();
                }
                self.esc_was_down = down;
                self.esc_armed = true; // Esc, зажатый ещё до открытия слоя, не считается
                if fire { self.escape() } else { done }
            }
            WM_SETCURSOR => {
                unsafe {
                    if let Ok(c) = LoadCursorW(None, self.markup.as_ref().map_or(IDC_CROSS, |m| m.cursor(self.cursor))) {
                        SetCursor(Some(c));
                    }
                }
                Some((1, After::Nothing))
            }
            WM_PAINT => {
                unsafe {
                    let _ = ValidateRect(Some(self.hwnd), None);
                }
                self.pace.add(self.drawn.elapsed());
                self.drawn = Instant::now();
                if let Err(e) = self.draw() {
                    crate::journal::debug("capture", &format!("кадр слоя не нарисован ({})", e.code()));
                    if e.code() == D2DERR_RECREATE_TARGET {
                        if self.revive().is_err() {
                            return self.cancel();
                        }
                        self.invalidate();
                    }
                }
                if !self.saving && self.markup.as_ref().is_some_and(Markup::animating) {
                    self.invalidate();
                }
                done
            }
            WM_ERASEBKGND => Some((1, After::Nothing)),
            // окно на несколько мониторов с разным масштабом: размер не меняем, всё в пикселях
            WM_DPICHANGED => done,
            WM_MOUSEACTIVATE => Some((MA_ACTIVATE as isize, After::Nothing)),
            _ => None,
        }
    }

    fn key(&mut self, vk: VIRTUAL_KEY) -> Option<(isize, After)> {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        self.invalidate();
        match vk {
            VK_ESCAPE => return self.escape(),
            VK_CONTROL if self.markup.is_none() => self.ctrl = true,
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if self.markup.is_none() => {
                // по пикселю, с Shift — по десять: курсор сдвинется, а выделение пойдёт за ним само
                let d = if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 { 10 } else { 1 };
                let (dx, dy) = match vk {
                    VK_LEFT => (-d, 0),
                    VK_RIGHT => (d, 0),
                    VK_UP => (0, -d),
                    _ => (0, d),
                };
                self.keys_at = Some(Instant::now());
                unsafe {
                    let _ = SetCursorPos(self.cursor.0 + self.origin.0 + dx, self.cursor.1 + self.origin.1 + dy);
                }
            }
            VK_RETURN => {
                return match &mut self.markup {
                    Some(m) => {
                        let d = m.enter();
                        self.act(d)
                    }
                    None if self.mode == Mode::Pipette => self.pixel_pick(),
                    None => {
                        self.start = None;
                        // весь экран — тот, где курсор сейчас, а не где был при открытии
                        let mut c = POINT::default();
                        let here = unsafe { GetCursorPos(&mut c) }
                            .is_ok()
                            .then(|| unsafe { MonitorFromPoint(c, MONITOR_DEFAULTTONEAREST) });
                        let mon = here.map_or(self.mon, |m| monitor(m, self.origin, &self.full));
                        let r = self.sel.take().unwrap_or(mon);
                        self.picked(Some(r))
                    }
                };
            }
            _ => {
                if let Some(m) = &mut self.markup
                    && ctrl
                {
                    match vk {
                        VK_Z => m.undo(),
                        VK_V if m.typing() => {
                            if let Some(t) = crate::clip::paste_text(self.hwnd) {
                                m.insert(&t);
                            }
                        }
                        // привычные «скопировать» и «сохранить»
                        VK_C | VK_S if !m.typing() => return self.save(),
                        _ => {}
                    }
                }
            }
        }
        Some((0, After::Nothing))
    }

    fn act(&mut self, d: Do) -> Option<(isize, After)> {
        match d {
            Do::Nothing => Some((0, After::Nothing)),
            Do::Grab => Some((0, After::Capture)),
            Do::Cancel => self.cancel(),
            Do::Save => self.save(),
            Do::Video => {
                let r = self.markup.as_ref().map(|m| m.area);
                *VIDEO.lock().unwrap_or_else(|e| e.into_inner()) = r.map(|r| crate::recorder::Area {
                    x: r.l + self.origin.0,
                    y: r.t + self.origin.1,
                    w: r.w(),
                    h: r.h(),
                });
                self.cancel()
            }
        }
    }

    fn escape(&mut self) -> Option<(isize, After)> {
        self.invalidate();
        let d = self.markup.as_mut().map_or(Do::Cancel, Markup::escape);
        self.act(d)
    }

    fn cancel(&mut self) -> Option<(isize, After)> {
        self.result = None;
        Some((0, After::Close))
    }

    /// Пипетка: один пиксель под курсором.
    fn pixel_pick(&mut self) -> Option<(isize, After)> {
        let (x, y) = self.cursor;
        self.picked(Some(R {
            l: x,
            t: y,
            r: x + 1,
            b: y + 1,
        }))
    }

    /// Область выбрана: обычный снимок — к пометкам, инструментам хватает самого куска.
    fn picked(&mut self, r: Option<R>) -> Option<(isize, After)> {
        let Some(r) = r.and_then(|r| r.clip(&self.full)) else { return self.cancel() };
        if self.mode == Mode::Region {
            let mon = if self.hwnd.is_invalid() {
                self.mon
            } else {
                let c = POINT {
                    x: (r.l + r.r) / 2 + self.origin.0,
                    y: (r.t + r.b) / 2 + self.origin.1,
                };
                monitor(unsafe { MonitorFromPoint(c, MONITOR_DEFAULTTONEAREST) }, self.origin, &self.full)
            };
            match Markup::new(&self.cv, r, self.full, mon) {
                Ok(m) => {
                    (self.markup, self.hover, self.ctrl, self.keys_at) = (Some(m), None, false, None);
                    self.invalidate();
                    return Some((0, After::Nothing));
                }
                // без пометок, но снимок будет
                Err(e) => crate::journal::warn("capture", &format!("пометки не открылись ({})", e.code())),
            }
        }
        self.result = Some((self.shot.crop(r.l as u32, r.t as u32, r.w() as u32, r.h() as u32), r));
        Some((0, After::Close))
    }

    /// «Сохранить»: склеить снимок с пометками.
    fn save(&mut self) -> Option<(isize, After)> {
        let Some(m) = &mut self.markup else { return self.cancel() };
        m.finish(&self.cv);
        let r = m.area;
        let cut = |s: &Shot, r: &R| s.crop(r.l as u32, r.t as u32, r.w() as u32, r.h() as u32);
        let made = match &self.edit {
            Some(e) => {
                let part = e.part(&r);
                compose(&self.cv, m, cut(&e.src, &part), e.matrix(&part))
            }
            None => compose(&self.cv, m, cut(&self.shot, &r), Matrix3x2::translation(-r.l as f32, -r.t as f32)),
        };
        match made {
            Ok(s) => {
                self.result = Some((s, r));
                self.saving = true;
                self.invalidate();
                Some((0, After::Close))
            }
            Err(e) => {
                // без пометок не отдаём: под мозаикой мог быть пароль
                crate::journal::error("capture", &format!("снимок с пометками не склеен ({})", e.code()));
                self.cancel()
            }
        }
    }

    fn invalidate(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn pixel(&self, x: i32, y: i32) -> (u8, u8, u8) {
        let x = x.clamp(0, self.shot.w as i32 - 1) as u32;
        let y = y.clamp(0, self.shot.h as i32 - 1) as u32;
        let i = ((y * self.shot.w + x) * 4) as usize;
        (self.shot.bgra[i], self.shot.bgra[i + 1], self.shot.bgra[i + 2])
    }

    /// Лупа — только когда нужна точность.
    fn loupe_on(&self) -> bool {
        self.markup.is_none() && (self.mode == Mode::Pipette || self.ctrl || self.keys_at.is_some())
    }

    fn draw(&self) -> Result<()> {
        let s = self.scale;
        let cv = &self.cv;
        let dim = color(0.0, 0.0, 0.0, 0.43);
        let dark = color(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0, 0.92);
        unsafe {
            cv.rt.BeginDraw();
            cv.rt.DrawBitmap(&self.bmp, None, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
        }
        let area = self.markup.as_ref().map(|m| m.area).or(self.sel).or(self.hover);
        let f = self.full.f();
        match area {
            Some(a) => {
                let a = a.f();
                // затемнение — четыре полосы вокруг выделения
                cv.fill(D2D_RECT_F { bottom: a.top, ..f }, dim);
                cv.fill(D2D_RECT_F { top: a.bottom, ..f }, dim);
                cv.fill(
                    D2D_RECT_F {
                        left: f.left,
                        top: a.top,
                        right: a.left,
                        bottom: a.bottom,
                    },
                    dim,
                );
                cv.fill(
                    D2D_RECT_F {
                        left: a.right,
                        top: a.top,
                        right: f.right,
                        bottom: a.bottom,
                    },
                    dim,
                );
                let stroke = if self.sel.is_some() { 1.5 } else { 2.0 };
                if self.markup.is_none() {
                    cv.frame(
                        a,
                        color(1.0, 1.0, 1.0, if self.sel.is_some() { 1.0 } else { 0.85 }),
                        (stroke * s).round().max(1.0),
                    );
                }
            }
            None if self.mode == Mode::Pipette => {} // цвета не затемняем
            None => cv.fill(f, dim),
        }

        if let Some(m) = &self.markup {
            m.draw_items(cv);
            if self.saving {
                return unsafe { cv.rt.EndDraw(None, None) };
            }
            m.draw_ui(cv);
        }

        // размер области — под её левым нижним углом (у края экрана — внутри); с пометками — над левым верхним
        if let Some(a) = area {
            let real = self.edit.as_ref().map_or(a, |e| e.part(&a));
            let text = format!("{} × {}", real.w(), real.h());
            let ph = cv.measure(&text, &cv.small).map_or(20.0, |m| m.2 + 10.0 * s);
            let mut y = a.b as f32 + 6.0 * s;
            if self.markup.is_some() {
                y = a.t as f32 - ph - 9.0 * s;
            } else if y + ph > self.full.b as f32 {
                y = a.b as f32 - ph - 6.0 * s;
            }
            cv.pill(&text, &cv.small, a.l as f32, y.max(0.0), dark);
        }

        // подсказка сверху по центру монитора, нижние углы скруглены
        // пока тянут — не мешает увидеть, что под ней
        if self.start.is_none() {
            let hint = if self.markup.is_some() { MARK_HINT } else { self.mode.hint() };
            if let Some((lay, tw, th)) = cv.measure(hint, &cv.fmt) {
                let (pw, ph) = (tw + 36.0 * s, th + 20.0 * s);
                let x = (self.mon.l + self.mon.r) as f32 / 2.0 - pw / 2.0;
                let y = self.mon.t as f32;
                let r = 16.0 * s;
                // пометки под подсказкой не прячем
                let under = R {
                    l: x as i32,
                    t: y as i32,
                    r: (x + pw) as i32,
                    b: (y + ph) as i32,
                };
                if self.markup.as_ref().is_none_or(|m| m.area.clip(&under).is_none()) {
                    cv.round(
                        D2D_RECT_F {
                            left: x,
                            top: y - r,
                            right: x + pw,
                            bottom: y + ph,
                        },
                        r,
                        color(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0, 1.0),
                    );
                    cv.layout(x + 18.0 * s, y + 10.0 * s, &lay, color(1.0, 1.0, 1.0, 1.0));
                }
            }
        }

        if self.loupe_on() {
            self.draw_loupe();
        }
        unsafe { cv.rt.EndDraw(None, None) }
    }

    /// Лупа у курсора: пиксели крупно, центральный обведён, под ней цвет и координаты.
    fn draw_loupe(&self) {
        let s = self.scale;
        let cv = &self.cv;
        let (cx, cy) = self.cursor;
        let size = (120.0 * s).round();
        let cell = size / ZOOM_PX as f32;
        let gap = 22.0 * s;
        let label_h = 28.0 * s;
        // справа снизу от курсора; у края монитора — с другой стороны
        let mut x = cx as f32 + gap;
        let mut y = cy as f32 + gap;
        let m = if self.mon.contains(cx, cy) { self.mon } else { self.full };
        if x + size > m.r as f32 {
            x = cx as f32 - gap - size;
        }
        if y + size + label_h > m.b as f32 {
            y = cy as f32 - gap - size - label_h;
        }
        let bx = D2D_RECT_F {
            left: x,
            top: y,
            right: x + size,
            bottom: y + size,
        };
        cv.fill(bx, color(0.0, 0.0, 0.0, 1.0));
        // видимая часть экрана в лупе (у краёв экрана — только то, что есть)
        let half = ZOOM_PX / 2;
        let (sx0, sy0) = (cx - half, cy - half);
        let src = R {
            l: sx0,
            t: sy0,
            r: sx0 + ZOOM_PX,
            b: sy0 + ZOOM_PX,
        };
        if let Some(v) = src.clip(&self.full) {
            let dst = D2D_RECT_F {
                left: x + (v.l - sx0) as f32 * cell,
                top: y + (v.t - sy0) as f32 * cell,
                right: x + (v.r - sx0) as f32 * cell,
                bottom: y + (v.b - sy0) as f32 * cell,
            };
            unsafe {
                cv.rt
                    .DrawBitmap(&self.bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Some(&v.f()));
            }
        }
        let c0 = x + half as f32 * cell;
        let r0 = y + half as f32 * cell;
        // белый прицел с тёмной каймой: виден и на белом, и на чёрном
        let line = (1.5 * s).max(1.0);
        let grown = |r: &D2D_RECT_F, by: f32| D2D_RECT_F {
            left: r.left - by,
            top: r.top - by,
            right: r.right + by,
            bottom: r.bottom + by,
        };
        let aim = D2D_RECT_F {
            left: c0,
            top: r0,
            right: c0 + cell,
            bottom: r0 + cell,
        };
        for r in [&aim, &bx] {
            cv.frame(grown(r, line), color(0.0, 0.0, 0.0, 0.75), line);
            cv.frame(*r, color(1.0, 1.0, 1.0, 1.0), line);
        }
        let (b, g, r) = self.pixel(cx, cy);
        let text = format!("      {}   {}, {}", hex(b, g, r), cx, cy);
        let sw = 12.0 * s;
        let top = y + size + 4.0 * s;
        let (pw, ph) = cv.pill(&text, &cv.small, x, top, color(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0, 0.92));
        // квадратик цвета в начале плашки (место под него — пробелы в тексте)
        let ly = top + (ph - sw) / 2.0;
        let sq = D2D_RECT_F {
            left: x + 10.0 * s,
            top: ly,
            right: x + 10.0 * s + sw,
            bottom: ly + sw,
        };
        if pw > 0.0 {
            cv.fill(sq, color(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0));
            cv.frame(sq, color(1.0, 1.0, 1.0, 0.8), 1.0);
        }
    }
}

fn window_target(factory: &ID2D1Factory1, hwnd: HWND, full: R) -> Result<ID2D1RenderTarget> {
    let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: D2D_SIZE_U {
            width: full.w() as u32,
            height: full.h() as u32,
        },
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };
    unsafe { factory.CreateHwndRenderTarget(&target_props(D2D1_ALPHA_MODE_IGNORE), &hp)?.cast() }
}

fn target_props(alpha: D2D1_ALPHA_MODE) -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: alpha,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    }
}

/// Картинка в памяти, в которую можно рисовать.
fn paper(factory: &ID2D1Factory1, s: &Shot) -> Result<(IWICBitmap, ID2D1RenderTarget)> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bmp = wic.CreateBitmapFromMemory(s.w, s.h, &GUID_WICPixelFormat32bppPBGRA, s.w * 4, &s.bgra)?;
        let rt = factory.CreateWicBitmapRenderTarget(&bmp, &target_props(D2D1_ALPHA_MODE_PREMULTIPLIED))?;
        Ok((bmp, rt))
    }
}

/// Снимок с пометками: сам снимок — пиксель в пиксель, пометки поверх.
fn compose(cv: &Canvas, m: &Markup, crop: Shot, place: Matrix3x2) -> Result<Shot> {
    let (bmp, rt) = paper(&cv.factory, &crop)?;
    let c = Canvas::new(&cv.factory, rt, cv.scale)?;
    let mut out = crop;
    unsafe {
        c.rt.BeginDraw();
        c.rt.SetTransform(&place);
        m.draw_items(&c);
        c.rt.EndDraw(None, None)?;
        bmp.CopyPixels(std::ptr::null(), out.w * 4, &mut out.bgra)?;
    }
    for p in out.bgra.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    Ok(out)
}

/// Слой без окна для снимков CI: те же сообщения мыши, что и вживую, и готовый кадр после каждого шага.
#[cfg(test)]
pub fn film(shot: Shot, mut frame: impl FnMut(&str, Shot)) -> Result<()> {
    let factory: ID2D1Factory1 = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
    let full = R {
        l: 0,
        t: 0,
        r: shot.w as i32,
        b: shot.h as i32,
    };
    let (bmp, rt) = paper(&factory, &shot)?;
    let wins = vec![R { l: 60, t: 90, r: 700, b: 500 }];
    let (w, h) = (shot.w, shot.h);
    let mut ov = Overlay::new(&factory, rt, HWND::default(), Mode::Region, shot, (full, full, (0, 0)), wins, 1.25, (300, 300))?;
    let mut snap = |ov: &Overlay, name: &str| -> Result<()> {
        ov.draw()?;
        let mut bgra = vec![0; (w * h * 4) as usize];
        unsafe { bmp.CopyPixels(std::ptr::null(), w * 4, &mut bgra)? };
        frame(name, Shot { w, h, bgra });
        Ok(())
    };
    let send = |ov: &mut Overlay, m: u32, x: i32, y: i32| {
        ov.on(m, WPARAM(0), LPARAM((y << 16 | x) as isize));
    };
    let pull = |ov: &mut Overlay, pts: &[(i32, i32)]| {
        send(ov, WM_LBUTTONDOWN, pts[0].0, pts[0].1);
        pts.iter().for_each(|p| send(ov, WM_MOUSEMOVE, p.0, p.1));
        let l = pts[pts.len() - 1];
        send(ov, WM_LBUTTONUP, l.0, l.1);
    };
    snap(&ov, "shot-1-window")?;
    ov.ctrl = true;
    snap(&ov, "shot-2-loupe")?;
    ov.ctrl = false;
    send(&mut ov, WM_LBUTTONDOWN, 200, 150);
    send(&mut ov, WM_MOUSEMOVE, 1050, 600);
    snap(&ov, "shot-3-drag")?;
    send(&mut ov, WM_LBUTTONUP, 1050, 600);
    assert!(ov.markup.is_some(), "после выделения — пометки");
    std::thread::sleep(Duration::from_millis(400));
    pull(&mut ov, &[(240, 190), (520, 260)]);
    for (tool, colour, pts) in [
        (1, 0, vec![(560, 190), (800, 300)]),
        (2, 1, vec![(300, 520), (560, 330)]),
        (3, 3, (0..60).map(|i| (640 + i * 5, 430 + ((i as f32 / 6.0).sin() * 40.0) as i32)).collect()),
        (4, 2, vec![(620, 540), (980, 540)]),
        (5, 4, vec![(840, 220)]),
    ] {
        if let Some(m) = &mut ov.markup {
            m.choose(tool, colour);
        }
        pull(&mut ov, &pts);
    }
    "Смотри сюда".encode_utf16().for_each(|u| {
        ov.on(WM_CHAR, WPARAM(u as usize), LPARAM(0));
    });
    snap(&ov, "shot-4-markup")?;
    ov.save();
    let (s, _) = ov.result.take().expect("снимок склеен");
    assert_eq!((s.w, s.h), (851, 451));
    frame("shot-5-result", s);

    // готовая картинка больше экрана: уменьшена, обрезана, а сохранилась в своём размере
    let src = Arc::new(Shot {
        w: 2400,
        h: 1500,
        bgra: crate::snap::sample(2400, 1500),
    });
    let mut back = Shot {
        w,
        h,
        bgra: crate::snap::sample(w, h),
    };
    let e = Edit {
        at: Edit::place(&src, &full, 1.25),
        src,
    };
    e.paint(&mut back);
    let (bmp, rt) = paper(&factory, &back)?;
    let ov = Overlay::new(
        &factory,
        rt,
        HWND::default(),
        Mode::Region,
        back,
        (full, full, (0, 0)),
        Vec::new(),
        1.25,
        (300, 300),
    )?;
    let mut ov = ov.editing(Some(e))?;
    std::thread::sleep(Duration::from_millis(400));
    if let Some(m) = &mut ov.markup {
        m.choose(2, 1);
    }
    pull(&mut ov, &[(400, 500), (700, 300)]);
    ov.draw()?;
    let mut bgra = vec![0; (w * h * 4) as usize];
    unsafe { bmp.CopyPixels(std::ptr::null(), w * 4, &mut bgra)? };
    frame("shot-6-edit", Shot { w, h, bgra });
    ov.save();
    let (s, _) = ov.result.take().expect("картинка с пометками");
    assert_eq!((s.w, s.h), (2400, 1500));
    frame("shot-7-edited", s);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Рядом живёт окно полёта с незакрашенной областью: раньше очередь у слоя не кончалась, и снимки больше не делались.
    #[test]
    fn слой_закрывается_при_соседнем_окне() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let window = || {
                let style = WS_POPUP | WS_VISIBLE;
                CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), None, style, 0, 0, 40, 40, None, None, None, None).expect("окно")
            };
            let (near, layer) = (window(), window());
            let _ = InvalidateRect(Some(near), None, true);
            close(layer, HWND::default());
            let _ = tx.send(IsWindow(Some(layer)).as_bool());
            let _ = DestroyWindow(near);
        });
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)), Ok(false));
    }

    #[test]
    fn область_по_двум_углам() {
        let r = R::span((10, 20), (5, 8));
        assert_eq!(r, R { l: 5, t: 8, r: 11, b: 21 });
        assert_eq!((r.w(), r.h()), (6, 13));
    }

    #[test]
    fn пересечение() {
        let full = R { l: 0, t: 0, r: 100, b: 50 };
        assert_eq!(R { l: -10, t: 40, r: 20, b: 80 }.clip(&full), Some(R { l: 0, t: 40, r: 20, b: 50 }));
        assert_eq!(R { l: 100, t: 0, r: 120, b: 10 }.clip(&full), None);
    }

    #[test]
    fn картинка_на_экране() {
        let pic = |w, h| Shot {
            w,
            h,
            bgra: vec![200; (w * h * 4) as usize],
        };
        let mon = R { l: 0, t: 0, r: 1000, b: 800 };
        // мелкая — как есть, крупная — целиком на мониторе
        let r = Edit::place(&pic(300, 200), &mon, 1.0);
        assert_eq!((r.w(), r.h()), (300, 200));
        let e = Edit {
            at: Edit::place(&pic(2000, 1000), &mon, 1.0),
            src: Arc::new(pic(2000, 1000)),
        };
        assert_eq!((e.at.w(), e.at.h()), (920, 460));
        // вся область — вся картинка, половина — половина
        assert_eq!(e.part(&e.at), R { l: 0, t: 0, r: 2000, b: 1000 });
        let half = R { l: e.at.l + 460, ..e.at };
        assert_eq!(
            e.part(&half),
            R {
                l: 1000,
                t: 0,
                r: 2000,
                b: 1000
            }
        );
        let mut back = pic(1000, 800);
        e.paint(&mut back);
        assert_eq!(back.bgra[0], (200 * 90 / 255) as u8);
        assert_eq!(back.bgra[((e.at.t * 1000 + e.at.l) * 4) as usize], 200);
    }

    #[test]
    fn цвет_в_hex() {
        assert_eq!(hex(0x10, 0x20, 0xFF), "#FF2010");
    }
}
