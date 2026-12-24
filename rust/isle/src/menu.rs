//! Меню и выпадающие списки в виде самого острова — вместо белых системных. Вызов, как у `TrackPopupMenu`, возвращается, когда
//! выбрали пункт или закрыли меню. Мышь на это время захвачена: второй щелчок по той же кнопке просто закрывает список.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use crate::cliptab::measure;
use crate::gfx::{self, Gfx};
use crate::icons::Icons;
use crate::ui::{self, Kit};
use crate::{journal, motion, theme};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// Пункт: (id, текст, флаги); id 0 — разделитель.
pub type Item = (u32, String, MENU_ITEM_FLAGS);

/// Значки пунктов: id → путь или ключ `icons::app`.
pub type Pics = Vec<(u32, String)>;

/// Где раскрыть, точки экрана.
#[derive(Clone, Copy)]
pub enum Place {
    /// у курсора
    Cursor,
    /// списком под кнопкой
    Under(RECT),
}

const ROW: f32 = 33.0;
const LINE: f32 = 9.0;
const PAD: f32 = 6.0;
/// поля окна под тень
const EDGE: f32 = 22.0;
const RADIUS: f32 = 13.0;
const TALL: f32 = 420.0;
const OPEN: f32 = 0.17;
const CLOSE: f32 = 0.09;
const BACK: theme::Rgba = theme::hex(0x17171B, 1.0);
const CHECK: &str = "M5 12.5l4.5 4.5L19 7.5";

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Пункты с этого номера в `popup_marks` — галочки: меню после них не закрывается.
const MARKS: u32 = 10;

/// Что просят показать.
struct Ask {
    hwnd: HWND,
    place: Place,
    items: Vec<Item>,
    pics: Pics,
    marks: bool,
    /// то же меню с новыми галочками
    keep: bool,
}

/// Обработчик, который прогоняем заново с уже известными ответами (см. `host`).
#[derive(Default)]
struct Replay {
    /// меню по порядку и что в них выбрали
    answers: Vec<(Vec<Item>, u32)>,
    at: usize,
    ask: Option<Ask>,
    /// меню при повторе не сошлось с показанным
    lost: bool,
}

thread_local! {
    static REPLAY: RefCell<Option<Replay>> = const { RefCell::new(None) };
    static LATER: RefCell<Vec<Box<dyn Fn()>>> = const { RefCell::new(Vec::new()) };
}

pub fn popup(hwnd: HWND, items: &[Item]) -> u32 {
    show(hwnd, Place::Cursor, items.to_vec(), Pics::new(), None)
}

pub fn popup_at(hwnd: HWND, r: RECT, items: Vec<Item>) -> u32 {
    show(hwnd, Place::Under(r), items, Pics::new(), None)
}

/// Меню со значками слева; галочки тогда справа.
pub fn popup_pics(hwnd: HWND, items: Vec<Item>, pics: Pics) -> u32 {
    show(hwnd, Place::Cursor, items, pics, None)
}

/// То же, но пункты от `MARKS` — галочки: `mark` меняет одну и отдаёт новый список, меню остаётся открытым.
pub fn popup_marks(hwnd: HWND, items: Vec<Item>, pics: Pics, mut mark: impl FnMut(u32) -> Vec<Item>) -> u32 {
    show(hwnd, Place::Cursor, items, pics, Some(&mut mark))
}

/// Меню из чужого окна (поиск, настройки): откроется из главного цикла, чтобы остров не замирал.
pub fn later(f: impl Fn() + 'static) {
    LATER.with_borrow_mut(|l| l.push(Box::new(f)));
}

pub fn take_later() -> Vec<Box<dyn Fn()>> {
    LATER.take()
}

