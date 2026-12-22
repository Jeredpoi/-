//! Запускалка по Alt+Пробел: окно-строка поиска приложений по центру монитора с курсором.
//! Своё окно и своя отрисовка (Direct2D поверх DirectComposition), поле ввода — своё: символы из WM_CHAR,
//! курсор всегда в конце строки. Стрелки/Tab — выбор, Enter — запуск, Esc или уход фокуса — спрятать.
//! Порядок выдачи учитывает частоту и недавность запусков (`LaunchStats` в settings.json, как в C#-версии).

use std::cell::RefCell;
use std::collections::HashMap;

use crate::appcatalog::{self, Entry};
use crate::gfx::{self, Gfx};
use crate::theme;
use crate::ui::{self, Kit};
use serde_json::{Value, json};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// Своё окно — свой номер горячей клавиши (номера у разных окон не пересекаются).
const HK_LAUNCHER: i32 = 1;
/// Фоновый поток: каталог приложений обновился.
const WM_CATALOG: u32 = WM_APP + 20;
const WM_INPUTLANGCHANGEREQUEST: u32 = 0x0050;
const CF_UNICODETEXT: u32 = 13;
const TIMER_CARET: usize = 1;
const TIMER_FOCUS: usize = 2;

// размеры в DIP
const W: f32 = 560.0;
const FIELD_H: f32 = 48.0;
const ROW_H: f32 = 40.0;
const LIST_PAD: f32 = 6.0;
const MAX_ROWS: usize = 8;
const ICON_X: f32 = 14.0;
const CHIP: f32 = 30.0;
const TEXT_X: f32 = ICON_X + CHIP + 10.0;
const RADIUS: f32 = 14.0;

struct Res {
    gfx: Gfx,
    kit: Kit,
    field: IDWriteTextFormat,
    title: IDWriteTextFormat,
    letter: IDWriteTextFormat,
    small: IDWriteTextFormat,
}

struct Launcher {
    hwnd: HWND,
    res: Option<Res>,
    visible: bool,
    text: Vec<u16>,
    items: Vec<Entry>,
    sel: usize,
    caret_on: bool,
    retried: bool,
    /// где был курсор при открытии: пока мышь не сдвинулась, она строку не выбирает
    mouse0: POINT,
    dpi: u32,
    stats: HashMap<String, (i32, i64)>,
}

thread_local! {
    static STATE: RefCell<Option<Launcher>> = const { RefCell::new(None) };
}

/// Создать скрытое окно и зарегистрировать Alt+Пробел (если не выключено настройкой `CommandBarHotkey`).
pub fn start(settings: &crate::settings::Settings) {
    let hwnd = match unsafe { create() } {
        Ok(h) => h,
        Err(e) => {
            crate::journal::error("launcher", &format!("окно: {}", e.code()));
            return;
        }
    };
    if settings.rest.get("CommandBarHotkey").and_then(Value::as_bool) == Some(false) {
        crate::journal::info("launcher", "Alt+Пробел выключен в настройках");
    } else {
        crate::hotkeys::register(hwnd, HK_LAUNCHER, "запускалка", "Alt+Space");
    }
    let stats = parse_stats(settings.rest.get("LaunchStats"));
    STATE.with(|s| {
        *s.borrow_mut() = Some(Launcher {
            hwnd,
            res: None,
            visible: false,
            text: Vec::new(),
            items: Vec::new(),
            sel: 0,
            caret_on: true,
            retried: false,
            mouse0: POINT::default(),
            dpi: 96,
            stats,
        })
    });
    // каталог собираем заранее, чтобы первое открытие было мгновенным
    appcatalog::ensure(hwnd, WM_CATALOG);
}

fn parse_stats(v: Option<&Value>) -> HashMap<String, (i32, i64)> {
    let mut m = HashMap::new();
    if let Some(Value::Object(o)) = v {
        for (k, s) in o {
            let n = s.get("N").and_then(Value::as_i64).unwrap_or(0) as i32;
            let last = s.get("Last").and_then(Value::as_i64).unwrap_or(0);
            m.insert(k.clone(), (n, last));
        }
    }
    m
}

