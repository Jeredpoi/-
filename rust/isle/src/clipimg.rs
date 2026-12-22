//! Картинки буфера: чтение PNG/JPG через WIC (с уменьшением для миниатюр), запись PNG, SHA1 пикселей.
//! Всё тяжёлое — в фоновом потоке: 4K-снимок кодируется сотни миллисекунд, остров не должен замирать.

use crate::media::Cover;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{GUID, HSTRING, Result};

/// Готовая картинка из фона: ключ запроса и пиксели (или None — файла нет / не прочитался).
pub struct Done {
    pub key: String,
    pub cover: Option<Cover>,
}

/// Картинка из буфера записана на диск.
pub struct Saved {
    pub file: String,
    pub hash: String,
    pub w: u32,
    pub h: u32,
    pub source: String,
}

enum Job {
    /// Прочитать файл, вписав в max_w×max_h (0 — как есть).
    Load {
        key: String,
        path: PathBuf,
        max_w: u32,
        max_h: u32,
        straight: bool,
    },
    /// Сохранить пиксели из буфера в PNG и посчитать хэш.
    Save {
        bgra: Vec<u8>,
        w: u32,
        h: u32,
        dir: PathBuf,
        source: String,
    },
}

pub enum Out {
    Loaded(Done),
    Saved(Option<Saved>),
}

pub struct Worker {
    tx: Sender<Job>,
    rx: Mutex<Receiver<Out>>,
}

impl Worker {
    /// Поток работает, пока жив остров; о готовом сообщает окну сообщением `msg`.
    pub fn start(hwnd: HWND, msg: u32) -> Worker {
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel::<Out>();
        let h = hwnd.0 as isize;
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let wic: Option<IWICImagingFactory> = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
            for job in jobs {
                let out = match (&wic, job) {
                    (
                        Some(f),
                        Job::Load {
                            key,
                            path,
                            max_w,
                            max_h,
                            straight,
                        },
                    ) => Out::Loaded(Done {
                        key,
                        cover: load(f, &path, max_w, max_h, straight).ok(),
                    }),
                    (None, Job::Load { key, .. }) => Out::Loaded(Done { key, cover: None }),
                    (Some(f), Job::Save { bgra, w, h, dir, source }) => Out::Saved(save(f, &bgra, w, h, &dir, source)),
                    (None, Job::Save { .. }) => Out::Saved(None),
                };
                if done.send(out).is_err() {
                    break;
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
            }
        });
        Worker { tx, rx: Mutex::new(rx) }
    }

    /// `straight` — пиксели без домножения на альфу (для буфера обмена), иначе — для Direct2D.
    pub fn load(&self, key: String, path: PathBuf, max_w: u32, max_h: u32, straight: bool) {
        let _ = self.tx.send(Job::Load {
            key,
            path,
            max_w,
            max_h,
            straight,
        });
    }

    pub fn save(&self, bgra: Vec<u8>, w: u32, h: u32, dir: PathBuf, source: String) {
        let _ = self.tx.send(Job::Save { bgra, w, h, dir, source });
    }

    /// Всё, что готово к этому моменту.
    pub fn take(&self) -> Vec<Out> {
        self.rx.lock().map(|r| r.try_iter().collect()).unwrap_or_default()
    }
}

/// Маленькая картинка из файла; не читается — None. Поток должен быть с COM.
pub fn thumb(path: &Path, side: u32) -> Option<Cover> {
    let f: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
    load(&f, path, side, side, false).ok()
}

fn load(f: &IWICImagingFactory, path: &Path, max_w: u32, max_h: u32, straight: bool) -> Result<Cover> {
    unsafe {
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        fitted(f, dec.GetFrame(0)?.into(), max_w, max_h, straight)
    }
}

