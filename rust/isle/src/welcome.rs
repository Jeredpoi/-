//! Приветствие Rust-версии: рассказ о переезде и о том, что умеет остров. Клоди здоровается, перекидывает вещи из старого острова в новый,
//! показывает, что все данные на месте, а в конце карточка сжимается в чёлку и улетает наверх.
//! Дальше — музыка, командная строка, снимки и чат в движении. Идёт само (с полминуты), клик листает дальше, Esc и «Пропустить» — сразу к полёту.

use std::cell::RefCell;
#[cfg(test)]
use std::path::Path;
use std::sync::Once;
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};
use windows_numerics::Matrix3x2;

use crate::aurora::Aurora;
use crate::character::{Act, Character, Input, Rng};
use crate::cliptab::measure;
use crate::gfx::{self, Gfx};
use crate::ink::Ink;
use crate::media::Cover;
use crate::migrate::{self, Found};
use crate::motion::{back, both, out, placed, span, toward};
use crate::spectrum::Heard;
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use crate::{journal, pill};

/// Главному окну: 0 — показать приветствие заново, 1 — карточка долетела до чёлки.
pub const WM_WELCOME: u32 = WM_APP + 0x62;

/// карточка
const W: f32 = 640.0;
const H: f32 = 400.0;
/// поле вокруг карточки: тень, конфетти, Клоди на верхнем крае
const PAD: f32 = 90.0;
const WIN_W: f32 = W + PAD * 2.0;
/// во что сжимается карточка в конце
const NOTCH: (f32, f32) = (150.0, pill::H as f32);

const WHITE: Rgba = hex(0xFFFFFF, 1.0);
const SOFT: Rgba = hex(0xFFFFFF, 0.72);
const BLACK: Rgba = hex(0x000000, 1.0);
const RUST: Rgba = hex(0xF7A072, 1.0);
const DONE: Rgba = hex(0x7BE0A4, 1.0);

const SKIP: [f32; 4] = [W - 116.0, 16.0, 100.0, 28.0];
const GO: [f32; 4] = [W / 2.0 - 84.0, 306.0, 168.0, 44.0];

const CLIP: &str =
    "M9 3.5h6a1 1 0 0 1 1 1V6H8V4.5a1 1 0 0 1 1-1zM8 5H6.5A1.5 1.5 0 0 0 5 6.5v12A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-12A1.5 1.5 0 0 0 17.5 5H16";
const CALENDAR: &str = "M5.5 5.5h13A1.5 1.5 0 0 1 20 7v11.5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5V7a1.5 1.5 0 0 1 1.5-1.5zM4 10h16M8 3.5v4M16 3.5v4";
const NOTE: &str = "M6 3.5h8.5L19 8v11a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 5 19V5a1.5 1.5 0 0 1 1-1.5zM8.5 11h7M8.5 15h5";
const BELL: &str = "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4";
const CHAT: &str = "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v8.5a1.5 1.5 0 0 1-1.5 1.5h-7l-4.5 3.5V17H5a1.5 1.5 0 0 1-1.5-1.5V7A1.5 1.5 0 0 1 5 5.5z";
const SHELF: &str = "M4 13l2.5-7.5h11L20 13v5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18zM4 13h4.5l1.5 2.5h4l1.5-2.5H20";
const CHECK: &str = "M5.5 12.5l4 4 9-9.5";
const FIND: &str = "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M15.5 15.5L20 20";
const ICONS: [&str; 8] = [CLIP, CALENDAR, NOTE, CHAT, BELL, SHELF, CHECK, FIND];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scene {
    Hello,
    Move,
    Data,
    Music,
    Search,
    Shot,
    Chat,
    Ready,
}

impl Scene {
    /// Сколько сцена стоит на экране, с.
    fn secs(self) -> f32 {
        match self {
            Scene::Hello => 3.2,
            Scene::Move => 5.0,
            Scene::Data => 4.8,
            Scene::Music => 5.2,
            Scene::Search => 5.4,
            Scene::Shot => 4.8,
            Scene::Chat => 5.0,
            Scene::Ready => 20.0,
        }
    }

    /// Клоди: середина по x, пол, клетка.
    fn buddy(self) -> (f32, f32, f32) {
        match self {
            Scene::Hello => (W / 2.0, 212.0, 11.0),
            Scene::Move => (W / 2.0, 262.0, 8.0),
            // сидит на верхнем крае карточки
            Scene::Data => (96.0, 1.0, 6.0),
            Scene::Music => (126.0, 268.0, 9.0),
            Scene::Search => (548.0, 345.0, 6.0),
            Scene::Shot => (556.0, 300.0, 7.0),
            Scene::Chat => (104.0, 322.0, 8.0),
            Scene::Ready => (W / 2.0, 178.0, 10.0),
        }
    }

    /// Цвета живого фона: углы и пятно.
    fn colors(self) -> [u32; 5] {
        match self {
            Scene::Hello => [0x4B2A8C, 0xC2497A, 0x2A2350, 0xD8693C, 0xF0A35A],
            Scene::Move => [0x26304A, 0xB4491F, 0x1B1D2E, 0xE0702E, 0xF2B15C],
            Scene::Data => [0x14405A, 0x1F8A70, 0x15233F, 0x2C6FA8, 0x6FD3A6],
            Scene::Music => [0x5A1E6E, 0xC23A6B, 0x23154A, 0x7A35C8, 0xF29A4A],
            Scene::Search => [0x1D3557, 0x3A5FB0, 0x141C33, 0x5B4BC4, 0x63C5E8],
            Scene::Shot => [0x5A2A3C, 0xC2553A, 0x2A1830, 0xE08A3C, 0xF4C067],
            Scene::Chat => [0x123A4A, 0x2A7F8C, 0x141F38, 0x4C5FC0, 0x8FE0C8],
            Scene::Ready => [0x3A2A9C, 0x7A3FC4, 0x1C2A6E, 0xC64C8E, 0x5FA8F0],
        }
    }
}

/// Плитки с данными: что, значок, сколько. Пустое не показываем.
fn tiles(f: &Found) -> Vec<(&'static str, usize, usize)> {
    [
        ("Буфер обмена", 0, f.clips),
        ("Календарь", 1, f.events),
        ("Заметки", 2, f.notes),
        ("Напоминания", 4, f.reminders),
        ("Чаты", 3, f.chats),
        ("Полка", 5, f.shelf),
    ]
    .into_iter()
    .filter(|t| t.2 > 0)
    .collect()
}