unsafe fn create() -> Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleRustLauncher");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Isle — запуск"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
}
/// Открыть запускалку кнопкой «Команда». Состояние создаётся при старте, даже если Alt+Пробел выключен.
pub fn show() {
    with(|l| {
        if !l.visible {
            l.open()
        }
    });
}

/// Сделать что-то с состоянием; при повторном входе (SetForegroundWindow, ShowWindow шлют сообщения сами) — пропуск.
fn with<R>(f: impl FnOnce(&mut Launcher) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_HOTKEY if wp.0 as i32 == HK_LAUNCHER => with(|l| l.toggle()).is_some(),
        WM_CATALOG => with(|l| {
            if l.visible {
                l.rebuild();
                l.render();
            }
        })
        .is_some(),
        WM_CHAR => with(|l| l.on_char(wp.0 as u16)).is_some(),
        WM_KEYDOWN => with(|l| l.on_key(wp.0 as u16)).unwrap_or(false),
        WM_MOUSEMOVE => with(|l| l.on_mouse(lp, false)).is_some(),
        WM_LBUTTONDOWN => with(|l| l.on_mouse(lp, true)).is_some(),
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => with(|l| l.hide()).is_some(),
        WM_TIMER => with(|l| l.on_timer(wp.0)).is_some(),
        WM_DPICHANGED => with(|l| {
            if l.visible {
                l.place();
                l.render();
            }
        })
        .is_some(),
        _ => false,
    };
    if handled { LRESULT(0) } else { unsafe { DefWindowProcW(hwnd, msg, wp, lp) } }
}

impl Launcher {
    fn toggle(&mut self) {
        if self.visible { self.hide() } else { self.open() }
    }

