//! Область для записи видео: экран чуть темнеет, но остаётся живым; тянешь рамку мышью, рядом — звук, микрофон и
//! «Начать». И тонкая рамка вокруг области, пока идёт запись. Как `RecordPicker` и `RecordFrame` C#-версии.

use std::cell::RefCell;

use crate::gfx::{self, Gfx};
use crate::recorder::Area;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1PathGeometry;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

pub const SPEAKER: &str = "M4 9.5h3l4.5-4v13L7 14.5H4zM15 9a4 4 0 0 1 0 6M17.8 6.5a7.5 7.5 0 0 1 0 11";
pub const SPEAKER_OFF: &str = "M4 9.5h3l4.5-4v13L7 14.5H4zM15.5 9.5l5 5M20.5 9.5l-5 5";
pub const MIC: &str = crate::voiceacts::MIC;
pub const MIC_OFF: &str =
    "M15 6.5a3 3 0 0 0-6 0V12a3 3 0 0 0 .6 1.8M15 10.5V12a3 3 0 0 1-3 3M18 11.5a6 6 0 0 1-9.3 5M6 11.5a6 6 0 0 0 .6 2.6M12 17.5v3M4 4l16 16";

const ON: Rgba = theme::status::SUCCESS;
const RED: Rgba = theme::status::ERROR;
const PANEL: Rgba = (0.07, 0.07, 0.086, 0.95);
const WHITE: Rgba = (1.0, 1.0, 1.0, 1.0);
const BAR_W: f32 = 6.0 + 34.0 + 6.0 + 34.0 + 8.0 + 102.0 + 4.0 + 32.0 + 6.0;
const BAR_H: f32 = 46.0;

type Sel = (f32, f32, f32, f32);

#[derive(Clone, Copy, PartialEq)]
enum Btn {
    Sys,
    Mic,
    Go,
    Cancel,
}

struct Picker {
    g: Gfx,
    k: Kit,
    text: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    small: IDWriteTextFormat,
    icons: [ID2D1PathGeometry; 5],
    /// монитор: угол и размер в пикселях, масштаб
    at: (i32, i32),
    px: (i32, i32),
    s: f32,
    from: Option<(f32, f32)>,
    sel: Option<Sel>,
    sys: bool,
    mic: bool,
    hover: Option<Btn>,
    go: Option<bool>,
}