/// Кусочек конфетти.
struct Bit {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    ang: f32,
    spin: f32,
    c: Rgba,
}

struct Fonts {
    hello: IDWriteTextFormat,
    title: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    chip: IDWriteTextFormat,
    num: IDWriteTextFormat,
    label: IDWriteTextFormat,
    song: IDWriteTextFormat,
    row: IDWriteTextFormat,
}

struct Win {
    hwnd: HWND,
    owner: HWND,
    gfx: Gfx,
    kit: Kit,
    fonts: Fonts,
    icons: Vec<ID2D1PathGeometry>,
    dpi: u32,
    /// высота окна и середина карточки по y
    mid: f32,
    /// во сколько раз карточка крупнее обычного
    zoom: f32,
    scenes: Vec<Scene>,
    cur: usize,
    /// с начала всего, сцены, ухода сцены и полёта в чёлку
    total: f32,
    at: f32,
    leave: Option<f32>,
    fly: Option<f32>,
    aurora: Aurora,
    clawd: Character,
    buddy: (f32, f32, f32),
    bits: Vec<Bit>,
    rng: Rng,
    found: Found,
    key: String,
    /// буквы приветствия: что и где
    hello: Vec<(String, f32, f32)>,
    mouse: (f32, f32),
    glow: [f32; 2],
    through: bool,
    last: Instant,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    static WAITING: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

/// Запуск программы: приветствие ещё не видели — покажем, как только экран освободится.
pub fn boot() {
    if migrate::greet() {
        WAITING.set(Some(Instant::now()));
    }
}

/// Раз в секунду: пора ли показать. Поверх игры и показа слайдов не лезем, ждём.
pub fn tick(owner: HWND, key: &str) {
    let ready = WAITING.with_borrow(|w| w.is_some_and(|t| t.elapsed().as_secs_f32() > 1.2));
    if !ready {
        return;
    }
    let state = unsafe { SHQueryUserNotificationState() }.unwrap_or(QUNS_ACCEPTS_NOTIFICATIONS);
    if [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE, QUNS_NOT_PRESENT].contains(&state) {
        return;
    }
    WAITING.set(None);
    // отметка до показа: если приветствие упадёт, оно не должно ронять каждый запуск
    migrate::greeted();
    open(owner, key);
}

pub fn open(owner: HWND, key: &str) {
    if WIN.with(|w| w.try_borrow().map_or(true, |w| w.is_some())) {
        return;
    }
    match create(owner, key, migrate::found()) {
        Ok(()) => journal::info("welcome", "приветствие показано"),
        Err(e) => journal::error("welcome", &format!("приветствие не открылось: {e}")),
    }
}

/// Кадр. `true` — приветствие на экране.
pub fn step() -> bool {
    let Some(alive) = WIN.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.as_mut().map(Win::tick))) else {
        return false;
    };
    if !alive && let Some(w) = WIN.take() {
        unsafe {
            let _ = PostMessageW(Some(w.owner), WM_WELCOME, WPARAM(1), LPARAM(0));
            let _ = DestroyWindow(w.hwnd);
        }
    }
    alive
}