/// Пиксели картинки, вписанной в рамку (0 — как есть).
fn fitted(f: &IWICImagingFactory, src: IWICBitmapSource, max_w: u32, max_h: u32, straight: bool) -> Result<Cover> {
    unsafe {
        let (mut w, mut h) = (0u32, 0u32);
        src.GetSize(&mut w, &mut h)?;
        let (src, w, h) = if max_w > 0 && (w > max_w || h > max_h) {
            let k = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
            let (nw, nh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
            let sc = f.CreateBitmapScaler()?;
            sc.Initialize(&src, nw, nh, WICBitmapInterpolationModeFant)?;
            (sc.into(), nw, nh)
        } else {
            (src, w, h)
        };
        let conv = f.CreateFormatConverter()?;
        let fmt = if straight {
            GUID_WICPixelFormat32bppBGRA
        } else {
            GUID_WICPixelFormat32bppPBGRA
        };
        conv.Initialize(&src, &fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Cover { w, h, bgra })
    }
}

/// Что уменьшить для чата.
pub enum Source {
    File(PathBuf),
    /// BGRA сверху вниз, альфа не умножена
    Pixels(Vec<u8>, u32, u32),
}

/// Копия картинки для ИИ: не больше 1568 точек по стороне, JPEG на белом. Возвращает путь.
pub fn shrink(src: Source, dir: &Path) -> Option<String> {
    const MAX: u32 = 1568;
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let made = || -> Result<PathBuf> {
        unsafe {
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let c = match src {
                Source::File(p) => load(&f, &p, MAX, MAX, true)?,
                Source::Pixels(px, w, h) => {
                    let b = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, &px)?;
                    fitted(&f, b.into(), MAX, MAX, true)?
                }
            };
            let mut bgr = Vec::with_capacity((c.w * c.h * 3) as usize);
            for p in c.bgra.as_chunks::<4>().0 {
                let a = p[3] as u32;
                bgr.extend(p[..3].iter().map(|&v| ((v as u32 * a + 255 * (255 - a)) / 255) as u8));
            }
            let _ = std::fs::create_dir_all(dir);
            let path = dir.join(format!("{}.jpg", new_id()));
            write(&f, &GUID_ContainerFormatJpeg, &GUID_WICPixelFormat24bppBGR, &bgr, c.w, c.h, 3, &path)?;
            Ok(path)
        }
    };
    match made() {
        Ok(p) => Some(p.to_string_lossy().into_owned()),
        Err(e) => {
            crate::journal::debug("chat", &format!("картинка не уменьшилась: {:#x}", e.code().0));
            None
        }
    }
}

fn save(f: &IWICImagingFactory, bgra: &[u8], w: u32, h: u32, dir: &Path, source: String) -> Option<Saved> {
    let hash = sha1_hex(bgra)?;
    let _ = std::fs::create_dir_all(dir);
    let file = format!("{}.png", new_id());
    let path = dir.join(&file);
    let r = unsafe { write_png(f, bgra, w, h, &path) };
    if let Err(e) = r {
        crate::journal::error("clipboard", &format!("картинка не записалась: {e}"));
        let _ = std::fs::remove_file(&path);
        return None;
    }
    Some(Saved { file, hash, w, h, source })
}

unsafe fn write_png(f: &IWICImagingFactory, bgra: &[u8], w: u32, h: u32, path: &Path) -> Result<()> {
    unsafe { write(f, &GUID_ContainerFormatPng, &GUID_WICPixelFormat32bppBGRA, bgra, w, h, 4, path) }
}

#[allow(clippy::too_many_arguments)]
unsafe fn write(f: &IWICImagingFactory, kind: &GUID, pixel: &GUID, px: &[u8], w: u32, h: u32, bytes: u32, path: &Path) -> Result<()> {
    unsafe {
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
        let enc = f.CreateEncoder(kind, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut fmt = *pixel;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WritePixels(h, w * bytes, px)?;
        frame.Commit()?;
        enc.Commit()
    }
}

/// SHA1 пикселей шестнадцатеричной строкой заглавными — как `Convert.ToHexString(SHA1.HashData(px))` в C#.
pub fn sha1_hex(data: &[u8]) -> Option<String> {
    let mut out = [0u8; 20];
    let st = unsafe { BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, data, &mut out) };
    st.is_ok().then(|| out.iter().map(|b| format!("{b:02X}")).collect())
}

/// Имя файла как `Guid.NewGuid().ToString("N")`: 32 шестнадцатеричных знака.
pub fn new_id() -> String {
    let mut g = windows::core::GUID::zeroed();
    if let Ok(n) = windows::core::GUID::new() {
        g = n;
    }
    format!(
        "{:08x}{:04x}{:04x}{}",
        g.data1,
        g.data2,
        g.data3,
        g.data4.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn хэш_как_в_csharp() {
        assert_eq!(sha1_hex(b"abc").as_deref(), Some("A9993E364706816ABA3E25717850C26C9CD0D89D"));
        assert_eq!(new_id().len(), 32);
    }
}