/// Обработчик с меню внутри, при котором остров живёт. Меню при первом прогоне только записывается и отвечает «ничего»;
/// показываем его здесь, на каждом шаге отдавая ход `beat`, и прогоняем обработчик снова — уже с ответом.
pub fn host<A, R>(ctx: &mut A, f: impl Fn(&mut A) -> R, mut beat: impl FnMut(&mut A)) -> R {
    if REPLAY.with_borrow(Option::is_some) {
        return f(ctx);
    }
    let mut answers: Vec<(Vec<Item>, u32)> = Vec::new();
    let mut menu: Option<Menu> = None;
    loop {
        let replay = Replay {
            answers: answers.clone(),
            ..Default::default()
        };
        REPLAY.set(Some(replay));
        let r = f(ctx);
        let Some(ask) = REPLAY.take().and_then(|r| r.ask) else { return r };
        let (items, marks, keep) = (ask.items.clone(), ask.marks, ask.keep);
        // список под меню сменился (открыли или закрыли программу) — окно нужно новое: другие значки и высота
        match menu.as_mut().filter(|m| keep && m.items.len() == items.len() && m.pics == ask.pics) {
            Some(m) => m.set(ask.items),
            None => {
                drop(menu.take()); // сначала закрыть старое: оно держит мышь
                menu = open(ask);
            }
        }
        let Some(m) = &mut menu else { return r };
        let id = m.pump(marks, || beat(ctx));
        if id == 0 {
            return r;
        }
        if keep {
            answers.pop();
        }
        answers.push((items, id));
    }
}

fn open(ask: Ask) -> Option<Menu> {
    Menu::open(ask.hwnd, ask.place, ask.items, ask.pics)
        .map_err(|e| journal::warn("menu", &format!("меню не открылось ({})", e.code())))
        .ok()
}

/// Ответ на меню при повторе: пункт тот же, что выбрали. Список мог сдвинуться — тогда ищем его по подписи.
fn same(was: &[Item], now: &[Item], id: u32) -> Option<u32> {
    let text = &was.iter().find(|i| i.0 == id)?.1;
    let mut found = now.iter().filter(|i| i.0 != 0 && i.1 == *text);
    if now.iter().any(|i| i.0 == id && i.1 == *text) {
        return Some(id);
    }
    found.next().filter(|_| found.next().is_none()).map(|i| i.0)
}

type Mark<'a> = Option<&'a mut dyn FnMut(u32) -> Vec<Item>>;

fn show(hwnd: HWND, place: Place, items: Vec<Item>, pics: Pics, mark: Mark) -> u32 {
    let marks = mark.is_some();
    enum Way {
        Plain,
        Asked,
        Answer(u32, bool),
    }
    let way = REPLAY.with_borrow_mut(|r| {
        let Some(r) = r else { return Way::Plain };
        if r.lost || r.ask.is_some() {
            return Way::Asked;
        }
        let Some((was, id)) = r.answers.get(r.at) else {
            r.ask = Some(Ask {
                hwnd,
                place,
                items: items.clone(),
                pics: pics.clone(),
                marks,
                keep: false,
            });
            return Way::Asked;
        };
        r.at += 1;
        // у меню перед последним подпись могла смениться («…(2)»), а номер — нет
        let last = r.at == r.answers.len();
        match same(was, &items, *id).or((!last).then_some(*id)) {
            Some(id) => Way::Answer(id, last),
            None => {
                r.lost = true;
                Way::Asked
            }
        }
    });
    match (way, mark) {
        (Way::Asked, _) => 0,
        (Way::Answer(id, true), Some(mark)) if id >= MARKS => {
            let new = mark(id);
            REPLAY.with_borrow_mut(|r| {
                if let Some(r) = r {
                    r.ask = Some(Ask {
                        hwnd,
                        place,
                        items: new,
                        pics,
                        marks: true,
                        keep: true,
                    });
                }
            });
            0
        }
        (Way::Answer(id, _), _) => id,
        (Way::Plain, mut mark) => {
            let Some(mut m) = open(Ask {
                hwnd,
                place,
                items,
                pics,
                marks: false,
                keep: false,
            }) else {
                return 0;
            };
            loop {
                let id = m.pump(mark.is_some(), || {});
                match &mut mark {
                    Some(f) if id >= MARKS => m.set(f(id)),
                    _ => return id,
                }
            }
        }
    }
}