    fn open(&mut self) {
        unsafe {
            // раскладка окна, из которого вызвали: в поле печатается на том же языке
            let fg = GetForegroundWindow();
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(fg, Some(&mut pid));
            let hkl = if !fg.is_invalid() && pid != GetCurrentProcessId() {
                Some(GetKeyboardLayout(tid))
            } else {
                None
            };

            self.text.clear();
            self.sel = 0;
            self.caret_on = true;
            self.retried = false;
            let _ = GetCursorPos(&mut self.mouse0);
            appcatalog::ensure(self.hwnd, WM_CATALOG);
            self.rebuild();
            self.visible = true;
            self.place();
            self.render();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            self.force_foreground();
            let _ = SetFocus(Some(self.hwnd));
            if let Some(hkl) = hkl {
                let _ = PostMessageW(Some(self.hwnd), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl.0 as isize));
            }
            SetTimer(Some(self.hwnd), TIMER_CARET, GetCaretBlinkTime().clamp(200, 1200), None);
            // Windows иногда не отдаёт фокус с первого раза — одна повторная попытка
            SetTimer(Some(self.hwnd), TIMER_FOCUS, 120, None);
        }
        crate::journal::debug("launcher", "открыта");
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Вывести окно на передний план. После горячей клавиши Windows обычно разрешает; если нет —
    /// на миг привязываем ввод к потоку активного окна.
    fn force_foreground(&self) {
        unsafe {
            if SetForegroundWindow(self.hwnd).as_bool() {
                return;
            }
            let fg = GetForegroundWindow();
            let other = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let attached = other != 0 && other != me && AttachThreadInput(me, other, true).as_bool();
            let _ = BringWindowToTop(self.hwnd);
            let _ = SetForegroundWindow(self.hwnd);
            if attached {
                let _ = AttachThreadInput(me, other, false);
            }
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_CARET => {
                self.caret_on = !self.caret_on;
                self.render();
            }
            TIMER_FOCUS => unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
                if self.visible && !self.retried && GetForegroundWindow() != self.hwnd {
                    self.retried = true;
                    self.force_foreground();
                    let _ = SetFocus(Some(self.hwnd));
                }
            },
            _ => {}
        }
    }

    fn query(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    /// Пересобрать выдачу под текущий запрос.
    fn rebuild(&mut self) {
        let q = self.query();
        let ql = appcatalog::norm(&q);
        let other = appcatalog::other_layout(&q);
        let now = appcatalog::now_ticks();
        let Some(apps) = appcatalog::apps() else {
            self.items.clear();
            return;
        };
        let stat = |e: &Entry| self.stats.get(&format!("app:{}", e.path)).copied();
        let mut found: Vec<(i32, &Entry)> = Vec::new();
        if ql.is_empty() {
            // пустой ввод: недавние и частые приложения
            for a in apps.iter() {
                if let Some((n, last)) = stat(a) {
                    let r = appcatalog::frecency(n, last, now);
                    if r > 0 {
                        found.push((r, a));
                    }
                }
            }
            found.sort_by_key(|x| std::cmp::Reverse(x.0));
        } else {
            for a in apps.iter() {
                let s = appcatalog::score(&a.names, &ql, other.as_deref());
                if s <= 0 {
                    continue;
                }
                let b = stat(a).map_or(0, |(n, last)| appcatalog::boost(n, last, now));
                found.push((s + b, a));
            }
            found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.chars().count().cmp(&b.1.name.chars().count())));
        }
        self.items = found.into_iter().take(MAX_ROWS).map(|(_, e)| e.clone()).collect();
        self.sel = self.sel.min(self.items.len().saturating_sub(1));
    }

    fn edited(&mut self) {
        self.sel = 0;
        self.caret_on = true;
        self.rebuild();
        self.place();
        self.render();
    }

    fn on_char(&mut self, c: u16) {
        match c {
            0x08 => {
                // Backspace: последний символ (с суррогатной парой)
                if let Some(last) = self.text.pop()
                    && (0xDC00..0xE000).contains(&last)
                    && self.text.last().is_some_and(|h| (0xD800..0xDC00).contains(h))
                {
                    self.text.pop();
                }
            }
            0x7F => {
                // Ctrl+Backspace: слово целиком
                let s = self.query();
                let t = s.trim_end();
                let cut = t.rfind(|ch: char| ch.is_whitespace()).map_or(0, |i| i + 1);
                self.text = t[..cut].encode_utf16().collect();
            }
            0x16 => {
                // Ctrl+V: первая строка буфера обмена
                if let Some(p) = clipboard_text() {
                    let line = p.lines().next().unwrap_or("").trim().to_string();
                    self.text.extend(line.encode_utf16());
                }
            }
            0x01 => self.text.clear(), // Ctrl+A: в однострочном поле проще сразу очистить
            c if c < 0x20 => return,
            c => {
                if self.text.len() >= 200 {
                    return;
                }
                self.text.push(c);
            }
        }
        self.edited();
    }

    /// true — клавиша обработана.
    fn on_key(&mut self, vk: u16) -> bool {
        let n = self.items.len();
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE => self.hide(),
            VK_RETURN => self.run(self.sel),
            VK_DOWN if n > 0 => self.sel = (self.sel + 1) % n,
            VK_UP if n > 0 => self.sel = (self.sel + n - 1) % n,
            VK_TAB if n > 0 => self.sel = if shift { (self.sel + n - 1) % n } else { (self.sel + 1) % n },
            VK_HOME if n > 0 => self.sel = 0,
            VK_END if n > 0 => self.sel = n - 1,
            _ => return false,
        }
        if self.visible {
            self.render();
        }
        true
    }

    fn on_mouse(&mut self, lp: LPARAM, click: bool) {
        let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
        let k = self.dpi as f32 / 96.0;
        let (x, y) = (x / k, y / k);
        if !click {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            if p.x == self.mouse0.x && p.y == self.mouse0.y {
                return;
            }
            self.mouse0 = POINT { x: -1_000_000, y: -1_000_000 }; // дальше — каждое движение
        }
        let top = FIELD_H + 1.0 + LIST_PAD;
        if !(0.0..W).contains(&x) || y < top {
            return;
        }
        let i = ((y - top) / ROW_H) as usize;
        if i >= self.items.len() {
            return;
        }
        if click {
            self.run(i);
        } else if self.sel != i {
            self.sel = i;
            self.render();
        }
    }

    /// Запустить выбранное и запомнить запуск.
    fn run(&mut self, i: usize) {
        let Some(e) = self.items.get(i).cloned() else { return };
        self.hide();
        let key = format!("app:{}", e.path);
        let now = appcatalog::now_ticks();
        let st = self.stats.entry(key.clone()).or_insert((0, 0));
        st.0 += 1;
        st.1 = now;
        let st = *st;
        appcatalog::launch(&e.path);
        crate::journal::debug("launcher", "запуск приложения");
        save_stat(&key, st);
    }

    /// Высота окна в DIP под текущее число строк.
    fn height(&self) -> f32 {
        if self.items.is_empty() {
            FIELD_H
        } else {
            FIELD_H + 1.0 + LIST_PAD * 2.0 + ROW_H * self.items.len() as f32
        }
    }

    /// По центру рабочей области монитора с курсором, чуть ниже верхнего края; размер — под строки.
    fn place(&mut self) {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.dpi = dx.max(96);
            let k = self.dpi as f32 / 96.0;
            let (pw, ph) = ((W * k).round() as i32, (self.height() * k).round() as i32);
            let wa = mi.rcWork;
            let x = wa.left + (wa.right - wa.left - pw) / 2;
            let y = wa.top + (40.0 * k).round() as i32;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, pw, ph, SWP_NOACTIVATE);
            let res = match self.res.take() {
                Some(mut r) => {
                    if (r.gfx.width, r.gfx.height) != (pw as u32, ph as u32)
                        && let Err(e) = r.gfx.resize(pw as u32, ph as u32, self.dpi as f32)
                    {
                        crate::journal::warn("launcher", &format!("размер: {}", e.code()));
                    }
                    Some(r)
                }
                None => match Res::new(self.hwnd, pw as u32, ph as u32, self.dpi as f32, mon) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        crate::journal::error("launcher", &format!("графика: {}", e.code()));
                        None
                    }
                },
            };
            self.res = res;
        }
    }

    fn render(&self) {
        let Some(r) = &self.res else { return };
        if let Err(e) = self.draw(r) {
            crate::journal::warn("launcher", &format!("кадр: {}", e.code()));
        }
    }

    fn draw(&self, r: &Res) -> Result<()> {
        let g = &r.gfx;
        let k = &r.kit;
        let h = self.height();
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
            k.fill_round(g, 0.0, 0.0, W, h, RADIUS, theme::CARD, 1.0);
            k.stroke_round(g, 0.5, 0.5, W - 1.0, h - 1.0, RADIUS, theme::CARD_BORDER, 1.0);

            // значок поиска: лупа из круга и ручки
            let (cx, cy) = (ICON_X + CHIP / 2.0 - 1.5, FIELD_H / 2.0 - 1.5);
            let brush = k.color(g, theme::MUTED, 1.0);
            let el = D2D1_ELLIPSE {
                point: gfx::pt(cx, cy),
                radiusX: 6.5,
                radiusY: 6.5,
            };
            g.ctx.DrawEllipse(&el, brush, 2.0, None);
            g.ctx.DrawLine(gfx::pt(cx + 4.8, cy + 4.8), gfx::pt(cx + 9.0, cy + 9.0), brush, 2.0, None);

            // поле ввода
            let avail = W - TEXT_X - 16.0;
            if self.text.is_empty() {
                k.text(g, "Найти программу…", &r.field, gfx::rect(TEXT_X, 0.0, W - 16.0, FIELD_H), theme::MUTED, 1.0);
            }
            let layout = g.dwrite.CreateTextLayout(&self.text, &r.field, 10_000.0, FIELD_H)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let tw = m.widthIncludingTrailingWhitespace;
            let shift = (tw - avail + 2.0).max(0.0); // длинный запрос уезжает влево, конец виден
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(TEXT_X - 1.0, 0.0, W - 14.0, FIELD_H), D2D1_ANTIALIAS_MODE_ALIASED);
            g.ctx
                .DrawTextLayout(gfx::pt(TEXT_X - shift, 0.0), &layout, k.color(g, theme::FG, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
            if self.caret_on {
                let x = (TEXT_X + tw - shift).round() + 0.5;
                g.ctx.DrawLine(
                    gfx::pt(x, FIELD_H / 2.0 - 10.0),
                    gfx::pt(x, FIELD_H / 2.0 + 10.0),
                    k.color(g, theme::FG, 1.0),
                    1.5,
                    None,
                );
            }
            g.ctx.PopAxisAlignedClip();

            if !self.items.is_empty() {
                g.ctx
                    .FillRectangle(&gfx::rect(0.0, FIELD_H, W, FIELD_H + 1.0), k.color(g, theme::CARD_BORDER, 1.0));
                let mut y = FIELD_H + 1.0 + LIST_PAD;
                for (i, e) in self.items.iter().enumerate() {
                    if i == self.sel {
                        k.fill_round(g, LIST_PAD, y, W - LIST_PAD * 2.0, ROW_H, 8.0, theme::SEL_BG, 1.0);
                    }
                    // плашка с первой буквой вместо значка
                    let (cx, cy) = (ICON_X + CHIP / 2.0, y + ROW_H / 2.0);
                    k.circle(g, cx, cy, CHIP / 2.0, theme::PLATE, 1.0);
                    let letter: String = e
                        .name
                        .chars()
                        .find(|c| c.is_alphanumeric())
                        .map(|c| c.to_uppercase().collect())
                        .unwrap_or_default();
                    k.text(g, &letter, &r.letter, gfx::rect(cx - CHIP / 2.0, y, cx + CHIP / 2.0, y + ROW_H), theme::FG, 1.0);
                    k.text(g, &e.name, &r.title, gfx::rect(TEXT_X, y, W - 110.0, y + ROW_H), theme::FG, 1.0);
                    let tag = if i == self.sel { "Enter — открыть" } else { "Приложение" };
                    k.text(g, tag, &r.small, gfx::rect(W - 160.0, y, W - 18.0, y + ROW_H), theme::MUTED, 1.0);
                    y += ROW_H;
                }
            }
            g.ctx.EndDraw(None, None)?;
        }
        g.present()
    }
}