thread_local! {
    static PICK: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

/// Выбрать область на мониторе с курсором; `preset` — она уже выбрана на снимке, осталось подтвердить. Крутит свой цикл сообщений — звать из отдельного потока.
pub fn run(preset: Option<Area>, sys: bool, mic: bool) -> Option<(Area, bool, bool)> {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        if let Some(a) = preset {
            (p.x, p.y) = (a.x + a.w / 2, a.y + a.h / 2);
        }
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let m = mi.rcMonitor;
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let px = (m.right - m.left, m.bottom - m.top);
        let hinst = GetModuleHandleW(None).ok()?;
        let class = w!("IsleRecordPicker");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc); // второй раз класс уже есть — это не ошибка
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            class,
            w!("Isle — область записи"),
            WS_POPUP,
            m.left,
            m.top,
            px.0,
            px.1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?;
        let prev = GetForegroundWindow();
        match Picker::new(hwnd, (m.left, m.top), px, dx.max(96) as f32, crate::hdr::sdr_white(mon), sys, mic) {
            Ok(mut p) => {
                p.sel = preset.map(|a| {
                    let (l, t) = ((a.x - m.left).max(0) as f32, (a.y - m.top).max(0) as f32);
                    let (r, b) = ((a.x + a.w - m.left).min(px.0) as f32, (a.y + a.h - m.top).min(px.1) as f32);
                    (l / p.s, t / p.s, r / p.s, b / p.s)
                });
                p.show();
                PICK.with(|c| *c.borrow_mut() = Some(p));
            }
            Err(e) => {
                crate::journal::error("record", &format!("окно выбора не создано ({})", e.code()));
                let _ = DestroyWindow(hwnd);
                return None;
            }
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        crate::capture::force_foreground(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let p = PICK.with(|c| c.borrow_mut().take());
        let _ = DestroyWindow(hwnd);
        if !prev.is_invalid() {
            let _ = SetForegroundWindow(prev);
        }
        let p = p?;
        (p.go == Some(true)).then(|| (p.area(), p.sys, p.mic))
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let done = PICK.with(|c| {
        let mut c = c.try_borrow_mut().ok()?;
        let p = c.as_mut()?;
        let used = p.on(hwnd, msg, wp, lp);
        used.then_some(p.go.is_some())
    });
    match done {
        Some(end) => unsafe {
            if end {
                PostQuitMessage(0);
            }
            LRESULT(0)
        },
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

impl Picker {
    fn new(hwnd: HWND, at: (i32, i32), px: (i32, i32), dpi: f32, white: f32, sys: bool, mic: bool) -> Result<Self> {
        let mut g = Gfx::new(hwnd, px.0.max(1) as u32, px.1.max(1) as u32, dpi)?;
        g.white = white;
        let k = Kit::new(&g)?;
        let (mid, lead) = (DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING);
        Ok(Self {
            text: ui::one_line(&g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, mid)?,
            bold: ui::one_line(&g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            small: ui::one_line(&g, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, mid)?,
            icons: [
                ui::geo(&g, SPEAKER)?,
                ui::geo(&g, SPEAKER_OFF)?,
                ui::geo(&g, MIC)?,
                ui::geo(&g, MIC_OFF)?,
                ui::geo(&g, crate::notesview::CLOSE)?,
            ],
            g,
            k,
            at,
            px,
            s: dpi / 96.0,
            from: None,
            sel: None,
            sys,
            mic,
            hover: None,
            go: None,
        })
    }

    fn size(&self) -> (f32, f32) {
        (self.px.0 as f32 / self.s, self.px.1 as f32 / self.s)
    }

    fn area(&self) -> Area {
        let Some((l, t, r, b)) = self.sel else {
            return Area {
                x: self.at.0,
                y: self.at.1,
                w: self.px.0,
                h: self.px.1,
            };
        };
        let px = |v: f32| (v * self.s).round() as i32;
        Area {
            x: self.at.0 + px(l),
            y: self.at.1 + px(t),
            w: px(r) - px(l),
            h: px(b) - px(t),
        }
    }

    fn on(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let x = (lp.0 & 0xFFFF) as u16 as i16 as f32 / self.s;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / self.s;
        match msg {
            WM_SETCURSOR => unsafe {
                let c = if self.hover.is_some() { IDC_HAND } else { IDC_CROSS };
                SetCursor(LoadCursorW(None, c).ok());
            },
            WM_LBUTTONDOWN => match self.hit(x, y) {
                Some(Btn::Sys) => self.sys = !self.sys,
                Some(Btn::Mic) => self.mic = !self.mic,
                Some(Btn::Go) => self.go = Some(true),
                Some(Btn::Cancel) => self.go = Some(false),
                None => {
                    (self.from, self.sel) = (Some((x, y)), None);
                    unsafe { SetCapture(hwnd) };
                }
            },
            WM_MOUSEMOVE => {
                if let Some((fx, fy)) = self.from {
                    let (w, h) = self.size();
                    let (x, y) = (x.clamp(0.0, w), y.clamp(0.0, h));
                    self.sel = Some((fx.min(x), fy.min(y), fx.max(x), fy.max(y)));
                } else {
                    let h = self.hit(x, y);
                    if h == self.hover {
                        return true;
                    }
                    self.hover = h;
                }
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.from = None;
                // случайный щелчок — не область
                self.sel = self.sel.filter(|s| s.2 - s.0 >= 8.0 && s.3 - s.1 >= 8.0);
            }
            WM_RBUTTONDOWN | WM_CLOSE => self.go = Some(false),
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => self.go = Some(false),
            // без выделения Enter пишет весь экран
            WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 => self.go = Some(true),
            // ушли в другое окно, ничего не выделив
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize && self.sel.is_none() && self.from.is_none() => {
                self.go = Some(false);
            }
            _ => return false,
        }
        self.show();
        true
    }

    /// Панель под областью; не влезает — над ней, а у области во весь экран — внутри.
    fn bar(&self) -> Option<(f32, f32)> {
        let (_, t, r, b) = self.sel.filter(|_| self.from.is_none())?;
        let (w, h) = self.size();
        let x = (r - BAR_W).clamp(8.0, w - BAR_W - 8.0);
        let y = if b + 10.0 + BAR_H < h {
            b + 10.0
        } else if t > BAR_H + 18.0 {
            t - BAR_H - 10.0
        } else {
            b - BAR_H - 12.0
        };
        Some((x, y))
    }

    /// Кнопки: место в панели и ширина.
    const BTNS: [(Btn, f32, f32); 4] = [
        (Btn::Sys, 6.0, 34.0),
        (Btn::Mic, 46.0, 34.0),
        (Btn::Go, 88.0, 102.0),
        (Btn::Cancel, 194.0, 32.0),
    ];

    fn hit(&self, x: f32, y: f32) -> Option<Btn> {
        let (bx, by) = self.bar()?;
        let on = |b: &&(Btn, f32, f32)| (bx + b.1..bx + b.1 + b.2).contains(&x) && (by + 5.0..by + BAR_H - 5.0).contains(&y);
        Self::BTNS.iter().find(on).map(|b| b.0)
    }

    fn show(&self) {
        let r = unsafe {
            self.g.ctx.BeginDraw();
            self.g.ctx.Clear(Some(&gfx::clear()));
            self.paint();
            self.g.ctx.EndDraw(None, None)
        };
        if r.and_then(|_| self.g.present()).is_err() {
            crate::journal::debug("record", "кадр выбора области не нарисован");
        }
    }

    fn paint(&self) {
        let (g, k) = (&self.g, &self.k);
        let (w, h) = self.size();
        let dim = |l: f32, t: f32, r: f32, b: f32| unsafe {
            if r > l && b > t {
                g.ctx.FillRectangle(&gfx::rect(l, t, r, b), k.color(g, (0.0, 0.0, 0.0, 0.44), 1.0));
            }
        };
        let Some((l, t, r, b)) = self.sel else {
            dim(0.0, 0.0, w, h);
            let (pw, y) = (430.0, h * 0.42);
            let x = (w - pw) / 2.0;
            k.fill_round(g, x, y, pw, 40.0, 14.0, PANEL, 1.0);
            k.circle(g, x + 21.0, y + 20.0, 5.0, RED, 1.0);
            let line = gfx::rect(x + 30.0, y, x + pw - 6.0, y + 40.0);
            k.text(g, "Выдели область для видео · Enter — весь экран · Esc — отмена", &self.text, line, WHITE, 1.0);
            return;
        };
        // область остаётся чистой; едва заметная заливка нужна, чтобы мышь её не проскакивала
        dim(0.0, 0.0, w, t);
        dim(0.0, b, w, h);
        dim(0.0, t, l, b);
        dim(r, t, w, b);
        unsafe {
            g.ctx.FillRectangle(&gfx::rect(l, t, r, b), k.color(g, (0.0, 0.0, 0.0, 0.004), 1.0));
        }
        k.stroke_round(g, l - 1.0, t - 1.0, r - l + 2.0, b - t + 2.0, 2.0, WHITE, 0.95);
        let a = self.area();
        let y = if t >= 26.0 { t - 24.0 } else { t + 6.0 };
        k.fill_round(g, l, y, 92.0, 19.0, 6.0, PANEL, 0.9);
        let size = format!("{} × {}", a.w & !1, a.h & !1);
        k.text(g, &size, &self.small, gfx::rect(l, y, l + 92.0, y + 19.0), WHITE, 1.0);

        let Some((x, y)) = self.bar() else { return };
        k.fill_round(g, x, y, BAR_W, BAR_H, 15.0, PANEL, 1.0);
        k.stroke_round(g, x, y, BAR_W, BAR_H, 15.0, theme::CARD_BORDER, 1.0);
        for (b, bx, bw) in Self::BTNS {
            let (l, cy, hot) = (x + bx, y + BAR_H / 2.0, self.hover == Some(b));
            let a = if hot { 1.0 } else { 0.88 };
            match b {
                Btn::Sys | Btn::Mic => {
                    let (on, i) = if b == Btn::Sys { (self.sys, 0) } else { (self.mic, 2) };
                    k.circle(g, l + 17.0, cy, 17.0, if on { ON } else { RED }, a);
                    k.icon(g, &self.icons[i + !on as usize], l + 9.0, cy - 8.0, 16.0, 2.0, theme::BG, 1.0);
                }
                Btn::Go => {
                    k.fill_round(g, l, cy - 17.0, bw, 34.0, 12.0, (0.937, 0.267, 0.267, 1.0), a);
                    k.circle(g, l + 20.0, cy, 4.5, WHITE, 1.0);
                    k.text(g, "Начать", &self.bold, gfx::rect(l + 33.0, y, l + bw, y + BAR_H), WHITE, 1.0);
                }
                Btn::Cancel => {
                    if hot {
                        k.fill_round(g, l, cy - 16.0, bw, 32.0, 10.0, theme::CHIP_HOVER, 1.0);
                    }
                    k.icon(g, &self.icons[4], l + 9.5, cy - 6.5, 13.0, 1.8, WHITE, 1.0);
                }
            }
        }
        // кнопки без подписей поясняем строкой рядом с панелью
        let tip = match self.hover {
            Some(Btn::Sys) if self.sys => "Звук компьютера пишется",
            Some(Btn::Sys) => "Звук компьютера не пишется",
            Some(Btn::Mic) if self.mic => "Микрофон пишется",
            Some(Btn::Mic) => "Микрофон не пишется",
            _ => return,
        };
        let ty = if y > b { y + BAR_H + 6.0 } else { y - 28.0 };
        k.fill_round(g, x, ty, 200.0, 22.0, 7.0, PANEL, 1.0);
        k.text(g, tip, &self.small, gfx::rect(x, ty, x + 200.0, ty + 22.0), WHITE, 1.0);
    }
}

/// Окно выбора для снимка CI.
#[cfg(test)]
pub fn shoot(dir: &std::path::Path) -> Result<()> {
    // своё окно: на окне снимков уже есть картинка
    let ex = WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = unsafe { CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 0, 0, 1262, 825, None, None, None, None)? };
    let mut p = Picker::new(hwnd, (0, 0), (1262, 825), 120.0, 1.0, true, false)?;
    crate::snap::picture(&p.g, dir, "rec-pick", |g| unsafe {
        g.ctx.BeginDraw();
        g.ctx.Clear(Some(&gfx::clear()));
        p.paint();
        g.ctx.EndDraw(None, None)
    })?;
    (p.sel, p.hover) = (Some((160.0, 90.0, 800.0, 450.0)), Some(Btn::Mic));
    crate::snap::picture(&p.g, dir, "rec-area", |g| unsafe {
        g.ctx.BeginDraw();
        g.ctx.Clear(Some(&gfx::clear()));
        p.paint();
        g.ctx.EndDraw(None, None)
    })
}

// ---------- рамка вокруг записываемого ----------

/// Тонкая рамка чуть снаружи области: клики сквозь неё, в видео не попадает. Красная, на паузе — жёлтая.
pub struct Frame(HWND);

impl Frame {
    pub fn new(a: Area) -> Option<Self> {
        const T: i32 = 2;
        unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            let class = w!("IsleRecordFrame");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(frame_proc),
                hInstance: hinst.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let (w, h) = (a.w + 6, a.h + 6);
            let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(ex, class, None, WS_POPUP, a.x - 3, a.y - 3, w, h, None, None, Some(hinst.into()), None).ok()?;
            // середина вырезана: остаётся только кайма
            let (all, hole) = (CreateRectRgn(0, 0, w, h), CreateRectRgn(T, T, w - T, h - T));
            CombineRgn(Some(all), Some(all), Some(hole), RGN_DIFF);
            let _ = DeleteObject(hole.into());
            SetWindowRgn(hwnd, Some(all), false); // область теперь принадлежит окну
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 224, LWA_ALPHA);
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(Self(hwnd))
        }
    }

    pub fn set_paused(&self, on: bool) {
        unsafe {
            SetWindowLongPtrW(self.0, GWLP_USERDATA, on as isize);
            let _ = InvalidateRect(Some(self.0), None, true);
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_ERASEBKGND {
            let paused = GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0;
            let b = CreateSolidBrush(COLORREF(if paused { 0x0015_CCFA } else { 0x0044_44EF }));
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            FillRect(HDC(wp.0 as *mut _), &r, b);
            let _ = DeleteObject(b.into());
            return LRESULT(1);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