struct Menu {
    hwnd: HWND,
    g: Gfx,
    kit: Kit,
    font: IDWriteTextFormat,
    check: ID2D1PathGeometry,
    items: Vec<Item>,
    pics: Pics,
    icons: Icons,
    /// место под галочки слева
    left: f32,
    w: f32,
    h: f32,
    /// раскрывается вверх
    up: bool,
    scroll: f32,
    hover: Option<usize>,
    /// подложка выбранного едет за курсором
    bar: Option<f32>,
    t: f32,
    a: f32,
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn height(it: &Item) -> f32 {
    if it.0 == 0 { LINE } else { ROW }
}

fn live(it: &Item) -> bool {
    it.0 != 0 && it.2.0 & (MF_GRAYED.0 | MF_DISABLED.0) == 0
}

/// «&&» системных меню — это просто «&».
fn label(it: &Item) -> String {
    it.1.replace("&&", "&")
}

fn any_button() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .into_iter()
        .any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
}

fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

/// Начало меню на оси: от `at`, а не влезло — по другую сторону от `flip`. Второе — перевернули ли.
fn fit(at: i32, size: i32, flip: i32, lo: i32, hi: i32) -> (i32, bool) {
    if at + size <= hi {
        (at.max(lo), false)
    } else if flip - size >= lo {
        (flip - size, true)
    } else {
        ((hi - size).max(lo), false)
    }
}

