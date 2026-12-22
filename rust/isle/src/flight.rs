//! Снимок плавно уменьшается и улетает в остров — как `ShotFlight` в C#. Своё сквозное окошко на весь путь; картинка лежит
//! в видеопамяти один раз, двигает и уменьшает её композиция Windows, поэтому кадры идут в такт монитору и ничего не перерисовывается.

use std::f32::consts::PI;
use std::time::Instant;

use crate::shots::Shot;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};
use windows_numerics::Matrix3x2;

/// Сначала снимок «щёлкает» на месте, потом летит, с.
const HOLD: f32 = 0.16;
const FLY: f32 = 0.9;

/// Место картинки: середина, ширина, высота (пиксели экрана).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Где картинка через `t` секунд и насколько она видна.
fn place(from: Spot, to: Spot, t: f32) -> (Spot, f32) {
    // лёгкое «нажатие» на месте: глаз успевает понять, что сейчас будет
    let pop = if t < HOLD { 1.0 - 0.03 * (PI * t / HOLD).sin() } else { 1.0 };
    let u = ((t - HOLD) / FLY).clamp(0.0, 1.0);
    let size = (1.0 - (PI * u).cos()) / 2.0;
    let way = if u < 0.5 { 4.0 * u * u * u } else { 1.0 - (2.0 - 2.0 * u).powi(3) / 2.0 };
    let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let s = Spot {
        x: mix(from.x, to.x, way),
        y: mix(from.y, to.y, way),
        w: mix(from.w, to.w, size) * pop,
        h: mix(from.h, to.h, size) * pop,
    };
    (s, if u > 0.82 { (1.0 - u) / 0.18 } else { 1.0 })
}

/// Куда лететь: середина чёлки, высота — 80 % чёлки, пропорции снимка.
fn target(island: HWND, from: Spot) -> Option<Spot> {
    let mut r = RECT::default();
    let k = unsafe {
        GetWindowRect(island, &mut r).ok()?;
        crate::island::DPI.load(std::sync::atomic::Ordering::Relaxed) as f32 / 96.0
    };
    let h = 34.0 * k;
    let th = (h * 0.8).max(20.0);
    Some(Spot {
        x: (r.left + r.right) as f32 / 2.0,
        y: r.top as f32 + h / 2.0,
        w: (th * from.w / from.h.max(1.0)).min(210.0 * k * 0.8),
        h: th,
    })
}

/// Скруглить углы картинки (альфа умножена на цвет).
fn round_corners(s: &Shot, radius: f32) -> Vec<u8> {
    let mut px = s.bgra.clone();
    let r = radius.min(s.w.min(s.h) as f32 / 2.0);
    let n = r.ceil() as u32;
    for y in (0..n).chain(s.h - n.min(s.h)..s.h) {
        for x in (0..n).chain(s.w - n.min(s.w)..s.w) {
            // расстояние до середины ближнего угла
            let d = |v: u32, size: u32| {
                let v = v as f32 + 0.5;
                (r - v).max(v - (size as f32 - r)).max(0.0)
            };
            let a = (r + 0.5 - d(x, s.w).hypot(d(y, s.h))).clamp(0.0, 1.0);
            let i = ((y * s.w + x) * 4) as usize;
            // угол маленького снимка попадает в обход дважды — берём из исходника, а не умножаем повторно
            for (p, v) in px[i..i + 4].iter_mut().zip(&s.bgra[i..i + 4]) {
                *p = (*v as f32 * a).round() as u8;
            }
        }
    }
    px
}

struct Stage {
    comp: IDCompositionDevice,
    visual: IDCompositionVisual,
    fade: IDCompositionEffectGroup,
    _target: IDCompositionTarget,
    _swap: IDXGISwapChain1,
}

impl Stage {
    fn new(hwnd: HWND, s: &Shot, radius: f32) -> Result<Self> {
        unsafe {
            let make = |kind| {
                let mut d: Option<ID3D11Device> = None;
                let mut c: Option<ID3D11DeviceContext> = None;
                D3D11CreateDevice(
                    None,
                    kind,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d),
                    None,
                    Some(&mut c),
                )
                .map(|_| (d, c))
            };
            let (Some(d3d), Some(ctx)) = make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| make(D3D_DRIVER_TYPE_WARP))? else {
                return Err(E_FAIL.into());
            };
            let dxgi: IDXGIDevice = d3d.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: s.w,
                Height: s.h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForComposition(&dxgi, &desc, None)?;
            let back: ID3D11Texture2D = swap.GetBuffer(0)?;
            let px = round_corners(s, radius);
            ctx.UpdateSubresource(&back, 0, None, px.as_ptr().cast(), s.w * 4, 0);
            swap.Present(0, DXGI_PRESENT(0)).ok()?;

