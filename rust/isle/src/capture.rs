//! Слой выделения области поверх «замороженного» снимка экрана — как `CaptureOverlay` C#-версии.
//! Своё окно на весь виртуальный экран в отдельном потоке, рисует Direct2D (HwndRenderTarget, пиксель в пиксель):
//! затемнение вокруг выделения, рамка с размерами, лупа с цветом под курсором, подсветка окна под курсором.
//! Мышь: тянуть — область, клик — окно под курсором. Enter — выделенное или весь экран под курсором, Esc / правая кнопка — отмена.

use std::cell::RefCell;

use crate::shots::Shot;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

const TIMER_ESC: usize = 1;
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
    fn contains(&self, x: i32, y: i32) -> bool {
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
    fn f(&self) -> D2D_RECT_F {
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
}

impl Mode {
    fn hint(self) -> &'static str {
        match self {
            Mode::Region => "Выдели область или кликни по окну · Enter — весь экран · Esc — отмена",
            Mode::Ocr => "Выдели текст для распознавания · Esc — отмена",
            Mode::Qr => "Выдели QR-код · Esc — отмена",
            Mode::Pipette => "Наведи и кликни, чтобы скопировать цвет · Esc — отмена",
        }
    }
}

enum After {
    Nothing,
    Capture,
    Close,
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
    rt: ID2D1HwndRenderTarget,
    bmp: ID2D1Bitmap,
    brush: ID2D1SolidColorBrush,
    dw: IDWriteFactory,
    fmt: IDWriteTextFormat,
    small: IDWriteTextFormat,
    cursor: (i32, i32),
    start: Option<(i32, i32)>,
    sel: Option<R>,
    hover: Option<R>,
    result: Option<R>,
    esc_was_down: bool,
    esc_armed: bool,
}

thread_local! {
    static OV: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

/// Открыть слой и дождаться выбора. Вернёт вырезанную область или None (отмена, ошибка).
pub fn run(mode: Mode) -> Option<Shot> {
    let t = std::time::Instant::now();
    unsafe {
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
        let shot = match grab(vx, vy, vw, vh) {
            Ok(s) => s,
            Err(e) => {
                crate::journal::error("capture", &format!("экран не снят ({})", e.code()));
                return None;
            }
        };
        let full = R { l: 0, t: 0, r: vw, b: vh };
        let wins = windows_at_shot(vx, vy, &full);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mon = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let m = mi.rcMonitor;
            R {
                l: m.left - vx,
                t: m.top - vy,
                r: m.right - vx,
                b: m.bottom - vy,
            }
            .clip(&full)
            .unwrap_or(full)
        } else {
            full
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx.max(96) as f32 / 96.0;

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
        let ov = match Overlay::new(hwnd, mode, shot, full, mon, wins, scale) {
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
        let ov = OV.with(|o| o.borrow_mut().take())?;
        let Some(r) = ov.result.and_then(|r| r.clip(&ov.full)) else {
            crate::journal::info("capture", "выделение отменено");
            return None;
        };
        Some(ov.shot.crop(r.l as u32, r.t as u32, r.w() as u32, r.h() as u32))
    }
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
        res
    }
}

/// Видимые окна других программ сверху вниз (рамка без тени — как их видно на снимке).
fn windows_at_shot(vx: i32, vy: i32, full: &R) -> Vec<R> {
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
                out.push(c);
            }
        }
    }
    out
}