impl Menu {
    fn open(owner: HWND, place: Place, items: Vec<Item>, pics: Pics) -> Result<Self> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = w!("IsleMenu");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst,
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc); // второй раз вернёт 0 — класс уже есть
            let from = match place {
                Place::Cursor => {
                    let p = cursor();
                    RECT {
                        left: p.x,
                        top: p.y,
                        right: p.x,
                        bottom: p.y,
                    }
                }
                Place::Under(r) => r,
            };
            let mon = MonitorFromPoint(POINT { x: from.left, y: from.top }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let area = mi.rcMonitor;
            let dpi = crate::island::DPI.load(std::sync::atomic::Ordering::Relaxed).max(96) as f32;
            let s = dpi / 96.0;
            let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
            let hwnd = CreateWindowExW(
                ex,
                class,
                w!("Isle — меню"),
                WS_POPUP,
                from.left,
                from.top,
                8,
                8,
                Some(owner),
                None,
                Some(hinst),
                None,
            )?;
            let mut m = match Self::on_window(hwnd, dpi, crate::hdr::sdr_white(mon), items, pics) {
                Ok(m) => m,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e);
                }
            };
            m.h = m.h.min(((area.bottom - area.top) as f32 / s - 40.0).max(ROW * 3.0));
            if let Place::Under(r) = place {
                m.w = m.w.max((r.right - r.left) as f32 / s);
            }
            let px = |v: f32| (v * s).round() as i32;
            let gap = px(if matches!(place, Place::Under(_)) { 6.0 } else { 2.0 });
            let (x, _) = match place {
                Place::Cursor => fit(from.left + gap, px(m.w), from.left - gap, area.left, area.right),
                Place::Under(_) => fit(from.left, px(m.w), from.right, area.left, area.right),
            };
            let (y, up) = fit(from.bottom + gap, px(m.h), from.top - gap, area.top, area.bottom);
            m.up = up;
            m.size(dpi)?;
            let (w, h) = (m.g.width as i32, m.g.height as i32);
            crate::shots::hide_like_island(hwnd);
            m.draw_now();
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x - px(EDGE), y - px(EDGE), w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
            Ok(m)
        }
    }

    fn on_window(hwnd: HWND, dpi: f32, white: f32, items: Vec<Item>, pics: Pics) -> Result<Self> {
        let mut g = Gfx::new(hwnd, 8, 8, dpi)?;
        g.white = white;
        let mut icons = Icons::default();
        icons.want(pics.iter().map(|p| p.1.clone()));
        let mut m = Self {
            hwnd,
            pics,
            icons,
            kit: Kit::new(&g)?,
            font: ui::one_line(&g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            check: ui::geo(&g, CHECK)?,
            g,
            items,
            left: 0.0,
            w: 0.0,
            h: 0.0,
            up: false,
            scroll: 0.0,
            hover: None,
            bar: None,
            t: 0.0,
            a: 1.0,
        };
        m.measure();
        Ok(m)
    }

    fn measure(&mut self) {
        let checks = self.items.iter().any(|i| i.2.0 & MF_CHECKED.0 != 0);
        self.left = if checks || !self.pics.is_empty() { 38.0 } else { 16.0 };
        if !self.pics.is_empty() {
            self.left += 8.0;
        }
        let text = self.items.iter().map(|i| measure(&self.g, &label(i), &self.font)).fold(0.0, f32::max);
        self.w = (self.left + text + 20.0 + self.right()).ceil().clamp(150.0, 460.0);
        self.h = self.content().min(TALL);
    }

    /// Место под галочки справа — когда слева значки.
    fn right(&self) -> f32 {
        if self.pics.is_empty() { 0.0 } else { 26.0 }
    }

    fn content(&self) -> f32 {
        self.items.iter().map(height).sum::<f32>() + PAD * 2.0
    }

    fn size(&mut self, dpi: f32) -> Result<()> {
        let px = |v: f32| ((v + EDGE * 2.0) * dpi / 96.0).ceil() as u32;
        self.g.resize(px(self.w), px(self.h), dpi)
    }

    /// Верх пункта от начала списка.
    fn top(&self, n: usize) -> f32 {
        self.items[..n].iter().map(height).sum()
    }

    /// Пункт под точкой (от угла меню).
    fn at(&self, x: f32, y: f32) -> Option<usize> {
        if !(0.0..self.w).contains(&x) || !(PAD..self.h - PAD).contains(&y) {
            return None;
        }
        let y = y - PAD + self.scroll;
        let n = (0..self.items.len()).find(|&i| (self.top(i)..self.top(i) + height(&self.items[i])).contains(&y))?;
        live(&self.items[n]).then_some(n)
    }

    /// Курсор от угла меню, DIP.
    fn mouse(&self) -> (f32, f32) {
        let (p, mut r) = (cursor(), RECT::default());
        let mut dpi = (96.0, 96.0);
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
            self.g.ctx.GetDpi(&mut dpi.0, &mut dpi.1);
        }
        let k = 96.0 / dpi.0;
        ((p.x - r.left) as f32 * k - EDGE, (p.y - r.top) as f32 * k - EDGE)
    }

    fn scroll_by(&mut self, d: f32) {
        self.scroll = (self.scroll + d).clamp(0.0, (self.content() - self.h).max(0.0));
    }

    /// Стрелка: следующий живой пункт, по кругу.
    fn go(&mut self, dir: isize) {
        let n = self.items.len() as isize;
        let from = self.hover.map_or(if dir > 0 { -1 } else { n }, |h| h as isize);
        let next = (1..=n).map(|k| (from + dir * k).rem_euclid(n) as usize).find(|&i| live(&self.items[i]));
        if let Some(i) = next {
            self.hover = Some(i);
            let (top, view) = (self.top(i), self.h - PAD * 2.0);
            self.scroll = self.scroll.clamp((top + ROW - view).max(0.0), top.max(0.0));
        }
    }

    /// Те же пункты с новыми галочками; размер окна прежний.
    fn set(&mut self, items: Vec<Item>) {
        self.items = items;
        self.hover = self.hover.filter(|&h| h < self.items.len());
        self.scroll_by(0.0);
        self.draw_now();
    }

    /// Ждём выбора. С `marks` пункты-галочки отдаём сразу, меню остаётся на экране. `beat` — ход острова.
    fn pump(&mut self, marks: bool, mut beat: impl FnMut()) -> u32 {
        let me = self.hwnd;
        let front = unsafe { GetForegroundWindow() };
        unsafe { SetCapture(me) };
        let mut out = 0;
        let (mut closing, mut armed, mut dirty) = (false, false, true);
        let mut held = any_button();
        let (mut last, mut seen, mut since) = (Instant::now(), cursor(), Instant::now());
        loop {
            let mut msg = MSG::default();
            let mut pick = None;
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                let mine = msg.hwnd == me;
                match msg.message {
                    WM_QUIT => {
                        unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                        return 0;
                    }
                    // снимок экрана делается вместе с открытым меню
                    crate::shots::WM_SHOT if msg.wParam.0 == 0 => crate::shots::start_tool(crate::shots::Tool::Area(crate::capture::Mode::Region), 0),
                    WM_HOTKEY if msg.wParam.0 as i32 == crate::hotkeys::HK_SHOT => {
                        crate::shots::start_tool(crate::shots::Tool::Area(crate::capture::Mode::Region), 0)
                    }
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => {
                        let (x, y) = self.mouse();
                        armed = (0.0..self.w).contains(&x) && (0.0..self.h).contains(&y);
                        closing |= !armed;
                    }
                    WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP if mine => {
                        let (x, y) = self.mouse();
                        if std::mem::take(&mut armed) {
                            pick = self.at(x, y);
                        }
                    }
                    WM_MOUSEWHEEL => {
                        self.scroll_by(-((msg.wParam.0 >> 16) as u16 as i16 as f32) / 120.0 * ROW * 2.0);
                        dirty = true;
                    }
                    WM_KEYDOWN | WM_SYSKEYDOWN => {
                        dirty = true;
                        match VIRTUAL_KEY(msg.wParam.0 as u16) {
                            VK_DOWN => self.go(1),
                            VK_UP => self.go(-1),
                            VK_RETURN | VK_SPACE => pick = self.hover,
                            VK_ESCAPE | VK_LEFT | VK_MENU => closing = true,
                            _ => {}
                        }
                    }
                    WM_CHAR | WM_SYSCHAR => {}
                    _ => unsafe {
                        DispatchMessageW(&msg);
                    },
                }
            }
            if let Some(id) = pick.filter(|_| !closing).and_then(|n| self.items.get(n)).map(|i| i.0) {
                if marks && id >= MARKS {
                    return id;
                }
                (out, closing) = (id, true);
                dirty = true;
            }
            // щелчок по чужому окну сюда не приходит — смотрим на сами кнопки мыши
            let down = any_button();
            if down && !held {
                let (x, y) = self.mouse();
                closing |= !((0.0..self.w).contains(&x) && (0.0..self.h).contains(&y));
            }
            held = down;
            closing |= unsafe { GetForegroundWindow() } != front;
            let p = cursor();
            if p != seen && !closing {
                seen = p;
                let (x, y) = self.mouse();
                let on = self.at(x, y);
                dirty |= std::mem::replace(&mut self.hover, on) != on;
            }

            let dt = last.elapsed().as_secs_f32().min(0.05);
            last = Instant::now();
            let mut moving = self.t < 1.0 || closing;
            dirty |= self.icons.news();
            self.t = (self.t + dt / OPEN).min(1.0);
            if closing {
                self.a = (self.a - dt / CLOSE).max(0.0);
            } else {
                since = last;
            }
            match (self.hover.map(|h| self.top(h)), &mut self.bar) {
                (Some(to), Some(b)) => {
                    let mut left = *b - to;
                    moving |= motion::toward(&mut left, 0.0, 30.0, dt);
                    *b = to + left;
                }
                (to, b) => *b = to,
            }
            if dirty || moving {
                dirty = false;
                self.draw_now();
            }
            // кнопку мыши дожидаемся: иначе её отпускание достанется острову
            if closing && self.a <= 0.0 && (!any_button() || since.elapsed() > Duration::from_millis(800)) {
                unsafe {
                    let _ = ReleaseCapture();
                }
                return out;
            }
            beat();
            if !moving {
                unsafe { MsgWaitForMultipleObjects(None, false, 15, QS_ALLINPUT) };
            }
        }
    }

    fn draw_now(&self) {
        if let Err(e) = self.draw(&self.g).and_then(|_| self.g.present()) {
            journal::warn("menu", &format!("кадр: {}", e.code()));
        }
    }

    fn draw(&self, g: &Gfx) -> Result<()> {
        let k = &self.kit;
        let p = motion::out(self.t);
        let a = (self.t * 2.0).min(1.0) * motion::both(self.a);
        // список вырастает от кнопки
        let h = self.h * (0.3 + 0.7 * p);
        let (x, y) = (EDGE, if self.up { EDGE + self.h - h } else { EDGE });
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
        }
        for i in 1..=14 {
            let d = i as f32;
            k.fill_round(g, x - d, y - d + 4.0, self.w + d * 2.0, h + d * 2.0 - 1.0, RADIUS + d, theme::BG, 0.045 * a);
        }
        k.fill_round(g, x, y, self.w, h, RADIUS, BACK, a);
        k.stroke_round(g, x + 0.5, y + 0.5, self.w - 1.0, h - 1.0, RADIUS, theme::hex(0xFFFFFF, 0.1), a);
        let (top, low) = (y + PAD, y + h - PAD);
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(x, top, x + self.w, low), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let base = EDGE + PAD - self.scroll;
        if let Some(b) = self.bar {
            k.fill_round(g, x + 6.0, base + b, self.w - 12.0, ROW, 9.0, theme::hex(0xFFFFFF, 0.09), a);
        }
        for (i, it) in self.items.iter().enumerate() {
            let y = base + self.top(i);
            if it.0 == 0 {
                k.fill_round(g, x + 14.0, y + LINE / 2.0, self.w - 28.0, 1.0, 0.0, theme::hex(0xFFFFFF, 0.09), a);
                continue;
            }
            let c = if live(it) { theme::FG } else { theme::MUTED };
            let r = gfx::rect(x + self.left, y, x + self.w - 14.0 - self.right(), y + ROW);
            if let Some((_, p)) = self.pics.iter().find(|p| p.0 == it.0) {
                self.icons.draw(g, p, x + 14.0, y + (ROW - 20.0) / 2.0, 20.0, a);
            }
            k.text(g, &label(it), &self.font, r, c, a);
            if it.2.0 & MF_CHECKED.0 != 0 {
                let cx = if self.pics.is_empty() { x + 14.0 } else { x + self.w - 32.0 };
                k.icon(g, &self.check, cx, y + 9.5, 14.0, 2.4, theme::accent(), a);
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        let (all, view) = (self.content(), self.h);
        if all > view {
            let len = ((view - 16.0) * view / all).max(24.0);
            let at = y + 8.0 + (view - 16.0 - len) * self.scroll / (all - view);
            k.fill_round(g, x + self.w - 7.0, at, 3.0, len, 1.5, crate::edit::THUMB, a * p);
        }
        unsafe { g.ctx.EndDraw(None, None) }
    }
}