            let comp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = comp.CreateTargetForHwnd(hwnd, true)?;
            let visual = comp.CreateVisual()?;
            visual.SetContent(&swap)?;
            visual.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            let fade = comp.CreateEffectGroup()?;
            visual.SetEffect(&fade)?;
            target.SetRoot(&visual)?;
            Ok(Self {
                comp,
                visual,
                fade,
                _target: target,
                _swap: swap,
            })
        }
    }

    /// `s` — в пикселях окна.
    fn show(&self, s: Spot, alpha: f32, (w, h): (f32, f32)) -> Result<()> {
        let m = Matrix3x2 {
            m11: s.w / w,
            m12: 0.0,
            m21: 0.0,
            m22: s.h / h,
            m31: s.x - s.w / 2.0,
            m32: s.y - s.h / 2.0,
        };
        unsafe {
            self.visual.SetTransform2(&m)?;
            self.fade.SetOpacity2(alpha)?;
            self.comp.Commit()
        }
    }
}

/// Пустить снимок с места `at` в остров и дождаться конца. `shown` — окошко уже на экране, слой под ним можно убрать;
/// вызывается всегда, даже если полёт не вышел.
pub fn fly(island: HWND, shot: &Shot, at: RECT, shown: impl FnOnce()) {
    let mut shown = Some(shown);
    if let Err(e) = run(island, shot, at, &mut shown) {
        crate::journal::warn("capture", &format!("полёт снимка не вышел ({})", e.code()));
    }
    if let Some(f) = shown {
        f();
    }
}

fn run(island: HWND, shot: &Shot, at: RECT, shown: &mut Option<impl FnOnce()>) -> Result<()> {
    let (w, h) = ((at.right - at.left) as f32, (at.bottom - at.top) as f32);
    let from = Spot {
        x: at.left as f32 + w / 2.0,
        y: at.top as f32 + h / 2.0,
        w,
        h,
    };
    let to = target(island, from).ok_or_else(|| windows::core::Error::from(E_FAIL))?;
    // окно — на весь путь
    let edge = |a: f32, b: f32, sa: f32, sb: f32| ((a - sa / 2.0).min(b - sb / 2.0).floor() as i32, (a + sa / 2.0).max(b + sb / 2.0).ceil() as i32);
    let ((l, r), (t, b)) = (edge(from.x, to.x, from.w, to.w), edge(from.y, to.y, from.h, to.h));
    let local = |s: Spot| Spot {
        x: s.x - l as f32,
        y: s.y - t as f32,
        ..s
    };
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleShotFlight");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc); // второй раз вернёт 0 — класс уже есть
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class,
            w!("Isle — полёт снимка"),
            WS_POPUP,
            l,
            t,
            r - l,
            b - t,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        let mut go = || -> Result<()> {
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            // следующий снимок можно сделать, не дожидаясь конца полёта, — летящего в нём быть не должно
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let stage = Stage::new(hwnd, shot, 10.0 * scale)?;
            stage.show(local(from), 1.0, (w, h))?;
            SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
            // слой убираем, только когда окошко точно видно: иначе снимок на кадр пропадал
            for _ in 0..2 {
                let _ = DwmFlush();
            }
            if let Some(f) = shown.take() {
                f();
            }
            let (start, mut frames) = (Instant::now(), 0u32);
            loop {
                let t = start.elapsed().as_secs_f32();
                let (s, a) = place(from, to, t);
                stage.show(local(s), a, (w, h))?;
                frames += 1;
                if t >= HOLD + FLY {
                    break;
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                // следующий кадр — когда композиция приняла этот
                if stage.comp.WaitForCommitCompletion().is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
            }
            crate::journal::debug(
                "capture",
                &format!("полёт снимка: {:.0} кадров/с", frames as f32 / start.elapsed().as_secs_f32()),
            );
            Ok(())
        };
        let res = go();
        let _ = DestroyWindow(hwnd);
        res
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn путь_снимка() {
        let from = Spot {
            x: 900.0,
            y: 800.0,
            w: 600.0,
            h: 400.0,
        };
        let to = Spot {
            x: 960.0,
            y: 20.0,
            w: 40.0,
            h: 27.0,
        };
        assert_eq!(place(from, to, 0.0), (from, 1.0));
        let (end, a) = place(from, to, HOLD + FLY);
        assert!((end.x - to.x).abs() < 0.1 && (end.y - to.y).abs() < 0.1 && (end.w - to.w).abs() < 0.1 && a < 0.01);
        // после «щелчка» только уменьшается и поднимается, без скачков
        let mut last = place(from, to, HOLD).0;
        for i in 1..=100 {
            let s = place(from, to, HOLD + FLY * i as f32 / 100.0).0;
            assert!(s.w <= last.w && s.y <= last.y && last.y - s.y < 40.0);
            last = s;
        }
    }

    #[test]
    fn углы_скруглены() {
        let s = Shot {
            w: 40,
            h: 30,
            bgra: vec![255; 40 * 30 * 4],
        };
        let px = round_corners(&s, 10.0);
        let a = |x: usize, y: usize| px[(y * 40 + x) * 4 + 3];
        assert_eq!((a(0, 0), a(39, 0), a(0, 29), a(39, 29)), (0, 0, 0, 0));
        assert_eq!((a(20, 0), a(0, 15), a(20, 15)), (255, 255, 255));
        // крошечный снимок не роняет программу
        assert_eq!(round_corners(&s.crop(0, 0, 1, 1), 10.0).len(), 4);
    }
}