impl Res {
    fn new(hwnd: HWND, w: u32, h: u32, dpi: f32, mon: HMONITOR) -> Result<Self> {
        let mut gfx = Gfx::new(hwnd, w, h, dpi)?;
        gfx.white = crate::hdr::sdr_white(mon);
        let kit = Kit::new(&gfx)?;
        let field = gfx.text_format(16.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            field.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            field.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        let title = ui::one_line(&gfx, 14.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let letter = ui::one_line(&gfx, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let small = ui::one_line(&gfx, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        Ok(Self {
            gfx,
            kit,
            field,
            title,
            letter,
            small,
        })
    }
}

/// Текст из буфера обмена.
fn clipboard_text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let hg = windows::Win32::Foundation::HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 4096 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                let _ = GlobalUnlock(hg);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// Записать счётчик запуска в settings.json (поле `LaunchStats`, формат C#-версии), остальное — как было.
fn save_stat(key: &str, (n, last): (i32, i64)) {
    let mut s = crate::settings::load();
    let stats = s.rest.entry("LaunchStats").or_insert_with(|| json!({}));
    if !stats.is_object() {
        *stats = json!({});
    }
    if let Some(o) = stats.as_object_mut() {
        o.insert(key.to_string(), json!({ "N": n, "Last": last }));
    }
    crate::storage::save("settings.json", &s);
}