/// Кадр меню для проверки глазами.
#[cfg(test)]
pub fn shoot(dir: &std::path::Path) -> Result<()> {
    let item = |id, t: &str, f| (id, t.to_string(), f);
    let on = MF_CHECKED;
    let no = MENU_ITEM_FLAGS(0);
    for (name, items, hover) in [
        (
            "devices",
            vec![
                item(1, "Монитор (NVIDIA High Definition Audio)", no),
                item(2, "Динамики (Realtek(R) Audio)", on),
                item(3, "Наушники", no),
            ],
            2,
        ),
        (
            "apps",
            vec![
                item(1, "Снимки из этих приложений попадут в «Админы»", MF_GRAYED),
                item(0, "", no),
                item(10, "Discord", no),
                item(11, "MuMu Android Device", on),
                item(12, "Q&&A", no),
            ],
            4,
        ),
        (
            "shortcuts",
            vec![
                item(10, "Блокнот", on),
                item(11, "Проводник", no),
                item(12, "Редактор реестра", on),
                item(13, "Папка Windows", no),
                item(0, "", no),
                item(1, "Другой файл или программа…", no),
                item(2, "Папка…", no),
            ],
            1,
        ),
    ] {
        unsafe {
            let win = |id, f: &str| (id, format!(r"C:\Windows{f}"));
            let pics = if name == "shortcuts" {
                vec![win(10, r"\notepad.exe"), win(11, r"\explorer.exe"), win(12, r"\regedit.exe"), win(13, "")]
            } else {
                Pics::new()
            };
            let begun = Instant::now();
            let ex = WS_EX_NOREDIRECTIONBITMAP;
            let hwnd = CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 0, 0, 8, 8, None, None, None, None)?;
            let mut m = Menu::on_window(hwnd, 120.0, 1.0, items, pics)?;
            while !m.pics.iter().all(|p| m.icons.has(&p.1)) && begun.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(30));
            }
            m.size(120.0)?;
            (m.t, m.hover) = (1.0, Some(hover));
            m.bar = Some(m.top(hover));
            crate::snap::picture(&m.g, dir, &format!("menu-{name}"), |g| m.draw(g))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Обработчик с двумя меню подряд прогоняется заново с ответами, а действие случается один раз.
    #[test]
    fn повтор_с_ответами() {
        let item = |id, t: &str| (id, t.to_string(), MENU_ITEM_FLAGS(0));
        let first = vec![item(4, "Приложения (0)…")];
        let second = vec![item(10, "а"), item(11, "б")];
        let run = |answers: Vec<(Vec<Item>, u32)>, now: Vec<Item>| {
            // после выбора во втором меню счётчик в подписи первого уже другой
            let label = if answers.len() > 1 {
                "Приложения (1)…"
            } else {
                "Приложения (0)…"
            };
            REPLAY.set(Some(Replay { answers, ..Default::default() }));
            let mut done = 0;
            if popup(HWND::default(), &[item(4, label)]) == 4 {
                done = popup(HWND::default(), &now);
            }
            (done, REPLAY.take().and_then(|r| r.ask).map(|a| a.items.len()))
        };
        assert_eq!(run(vec![], second.clone()), (0, Some(1)));
        assert_eq!(run(vec![(first.clone(), 4)], second.clone()), (0, Some(2)));
        assert_eq!(run(vec![(first.clone(), 4), (second.clone(), 11)], second.clone()), (11, None));
        // список сдвинулся — тот же пункт под другим номером; пропал — ничего не делаем
        assert_eq!(run(vec![(first.clone(), 4), (second.clone(), 11)], vec![item(10, "б")]), (10, None));
        assert_eq!(run(vec![(first, 4), (second, 11)], vec![item(11, "в")]), (0, None));
    }

    #[test]
    fn меню_не_вылезает_за_экран() {
        assert_eq!(fit(100, 200, 100, 0, 1000), (100, false));
        assert_eq!(fit(900, 200, 890, 0, 1000), (690, true));
        // не влезает ни туда ни сюда — прижать к краю
        assert_eq!(fit(150, 900, 140, 0, 1000), (100, false));
    }
}