/// Windows не даёт фоновой программе просто забрать фокус — без него не дошёл бы Esc.
fn force_foreground(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let ft = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = ft != 0 && ft != me && AttachThreadInput(me, ft, true).as_bool();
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
                    After::Capture => {
                        SetCapture(hwnd);
                    }
                    After::Close => {
                        let _ = ReleaseCapture();
                        let _ = DestroyWindow(hwnd);
                    }
                }
                LRESULT(v)
            }
            None => match msg {
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            },
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Цвет пикселя как «#RRGGBB».
pub fn hex(b: u8, g: u8, r: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

impl Overlay {
    fn new(hwnd: HWND, mode: Mode, shot: Shot, full: R, mon: R, wins: Vec<R>, scale: f32) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let pf = D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            };
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: pf,
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: full.w() as u32,
                    height: full.h() as u32,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = factory.CreateHwndRenderTarget(&props, &hp)?;
            rt.SetDpi(96.0, 96.0);
            let max = rt.GetMaximumBitmapSize();
            if shot.w > max || shot.h > max {
                crate::journal::warn("capture", &format!("экран {}×{} больше предела видеокарты {max}", shot.w, shot.h));
                return Err(E_INVALIDARG.into());
            }
            let bp = D2D1_BITMAP_PROPERTIES {
                pixelFormat: pf,
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bmp = rt.CreateBitmap(
                D2D_SIZE_U { width: shot.w, height: shot.h },
                Some(shot.bgra.as_ptr() as *const _),
                shot.w * 4,
                &bp,
            )?;
            let brush = rt.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 1.0), None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tf = |size: f32| {
                dw.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!("ru-ru"),
                )
            };
            let fmt = tf(13.0)?;
            let small = tf(12.0)?;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            let mut ov = Overlay {
                hwnd,
                mode,
                shot,
                full,
                mon,
                wins,
                scale,
                rt,
                bmp,
                brush,
                dw,
                fmt,
                small,
                cursor: (pt.x, pt.y),
                start: None,
                sel: None,
                hover: None,
                result: None,
                esc_was_down: true,
                esc_armed: false,
            };
            ov.hover = ov.window_at(pt.x, pt.y);
            Ok(ov)
        }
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
                if let Some(s) = self.start {
                    let moved = (self.cursor.0 - s.0).abs() > 3 || (self.cursor.1 - s.1).abs() > 3;
                    if moved || self.sel.is_some() {
                        self.sel = R::span(s, self.cursor).clip(&self.full);
                        self.hover = None;
                    }
                } else {
                    self.hover = self.window_at(self.cursor.0, self.cursor.1);
                }
                self.invalidate();
                done
            }
            WM_LBUTTONDOWN => {
                self.cursor = pos();
                if self.mode == Mode::Pipette {
                    let (x, y) = self.cursor;
                    return self.finish(Some(R {
                        l: x,
                        t: y,
                        r: x + 1,
                        b: y + 1,
                    }));
                }
                self.start = Some(self.cursor);
                self.sel = None;
                Some((0, After::Capture))
            }
            WM_LBUTTONUP => {
                if self.start.take().is_none() {
                    return done;
                }
                self.cursor = pos();
                // протянули совсем чуть-чуть — считаем кликом по окну под курсором
                let pick = match self.sel.take() {
                    Some(r) if r.w() >= 4 && r.h() >= 4 => Some(r),
                    _ => self.window_at(self.cursor.0, self.cursor.1),
                };
                self.finish(pick)
            }
            WM_RBUTTONDOWN => self.finish(None),
            WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
                VK_ESCAPE => self.finish(None),
                VK_RETURN if self.mode == Mode::Pipette => {
                    let (x, y) = self.cursor;
                    self.finish(Some(R {
                        l: x,
                        t: y,
                        r: x + 1,
                        b: y + 1,
                    }))
                }
                VK_RETURN => {
                    let r = self.sel.unwrap_or(self.mon);
                    self.finish(Some(r))
                }
                _ => done,
            },
            WM_TIMER => {
                // запасной путь для Esc: если Windows не сделала слой передним окном, клавиша до него не дойдёт
                let down = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0;
                let fire = down && !self.esc_was_down && self.esc_armed;
                self.esc_was_down = down;
                self.esc_armed = true; // Esc, зажатый ещё до открытия слоя, не считается
                if fire { self.finish(None) } else { done }
            }
            WM_SETCURSOR => {
                unsafe {
                    if let Ok(c) = LoadCursorW(None, IDC_CROSS) {
                        SetCursor(Some(c));
                    }
                }
                Some((1, After::Nothing))
            }
            WM_PAINT => {
                self.draw();
                unsafe {
                    let _ = ValidateRect(Some(self.hwnd), None);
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

    fn finish(&mut self, r: Option<R>) -> Option<(isize, After)> {
        self.result = r;
        Some((0, After::Close))
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn fill(&self, r: D2D_RECT_F, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            self.rt.FillRectangle(&r, &self.brush);
        }
    }

    fn frame(&self, r: D2D_RECT_F, c: D2D1_COLOR_F, width: f32) {
        unsafe {
            self.brush.SetColor(&c);
            let h = width / 2.0;
            let r = D2D_RECT_F {
                left: r.left + h,
                top: r.top + h,
                right: r.right - h,
                bottom: r.bottom - h,
            };
            self.rt.DrawRectangle(&r, &self.brush, width, None);
        }
    }

    fn round(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
    }

    /// Размер надписи.
    fn measure(&self, s: &[u16], fmt: &IDWriteTextFormat) -> Option<(IDWriteTextLayout, f32, f32)> {
        unsafe {
            let lay = self.dw.CreateTextLayout(s, fmt, 4000.0, 400.0).ok()?;
            let mut m = DWRITE_TEXT_METRICS::default();
            lay.GetMetrics(&mut m).ok()?;
            Some((lay, m.widthIncludingTrailingWhitespace, m.height))
        }
    }

    /// Плашка с текстом; (x, y) — левый верхний угол, вернёт размер плашки.
    fn pill(&self, text: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, bg: D2D1_COLOR_F) -> (f32, f32) {
        let s = self.scale;
        let Some((lay, tw, th)) = self.measure(&wide(text), fmt) else {
            return (0.0, 0.0);
        };
        let (pw, ph) = (tw + 20.0 * s, th + 10.0 * s);
        self.round(
            D2D_RECT_F {
                left: x,
                top: y,
                right: x + pw,
                bottom: y + ph,
            },
            ph / 2.0,
            bg,
        );
        unsafe {
            self.brush.SetColor(&color(1.0, 1.0, 1.0, 1.0));
            self.rt
                .DrawTextLayout(crate::gfx::pt(x + 10.0 * s, y + 5.0 * s), &lay, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        (pw, ph)
    }

    fn pixel(&self, x: i32, y: i32) -> (u8, u8, u8) {
        let x = x.clamp(0, self.shot.w as i32 - 1) as u32;
        let y = y.clamp(0, self.shot.h as i32 - 1) as u32;
        let i = ((y * self.shot.w + x) * 4) as usize;
        (self.shot.bgra[i], self.shot.bgra[i + 1], self.shot.bgra[i + 2])
    }

    fn draw(&self) {
        let s = self.scale;
        let dim = color(0.0, 0.0, 0.0, 0.43);
        let dark = color(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0, 0.92);
        unsafe {
            self.rt.BeginDraw();
            self.rt.DrawBitmap(&self.bmp, None, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
        }
        let area = self.sel.or(self.hover);
        let f = self.full.f();
        match area {
            Some(a) => {
                let a = a.f();
                // затемнение — четыре полосы вокруг выделения
                self.fill(D2D_RECT_F { bottom: a.top, ..f }, dim);
                self.fill(D2D_RECT_F { top: a.bottom, ..f }, dim);
                self.fill(
                    D2D_RECT_F {
                        left: f.left,
                        top: a.top,
                        right: a.left,
                        bottom: a.bottom,
                    },
                    dim,
                );
                self.fill(
                    D2D_RECT_F {
                        left: a.right,
                        top: a.top,
                        right: f.right,
                        bottom: a.bottom,
                    },
                    dim,
                );
                let stroke = if self.sel.is_some() { 1.5 } else { 2.0 };
                self.frame(
                    a,
                    color(1.0, 1.0, 1.0, if self.sel.is_some() { 1.0 } else { 0.85 }),
                    (stroke * s).round().max(1.0),
                );
            }
            None if self.mode == Mode::Pipette => {} // цвета не затемняем
            None => self.fill(f, dim),
        }

        // размер области — под её левым нижним углом (у края экрана — внутри)
        if let Some(a) = area {
            let text = format!("{} × {}", a.w(), a.h());
            let ph = self.measure(&wide(&text), &self.small).map_or(20.0, |m| m.2 + 10.0 * s);
            let mut y = a.b as f32 + 6.0 * s;
            if y + ph > self.full.b as f32 {
                y = a.b as f32 - ph - 6.0 * s;
            }
            self.pill(&text, &self.small, a.l as f32, y.max(0.0), dark);
        }

        // подсказка сверху по центру монитора, нижние углы скруглены
        {
            let hint = self.mode.hint();
            if let Some((lay, tw, th)) = self.measure(&wide(hint), &self.fmt) {
                let (pw, ph) = (tw + 36.0 * s, th + 20.0 * s);
                let x = (self.mon.l + self.mon.r) as f32 / 2.0 - pw / 2.0;
                let y = self.mon.t as f32;
                let r = 16.0 * s;
                self.round(
                    D2D_RECT_F {
                        left: x,
                        top: y - r,
                        right: x + pw,
                        bottom: y + ph,
                    },
                    r,
                    color(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0, 1.0),
                );
                unsafe {
                    self.brush.SetColor(&color(1.0, 1.0, 1.0, 1.0));
                    self.rt
                        .DrawTextLayout(crate::gfx::pt(x + 18.0 * s, y + 10.0 * s), &lay, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
        }

        self.draw_loupe();

        unsafe {
            if let Err(e) = self.rt.EndDraw(None, None) {
                crate::journal::debug("capture", &format!("кадр слоя не нарисован ({})", e.code()));
            }
        }
    }

    /// Лупа у курсора: пиксели крупно, центральный обведён, под ней цвет и координаты.
    fn draw_loupe(&self) {
        let s = self.scale;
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
        self.fill(bx, color(0.0, 0.0, 0.0, 1.0));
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
                self.rt
                    .DrawBitmap(&self.bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Some(&v.f()));
            }
        }
        let c0 = x + half as f32 * cell;
        let r0 = y + half as f32 * cell;
        self.frame(
            D2D_RECT_F {
                left: c0,
                top: r0,
                right: c0 + cell,
                bottom: r0 + cell,
            },
            color(1.0, 1.0, 1.0, 1.0),
            (1.5 * s).max(1.0),
        );
        self.frame(bx, color(1.0, 1.0, 1.0, 0.9), (1.5 * s).max(1.0));
        let (b, g, r) = self.pixel(cx, cy);
        let text = format!("      {}   {}, {}", hex(b, g, r), cx, cy);
        let sw = 12.0 * s;
        let top = y + size + 4.0 * s;
        let (pw, ph) = self.pill(&text, &self.small, x, top, color(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0, 0.92));
        // квадратик цвета в начале плашки (место под него — пробелы в тексте)
        let ly = top + (ph - sw) / 2.0;
        let sq = D2D_RECT_F {
            left: x + 10.0 * s,
            top: ly,
            right: x + 10.0 * s + sw,
            bottom: ly + sw,
        };
        if pw > 0.0 {
            self.fill(sq, color(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0));
            self.frame(sq, color(1.0, 1.0, 1.0, 0.8), 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn цвет_в_hex() {
        assert_eq!(hex(0x10, 0x20, 0xFF), "#FF2010");
    }
}