fn create(owner: HWND, key: &str, found: Found) -> Result<()> {
    static CLASS: Once = Once::new();
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleRustWelcome");
        CLASS.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: crate::tray::icon(32).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
        });
        // там же, где остров: окно тянется от верхнего края экрана, чтобы карточке было куда лететь
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        // снимки — как на 4K при 125 %: экран у проверочной машины маленький; ролику хватает обычного размера
        if cfg!(test) {
            let small = std::env::var_os("ISLE_REEL").is_some();
            (dx, mi.rcMonitor) = (
                120,
                RECT {
                    right: if small { 1280 } else { 3840 },
                    bottom: if small { 750 } else { 2160 },
                    ..Default::default()
                },
            );
        }
        let m = mi.rcMonitor;
        let real = dx.max(96) as f32 / 96.0;
        let zoom = zoom((m.right - m.left) as f32 / real, (m.bottom - m.top) as f32 / real);
        // всё рисуется как при большем масштабе Windows: и карточка, и буквы, и Клоди
        let dpi = (dx.max(96) as f32 * zoom).round() as u32;
        let s = dpi as f32 / 96.0;
        let mid = ((m.bottom - m.top) as f32 / s / 2.0).max(H / 2.0 + 20.0);
        let (pw, ph) = ((WIN_W * s).round() as i32, ((mid + H / 2.0 + PAD) * s).round() as i32);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class,
            w!("Isle"),
            WS_POPUP,
            m.left + (m.right - m.left - pw) / 2,
            m.top,
            pw,
            ph,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        let win = Win::new(hwnd, owner, (pw as u32, ph as u32, dpi), (mid, zoom), key, found).inspect_err(|_| {
            let _ = DestroyWindow(hwnd);
        })?;
        WIN.set(Some(win));
        // фокус не забираем: человек мог уже что-то печатать
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    Ok(())
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let with = |f: &dyn Fn(&mut Win)| {
        WIN.with(|w| {
            if let Ok(mut w) = w.try_borrow_mut()
                && let Some(w) = w.as_mut()
            {
                f(w)
            }
        })
    };
    match msg {
        WM_LBUTTONUP => with(&|w| w.click()),
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => with(&Win::finish),
        WM_KEYDOWN if [VK_SPACE.0, VK_RETURN.0, VK_RIGHT.0].contains(&(wp.0 as u16)) => with(&Win::next),
        WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED => with(&|w| w.fly = Some(9.0)), // размеры уже не те — просто закрыть
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Карточка занимает заметную часть экрана: на 4K — почти вдвое крупнее исходной, на маленьком ноутбуке — как есть.
fn zoom(w: f32, h: f32) -> f32 {
    (w * 0.45 / W).min(h * 0.52 / H).clamp(1.0, 1.9)
}

fn inside(r: [f32; 4], (x, y): (f32, f32)) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

/// Картинка для живого фона: переход между углами и яркое пятно.
fn cover(c: [u32; 5]) -> Cover {
    const N: u32 = 48;
    let rgb = c.map(|v| hex(v, 1.0)).map(|c| [c.2, c.1, c.0]);
    let mut bgra = Vec::with_capacity((N * N * 4) as usize);
    for i in 0..N * N {
        let (x, y) = ((i % N) as f32 / N as f32, (i / N) as f32 / N as f32);
        let spot = (1.0 - (x - 0.62).hypot(y - 0.4) / 0.3).clamp(0.0, 1.0);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        for (((a, b), (c, d)), e) in rgb[0].iter().zip(rgb[1]).zip(rgb[2].iter().zip(rgb[3])).zip(rgb[4]) {
            let v = mix(mix(*a, b, x), mix(*c, d, x), y);
            bgra.push((mix(v, e, both(spot)) * 255.0) as u8);
        }
        bgra.push(255);
    }
    Cover { w: N, h: N, bgra }
}

impl Win {
    fn new(hwnd: HWND, owner: HWND, (pw, ph, dpi): (u32, u32, u32), (mid, zoom): (f32, f32), key: &str, found: Found) -> Result<Self> {
        let mut g = Gfx::new(hwnd, pw, ph, dpi as f32)?;
        g.white = crate::hdr::sdr_white(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) });
        let (mid_a, lead) = (DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING);
        let fonts = Fonts {
            hello: ui::one_line(&g, 54.0, DWRITE_FONT_WEIGHT_BOLD, lead)?,
            title: ui::one_line(&g, 28.0, DWRITE_FONT_WEIGHT_BOLD, mid_a)?,
            sub: ui::one_line(&g, 15.0, DWRITE_FONT_WEIGHT_NORMAL, mid_a)?,
            chip: ui::one_line(&g, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, mid_a)?,
            num: ui::one_line(&g, 24.0, DWRITE_FONT_WEIGHT_BOLD, lead)?,
            label: ui::one_line(&g, 12.5, DWRITE_FONT_WEIGHT_MEDIUM, lead)?,
            song: ui::one_line(&g, 22.0, DWRITE_FONT_WEIGHT_BOLD, lead)?,
            row: ui::one_line(&g, 14.5, DWRITE_FONT_WEIGHT_MEDIUM, lead)?,
        };
        let text = "Привет!";
        let left = (W - measure(&g, text, &fonts.hello)) / 2.0;
        let hello = text
            .char_indices()
            .map(|(i, c)| {
                let x = left + measure(&g, &text[..i], &fonts.hello);
                (c.to_string(), x, measure(&g, &c.to_string(), &fonts.hello))
            })
            .collect();
        let icons = ICONS.iter().map(|d| ui::geo(&g, d)).collect::<Result<_>>()?;
        let kit = Kit::new(&g)?;
        let mut scenes = vec![
            Scene::Hello,
            Scene::Move,
            Scene::Data,
            Scene::Music,
            Scene::Search,
            Scene::Shot,
            Scene::Chat,
            Scene::Ready,
        ];
        if tiles(&found).is_empty() {
            scenes.retain(|s| *s != Scene::Data);
        }
        let mut aurora = Aurora::new();
        aurora.set_cover(Some(&cover(Scene::Hello.colors())));
        // первый кадр — сразу в своих цветах, без перетекания
        while aurora.fading() {
            aurora.step(0.1, &Heard::SILENCE);
        }
        let mut clawd = Character::new(7);
        clawd.force_act(Act::Wave);
        Ok(Self {
            hwnd,
            owner,
            gfx: g,
            kit,
            fonts,
            icons,
            dpi,
            mid,
            zoom,
            scenes,
            cur: 0,
            total: 0.0,
            at: 0.0,
            leave: None,
            fly: None,
            aurora,
            clawd,
            buddy: Scene::Hello.buddy(),
            bits: Vec::new(),
            rng: Rng::new(std::process::id() as u64),
            found,
            key: key.replace('+', " + ").replace("Space", "Пробел"),
            hello,
            mouse: (-1.0, -1.0),
            glow: [0.0; 2],
            through: true,
            last: Instant::now(),
        })
    }

    fn scene(&self) -> Scene {
        self.scenes[self.cur]
    }

    /// Листнуть дальше; с последней сцены — в чёлку.
    fn next(&mut self) {
        if self.scene() == Scene::Ready {
            self.finish();
        } else if self.leave.is_none() && self.fly.is_none() {
            self.leave = Some(0.0);
        }
    }

    fn finish(&mut self) {
        self.fly.get_or_insert(0.0);
    }

    fn click(&mut self) {
        if self.scene() == Scene::Ready {
            if inside(GO, self.mouse) {
                self.finish();
            }
        } else if inside(SKIP, self.mouse) {
            self.finish();
        } else {
            self.next();
        }
    }

    fn tick(&mut self) -> bool {
        let dt = self.last.elapsed().as_secs_f32().min(0.05);
        self.last = Instant::now();
        self.point();
        if !self.advance(dt) {
            return false;
        }
        let drawn = self.frame(&self.gfx).and_then(|_| self.gfx.present());
        if let Err(e) = &drawn {
            journal::error("welcome", &format!("кадр не нарисован: {e}"));
        }
        drawn.is_ok()
    }

    /// Где курсор. Мимо карточки клики идут сквозь окно.
    fn point(&mut self) {
        unsafe {
            let (mut p, mut rc) = (POINT::default(), RECT::default());
            let _ = GetCursorPos(&mut p);
            let _ = GetWindowRect(self.hwnd, &mut rc);
            let s = self.dpi as f32 / 96.0;
            self.mouse = ((p.x - rc.left) as f32 / s - PAD, (p.y - rc.top) as f32 / s - (self.mid - H / 2.0));
            let through = self.fly.is_some() || !inside([0.0, 0.0, W, H], self.mouse);
            if through != self.through {
                self.through = through;
                let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
                let t = WS_EX_TRANSPARENT.0 as isize;
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if through { ex | t } else { ex & !t });
            }
        }
    }

    /// Время идёт. `false` — всё, карточка в чёлке.
    fn advance(&mut self, dt: f32) -> bool {
        self.total += dt;
        self.at += dt;
        if let Some(f) = &mut self.fly {
            *f += dt;
            if *f > 0.85 {
                return false;
            }
        } else if let Some(l) = &mut self.leave {
            *l += dt;
            if *l > 0.26 {
                self.cur += 1;
                self.enter();
            }
        } else if self.at > self.scene().secs() {
            self.next();
        }
        // Клоди перебирается на новое место прыжком, а не рывком
        let to = self.scene().buddy();
        toward(&mut self.buddy.0, to.0, 7.0, dt);
        toward(&mut self.buddy.1, to.1, 7.0, dt);
        toward(&mut self.buddy.2, to.2, 7.0, dt);
        let hot = [inside(SKIP, self.mouse), inside(GO, self.mouse) && self.scene() == Scene::Ready];
        for (g, on) in self.glow.iter_mut().zip(hot) {
            toward(g, if on { 1.0 } else { 0.0 }, 14.0, dt);
        }
        for b in &mut self.bits {
            b.vy += 620.0 * dt;
            b.vx *= 1.0 - 1.3 * dt;
            b.x += b.vx * dt;
            b.y += b.vy * dt;
            b.ang += b.spin * dt;
        }
        self.bits.retain(|b| b.y < H + PAD);
        let look = (self.mouse.0 - self.buddy.0, self.mouse.1 - self.buddy.1 + 4.5 * self.buddy.2);
        self.clawd.step(
            dt as f64,
            &Input {
                cursor: Some(look),
                screen: (W * 2.0, H * 2.0),
                ..Default::default()
            },
        );
        self.aurora.step(dt as f64, &Heard::SILENCE);
        true
    }

    fn enter(&mut self) {
        (self.at, self.leave) = (0.0, None);
        let s = self.scene();
        self.aurora.set_cover(Some(&cover(s.colors())));
        self.clawd.force_act(match s {
            Scene::Hello => Act::Wave,
            Scene::Move => Act::Juggle,
            Scene::Data => Act::Sit,
            Scene::Music => Act::Guitar,
            Scene::Search => Act::Look,
            Scene::Shot => Act::Camera,
            Scene::Chat => Act::Phone,
            Scene::Ready => Act::Hop,
        });
        if s == Scene::Ready {
            self.clawd.cheer();
            let mut r = |a: f64, b: f64| (a + (b - a) * self.rng.f()) as f32;
            for i in 0..110 {
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                self.bits.push(Bit {
                    x: W / 2.0 - side * W * 0.42,
                    y: H * 0.72,
                    vx: side * r(60.0, 620.0),
                    vy: r(-720.0, -260.0),
                    ang: r(0.0, 6.0),
                    spin: r(-9.0, 9.0),
                    c: hex([0xF7A072, 0x7BE0A4, 0x6FA8FF, 0xFFD166, 0xE77BC0][i % 5], 1.0),
                });
            }
        }
    }

    fn frame(&self, g: &Gfx) -> Result<()> {
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
            let drawn = self.draw(g);
            g.ctx.EndDraw(None, None)?;
            drawn
        }
    }

    fn draw(&self, g: &Gfx) -> Result<()> {
        let k = &self.kit;
        let grow = back(span(self.total, 0.0, 0.62));
        let f = self.fly.unwrap_or(0.0);
        let (small, up) = (both(span(f, 0.0, 0.42)), both(span(f, 0.18, 0.52)));
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        // из точки — в карточку, из карточки — в чёлку
        // чёлка настоящая, её размер от увеличения не зависит
        let notch = (NOTCH.0 / self.zoom, NOTCH.1 / self.zoom);
        let w = lerp(lerp(70.0, W, grow), notch.0, small);
        let h = lerp(lerp(notch.1, H, grow), notch.1, small);
        let r = lerp(28.0, notch.1 / 2.0, small).min(h / 2.0);
        let (cx, cy) = (WIN_W / 2.0, lerp(self.mid, notch.1 / 2.0, up));
        let (l, t) = (cx - w / 2.0, cy - h / 2.0);
        // долетела — растворяется в настоящей чёлке
        let a = span(self.total, 0.0, 0.12) * (1.0 - span(f, 0.72, 0.12));
        for i in 1..=9 {
            let d = i as f32 * 3.0;
            k.fill_round(g, l - d, t - d + 8.0, w + d * 2.0, h + d * 2.0, r + d, BLACK, 0.035 * a * (1.0 - up));
        }
        k.fill_round(g, l, t, w, h, r, BLACK, a);
        self.backdrop(g, (l, t, w, h, r), a * (1.0 - both(span(f, 0.0, 0.34))))?;
        k.stroke_round(g, l, t, w, h, r, WHITE, 0.14 * a * (1.0 - small));

        let shown = span(self.total, 0.3, 0.3) * (1.0 - span(f, 0.0, 0.16));
        if shown <= 0.0 {
            return Ok(());
        }
        let left = out(span(self.leave.unwrap_or(0.0), 0.0, 0.26));
        placed(g, 1.0 - 0.12 * small, 0.0, (W / 2.0, H / 2.0), (cx - W / 2.0, cy - H / 2.0), || {
            // уходящая сцена уезжает влево и гаснет
            placed(g, 1.0, 0.0, (0.0, 0.0), (-36.0 * left, 0.0), || {
                let a = shown * (1.0 - left);
                match self.scene() {
                    Scene::Hello => self.hello(g, a),
                    Scene::Move => self.moving(g, a),
                    Scene::Data => self.data(g, a),
                    Scene::Music => self.music(g, a),
                    Scene::Search => self.search(g, a),
                    Scene::Shot => self.shot(g, a),
                    Scene::Chat => self.chat(g, a),
                    Scene::Ready => self.ready(g, a),
                }
            });
            self.buddy(g, shown);
            for b in &self.bits {
                placed(g, 1.0, b.ang, (b.x, b.y), (0.0, 0.0), || {
                    k.fill_round(g, b.x - 4.0, b.y - 2.5, 8.0, 5.0, 1.5, b.c, shown);
                });
            }
            self.marks(g, shown);
        });
        Ok(())
    }

    /// Живой фон внутри карточки и лёгкая тень под белый текст.
    fn backdrop(&self, g: &Gfx, (l, t, w, h, r): (f32, f32, f32, f32, f32), a: f32) -> Result<()> {
        if a <= 0.0 {
            return Ok(());
        }
        let b = self.aurora.bitmap(g, 1.0)?;
        let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_CUBIC,
        };
        let card = D2D1_ROUNDED_RECT {
            rect: gfx::rect(l, t, l + w, t + h),
            radiusX: r,
            radiusY: r,
        };
        unsafe {
            let br = g.ctx.CreateBitmapBrush(&b, Some(&props), None)?;
            let sz: D2D_SIZE_F = b.GetSize();
            br.SetTransform(&Matrix3x2 {
                m11: w / sz.width,
                m12: 0.0,
                m21: 0.0,
                m22: h / sz.height,
                m31: l,
                m32: t,
            });
            br.SetOpacity(a);
            g.ctx.FillRoundedRectangle(&card, &br);
            g.ctx.FillRoundedRectangle(&card, self.kit.color(g, BLACK, a * 0.34));
        }
        Ok(())
    }

    /// Строка по центру, выплывает снизу с задержкой.
    fn line(&self, g: &Gfx, s: &str, f: &IDWriteTextFormat, y: f32, delay: f32, c: Rgba, a: f32) {
        let p = out(span(self.at, delay, 0.45));
        let y = y + 16.0 * (1.0 - p);
        self.kit.text(g, s, f, gfx::rect(20.0, y, W - 20.0, y + 40.0), c, a * p);
    }

    fn hello(&self, g: &Gfx, a: f32) {
        for (i, (s, x, w)) in self.hello.iter().enumerate() {
            let p = span(self.at, 0.55 + i as f32 * 0.06, 0.5);
            let bob = (self.at * 3.0 - i as f32 * 0.5).sin() * 2.0 * span(self.at, 1.3, 0.5);
            let (cx, cy) = (x + w / 2.0, 262.0);
            placed(
                g,
                0.3 + 0.7 * back(p),
                0.5 * (1.0 - out(p)),
                (cx, cy),
                (0.0, 40.0 * (1.0 - back(p)) + bob),
                || {
                    let r = gfx::rect(*x, 226.0, x + w + 12.0, 298.0);
                    self.kit.text(g, s, &self.fonts.hello, r, WHITE, a * span(p, 0.0, 0.4));
                },
            );
        }
        self.line(g, "Это Isle — теперь на Rust", &self.fonts.sub, 304.0, 1.25, SOFT, a);
    }

    fn moving(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Я переехал", &self.fonts.title, 36.0, 0.05, WHITE, a);
        self.line(g, "Тот же остров, написанный заново на Rust", &self.fonts.sub, 74.0, 0.18, SOFT, a);
        const BOXES: usize = 6;
        let fall = |i: usize| span(self.at, 0.7 + i as f32 * 0.4, 0.85);
        let moved = (0..BOXES).map(fall).sum::<f32>() / BOXES as f32;
        // старый остров тускнеет, новый толкается от каждой посылки
        let hit = (0..BOXES).map(|i| (self.at - 1.55 - i as f32 * 0.4).max(0.0)).filter(|t| *t > 0.0);
        let kick = hit.map(|t| (-t * 7.0).exp() * (t * 26.0).sin()).sum::<f32>();
        let house = |x: f32, name: &str, c: Rgba, back: f32, s: f32, a: f32| {
            placed(g, s, 0.0, (x, 206.0), (0.0, 0.0), || {
                k.fill_round(g, x - 62.0, 166.0, 124.0, 80.0, 20.0, BLACK, back * a);
                k.stroke_round(g, x - 62.0, 166.0, 124.0, 80.0, 20.0, c, 0.8 * a);
                k.text(g, name, &self.fonts.title, gfx::rect(x - 62.0, 166.0, x + 62.0, 246.0), c, a);
            });
        };
        let near = out(span(self.at, 0.2, 0.5));
        house(118.0, "C#", SOFT, 0.35, 1.0 - 0.14 * moved, a * near * (1.0 - 0.6 * moved));
        house(W - 118.0, "Rust", RUST, 0.6, 0.86 + 0.14 * near + 0.05 * moved + 0.05 * kick, a * near);
        for (i, icon) in self.icons.iter().take(BOXES).enumerate() {
            let p = fall(i);
            if p <= 0.0 || p >= 1.0 {
                continue;
            }
            let (x, y) = (118.0 + (W - 236.0) * p, 202.0 - 70.0 * (p * std::f32::consts::PI).sin());
            let size = 1.0 - 0.5 * span(p, 0.86, 0.14);
            placed(g, size, (p - 0.5) * 2.4, (x, y), (0.0, 0.0), || {
                let a = a * span(p, 0.0, 0.1);
                k.fill_round(g, x - 19.0, y - 19.0, 38.0, 38.0, 11.0, WHITE, a);
                k.icon(g, icon, x - 11.0, y - 11.0, 22.0, 1.8, BLACK, a);
            });
        }
        // только то, что правда: видно по самой программе
        let chips = ["Рисует видеокарта", "Без .NET", "Без дела — спит"];
        let widths = chips.map(|c| measure(g, c, &self.fonts.chip) + 30.0);
        let mut x = (W - widths.iter().sum::<f32>() - 20.0) / 2.0;
        for (i, (c, w)) in chips.iter().zip(widths).enumerate() {
            let p = span(self.at, 1.5 + i as f32 * 0.55, 0.45);
            placed(g, 0.7 + 0.3 * back(p), 0.0, (x + w / 2.0, 323.0), (0.0, 0.0), || {
                k.fill_round(g, x, 306.0, w, 34.0, 17.0, BLACK, 0.42 * a * out(p));
                k.text(g, c, &self.fonts.chip, gfx::rect(x, 306.0, x + w, 340.0), WHITE, a * out(p));
            });
            x += w + 10.0;
        }
    }

    fn data(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Всё на месте", &self.fonts.title, 36.0, 0.05, WHITE, a);
        self.line(g, "Ничего не потерялось по дороге", &self.fonts.sub, 74.0, 0.18, SOFT, a);
        let list = tiles(&self.found);
        const TW: f32 = 178.0;
        const TH: f32 = 80.0;
        let rows = list.chunks(3);
        let top = 218.0 - (rows.len() as f32 * (TH + 12.0) - 12.0) / 2.0;
        for (j, row) in rows.enumerate() {
            let left = (W - row.len() as f32 * (TW + 12.0) + 12.0) / 2.0;
            for (i, (name, icon, n)) in row.iter().enumerate() {
                let d = 0.35 + (j * 3 + i) as f32 * 0.12;
                let p = span(self.at, d, 0.5);
                let (x, y) = (left + i as f32 * (TW + 12.0), top + j as f32 * (TH + 12.0));
                placed(g, 0.8 + 0.2 * back(p), 0.0, (x + TW / 2.0, y + TH / 2.0), (0.0, 22.0 * (1.0 - out(p))), || {
                    let a = a * out(p);
                    k.fill_round(g, x, y, TW, TH, 18.0, BLACK, 0.42 * a);
                    k.icon(g, &self.icons[*icon], x + 16.0, y + 28.0, 24.0, 1.7, WHITE, a);
                    let count = (*n as f32 * out(span(self.at, d + 0.1, 0.9))).round() as usize;
                    let tx = x + 54.0;
                    k.text(
                        g,
                        &count.to_string(),
                        &self.fonts.num,
                        gfx::rect(tx, y + 13.0, x + TW - 34.0, y + 43.0),
                        WHITE,
                        a,
                    );
                    k.text(g, name, &self.fonts.label, gfx::rect(tx, y + 44.0, x + TW - 6.0, y + 64.0), SOFT, a);
                    // досчитали — галочка
                    let c = span(self.at, d + 0.95, 0.35);
                    let (ox, oy) = (x + TW - 23.0, y + 22.0);
                    placed(g, back(c).max(0.01), 0.0, (ox, oy), (0.0, 0.0), || {
                        k.circle(g, ox, oy, 9.0, DONE, a * span(c, 0.0, 0.3));
                        k.icon(g, &self.icons[6], ox - 6.0, oy - 6.0, 12.0, 1.8, BLACK, a * span(c, 0.0, 0.3));
                    });
                });
            }
        }
        if self.found.old {
            self.line(g, "И запасная копия — в папке данных", &self.fonts.sub, 324.0, 1.9, SOFT, a);
        }
    }

    /// Караоке: строки загораются по буквам, внизу пляшут полоски.
    fn music(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Музыка с караоке", &self.fonts.title, 36.0, 0.05, WHITE, a);
        self.line(g, "Слова загораются в такт, фон — в цветах обложки", &self.fonts.sub, 74.0, 0.18, SOFT, a);
        const SONG: [(&str, f32); 3] = [
            ("Остров плывёт по экрану", 0.8),
            ("Буквы горят одна за другой", 2.1),
            ("Клоди играет в такт", 3.5),
        ];
        for (i, (text, from)) in SONG.iter().enumerate() {
            let p = out(span(self.at, 0.3 + i as f32 * 0.12, 0.45));
            let (x, y) = (232.0, 138.0 + i as f32 * 46.0 + 18.0 * (1.0 - p));
            let sung = span(self.at, *from, 1.15);
            let rect = gfx::rect(x, y, W - 16.0, y + 36.0);
            k.text(g, text, &self.fonts.song, rect, WHITE, a * p * 0.36);
            if sung > 0.0 {
                let w = measure(g, text, &self.fonts.song);
                let clip = gfx::rect(x - 2.0, y - 4.0, x + w * sung, y + 40.0);
                unsafe { g.ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                k.text(g, text, &self.fonts.song, rect, WHITE, a * p);
                unsafe { g.ctx.PopAxisAlignedClip() };
            }
        }
        let p = out(span(self.at, 0.6, 0.6));
        for i in 0..32 {
            let t = self.at * 5.2 + i as f32 * 0.9;
            let h = 6.0 + 30.0 * ((t.sin() * 0.5 + 0.5) * ((t * 0.37 + i as f32).cos() * 0.4 + 0.6)) * p;
            k.fill_round(g, 232.0 + i as f32 * 11.4, 344.0 - h, 6.0, h, 3.0, WHITE, a * p * 0.75);
        }
    }

    /// Командная строка: печатается запрос, под ним сразу ответ; сначала пример, потом поиск файла.
    fn search(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Всё в одной строке", &self.fonts.title, 36.0, 0.05, WHITE, a);
        let sub = "Alt + Пробел: программы, файлы и калькулятор";
        self.line(g, sub, &self.fonts.sub, 74.0, 0.18, SOFT, a);
        // что набрано, когда начали печатать, что нашлось
        type Ask = (&'static str, f32, &'static [(usize, &'static str)]);
        const ASKS: [Ask; 2] = [
            ("245 * 12", 0.7, &[(6, "= 2940")]),
            ("отчёт", 2.9, &[(2, "Отчёт за декабрь.docx"), (5, "Папка «Отчёты»")]),
        ];
        let (text, from, found) = ASKS[(self.at >= ASKS[1].1) as usize];
        let p = span(self.at, 0.3, 0.45);
        let (x, y, w) = (90.0, 134.0, 400.0);
        placed(g, 0.86 + 0.14 * back(p), 0.0, (x + w / 2.0, y + 24.0), (0.0, 0.0), || {
            let a = a * out(p);
            k.fill_round(g, x, y, w, 48.0, 16.0, BLACK, 0.62 * a);
            k.stroke_round(g, x, y, w, 48.0, 16.0, WHITE, 0.16 * a);
            k.icon(g, &self.icons[7], x + 16.0, y + 14.0, 20.0, 1.8, SOFT, a);
            let n = ((self.at - from).max(0.0) / 0.085) as usize;
            let typed: String = text.chars().take(n).collect();
            k.text(g, &typed, &self.fonts.row, gfx::rect(x + 50.0, y, x + w - 16.0, y + 48.0), WHITE, a);
            // точка вместо пробела: ширину хвостового пробела измерение не видит
            let cx = x + 52.0 + measure(g, &typed.replace(' ', "."), &self.fonts.row);
            let blink = if self.at % 1.0 < 0.6 { 0.9 } else { 0.0 };
            k.line(g, (cx, y + 15.0), (cx, y + 33.0), 1.6, WHITE, a * blink);
        });
        let ready = from + text.chars().count() as f32 * 0.085 + 0.12;
        for (i, (icon, name)) in found.iter().enumerate() {
            let p = span(self.at, ready + i as f32 * 0.1, 0.4);
            let t = y + 58.0 + i as f32 * 52.0 + 14.0 * (1.0 - out(p));
            let a = a * out(p);
            k.fill_round(g, x, t, w, 46.0, 14.0, BLACK, a * if i == 0 { 0.5 } else { 0.32 });
            k.icon(g, &self.icons[*icon], x + 16.0, t + 13.0, 20.0, 1.7, WHITE, a);
            k.text(g, name, &self.fonts.row, gfx::rect(x + 50.0, t, x + w - 16.0, t + 46.0), WHITE, a);
        }
    }

    /// Снимок: рамка выделяет область, рисуется стрелка, снимок улетает в маленький остров.
    fn shot(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Снимок — и сразу в остров", &self.fonts.title, 36.0, 0.05, WHITE, a);
        self.line(g, "Выдели область, отметь важное, запиши видео", &self.fonts.sub, 74.0, 0.18, SOFT, a);
        let p = span(self.at, 0.25, 0.45);
        // маленький экран
        let (x, y, w, h) = (96.0, 126.0, 372.0, 216.0);
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        placed(g, 0.9 + 0.1 * back(p), 0.0, (x + w / 2.0, y + h / 2.0), (0.0, 0.0), || {
            let a = a * out(p);
            k.fill_round(g, x, y, w, h, 16.0, BLACK, 0.42 * a);
            k.stroke_round(g, x, y, w, h, 16.0, WHITE, 0.16 * a);
            for (i, len) in [150.0, 110.0, 134.0].into_iter().enumerate() {
                k.fill_round(g, x + 26.0, y + 58.0 + i as f32 * 24.0, len, 9.0, 4.5, WHITE, 0.2 * a);
            }
            let sel = out(span(self.at, 0.9, 0.7));
            let fly = both(span(self.at, 2.9, 0.65));
            // остров принимает снимок и пружинит
            let hit = (self.at - 3.5).max(0.0);
            let kick = if hit > 0.0 { (-hit * 6.0).exp() * (hit * 22.0).sin() } else { 0.0 };
            let (nw, nh) = (86.0 + 26.0 * kick, 20.0 + 6.0 * kick);
            let (sx, sy) = (x + 196.0, y + 52.0);
            let (l, t) = (lerp(sx, x + w / 2.0 - 10.0, fly), lerp(sy, y + 4.0, fly));
            let (sw, sh) = (lerp(150.0 * sel, 20.0, fly), lerp(126.0 * sel, 14.0, fly));
            if sel > 0.0 && fly < 1.0 {
                let r = lerp(4.0, 5.0, fly);
                k.fill_round(g, l, t, sw, sh, r, RUST, a * (0.3 + 0.6 * fly));
                k.stroke_round(g, l, t, sw, sh, r, WHITE, a);
                // стрелка пометки
                let arrow = out(span(self.at, 1.8, 0.45)) * (1.0 - span(fly, 0.0, 0.25));
                if arrow > 0.0 {
                    let (ax, ay) = (l + 28.0, t + 98.0);
                    let (bx, by) = (ax + 80.0 * arrow, ay - 62.0 * arrow);
                    for (dx, dy) in [(-80.0 * arrow, 62.0 * arrow), (-20.0, 1.0), (-7.0, 19.0)] {
                        k.line(g, (bx, by), (bx + dx, by + dy), 4.0, WHITE, a * arrow.min(1.0));
                    }
                }
                // вспышка
                let flash = span(self.at, 2.5, 0.08) * (1.0 - span(self.at, 2.58, 0.3));
                k.fill_round(g, l, t, sw, sh, r, WHITE, a * flash * 0.85);
            }
            k.fill_round(g, x + (w - nw) / 2.0, y + 1.0, nw, nh, nh / 2.0, BLACK, a);
            let ok = span(self.at, 3.6, 0.3);
            k.icon(g, &self.icons[6], x + w / 2.0 - 6.0, y + 5.0, 12.0, 1.8, DONE, a * ok);
        });
    }

    /// Чат: вопрос, точки ожидания, ответ.
    fn chat(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Спроси или попроси", &self.fonts.title, 36.0, 0.05, WHITE, a);
        self.line(g, "Чат с ИИ отвечает и сам ставит напоминания", &self.fonts.sub, 74.0, 0.18, SOFT, a);
        let bubble = |text: &str, right: bool, y: f32, from: f32, back_c: Rgba, back_a: f32, c: Rgba| {
            let p = span(self.at, from, 0.45);
            if p <= 0.0 {
                return;
            }
            let w = measure(g, text, &self.fonts.row) + 36.0;
            let x = if right { W - 56.0 - w } else { 184.0 };
            let corner = (if right { x + w } else { x }, y + 46.0);
            placed(g, (0.4 + 0.6 * back(p)).max(0.01), 0.0, corner, (0.0, 0.0), || {
                k.fill_round(g, x, y, w, 46.0, 20.0, back_c, back_a * a * out(p));
                k.text(g, text, &self.fonts.row, gfx::rect(x + 18.0, y, x + w, y + 46.0), c, a * out(p));
            });
        };
        bubble("Напомни в шесть забрать посылку", true, 138.0, 0.6, WHITE, 0.94, BLACK);
        // думает
        let wait = span(self.at, 1.3, 0.25) * (1.0 - span(self.at, 2.3, 0.15));
        if wait > 0.0 {
            k.fill_round(g, 184.0, 204.0, 74.0, 46.0, 20.0, BLACK, 0.5 * a * wait);
            for i in 0..3 {
                let up = (self.at * 7.0 - i as f32 * 0.8).sin().max(0.0) * 5.0;
                k.circle(g, 205.0 + i as f32 * 16.0, 227.0 - up, 3.4, WHITE, a * wait);
            }
        }
        bubble("Готово, напомню в 18:00", false, 204.0, 2.4, BLACK, 0.5, WHITE);
        bubble("Включить музыку на дорогу?", false, 262.0, 3.1, BLACK, 0.5, WHITE);
    }

    fn ready(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        self.line(g, "Добро пожаловать домой", &self.fonts.title, 200.0, 0.1, WHITE, a);
        let hint = format!("Нажми на чёлку сверху или {}", self.key);
        self.line(g, &hint, &self.fonts.sub, 240.0, 0.25, SOFT, a);
        let p = span(self.at, 0.45, 0.5);
        let hot = self.glow[1];
        let [x, y, w, h] = GO;
        placed(g, 0.7 + 0.3 * back(p) + 0.03 * hot, 0.0, (x + w / 2.0, y + h / 2.0), (0.0, 0.0), || {
            k.fill_round(g, x, y, w, h, h / 2.0, WHITE, a * out(p) * (0.92 + 0.08 * hot));
            k.text(g, "Поехали", &self.fonts.chip, gfx::rect(x, y, x + w, y + h), BLACK, a * out(p));
        });
    }

    fn buddy(&self, g: &Gfx, a: f32) {
        let (x, floor, cell) = self.buddy;
        // влетает сверху и пружинит о пол
        let p = span(self.total, 0.3, 0.6);
        let drop = 240.0 * (1.0 - out(p)) * (1.0 - p);
        // между сценами — дуга прыжка
        let to = self.scene().buddy();
        let far = (((to.0 - x).hypot(to.1 - floor)) / 160.0).min(1.0);
        let hop = (far * std::f32::consts::PI).sin() * 34.0;
        let mut ink = Ink::new([cell, 0.0, 0.0, cell, x - 6.5 * cell, floor - 9.0 * cell - drop - hop]);
        self.clawd.draw(&mut ink);
        pill::paint(g, &self.kit, &ink.shapes, a);
    }

    /// Точки сцен внизу и «Пропустить».
    fn marks(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        let n = self.scenes.len() as f32;
        let mut x = (W - (n * 14.0 + 10.0)) / 2.0;
        for i in 0..self.scenes.len() {
            let on = i == self.cur;
            let w = if on { 18.0 } else { 6.0 };
            k.fill_round(g, x, H - 24.0, w, 6.0, 3.0, WHITE, a * if on { 0.95 } else { 0.35 });
            x += w + 8.0;
        }
        if self.scene() != Scene::Ready {
            let [x, y, w, h] = SKIP;
            k.fill_round(g, x, y, w, h, h / 2.0, WHITE, a * 0.14 * self.glow[0]);
            k.text(
                g,
                "Пропустить",
                &self.fonts.chip,
                gfx::rect(x, y, x + w, y + h),
                theme::FG,
                a * (0.6 + 0.4 * self.glow[0]),
            );
        }
    }
}

/// Снимки: каждая сцена в нескольких моментах и полёт.
#[cfg(test)]
pub fn shoot(dir: &Path) -> Result<()> {
    let found = Found {
        old: true,
        clips: 128,
        events: 36,
        notes: 14,
        reminders: 5,
        chats: 9,
        shelf: 3,
    };
    create(HWND::default(), "Ctrl+Alt+Space", found)?;
    let mut w = WIN.take().expect("приветствие не открылось");
    let go = |w: &mut Win, scene: usize, at: f32, name: &str| -> Result<()> {
        while w.cur < scene || w.at < at {
            w.advance(1.0 / 60.0);
        }
        crate::snap::picture(&w.gfx, dir, &format!("welcome-{name}"), |g| w.frame(g))
    };
    for (scene, at, name) in [
        (0, 0.25, "0-grow"),
        (0, 0.85, "0-letters"),
        (0, 2.4, "0-hello"),
        (1, 0.2, "1-enter"),
        (1, 2.0, "1-boxes"),
        (1, 4.4, "1-end"),
        (2, 0.9, "2-count"),
        (2, 3.6, "2-data"),
        (3, 0.7, "3-music-a"),
        (3, 2.9, "3-music-b"),
        (4, 2.4, "4-search-a"),
        (4, 4.6, "4-search-b"),
        (5, 2.3, "5-shot-a"),
        (5, 3.25, "5-shot-b"),
        (6, 1.8, "6-chat-a"),
        (6, 4.4, "6-chat-b"),
        (7, 0.4, "7-confetti"),
        (7, 2.5, "7-ready"),
    ] {
        go(&mut w, scene, at, name)?;
    }
    w.finish();
    for (i, n) in [9, 10, 12].into_iter().enumerate() {
        (0..n).for_each(|_| _ = w.advance(1.0 / 60.0));
        crate::snap::picture(&w.gfx, dir, &format!("welcome-8-fly-{i}"), |g| w.frame(g))?;
    }
    unsafe { DestroyWindow(w.hwnd) }
}

/// Приветствие целиком, 15 кадров в секунду.
#[cfg(test)]
pub fn reel(dir: &Path) -> Result<()> {
    let found = Found {
        old: true,
        clips: 128,
        events: 36,
        notes: 14,
        reminders: 5,
        chats: 9,
        shelf: 3,
    };
    create(HWND::default(), "Ctrl+Alt+Space", found)?;
    let mut w = WIN.take().expect("приветствие не открылось");
    let mut n = 0;
    while w.cur < 7 || w.at < 3.0 {
        (0..2).for_each(|_| _ = w.advance(1.0 / 60.0));
        crate::snap::picture(&w.gfx, dir, &format!("welcome-{n:04}"), |g| w.frame(g))?;
        n += 1;
    }
    unsafe { DestroyWindow(w.hwnd) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn приветствие_не_затянуто_и_без_пустых_плиток() {
        let all = [Scene::Hello, Scene::Move, Scene::Data, Scene::Music, Scene::Search, Scene::Shot, Scene::Chat];
        assert!(all.iter().map(|s| s.secs()).sum::<f32>() < 36.0);
        // 4K при 125 %, обычный Full HD и маленький экран
        assert_eq!(zoom(3072.0, 1728.0), 1.9);
        assert!((1.3..1.4).contains(&zoom(1920.0, 1080.0)));
        assert_eq!(zoom(1024.0, 600.0), 1.0);
        assert!(tiles(&Found::default()).is_empty());
        let f = Found {
            clips: 3,
            chats: 1,
            ..Default::default()
        };
        assert_eq!(tiles(&f).iter().map(|t| t.2).collect::<Vec<_>>(), [3, 1]);
        assert_eq!(cover(Scene::Hello.colors()).bgra.len(), 48 * 48 * 4);
    }
}
