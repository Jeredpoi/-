//! Окно настроек: своё окно на той же отрисовке (DirectComposition + Direct2D), что и остров.
//! Слева разделы с поиском, справа карточки со строками (что в них — в `settings_list`).
//! Каждое изменение сразу пишется в `settings.json` (свежее чтение → правка одного поля → запись:
//! неизвестные Rust-версии поля не теряются), а главному окну уходит `WM_SETTINGS` — оно применяет.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Once;
use std::time::Instant;

use serde_json::{Map, Value, json};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::aisettings::{self, Pick, Press, Ready};
use crate::character::{Character, Input, Outfit};
use crate::cliptab::{measure, shell};
use crate::edit::{Edit, Field};
use crate::gfx::{self, Gfx};
use crate::icons::Icons;
use crate::ink::Ink;
use crate::settings_list::{self as list, ACCENTS, Kind, OUTFITS, Row, STATS, Section};
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use crate::{games, hotkeys, journal, motion, panel, pill, settings, storage};

/// Главному окну: настройки изменились — перечитать и применить.
pub const WM_SETTINGS: u32 = WM_APP + 40;
/// Главному окну: ползунок ещё тянут, новое значение — в `live()`.
pub const WM_LIVE: u32 = WM_APP + 0x49;
/// Настройки, которые видно прямо под ползунком.
const LIVE: [&str; 2] = ["Scale", "IslandOpacity"];
/// номер в `LIVE` × 1000 + проценты; −1 — уже забрали
static LIVE_NOW: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// Последнее значение ползунка: промежуточные, которые не успели показать, пропускаются.
pub fn live() -> Option<(&'static str, i32)> {
    let v = LIVE_NOW.swap(-1, std::sync::atomic::Ordering::AcqRel);
    (v >= 0).then(|| (LIVE[v as usize / 1000], v % 1000))
}

/// Главному окну: «Закрыть Isle».
pub const WM_EXIT: u32 = WM_APP + 0x48;

// размеры в DIP
const W: f32 = 900.0;
const H: f32 = 660.0;
const SIDE_W: f32 = 216.0;
const NAV_X: f32 = 12.0;
const NAV_W: f32 = SIDE_W - 24.0;
const NAV_T: f32 = 114.0;
const NAV_H: f32 = 32.0;
const FIND_T: f32 = 68.0;
const EXIT_T: f32 = H - 46.0;
/// за верхнюю полосу окно тянут мышью
const DRAG_H: f32 = 56.0;
const CX: f32 = SIDE_W + 28.0;
const CR: f32 = W - 28.0;
/// где начинается прокручиваемое содержимое
const TOP: f32 = 88.0;
const PAD: f32 = 16.0;
const ROW_H: f32 = 56.0;
const GROUP_H: f32 = 40.0;
const SWITCH_W: f32 = 40.0;
const SWITCH_H: f32 = 22.0;
const PICK_W: f32 = 230.0;
const BTN_W: f32 = 104.0;
/// цвет «вышло обновление»
const FRESH: Rgba = theme::status::SUCCESS;
const FIELD_W: f32 = 230.0;
const FIELD_H: f32 = 32.0;
const SLIDE_W: f32 = 210.0;
const CHIP_H: f32 = 30.0;
const CHIP_GAP: f32 = 6.0;
/// кружок акцента и шаг между ними
const DOT: f32 = 20.0;
const DOT_STEP: f32 = 30.0;
const MENU_PAD: f32 = 6.0;
const MENU_MAX: f32 = 330.0;
/// поиск игр крутится хотя бы столько секунд: мгновенный ответ не успеть заметить
const SCAN_MIN: f32 = 1.3;
/// «Точно закрыть?» ждёт столько секунд
const SURE: f32 = 4.0;
const PREVIEW_H: f32 = 136.0;
const BUDDY_H: f32 = 150.0;
const STATS_H: f32 = 172.0;
const LINE_W: f32 = CR - CX - 2.0 * PAD - 18.0;
/// место под «вернуть» и «убрать» слева от сочетания
const KEY_TOOLS: f32 = 62.0;
/// мигание курсора в поле
const TIMER_CARET: usize = 1;
/// кадры Клоди на странице «Персонаж»
const TIMER_BUDDY: usize = 2;
/// поле поиска среди полей ввода
const FIND: &str = "?";
const SPICY: &str = "SpicyKeyProtected";

// цвета окна — как в C#-версии
const BG: Rgba = theme::hex(0x0C0C0E, 1.0);
const SIDE: Rgba = theme::hex(0x08080A, 1.0);
const CARD: Rgba = theme::hex(0x141417, 1.0);
const LINE: Rgba = theme::hex(0xFFFFFF, 0.06);
const TILE: Rgba = theme::hex(0x1E1E23, 1.0);
const TILE_FG: Rgba = theme::hex(0xD4D4DA, 1.0);
const SEG: Rgba = theme::hex(0x1D1D22, 1.0);
const SEG_SEL: Rgba = theme::hex(0x34343C, 1.0);
const NAV_SEL: Rgba = theme::hex(0x1C1C21, 1.0);
const LABEL: Rgba = theme::hex(0x8F8F9A, 1.0);
const DIM: Rgba = theme::hex(0xA6A6B0, 1.0);
const BLACK: Rgba = theme::hex(0x000000, 1.0);

const CROSS: &str = "M7 7l10 10M17 7L7 17";
const BACK: &str = "M4.5 12a7.5 7.5 0 1 0 2.2-5.3L4.5 9M4.5 4.5V9H9";
const UP: &str = "M12 18.5V6M6.5 11L12 5.5 17.5 11";
const DOWN: &str = "M12 5.5V18M6.5 13L12 18.5 17.5 13";
const CHEV: &str = "M7 10l5 5 5-5";

/// WM_MOUSELEAVE лежит в Win32_UI_Controls — ради одной константы фичу не тянем
const WM_MOUSELEAVE: u32 = 0x02A3;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Isle");

/// Часть строки под курсором.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    /// сама строка: у переключателя нажимается вся
    Row,
    /// вариант сегмента или наряд
    Opt(usize),
    Up,
    Down,
    Field,
    /// кнопка строки или рядом с полем
    Button,
    Reset,
    Clear,
    Slider,
}

/// О чём спрашивает раскрытый список.
enum Ask {
    Pick(Pick),
    Model(Press, Vec<String>),
    Running(Vec<crate::running::Running>),
}

/// Свой раскрывающийся список вместо системного меню.
struct Menu {
    ask: Ask,
    /// строка и подпись под ней
    items: Vec<(String, String)>,
    now: Option<usize>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    row: f32,
    hover: Option<usize>,
    scroll: f32,
    t: f32,
}

impl Menu {
    fn at(&self, x: f32, y: f32) -> Option<usize> {
        let inside = (self.x..self.x + self.w).contains(&x) && (self.y + MENU_PAD..self.y + self.h - MENU_PAD).contains(&y);
        let n = ((y - self.y - MENU_PAD + self.scroll) / self.row).max(0.0) as usize;
        (inside && n < self.items.len()).then_some(n)
    }

    fn max(&self) -> f32 {
        (self.items.len() as f32 * self.row + MENU_PAD * 2.0 - self.h).max(0.0)
    }

    /// Показать пункт целиком, если он за краем.
    fn reveal(&mut self, n: usize) {
        let top = n as f32 * self.row;
        self.scroll = self.scroll.clamp((top + self.row + MENU_PAD * 2.0 - self.h).max(0.0), top).min(self.max());
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Close,
    Exit,
    Find,
    Section(usize),
    Row(usize, Part),
}

/// Строка на странице: номер, верх (без прокрутки) и высота.
#[derive(Clone, Copy)]
struct Place {
    i: usize,
    y: f32,
    h: f32,
}

struct Fonts {
    title: IDWriteTextFormat,
    side: IDWriteTextFormat,
    head: IDWriteTextFormat,
    desc: IDWriteTextFormat,
    label: IDWriteTextFormat,
    row: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    key: IDWriteTextFormat,
    /// цифры у ползунка
    num: IDWriteTextFormat,
    clock: IDWriteTextFormat,
    /// цифры переезда и подписи под ними
    big: IDWriteTextFormat,
    under: IDWriteTextFormat,
    /// пункт списка изменений, переносится
    line: IDWriteTextFormat,
}

/// Картинка острова в «Виде»: всё, что в ней меняется, меняется плавно.
#[derive(Default, Clone, PartialEq)]
struct View {
    size: f32,
    black: f32,
    /// полоса вкладок: ширина и для каждой вкладки — место от середины и насколько видна
    wide: f32,
    tabs: [(f32, f32); panel::TABS.len()],
    /// кто живёт в чёлке и насколько проявился
    who: String,
    face: f32,
}

struct Win {
    hwnd: HWND,
    owner: HWND,
    gfx: Gfx,
    kit: Kit,
    fonts: Fonts,
    icons: HashMap<&'static str, ID2D1PathGeometry>,
    /// значки программ в списке открытых
    pics: Icons,
    /// ширина подписей кнопок выбора
    widths: HashMap<&'static str, f32>,
    /// секунд с открытия раздела — для бегущих чисел
    count: f32,
    dpi: u32,
    sections: Vec<Section>,
    current: usize,
    scroll: f32,
    scroll_to: f32,
    hover: Option<Hit>,
    tracking: bool,
    /// записываем новое сочетание: поле настроек и номер у Windows
    recording: Option<(&'static str, i32)>,
    /// это сочетание занято другой программой
    busy: Option<&'static str>,
    /// тянем ползунок: поле и проценты
    slide: Option<(&'static str, i32)>,
    /// поля ввода: ключ настройки и само поле
    edits: Vec<(&'static str, Edit)>,
    /// ответы проверок
    said: Vec<(Press, String)>,
    data: Map<String, Value>,
    autostart: bool,
    /// плавное положение переключателей и выбранных вариантов открытой страницы
    knobs: Vec<f32>,
    /// насколько строка доступна: зависимые гаснут плавно
    lit: Vec<f32>,
    /// вкладки поменялись местами: на сколько строка ещё не доехала
    slip: Vec<f32>,
    /// насколько выбран каждый наряд
    worn: Vec<f32>,
    view: View,
    /// каким акцентом рисовали в последний раз
    shade: theme::Paint,
    /// появление страницы и место подсветки раздела
    page: f32,
    nav: f32,
    last: Instant,
    clawd: Character,
    games: std::sync::Arc<Vec<games::Game>>,
    /// каким был список игр, когда собирали строки
    games_at: u32,
    menu: Option<Menu>,
    /// кнопка, под которой раскрыть список: правый край, верх, низ
    anchor: (f32, f32, f32),
    /// «Закрыть Isle» нажали один раз — ждём второго
    sure: Option<Instant>,
    /// ищем игры: с какого момента и сколько их было
    scan: Option<(Instant, usize)>,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
}

/// Открыть настройки сразу на разделе.
pub fn open_at(owner: HWND, title: &str) {
    open(owner);
    with(|w| {
        if let Some(i) = w.sections.iter().position(|s| s.title == title) {
            w.go(i);
        }
    });
}

/// Кадр движения окна (плавные переключатели, прокрутка). `true` — ещё движется.
pub fn step() -> bool {
    WIN.with(|w| match w.try_borrow_mut() {
        Ok(mut g) => g.as_mut().is_some_and(Win::tick),
        Err(_) => false,
    })
}

/// Открыть окно настроек (или поднять уже открытое). `owner` — главное окно, ему уходит `WM_SETTINGS`.
pub fn open(owner: HWND) {
    let existing = WIN.with(|w| w.borrow().as_ref().map(|w| w.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }
    if let Err(e) = create(owner) {
        journal::error("settings", &format!("окно настроек не открылось: {e}"));
    }
}

fn create(owner: HWND) -> Result<()> {
    static CLASS: Once = Once::new();
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleRustSettings");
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

        // по центру монитора, где сейчас курсор
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let s = dx.max(96) as f32 / 96.0;
        let (pw, ph) = ((W * s).round() as i32, (H * s).round() as i32);
        let wa = mi.rcWork;
        let x = wa.left + ((wa.right - wa.left) - pw) / 2;
        let y = wa.top + ((wa.bottom - wa.top) - ph) / 2;

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            class,
            w!("Настройки Isle"),
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            pw,
            ph,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        // скруглённые углы Windows 11
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let mut g = Gfx::new(hwnd, (rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32, dpi as f32)?;
        g.white = crate::hdr::sdr_white(mon);
        let kit = Kit::new(&g)?;
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        let fonts = Fonts {
            title: ui::one_line(&g, 14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            side: ui::one_line(&g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            head: ui::one_line(&g, 22.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            desc: ui::one_line(&g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            label: ui::one_line(&g, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            num: ui::one_line(&g, 12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            clock: ui::one_line(&g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            row: ui::one_line(&g, 13.5, DWRITE_FONT_WEIGHT_MEDIUM, lead)?,
            hint: ui::one_line(&g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            key: ui::one_line(&g, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            big: ui::one_line(&g, 25.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            under: ui::one_line(&g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            line: g.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        };
        let sections = list::sections();
        let rows = || sections.iter().flat_map(|s| &s.rows);
        let mut icons = HashMap::new();
        let used = rows()
            .map(|r| r.icon)
            .chain(sections.iter().map(|s| s.icon))
            .chain(panel::TABS.iter().map(|t| t.icon));
        for d in used.chain([CROSS, BACK, UP, DOWN, CHEV, list::FIND, list::EXIT]) {
            if !d.is_empty() && !icons.contains_key(d) {
                icons.insert(d, ui::geo(&g, d)?);
            }
        }
        let mut widths = HashMap::new();
        for r in rows() {
            if let Kind::Seg { opts, .. } = &r.kind {
                widths.extend(opts.iter().map(|o| (o.1, measure(&g, o.1, &fonts.key))));
            }
        }
        for r in rows() {
            // у пункта списка здесь высота текста
            if let Kind::Line(t) = r.kind {
                let wide: Vec<u16> = t.encode_utf16().collect();
                let mut m = DWRITE_TEXT_METRICS::default();
                g.dwrite.CreateTextLayout(&wide, &fonts.line, LINE_W, 1e4)?.GetMetrics(&mut m)?;
                widths.insert(t, m.height.ceil());
            }
        }
        widths.extend(OUTFITS.iter().map(|o| (o.1, measure(&g, o.1, &fonts.key))));
        let mut edits = vec![(FIND, Edit::new(&g, false, 13.0, NAV_W, FIELD_H, (30.0, 0.0), "Поиск")?)];
        for r in rows() {
            if let Kind::Text(key, place) = r.kind {
                let mut e = Edit::new(&g, false, 13.0, FIELD_W, FIELD_H, (10.0, 0.0), place)?;
                e.secret = key.ends_with("Protected");
                edits.push((key, e));
            }
        }
        let mut win = Win {
            hwnd,
            owner,
            gfx: g,
            kit,
            fonts,
            icons,
            pics: Icons::default(),
            widths,
            count: 0.0,
            dpi,
            sections,
            current: 0,
            scroll: 0.0,
            scroll_to: 0.0,
            hover: None,
            tracking: false,
            recording: None,
            busy: None,
            slide: None,
            edits,
            said: Vec::new(),
            data: fresh(),
            autostart: autostart_on(),
            knobs: Vec::new(),
            lit: Vec::new(),
            slip: Vec::new(),
            worn: Vec::new(),
            view: View::default(),
            shade: theme::shade(),
            page: 1.0,
            nav: 0.0,
            last: Instant::now(),
            clawd: Character::new(5),
            games: Default::default(),
            games_at: u32::MAX,
            menu: None,
            anchor: (CR, TOP, TOP),
            sure: None,
            scan: None,
        };
        for _ in 0..30 {
            win.dance(1.0 / 30.0);
        }
        win.games_changed();
        win.nav = win.nav_y(0);
        win.fill();
        win.settle();
        win.draw();
        SetTimer(Some(hwnd), TIMER_CARET, 265, None);
        WIN.with(|w| *w.borrow_mut() = Some(win));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        journal::debug("settings", "окно настроек открыто");
    }
    Ok(())
}

/// Что сделать после обработки сообщения, когда состояние окна уже отпущено
/// (такие вызовы сами шлют сообщения в оконную процедуру).
enum After {
    Nothing,
    Close,
    /// выбрать программу файлом
    Game,
    /// меню правой кнопки у поля
    Edit(&'static str),
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_DPICHANGED {
        unsafe {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WIN.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut()
                && let Some(w) = g.as_mut()
            {
                w.dpi = (wp.0 & 0xFFFF) as u32;
                w.resize();
            }
        });
        return LRESULT(0);
    }
    let mut res = None;
    let after = WIN.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return After::Nothing };
        let Some(w) = guard.as_mut().filter(|w| w.hwnd == hwnd) else {
            return After::Nothing;
        };
        let (r, a) = w.on(msg, wp, lp);
        res = r;
        a
    });
    match after {
        After::Game => pick_game(hwnd),
        After::Edit(key) => crate::menu::later({
            let h = hwnd.0 as isize;
            move || edit_menu(HWND(h as *mut _), key)
        }),
        After::Nothing => {}
        After::Close => {
            // сначала забираем состояние (без заимствования во время DestroyWindow), потом рушим окно
            let w = WIN.with(|w| w.borrow_mut().take());
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            drop(w);
            gfx::trim();
            journal::debug("settings", "окно настроек закрыто");
        }
    }
    match res {
        Some(r) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn with(f: impl FnOnce(&mut Win)) {
    WIN.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            f(w);
            w.draw();
        }
    });
}

/// Добавить игру файлом: окно выбора системное и само крутит сообщения.
fn pick_game(hwnd: HWND) {
    let Some(f) = crate::homeacts::pick_files(hwnd, "Программы\0*.exe\0", "Добавить игру").into_iter().next() else {
        return;
    };
    with(|w| w.add_game(Press::GameFile, &games::nice_name(&f), &f, ""));
}

fn edit_menu(hwnd: HWND, key: &'static str) {
    // меню поля держит его занятым, поэтому на это время забираем поле из окна
    let mut taken = None;
    with(|w| taken = w.edits.iter().position(|e| e.0 == key).map(|i| (i, w.edits.remove(i))));
    let Some((i, mut e)) = taken else { return };
    e.1.menu(hwnd);
    with(|w| w.edits.insert(i, e));
}

/// Текущие настройки с диска как JSON-объект (вместе с полями, которых Rust-версия не знает).
fn fresh() -> Map<String, Value> {
    match serde_json::to_value(settings::load()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn bool_of(m: &Map<String, Value>, key: &str, def: bool) -> bool {
    m.get(key).and_then(Value::as_bool).unwrap_or(def)
}

fn str_of<'a>(m: &'a Map<String, Value>, key: &str, def: &'a str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or(def)
}

/// Выбранный вариант: в файле строка или число.
fn chosen(m: &Map<String, Value>, key: &str, def: &str, opts: &[(&str, &str)]) -> usize {
    let v = match m.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => def.to_string(),
    };
    let at = |v: &str| opts.iter().position(|o| o.0 == v);
    at(&v).or_else(|| at(def)).unwrap_or(0)
}

/// Проценты ползунка: в файле — доля единицы.
fn percent(m: &Map<String, Value>, key: &str, min: i32, max: i32) -> i32 {
    let v = m.get(key).and_then(Value::as_f64).unwrap_or(1.0);
    ((v * 100.0).round() as i32).clamp(min, max)
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as u16 as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32)
}

/// Разложить наряды по строкам: левый верхний угол и ширина каждого.
fn chips(widths: &HashMap<&'static str, f32>) -> Vec<(f32, f32, f32)> {
    let (mut x, mut y) = (0.0, 0.0);
    let max = CR - CX - PAD * 2.0;
    OUTFITS
        .iter()
        .map(|o| {
            let w = widths.get(o.1).copied().unwrap_or(60.0) + 24.0;
            if x + w > max {
                (x, y) = (0.0, y + CHIP_H + CHIP_GAP);
            }
            let at = (x, y, w);
            x += w + CHIP_GAP;
            at
        })
        .collect()
}

impl Win {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn dip(&self, lp: LPARAM) -> (f32, f32) {
        let (x, y) = lparam_xy(lp);
        (x as f32 / self.scale(), y as f32 / self.scale())
    }

    fn resize(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (pw, ph) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
        if let Err(e) = self.gfx.resize(pw, ph, self.dpi as f32) {
            journal::error("settings", &format!("смена размера: {e}"));
        }
        self.draw();
    }

    fn on(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, After) {
        let done = (Some(LRESULT(0)), After::Nothing);
        match msg {
            WM_NCHITTEST => {
                let (x, y) = lparam_xy(lp);
                let mut p = POINT { x, y };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut p);
                }
                let (x, y) = (p.x as f32 / self.scale(), p.y as f32 / self.scale());
                let r = if y < DRAG_H && self.menu.is_none() && self.hit(x, y).is_none() {
                    HTCAPTION
                } else {
                    HTCLIENT
                };
                (Some(LRESULT(r as isize)), After::Nothing)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.tracking = true;
                }
                let (x, y) = self.dip(lp);
                if let Some(m) = &mut self.menu {
                    let on = m.at(x, y);
                    if std::mem::replace(&mut m.hover, on) != on {
                        self.draw();
                    }
                    return done;
                }
                if self.slide.is_some() {
                    self.slide_to(x);
                    self.draw();
                    return done;
                }
                if let Some(key) = self.edits.iter().find(|e| e.1.dragging()).map(|e| e.0) {
                    let (fx, fy) = self.field_xy(key).unwrap_or_default();
                    if self.edit(key).is_some_and(|e| e.drag(x - fx, y - fy)) {
                        self.draw();
                    }
                    return done;
                }
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.draw();
                }
                done
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    self.draw();
                }
                done
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.dip(lp);
                if let Some(m) = self.menu.take() {
                    // мимо списка — просто закрыть
                    if let Some(n) = m.at(x, y) {
                        self.chosen(m.ask, n);
                    }
                    self.draw();
                    return done;
                }
                let h = self.hit(x, y);
                let on = self.field_at(h, x, y);
                self.commit(on.map(|f| f.0));
                if let Some((key, fx, fy)) = on {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    if let Some(e) = self.edit(key) {
                        e.down(fx, fy, shift);
                    }
                    unsafe { SetCapture(self.hwnd) };
                }
                let a = self.press(h, x);
                if matches!(a, After::Nothing) {
                    self.draw();
                }
                (Some(LRESULT(0)), a)
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.edits.iter_mut().for_each(|e| e.1.up());
                // пишем один раз — там, где отпустили
                if let Some((key, v)) = self.slide.take() {
                    self.change(|m| {
                        m.insert(key.into(), json!(v as f64 / 100.0));
                    });
                    journal::debug("settings", &format!("{key} = {v} %"));
                    self.draw();
                }
                done
            }
            WM_RBUTTONUP => {
                let (x, y) = self.dip(lp);
                let on = self.field_at(self.hit(x, y), x, y);
                (Some(LRESULT(0)), on.map_or(After::Nothing, |f| After::Edit(f.0)))
            }
            WM_TIMER if wp.0 == TIMER_BUDDY => {
                if !unsafe { IsIconic(self.hwnd) }.as_bool() {
                    self.dance(1.0 / 30.0);
                    self.draw();
                }
                done
            }
            WM_TIMER => {
                let late = self.sure.take_if(|t| t.elapsed().as_secs_f32() > SURE).is_some();
                if self.edits.iter().any(|e| e.1.tick()) | self.games_changed() | late {
                    self.draw();
                }
                done
            }
            WM_CHAR => {
                let c = char::from_u32(wp.0 as u32).unwrap_or('\0');
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0 };
                if !ctrl && self.edits.iter_mut().any(|e| e.1.char(c)) {
                    self.draw();
                }
                done
            }
            aisettings::WM_READY => {
                self.put(crate::spotify::unsaved());
                for r in aisettings::take() {
                    match r {
                        Ready::Said(p, t) => self.tell(p, t),
                        Ready::Models(p, list) => {
                            self.said.retain(|s| s.0 != p);
                            let key = if p == Press::Models { "AiModel" } else { "VoiceModel" };
                            let now = list.iter().position(|o| o == str_of(&self.data, key, ""));
                            let items = list.iter().map(|o| (o.clone(), String::new())).collect();
                            self.open_menu(Ask::Model(p, list), items, now);
                        }
                        Ready::City(c) => {
                            self.change(|m| {
                                m.insert("City".into(), json!(c.name));
                                m.insert("Latitude".into(), json!(c.lat));
                                m.insert("Longitude".into(), json!(c.lon));
                            });
                            self.fill();
                            self.tell(Press::City, "Готово, погода обновляется".into());
                        }
                    }
                }
                self.draw();
                done
            }
            WM_MOUSEWHEEL => {
                let d = (wp.0 >> 16) as u16 as i16 as f32;
                if let Some(m) = &mut self.menu {
                    m.scroll = (m.scroll - d / 120.0 * 72.0).clamp(0.0, m.max());
                    m.hover = None;
                    self.draw();
                    return done;
                }
                self.scroll_to = (self.scroll_to - d / 120.0 * 84.0).clamp(0.0, self.max_scroll());
                done
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.key(wp.0 as u16),
            // во время записи Alt+клавиша не должна открывать системное меню
            WM_SYSCHAR | WM_SYSKEYUP if self.recording.is_some() => done,
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    self.menu = None;
                    self.sure = None;
                    self.commit(None);
                    if self.recording.is_some() {
                        self.stop_recording();
                    }
                } else {
                    // настройки могли поменяться в другом месте (чип «Не беспокоить», C#-версия)
                    self.data = fresh();
                    if !self.edits.iter().any(|e| e.1.focused) {
                        self.fill();
                    }
                }
                self.draw();
                (None, After::Nothing)
            }
            WM_CLOSE => {
                self.commit(None);
                (Some(LRESULT(0)), After::Close)
            }
            _ => (None, After::Nothing),
        }
    }

    fn key(&mut self, vk: u16) -> (Option<LRESULT>, After) {
        let done = (Some(LRESULT(0)), After::Nothing);
        if let Some(mut m) = self.menu.take() {
            let n = m.items.len();
            let k = VIRTUAL_KEY(vk);
            if k == VK_RETURN {
                if let Some(i) = m.hover {
                    self.chosen(m.ask, i);
                }
            } else if k != VK_ESCAPE {
                if k == VK_DOWN || k == VK_UP {
                    let i = match m.hover.or(m.now) {
                        Some(i) if k == VK_DOWN => (i + 1).min(n - 1),
                        Some(i) => i.saturating_sub(1),
                        None => 0,
                    };
                    m.hover = Some(i);
                    m.reveal(i);
                }
                self.menu = Some(m);
            }
            self.draw();
            return done;
        }
        if self.recording.is_some() {
            self.record_key(vk);
            self.draw();
            return done;
        }
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let (ctrl, shift, hwnd) = (down(VK_CONTROL) && !down(VK_MENU), down(VK_SHIFT), self.hwnd);
        if ctrl && vk == VK_F.0 {
            self.commit(Some(FIND));
            if let Some(e) = self.edit(FIND) {
                e.focus(true);
            }
            self.draw();
            return done;
        }
        if let Some(i) = self.edits.iter().position(|e| e.1.focused) {
            let find = self.edits[i].0 == FIND;
            if vk == VK_RETURN.0 && find {
                // Enter в поиске — первый найденный раздел
                if let Some(&s) = self.shown().first() {
                    self.go(s);
                }
            } else if vk == VK_RETURN.0 {
                self.commit(None);
            } else if vk == VK_ESCAPE.0 {
                // Esc в поле — вернуть как было
                if find {
                    self.edits[i].1.wipe();
                }
                self.edits[i].1.focus(false);
                self.fill();
            } else if !self.edits[i].1.key(vk, ctrl, shift, hwnd) {
                return (None, After::Nothing);
            }
            self.draw();
            return done;
        }
        if vk == VK_ESCAPE.0 {
            return (Some(LRESULT(0)), After::Close);
        }
        (None, After::Nothing)
    }

    // ── раскладка ──

    /// Список игр мог поменяться: собрать строки раздела заново.
    fn games_changed(&mut self) -> bool {
        games::apply(&self.data);
        let now = games::version();
        if self.games_at == now {
            return false;
        }
        self.games_at = now;
        let old = std::mem::replace(&mut self.games, games::list());
        if old.len() != self.games.len() || self.sections[list::GAMES].rows.len() < 10 {
            self.sections[list::GAMES].rows = list::games(self.games.len());
        }
        if self.current == list::GAMES && old.iter().map(|g| &g.key).ne(self.games.iter().map(|g| &g.key)) {
            self.settle();
            self.scroll_to = self.scroll_to.min(self.max_scroll());
        }
        true
    }

    fn rows(&self) -> &[Row] {
        &self.sections[self.current].rows
    }

    fn height(&self, i: usize) -> f32 {
        match self.rows()[i].kind {
            Kind::Group if i == 0 => GROUP_H - 14.0,
            Kind::Group => GROUP_H,
            Kind::Tab(_) => 46.0,
            Kind::Preview => PREVIEW_H,
            Kind::Buddy => BUDDY_H,
            Kind::Stats => STATS_H,
            Kind::Line(t) => self.widths.get(t).copied().unwrap_or(18.0) + 20.0,
            Kind::Accent => 84.0,
            Kind::Outfits => 44.0 + chips(&self.widths).last().map_or(0.0, |c| c.1 + CHIP_H) + 14.0,
            _ => ROW_H,
        }
    }

    fn places(&self) -> Vec<Place> {
        let mut y = 0.0;
        (0..self.rows().len())
            .map(|i| {
                let p = Place { i, y, h: self.height(i) };
                y += p.h;
                p
            })
            .collect()
    }

    fn max_scroll(&self) -> f32 {
        let h = self.places().last().map_or(0.0, |p| p.y + p.h);
        (h + 24.0 - (H - TOP)).max(0.0)
    }

    /// Нажимаемые части строки: (что, x, y от верха строки, ширина, высота).
    fn parts(&self, i: usize) -> Vec<(Part, f32, f32, f32, f32)> {
        let r = CR - PAD;
        let mid = |h: f32| (self.height(i) - h) / 2.0;
        match &self.rows()[i].kind {
            Kind::Seg { opts, .. } => {
                let w = |o: &(&str, &str)| self.widths.get(o.1).copied().unwrap_or(40.0) + 22.0;
                let mut x = r - 2.0 - opts.iter().map(w).sum::<f32>();
                let mut v = Vec::new();
                for (n, o) in opts.iter().enumerate() {
                    v.push((Part::Opt(n), x, mid(28.0), w(o), 28.0));
                    x += w(o);
                }
                v
            }
            Kind::Slide(..) => vec![(Part::Slider, r - 46.0 - SLIDE_W, mid(28.0), SLIDE_W, 28.0)],
            Kind::Tab(n) => {
                let x = r - SWITCH_W - 16.0 - 58.0;
                let mut v = Vec::new();
                if *n > 0 {
                    v.push((Part::Up, x, mid(28.0), 28.0, 28.0));
                }
                if n + 1 < panel::TABS.len() {
                    v.push((Part::Down, x + 30.0, mid(28.0), 28.0, 28.0));
                }
                v
            }
            Kind::Hotkey(key, _, def) => {
                let now = str_of(&self.data, key, def);
                let mut v = Vec::new();
                // слева от «фишек»: сами они стоят у края и при наведении не сдвигаются
                let mut x = self.keys_left(&self.gfx, key, def) - 8.0;
                if !now.trim().is_empty() {
                    x -= 26.0;
                    v.push((Part::Clear, x, mid(26.0), 26.0, 26.0));
                }
                if now != *def {
                    v.push((Part::Reset, x - 28.0, mid(26.0), 26.0, 26.0));
                }
                v
            }
            // добавленную вручную можно убрать
            Kind::Game(n) if self.games.get(*n).is_some_and(|g| g.manual) => {
                vec![(Part::Clear, r - SWITCH_W - 40.0, mid(28.0), 28.0, 28.0)]
            }
            Kind::Accent => (0..ACCENTS.len())
                .map(|n| (Part::Opt(n), CX + PAD + 40.0 + n as f32 * DOT_STEP - 5.0, 44.0, DOT_STEP, DOT_STEP))
                .collect(),
            // связь уже есть — подключать нечего
            Kind::Press(Press::Steam) if crate::steamlive::linked() => Vec::new(),
            Kind::Pick(_) => vec![(Part::Button, r - PICK_W, mid(FIELD_H), PICK_W, FIELD_H)],
            Kind::Press(_) => vec![(Part::Button, r - BTN_W, mid(FIELD_H), BTN_W, FIELD_H)],
            Kind::Text(key, _) => {
                let side = Press::beside(key, &self.data).is_some();
                let fx = r - FIELD_W - if side { BTN_W + 8.0 } else { 0.0 };
                let mut v = vec![(Part::Field, fx, mid(FIELD_H), FIELD_W, FIELD_H)];
                if side {
                    v.push((Part::Button, r - BTN_W, mid(FIELD_H), BTN_W, FIELD_H));
                }
                v
            }
            Kind::Outfits => chips(&self.widths)
                .iter()
                .enumerate()
                .map(|(n, c)| (Part::Opt(n), CX + PAD + c.0, 44.0 + c.1, c.2, CHIP_H))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if (W - 48.0..W - 12.0).contains(&x) && (12.0..44.0).contains(&y) {
            return Some(Hit::Close);
        }
        if x < SIDE_W {
            if !(NAV_X..NAV_X + NAV_W).contains(&x) {
                return None;
            }
            if (FIND_T..FIND_T + FIELD_H).contains(&y) {
                return Some(Hit::Find);
            }
            if (EXIT_T..EXIT_T + 32.0).contains(&y) {
                return Some(Hit::Exit);
            }
            let at = |&(n, _): &(usize, usize)| {
                let t = self.nav_y(n);
                (t..t + NAV_H - 2.0).contains(&y)
            };
            return self.shown().into_iter().enumerate().find(at).map(|(_, s)| Hit::Section(s));
        }
        if !(CX..CR).contains(&x) || y < TOP {
            return None;
        }
        let yy = y - TOP + self.scroll;
        let p = self.places().into_iter().find(|p| yy >= p.y && yy < p.y + p.h)?;
        let part = self
            .parts(p.i)
            .into_iter()
            .find(|q| x >= q.1 && x < q.1 + q.3 && yy - p.y >= q.2 && yy - p.y < q.2 + q.4);
        Some(Hit::Row(p.i, part.map_or(Part::Row, |q| q.0)))
    }

    // ── поиск и разделы ──

    fn query(&self) -> String {
        self.edits
            .iter()
            .find(|e| e.0 == FIND)
            .map_or(String::new(), |e| e.1.text().trim().to_lowercase())
    }

    /// Разделы, где нашлось набранное (пусто — все).
    fn shown(&self) -> Vec<usize> {
        let q = self.query();
        let has = |s: &Section| s.title.to_lowercase().contains(&q) || s.rows.iter().any(|r| found(r, &q));
        (0..self.sections.len()).filter(|&i| q.is_empty() || has(&self.sections[i])).collect()
    }

    /// Верх пункта меню; «О программе» отделена чертой.
    fn nav_y(&self, n: usize) -> f32 {
        NAV_T + n as f32 * NAV_H + if n + 1 == self.sections.len() { 14.0 } else { 0.0 }
    }

    /// Открыть раздел; если искали — сразу к найденной строке.
    fn go(&mut self, i: usize) {
        if i != self.current {
            self.page = 0.0;
            self.count = 0.0;
        }
        self.current = i;
        (self.scroll, self.scroll_to) = (0.0, 0.0);
        let q = self.query();
        if !q.is_empty()
            && let Some(p) = self.places().into_iter().find(|p| found(&self.rows()[p.i], &q))
        {
            self.scroll_to = (p.y - 60.0).clamp(0.0, self.max_scroll());
        }
        self.settle();
        let alive = self.rows().iter().any(|r| matches!(r.kind, Kind::Buddy));
        unsafe {
            if alive {
                SetTimer(Some(self.hwnd), TIMER_BUDDY, 33, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_BUDDY);
            }
        }
        self.draw();
    }

    // ── движение ──

    fn goal(&self, i: usize) -> f32 {
        let on = |b: bool| b as u8 as f32;
        match &self.rows()[i].kind {
            Kind::Flag(key, def) => on(bool_of(&self.data, key, *def)),
            Kind::Tab(n) => on(self.tab_on(panel::tab_order(&self.data)[*n])),
            Kind::Autostart => on(self.autostart),
            Kind::Game(n) => on(self.games.get(*n).is_some_and(|g| g.enabled)),
            Kind::Seg { key, def, opts, .. } => chosen(&self.data, key, def, opts) as f32,
            Kind::Slide(key, min, max) => self.value(key, *min, *max) as f32,
            Kind::Accent => {
                let now = self.accent();
                ACCENTS.iter().position(|a| a.0.eq_ignore_ascii_case(now)).map_or(-1.0, |n| n as f32)
            }
            _ => 0.0,
        }
    }

    /// Проценты ползунка: пока его тянут — ещё не записанные.
    fn value(&self, key: &str, min: i32, max: i32) -> i32 {
        match self.slide {
            Some((s, v)) if s == key => v,
            _ => percent(&self.data, key, min, max),
        }
    }

    fn worn_to(&self, n: usize) -> f32 {
        (str_of(&self.data, "BuddyOutfit", "auto") == OUTFITS[n].0) as u8 as f32
    }

    /// Каким картинке острова пора стать.
    fn view_to(&self) -> View {
        let mut v = View {
            size: 0.8 + (self.value("Scale", 70, 200) as f32 / 100.0 - 0.7) * 0.32,
            black: self.value("IslandOpacity", 50, 100) as f32 / 100.0,
            who: str_of(&self.data, "Character", "pixel").into(),
            face: 1.0,
            ..View::default()
        };
        let on: Vec<usize> = panel::tab_order(&self.data).into_iter().filter(|&t| self.tab_on(t)).collect();
        let home = 34.0 + measure(&self.gfx, panel::TABS[0].title, &self.fonts.key) + 10.0;
        v.wide = home + on.len().saturating_sub(1) as f32 * 34.0 + 12.0;
        let mut x = 6.0 - v.wide / 2.0;
        for i in on {
            v.tabs[i] = (x, 1.0);
            x += if i == 0 { home } else { 34.0 };
        }
        v
    }

    fn settle(&mut self) {
        self.knobs = (0..self.rows().len()).map(|i| self.goal(i)).collect();
        self.lit = self.rows().iter().map(|r| self.enabled(r) as u8 as f32).collect();
        self.slip = vec![0.0; self.rows().len()];
        self.worn = (0..OUTFITS.len()).map(|n| self.worn_to(n)).collect();
        self.view = self.view_to();
    }

    /// Всё, что меняют настройки на открытой странице, — на шаг ближе к цели.
    fn ease(&mut self, dt: f32) -> bool {
        theme::tick();
        let shade = theme::shade();
        let mut moved = std::mem::replace(&mut self.shade, shade) != shade;
        for i in 0..self.knobs.len().min(self.rows().len()) {
            let (to, lit) = (self.goal(i), self.enabled(&self.rows()[i]) as u8 as f32);
            // ползунок под рукой идёт за курсором почти без отставания
            let speed = if self.slide.is_some() { 45.0 } else { 20.0 };
            moved |= motion::toward(&mut self.knobs[i], to, speed, dt);
            moved |= motion::toward(&mut self.lit[i], lit, 14.0, dt);
            moved |= motion::toward(&mut self.slip[i], 0.0, 18.0, dt);
        }
        for n in 0..self.worn.len() {
            let to = self.worn_to(n);
            moved |= motion::toward(&mut self.worn[n], to, 18.0, dt);
        }
        if self.rows().iter().any(|r| matches!(r.kind, Kind::Preview | Kind::Buddy)) {
            let to = self.view_to();
            let v = &mut self.view;
            if v.who != to.who {
                (v.who, v.face) = (to.who, 0.0);
            }
            moved |= motion::toward(&mut v.face, 1.0, 11.0, dt);
            moved |= motion::toward(&mut v.size, to.size, 18.0, dt);
            moved |= motion::toward(&mut v.black, to.black, 18.0, dt);
            moved |= motion::toward(&mut v.wide, to.wide, 16.0, dt);
            for (t, to) in v.tabs.iter_mut().zip(to.tabs) {
                // скрытая гаснет там, где стояла, а новая проявляется сразу на своём месте
                if to.1 > 0.0 && t.1 < 0.02 {
                    t.0 = to.0;
                }
                if to.1 > 0.0 {
                    moved |= motion::toward(&mut t.0, to.0, 16.0, dt);
                }
                moved |= motion::toward(&mut t.1, to.1, 16.0, dt);
            }
        }
        moved
    }

    /// Шаг движения. `true` — кадр нарисован, нужен следующий.
    fn tick(&mut self) -> bool {
        let dt = self.last.elapsed().as_secs_f32().min(0.05);
        self.last = Instant::now();
        // значки приходят из другого потока — пока список открыт, ждём их
        let mut moved = self.pics.news() || matches!(&self.menu, Some(Menu { ask: Ask::Running(_), .. }));
        moved |= self.ease(dt);
        if let Some(n) = self.shown().iter().position(|&s| s == self.current) {
            let to = self.nav_y(n);
            moved |= motion::toward(&mut self.nav, to, 24.0, dt);
        }
        moved |= motion::toward(&mut self.scroll, self.scroll_to, 20.0, dt);
        if let Some(m) = self.menu.as_mut().filter(|m| m.t < 1.0) {
            m.t = (m.t + dt / 0.16).min(1.0);
            moved = true;
        }
        if let Some((t, was)) = self.scan {
            moved = true;
            if t.elapsed().as_secs_f32() > SCAN_MIN && !games::searching() {
                self.scan = None;
                self.games_changed();
                let n = self.games.len();
                let new = n.saturating_sub(was);
                self.tell(
                    Press::GameScan,
                    match (n, new) {
                        (0, _) => "Ничего не нашлось — добавь игру сам".into(),
                        (n, 0) => format!("Готово: игр {n}, новых нет"),
                        (n, new) => format!("Готово: игр {n}, новых {new}"),
                    },
                );
            }
        }
        if self.count < 2.0 && self.rows().iter().any(|r| matches!(r.kind, Kind::Stats)) {
            self.count += dt;
            moved = true;
        }
        if self.page < 1.0 {
            self.page = (self.page + dt / 0.24).min(1.0);
            moved = true;
        }
        if moved {
            self.draw();
        }
        moved
    }

    fn dance(&mut self, dt: f64) {
        let outfit = Outfit::parse(str_of(&self.data, "BuddyOutfit", "auto")).unwrap_or_default();
        self.clawd.step(dt, &Input { outfit, ..Default::default() });
    }

    // ── поля ввода ──

    fn edit(&mut self, key: &str) -> Option<&mut Edit> {
        self.edits.iter_mut().find(|e| e.0 == key).map(|e| &mut e.1)
    }

    /// Левый верхний угол поля ввода этой настройки, если она в открытом разделе.
    fn field_xy(&self, key: &str) -> Option<(f32, f32)> {
        if key == FIND {
            return Some((NAV_X, FIND_T));
        }
        let p = self
            .places()
            .into_iter()
            .find(|p| matches!(self.rows()[p.i].kind, Kind::Text(k, _) if k == key))?;
        let f = self.parts(p.i).into_iter().find(|q| q.0 == Part::Field)?;
        Some((f.1, TOP + p.y - self.scroll + f.2))
    }

    /// Поле под курсором и точка внутри него.
    fn field_at(&self, h: Option<Hit>, x: f32, y: f32) -> Option<(&'static str, f32, f32)> {
        let key = match h? {
            Hit::Find => FIND,
            Hit::Row(i, Part::Field) => match self.rows()[i].kind {
                Kind::Text(key, _) => key,
                _ => return None,
            },
            _ => return None,
        };
        let (fx, fy) = self.field_xy(key)?;
        Some((key, x - fx, y - fy))
    }

    /// Поля — из настроек; ключи не показываем.
    fn fill(&mut self) {
        for (key, e) in &mut self.edits {
            if *key == FIND {
                continue;
            }
            if e.secret {
                e.wipe();
                let saved = !str_of(&self.data, key, "").is_empty();
                e.set_hint(match (saved, key.starts_with("Obs")) {
                    (true, _) => "••••••••  сохранён",
                    (false, true) => "Вставь пароль",
                    (false, false) => "Вставь ключ",
                });
            } else {
                let v = match self.data.get(*key) {
                    _ if key.starts_with("SnowFrom") || key.starts_with("SnowTo") => list::snow_date(&self.data, key),
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                e.set_text(if v.is_empty() { aisettings::default_of(key) } else { &v });
            }
        }
    }

    /// Уйти из поля (кроме `keep`) и записать, что в нём набрано.
    fn commit(&mut self, keep: Option<&str>) {
        let Some(i) = self.edits.iter().position(|e| e.1.focused && Some(e.0) != keep) else {
            return;
        };
        let (key, e) = &mut self.edits[i];
        let (key, text, secret) = (*key, e.text().trim().to_string(), e.secret);
        e.focus(false);
        if key == FIND {
            return;
        }
        if key == "City" {
            self.find_city(text);
            return;
        }
        if secret {
            e.wipe();
            if text.is_empty() {
                return;
            }
        }
        if key == SPICY && !text.starts_with("sl_") {
            self.tell(Press::SpicyKey, "Ошибка: ключ начинается с sl_".into());
            self.tell(Press::SpicyDropKey, "Ошибка: ключ начинается с sl_".into());
            return;
        }
        let value = if secret { crate::ai::protect(&text) } else { Some(text.clone()) };
        // порт — число: строку на его месте C#-версия не прочитает
        if key == "ObsPort" {
            let port = text.parse::<u16>().ok().filter(|p| *p > 0).unwrap_or(4455);
            self.change(|m| {
                m.insert(key.into(), port.into());
            });
            self.fill();
            return;
        }
        // день и месяц лежат в файле двумя числами
        if key == "SnowFrom" || key == "SnowTo" {
            if let Some((d, m)) = list::day_month(&text) {
                self.change(|s| {
                    s.insert(format!("{key}Day"), d.into());
                    s.insert(format!("{key}Month"), m.into());
                });
            }
            self.fill();
            return;
        }
        let Some(v) = value else {
            journal::warn("settings", "ключ не удалось зашифровать");
            return;
        };
        if self.data.get(key).and_then(Value::as_str) == Some(&v) {
            return;
        }
        if key == "SpotifyClientId" && crate::spotify::linked() {
            // к другому приложению Spotify прежний вход не подходит
            self.put(crate::spotify::unlink());
        }
        self.change(|m| {
            m.insert(key.into(), Value::String(v));
        });
        if key == SPICY {
            crate::spicy::key_changed();
        }
        self.fill();
        self.said.clear();
        journal::debug("settings", &format!("{key} изменено"));
    }

    /// Название города проверяет сервис погоды: сохраняем только найденный.
    fn find_city(&mut self, text: String) {
        if text.is_empty() {
            self.fill();
        } else if text != str_of(&self.data, "City", aisettings::default_of("City")) {
            self.tell(Press::City, "Ищу…".into());
            aisettings::find_city(text, self.hwnd);
        }
    }

    fn tell(&mut self, p: Press, t: String) {
        self.said.retain(|s| s.0 != p);
        self.said.push((p, t));
    }

    // ── нажатия ──

    fn tab_on(&self, t: usize) -> bool {
        t == 0 || !panel::tab_hidden(&self.data, panel::TABS[t].id)
    }

    fn enabled(&self, r: &Row) -> bool {
        r.dep.is_none_or(|d| {
            let def = self.rows().iter().find_map(|r| match r.kind {
                Kind::Flag(k, def) if k == d => Some(def),
                _ => None,
            });
            bool_of(&self.data, d, def.unwrap_or(true))
        })
    }

    /// Строка нажимается целиком.
    fn whole(&self, r: &Row) -> bool {
        match r.kind {
            Kind::Tab(n) => panel::tab_order(&self.data)[n] != 0,
            Kind::Flag(..) | Kind::Autostart | Kind::Hotkey(..) | Kind::Pick(_) | Kind::Game(_) => self.enabled(r),
            _ => false,
        }
    }

    fn slide_to(&mut self, x: f32) {
        let Some((key, _)) = self.slide else { return };
        for i in 0..self.rows().len() {
            if let Kind::Slide(k, min, max) = self.rows()[i].kind
                && k == key
                && let Some(q) = self.parts(i).first()
            {
                let t = ((x - q.1 - 8.0) / (q.3 - 16.0)).clamp(0.0, 1.0);
                let v = (min as f32 + (max - min) as f32 * t).round() as i32;
                // у круглых значений ползунок слегка прилипает
                let near = (v as f32 / 10.0).round() as i32 * 10;
                let v = if (v - near).abs() <= 1 { near } else { v };
                if self.slide.replace((key, v)) != Some((key, v))
                    && let Some(n) = LIVE.iter().position(|k| *k == key)
                {
                    LIVE_NOW.store(n as i32 * 1000 + v, std::sync::atomic::Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(Some(self.owner), WM_LIVE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }

    fn press(&mut self, h: Option<Hit>, x: f32) -> After {
        let on_hotkey = matches!(h, Some(Hit::Row(i, Part::Row)) if matches!(self.rows()[i].kind, Kind::Hotkey(..)));
        if self.recording.is_some() && !on_hotkey {
            self.stop_recording();
        }
        let sure = self.sure.take();
        if let Some(Hit::Row(i, Part::Button)) = h {
            self.anchor = self.button_at(i);
        }
        match h {
            Some(Hit::Close) => {
                self.commit(None);
                return After::Close;
            }
            // первое нажатие спрашивает, второе закрывает; двойной щелчок по привычке — не ответ
            Some(Hit::Exit) if sure.is_none_or(|t| t.elapsed().as_millis() < 450) => {
                self.sure = Some(sure.unwrap_or_else(Instant::now));
            }
            Some(Hit::Exit) => {
                self.commit(None);
                unsafe {
                    let _ = PostMessageW(Some(self.owner), WM_EXIT, WPARAM(0), LPARAM(0));
                }
            }
            Some(Hit::Section(i)) => self.go(i),
            Some(Hit::Row(i, part)) if self.enabled(&self.rows()[i]) => return self.press_row(i, part, x),
            _ => {}
        }
        After::Nothing
    }

    fn press_row(&mut self, i: usize, part: Part, x: f32) -> After {
        match (&self.rows()[i].kind, part) {
            (&Kind::Flag(key, def), _) => {
                let v = !bool_of(&self.data, key, def);
                self.change(|m| {
                    m.insert(key.into(), Value::Bool(v));
                });
                journal::debug("settings", &format!("{key} = {v}"));
            }
            (Kind::Autostart, _) => {
                self.autostart = !self.autostart;
                let on = self.autostart;
                // планировщик отвечает не сразу — окно его не ждёт
                std::thread::spawn(move || set_autostart(on));
                journal::debug("settings", &format!("автозапуск = {on}"));
            }
            (&Kind::Seg { key, opts, num, .. }, Part::Opt(n)) => {
                let v = opts[n].0;
                self.change(|m| {
                    let v = if num { json!(v.parse::<i32>().unwrap_or(0)) } else { json!(v) };
                    m.insert(key.into(), v);
                });
                journal::debug("settings", &format!("{key} = {v}"));
            }
            (&Kind::Slide(key, min, max), Part::Slider) => {
                self.slide = Some((key, percent(&self.data, key, min, max)));
                self.slide_to(x);
                unsafe { SetCapture(self.hwnd) };
            }
            (&Kind::Tab(n), Part::Up) => self.swap_tabs(n - 1, n),
            (&Kind::Tab(n), Part::Down) => self.swap_tabs(n, n + 1),
            (&Kind::Tab(n), _) => {
                let t = panel::tab_order(&self.data)[n];
                if t != 0 {
                    let (id, hide) = (panel::TABS[t].id, self.tab_on(t));
                    self.change(|m| {
                        let mut list: Vec<Value> = m.get("HiddenTabs").and_then(Value::as_array).cloned().unwrap_or_default();
                        list.retain(|v| v.as_str() != Some(id));
                        if hide {
                            list.push(json!(id));
                        }
                        m.insert("HiddenTabs".into(), Value::Array(list));
                    });
                    journal::debug("settings", &format!("вкладка {id}: скрыта = {hide}"));
                }
            }
            (&Kind::Hotkey(key, id, def), Part::Reset) => self.save_hotkey(key, id, def.into()),
            (&Kind::Hotkey(key, id, _), Part::Clear) => self.save_hotkey(key, id, String::new()),
            (&Kind::Hotkey(key, id, _), _) => {
                if self.recording.is_some() {
                    self.stop_recording();
                } else {
                    self.recording = Some((key, id));
                    self.busy = None;
                    // пока записываем, старое сочетание не должно срабатывать
                    unsafe {
                        let _ = UnregisterHotKey(Some(self.owner), id);
                    }
                }
            }
            (&Kind::Pick(p), _) => {
                self.anchor = self.button_at(i);
                let list = p.options();
                let now = list.iter().position(|o| o.0 == p.value(&self.data));
                self.open_menu(Ask::Pick(p), list.iter().map(|o| (o.1.to_string(), String::new())).collect(), now);
            }
            (&Kind::Press(Press::GameFile), Part::Button) => return After::Game,
            (&Kind::Press(Press::GameRunning), Part::Button) => {
                let list = crate::running::list();
                let items = list.iter().map(|r| (r.title.clone(), format!("{}.exe", r.process))).collect();
                self.open_menu(Ask::Running(list), items, None);
            }
            (Kind::Accent, Part::Opt(n)) => {
                self.change(|m| {
                    m.insert("AccentHex".into(), json!(ACCENTS[n].0));
                });
                journal::debug("settings", &format!("акцент: {}", ACCENTS[n].0));
            }
            (&Kind::Press(Press::GameScan), Part::Button) if self.scan.is_some() => {}
            (&Kind::Press(Press::GameScan), Part::Button) => {
                self.scan = Some((Instant::now(), self.games.len()));
                self.said.clear();
                games::scan(std::time::Duration::ZERO);
            }
            (&Kind::Game(n), part) => {
                if let Some(g) = self.games.get(n).cloned() {
                    self.change(|m| match part {
                        Part::Clear => games::remove(m, &g.key),
                        _ => games::set_enabled(m, &g.key, !g.enabled),
                    });
                    self.said.clear();
                    self.games_changed();
                }
            }
            (&Kind::Press(p), Part::Button) => self.push(p),
            (&Kind::Text(key, _), Part::Button) => {
                if let Some(p) = Press::beside(key, &self.data) {
                    self.push(p);
                }
            }
            (Kind::Outfits, Part::Opt(n)) => {
                self.change(|m| {
                    m.insert("BuddyOutfit".into(), json!(OUTFITS[n].0));
                });
                journal::debug("settings", &format!("BuddyOutfit = {}", OUTFITS[n].0));
            }
            _ => {}
        }
        After::Nothing
    }

    /// Правый край, верх и низ кнопки строки на экране.
    fn button_at(&self, i: usize) -> (f32, f32, f32) {
        let y = self.places().get(i).map_or(0.0, |p| TOP + p.y - self.scroll);
        self.parts(i)
            .into_iter()
            .find(|q| q.0 == Part::Button)
            .map_or((CR - PAD, y, y), |q| (q.1 + q.3, y + q.2, y + q.2 + q.4))
    }

    /// Раскрыть список у кнопки: вниз, а если там тесно — вверх.
    fn open_menu(&mut self, ask: Ask, items: Vec<(String, String)>, now: Option<usize>) {
        if items.is_empty() {
            if let Ask::Running(_) = ask {
                self.tell(Press::GameRunning, "Открытых программ не видно".into());
            }
            return;
        }
        let wide = matches!(ask, Ask::Running(_));
        if let Ask::Running(list) = &ask {
            self.pics.want(list.iter().map(|r| crate::icons::app(&r.process, "")));
        }
        let (row, w) = if wide { (46.0, 320.0) } else { (34.0, PICK_W.max(260.0)) };
        let (right, top, bottom) = self.anchor;
        let h = (items.len() as f32 * row + MENU_PAD * 2.0).min(MENU_MAX);
        let below = bottom + 6.0 + h <= H - 10.0;
        let mut m = Menu {
            ask,
            items,
            now,
            x: right - w,
            y: if below { bottom + 6.0 } else { (top - 6.0 - h).max(10.0) },
            w,
            h,
            row,
            hover: None,
            scroll: 0.0,
            t: 0.0,
        };
        if let Some(n) = now {
            m.reveal(n);
        }
        self.menu = Some(m);
    }

    /// В списке выбрали пункт.
    fn chosen(&mut self, ask: Ask, n: usize) {
        match ask {
            Ask::Pick(p) => {
                let list = p.options();
                let Some(o) = list.get(n) else { return };
                self.change(|m| p.set(m, o.0));
                self.said.clear();
                self.fill();
            }
            Ask::Model(p, list) => {
                let key = if p == Press::Models { "AiModel" } else { "VoiceModel" };
                let Some(o) = list.get(n).cloned() else { return };
                self.change(|m| {
                    m.insert(key.into(), Value::String(o));
                });
                self.fill();
            }
            Ask::Running(list) => {
                if let Some(r) = list.get(n) {
                    self.add_game(Press::GameRunning, &r.title, "", &r.process);
                }
            }
        }
    }

    fn add_game(&mut self, p: Press, name: &str, path: &str, process: &str) {
        let mut new = false;
        self.change(|m| new = games::add(m, name, path, process));
        self.said.clear();
        self.tell(
            p,
            if new {
                format!("Добавлено: {name}")
            } else {
                "Уже есть в списке — нагрузка включена".into()
            },
        );
        self.games_changed();
    }

    fn swap_tabs(&mut self, a: usize, b: usize) {
        self.change(|m| {
            let mut order = panel::tab_order(m);
            order.swap(a, b);
            let ids: Vec<_> = order.iter().map(|&t| panel::TABS[t].id).collect();
            m.insert("TabOrder".into(), json!(ids));
        });
        self.settle();
        // строки меняются местами на глазах
        let at = |n: usize| self.rows().iter().position(|r| matches!(r.kind, Kind::Tab(m) if m == n));
        if let (Some(i), Some(j)) = (at(a), at(b)) {
            let d = self.height(i);
            (self.slip[i], self.slip[j]) = (d, -d);
        }
        journal::debug("settings", "порядок вкладок изменён");
    }

    fn push(&mut self, p: Press) {
        match p {
            Press::GetKey => {
                shell(Press::site(&self.data), None);
            }
            Press::NotifyAccess => {
                shell("ms-settings:privacy-notifications", None);
            }
            Press::Releases => {
                shell("https://github.com/Jeredpoi/-/releases", None);
            }
            Press::Welcome => unsafe {
                let _ = PostMessageW(Some(self.owner), crate::welcome::WM_WELCOME, WPARAM(0), LPARAM(0));
            },
            Press::DataDir => {
                shell(&storage::dir().to_string_lossy(), None);
            }
            Press::SpicyKey => {
                shell(crate::spicy::KEYS, None);
            }
            Press::DropKey | Press::VoiceDropKey | Press::SpicyDropKey => {
                let key = match p {
                    Press::DropKey => "AiKeyProtected",
                    Press::SpicyDropKey => SPICY,
                    _ => "VoiceKeyProtected",
                };
                self.change(|m| {
                    m.insert(key.into(), Value::String(String::new()));
                });
                if p == Press::SpicyDropKey {
                    crate::spicy::key_changed();
                }
                self.fill();
                self.said.clear();
            }
            Press::SpotifyApp => {
                shell(crate::spotify::DASHBOARD, None);
            }
            Press::SpotifyUri => {
                let ok = crate::clip::copy_text(self.hwnd, crate::spotify::REDIRECT);
                self.tell(
                    p,
                    if ok {
                        "Скопировано"
                    } else {
                        "Ошибка: буфер обмена занят"
                    }
                    .into(),
                );
            }
            Press::Update if crate::update::loading() => {}
            Press::Update if crate::update::found() => unsafe {
                let _ = PostMessageW(Some(self.owner), crate::update::WM_UPDATE, WPARAM(1), LPARAM(0));
                self.tell(p, "Скачиваю — Isle перезапустится сам".into());
            },
            Press::Spotify if crate::spotify::linking() => crate::spotify::cancel(),
            Press::Spotify if crate::spotify::linked() => {
                self.put(crate::spotify::unlink());
                self.said.clear();
            }
            // клик мимо поля уже запустил поиск города (`commit`)
            Press::City => {}
            _ => {
                let t = match p {
                    Press::Steam => "Перезапускаю Steam, это до пары минут…",
                    Press::Spotify => "Жду вход в браузере…",
                    _ => "Проверяю…",
                };
                self.tell(p, t.into());
                aisettings::run(p, self.hwnd);
            }
        }
    }

    fn put(&mut self, list: Vec<(&'static str, String)>) {
        if !list.is_empty() {
            self.change(|m| {
                for (k, v) in list {
                    m.insert(k.into(), Value::String(v));
                }
            });
        }
    }

    /// Свежее чтение → правка → запись → главное окно применяет.
    fn change(&mut self, f: impl FnOnce(&mut Map<String, Value>)) {
        let mut m = fresh();
        f(&mut m);
        match serde_json::from_value::<settings::Settings>(Value::Object(m)) {
            Ok(s) => {
                storage::save("settings.json", &s);
                self.data = fresh();
                self.notify_owner();
            }
            Err(e) => journal::error("settings", &format!("настройки не собрались: {e}")),
        }
    }

    fn notify_owner(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.owner), WM_SETTINGS, WPARAM(0), LPARAM(0));
        }
    }

    // ── сочетания клавиш ──

    fn stop_recording(&mut self) {
        self.recording = None;
        // главное окно заново зарегистрирует сочетание из файла
        self.notify_owner();
    }

    fn record_key(&mut self, vk: u16) {
        let k = VIRTUAL_KEY(vk);
        let mods = [
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LWIN,
            VK_RWIN,
        ];
        if mods.contains(&k) {
            return; // ждём основную клавишу
        }
        if k == VK_ESCAPE {
            self.stop_recording();
            return;
        }
        let down = |v: VIRTUAL_KEY| unsafe { GetKeyState(v.0 as i32) } < 0;
        let (ctrl, alt, shift, win) = (down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT), down(VK_LWIN) || down(VK_RWIN));
        if (k == VK_BACK || k == VK_DELETE) && !(ctrl || alt || shift || win) {
            // стереть — горячая клавиша выключена
            self.set_hotkey(String::new());
            return;
        }
        let Some(name) = key_name(vk) else { return };
        let mut parts: Vec<&str> = Vec::new();
        for (on, m) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (win, "Win")] {
            if on {
                parts.push(m);
            }
        }
        parts.push(&name);
        let gesture = parts.join("+");
        // без модификатора сочетание мешало бы печатать — ждём дальше
        if hotkeys::parse(&gesture, false).is_some() {
            self.set_hotkey(gesture);
        }
    }

    fn set_hotkey(&mut self, gesture: String) {
        if let Some((key, id)) = self.recording.take() {
            self.save_hotkey(key, id, gesture);
        }
    }

    /// Записать сочетание, если оно свободно; иначе остаётся прежнее.
    fn save_hotkey(&mut self, key: &'static str, id: i32, gesture: String) {
        const PROBE: i32 = 0x900;
        self.busy = None;
        if let Some((mods, vk)) = hotkeys::parse(&gesture, false) {
            unsafe {
                // своё прежнее сочетание пробе не мешает; главное окно зарегистрирует всё заново
                let _ = UnregisterHotKey(Some(self.owner), id);
                match RegisterHotKey(Some(self.hwnd), PROBE, mods | MOD_NOREPEAT, vk) {
                    Ok(()) => {
                        let _ = UnregisterHotKey(Some(self.hwnd), PROBE);
                    }
                    Err(e) => {
                        journal::debug("settings", &format!("{key}: сочетание занято ({})", e.code()));
                        self.busy = Some(key);
                        self.notify_owner();
                        return;
                    }
                }
            }
        }
        journal::debug("settings", &format!("{key}: сочетание изменено"));
        self.change(|m| {
            m.insert(key.into(), Value::String(gesture));
        }); // change() уже попросил главное окно перерегистрировать
    }

    // ── отрисовка ──

    fn draw(&self) {
        let r = self.frame(&self.gfx).and_then(|_| self.gfx.present());
        if let Err(e) = r {
            journal::error("settings", &format!("отрисовка: {e}"));
        }
    }

    fn icon(&self, g: &Gfx, d: &str, x: f32, y: f32, size: f32, c: Rgba, a: f32) {
        if let Some(geo) = self.icons.get(d) {
            self.kit.icon(g, geo, x, y, size, 1.6, c, a);
        }
    }

    /// Содержимое окна в текущую цель рисования.
    fn frame(&self, g: &Gfx) -> Result<()> {
        let (k, f) = (&self.kit, &self.fonts);
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&g.srgb(BG.0, BG.1, BG.2, 1.0)));
        }
        self.draw_side(g);
        let close = self.hover == Some(Hit::Close);
        if close {
            k.fill_round(g, W - 48.0, 12.0, 36.0, 32.0, 8.0, theme::CHIP_HOVER, 1.0);
        }
        self.icon(g, CROSS, W - 39.0, 19.0, 18.0, if close { theme::FG } else { theme::MUTED }, 1.0);

        let sec = &self.sections[self.current];
        let p = motion::out(self.page);
        k.text(g, sec.title, &f.head, gfx::rect(CX, 22.0, CR - 40.0, 54.0), theme::FG, p);
        k.text(g, sec.desc, &f.desc, gfx::rect(CX, 53.0, CR, 75.0), theme::MUTED, p);
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(SIDE_W + 1.0, TOP, W, H), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        motion::placed(g, 1.0, 0.0, (0.0, 0.0), (0.0, 12.0 * (1.0 - p)), || self.draw_page(g, p));
        let max = self.max_scroll();
        if max > 0.0 {
            let view = H - TOP - 16.0;
            let len = (view * (H - TOP) / (H - TOP + max)).max(36.0);
            let y = TOP + 4.0 + (view - len) * (self.scroll / max).clamp(0.0, 1.0);
            k.fill_round(g, W - 11.0, y, 4.0, len, 2.0, crate::edit::THUMB, p);
        }
        // содержимое мягко уходит под заголовок и за нижний край
        self.fade(g, TOP, TOP + 20.0, (self.scroll / 12.0).clamp(0.0, 1.0));
        self.fade(g, H, H - 28.0, ((max - self.scroll) / 12.0).clamp(0.0, 1.0));
        unsafe {
            g.ctx.PopAxisAlignedClip();
        }
        if let Some(m) = &self.menu {
            self.draw_menu(g, m);
        }
        unsafe { g.ctx.EndDraw(None, None) }
    }

    fn draw_side(&self, g: &Gfx) {
        let (k, f) = (&self.kit, &self.fonts);
        unsafe {
            g.ctx.FillRectangle(&gfx::rect(0.0, 0.0, SIDE_W, H), k.color(g, SIDE, 1.0));
        }
        k.line(g, (SIDE_W, 0.0), (SIDE_W, H), 1.0, LINE, 1.0);
        // логотип: чёлка с Клоди
        k.fill_round(g, 18.0, 20.0, 46.0, 28.0, 14.0, BLACK, 1.0);
        k.stroke_round(g, 18.0, 20.0, 46.0, 28.0, 14.0, theme::hex(0xFFFFFF, 0.14), 1.0);
        self.clawd_at(g, 41.0, 43.0, 1.6, 1.0);
        k.text(g, "Isle", &f.title, gfx::rect(74.0, 16.0, SIDE_W - 8.0, 35.0), theme::FG, 1.0);
        let (version, c) = if crate::update::found() {
            ("Есть обновление".to_string(), FRESH)
        } else {
            (format!("Версия {}", crate::update::version()), theme::MUTED)
        };
        k.text(g, &version, &f.hint, gfx::rect(74.0, 34.0, SIDE_W - 8.0, 52.0), c, 1.0);
        if let Some(e) = self.edits.iter().find(|e| e.0 == FIND) {
            e.1.draw(g, k, NAV_X, FIND_T, 1.0);
        }
        self.icon(g, list::FIND, NAV_X + 9.0, FIND_T + 8.5, 15.0, theme::MUTED, 1.0);

        let shown = self.shown();
        if shown.is_empty() {
            k.text(
                g,
                "Ничего не нашлось",
                &f.hint,
                gfx::rect(NAV_X + 8.0, NAV_T, SIDE_W - 8.0, NAV_T + 28.0),
                theme::MUTED,
                1.0,
            );
        }
        if shown.contains(&self.current) {
            k.fill_round(g, NAV_X, self.nav, NAV_W, NAV_H - 2.0, 8.0, NAV_SEL, 1.0);
        }
        for (n, &i) in shown.iter().enumerate() {
            let (s, y) = (&self.sections[i], self.nav_y(n));
            let (sel, hov) = (i == self.current, self.hover == Some(Hit::Section(i)));
            if n + 1 == self.sections.len() {
                k.line(g, (NAV_X + 8.0, y - 8.5), (NAV_X + NAV_W - 8.0, y - 8.5), 1.0, LINE, 1.0);
            }
            if hov && !sel {
                k.fill_round(g, NAV_X, y, NAV_W, NAV_H - 2.0, 8.0, theme::hex(0xFFFFFF, 0.04), 1.0);
            }
            k.fill_round(g, NAV_X + 5.0, y + 4.0, 22.0, 22.0, 6.0, if sel { theme::accent() } else { TILE }, 1.0);
            self.icon(g, s.icon, NAV_X + 9.0, y + 8.0, 14.0, if sel { BLACK } else { theme::CHIP_FG }, 1.0);
            let c = if sel || hov { theme::FG } else { theme::CHIP_FG };
            k.text(g, s.title, &f.side, gfx::rect(NAV_X + 37.0, y, SIDE_W - 14.0, y + NAV_H - 2.0), c, 1.0);
            if crate::update::found() && s.rows.iter().any(|r| matches!(r.kind, Kind::Press(Press::Update))) {
                k.circle(g, NAV_X + NAV_W - 13.0, y + NAV_H / 2.0 - 1.0, 3.5, FRESH, 1.0);
            }
        }

        let hov = self.hover == Some(Hit::Exit);
        if hov {
            k.fill_round(g, NAV_X, EXIT_T, NAV_W, 32.0, 8.0, theme::hex(0xFFFFFF, 0.04), 1.0);
        }
        let sure = self.sure.is_some();
        if sure {
            let red = theme::status::ERROR;
            k.fill_round(g, NAV_X, EXIT_T, NAV_W, 32.0, 8.0, (red.0, red.1, red.2, if hov { 0.24 } else { 0.16 }), 1.0);
        }
        let c = if hov || sure { theme::status::ERROR } else { theme::MUTED };
        self.icon(g, list::EXIT, NAV_X + 9.0, EXIT_T + 9.0, 14.0, c, 1.0);
        k.text(
            g,
            if sure { "Точно закрыть?" } else { "Закрыть Isle" },
            &f.side,
            gfx::rect(NAV_X + 37.0, EXIT_T, SIDE_W - 14.0, EXIT_T + 32.0),
            c,
            1.0,
        );
    }

    /// Клоди: середина по x, пол, клетка.
    fn clawd_at(&self, g: &Gfx, cx: f32, floor: f32, cell: f32, a: f32) {
        let mut ink = Ink::new([cell, 0.0, 0.0, cell, cx - 6.5 * cell, floor - 9.0 * cell]);
        self.clawd.draw(&mut ink);
        pill::paint(g, &self.kit, &ink.shapes, a);
    }

    fn draw_page(&self, g: &Gfx, a: f32) {
        let k = &self.kit;
        let places = self.places();
        let top = |p: &Place| TOP + p.y - self.scroll;
        let is_group = |p: &Place| matches!(self.rows()[p.i].kind, Kind::Group);
        // карточки: подряд идущие строки между подписями
        for card in places.split(is_group).filter(|c| !c.is_empty()) {
            let (y, last) = (top(&card[0]), &card[card.len() - 1]);
            let h = top(last) + last.h - y;
            k.fill_round(g, CX, y, CR - CX, h, 12.0, CARD, a);
            k.stroke_round(g, CX, y, CR - CX, h, 12.0, theme::CARD_BORDER, a);
            for p in &card[1..] {
                let left = self.text_x(p.i);
                k.line(g, (left, top(p)), (CR - 1.0, top(p)), 1.0, LINE, a);
            }
        }
        for p in &places {
            let y = top(p);
            if y < H && y + p.h > TOP {
                let y = y + self.slip.get(p.i).copied().unwrap_or(0.0);
                self.draw_row(g, p.i, y, p.h, a);
            }
        }
    }

    /// Левый край текста строки: после значка, зависимая — с отступом.
    fn text_x(&self, i: usize) -> f32 {
        let r = &self.rows()[i];
        let icon = !r.icon.is_empty() || matches!(r.kind, Kind::Tab(_));
        CX + PAD + if icon { 40.0 } else { 0.0 } + if r.dep.is_some() && !icon { 16.0 } else { 0.0 }
    }

    /// Заголовок и пояснение строки.
    fn words(&self, r: &Row) -> (&str, &str) {
        let said = |p: Press| self.said.iter().find(|s| s.0 == p).map(|s| s.1.as_str());
        match r.kind {
            Kind::Pick(p) => (p.title(), p.hint(&self.data)),
            Kind::Press(p @ Press::GameScan) if self.scan.is_some() || games::searching() => (p.title(), "Смотрю Steam, Epic, GOG и другие…"),
            Kind::Press(Press::Steam) if crate::steamlive::linked() => ("Steam", "Цифры идут из самого Steam"),
            Kind::Accent => (
                r.title,
                ACCENTS.iter().find(|a| a.0.eq_ignore_ascii_case(self.accent())).map_or("Свой цвет", |a| a.1),
            ),
            Kind::Game(n) => self.games.get(n).map_or(("", ""), |g| (g.name.as_str(), g.source)),
            Kind::Press(p @ Press::Spotify) if said(p).is_none() && crate::spotify::linked() => {
                let name = str_of(&self.data, "SpotifyUserName", "");
                (p.title(), if name.is_empty() { "Привязан" } else { name })
            }
            Kind::Press(p) => (p.title(), said(p).unwrap_or(p.hint())),
            Kind::Text(SPICY, _) if self.said.is_empty() && crate::spicy::refused() => (r.title, "Ошибка: ключ не принят"),
            Kind::Text(key, _) => (r.title, Press::beside(key, &self.data).and_then(said).unwrap_or(r.hint)),
            Kind::Hotkey(key, ..) if self.busy == Some(key) => (r.title, "Это сочетание занято — выбери другое"),
            Kind::Hotkey(key, ..) if self.recording.is_some_and(|k| k.0 == key) => (r.title, "Esc — отмена, Backspace — убрать"),
            Kind::Hotkey(_, id, _) if hotkeys::taken(id) => (r.title, "Не работает: занято другой программой"),
            Kind::Tab(n) => {
                let t = panel::tab_order(&self.data)[n];
                (panel::TABS[t].title, "")
            }
            _ => (r.title, r.hint),
        }
    }

    fn draw_row(&self, g: &Gfx, i: usize, y: f32, h: f32, a: f32) {
        let (k, f) = (&self.kit, &self.fonts);
        let r = &self.rows()[i];
        match r.kind {
            Kind::Group => {
                let b = y + h - 7.0;
                k.text(g, r.title, &f.label, gfx::rect(CX + 12.0, b - 16.0, CR, b), LABEL, a);
                return;
            }
            Kind::Preview => return self.draw_preview(g, y, a),
            Kind::Buddy => return self.draw_buddy(g, y, a),
            Kind::Stats => return self.draw_stats(g, y, a),
            Kind::Line(t) => {
                k.circle(g, CX + PAD + 2.5, y + 19.0, 2.5, theme::accent(), a);
                let x = CX + PAD + 18.0;
                k.text(g, t, &f.line, gfx::rect(x, y + 10.0, x + LINE_W, y + h), theme::FG, a);
                return;
            }
            _ => {}
        }
        let hover = match self.hover {
            Some(Hit::Row(n, p)) if n == i => Some(p),
            _ => None,
        };
        if hover.is_some() && self.whole(r) {
            k.fill_round(g, CX + 4.0, y + 4.0, CR - CX - 8.0, h - 8.0, 9.0, theme::hex(0xFFFFFF, 0.03), a);
        }
        let a = a * (0.45 + 0.55 * self.lit.get(i).copied().unwrap_or(1.0));
        let icon = match r.kind {
            Kind::Tab(n) => panel::TABS[panel::tab_order(&self.data)[n]].icon,
            _ => r.icon,
        };
        let fresh = matches!(r.kind, Kind::Press(Press::Update)) && crate::update::found();
        if fresh {
            k.fill_round(g, CX + 4.0, y + 4.0, CR - CX - 8.0, h - 8.0, 9.0, FRESH, a * 0.13);
        }
        let tall = matches!(r.kind, Kind::Outfits | Kind::Accent);
        let head = if tall { 44.0 } else { h };
        if !icon.is_empty() {
            let ty = y + (head - 28.0) / 2.0;
            let (tile, ink) = if fresh { (FRESH, BLACK) } else { (TILE, TILE_FG) };
            k.fill_round(g, CX + PAD, ty, 28.0, 28.0, 7.0, tile, a);
            self.icon(g, icon, CX + PAD + 6.5, ty + 6.5, 15.0, ink, a);
        }
        let parts = self.parts(i);
        let mut right = parts.first().map_or(CR - PAD - SWITCH_W, |p| p.1) - 14.0;
        if tall {
            right = CR - PAD;
        }
        if let Kind::Hotkey(key, _, def) = r.kind {
            self.draw_keys(g, key, def, y + h / 2.0, a);
            right = self.keys_left(g, key, def) - KEY_TOOLS - 10.0;
        }
        let (title, hint) = self.words(r);
        // вышло обновление: строка зелёная, с номером версии — от обычной проверки её не спутать
        let fresh = matches!(r.kind, Kind::Press(Press::Update)) && crate::update::found() && !crate::update::loading();
        let offer = if fresh {
            format!("Вышла версия {}", crate::update::offer())
        } else {
            String::new()
        };
        let (title, hint) = if fresh { (offer.as_str(), Press::Update.hint()) } else { (title, hint) };
        let tx = self.text_x(i);
        if hint.is_empty() {
            k.text(g, title, &f.row, gfx::rect(tx, y, right, y + head), theme::FG, a);
        } else {
            let m = y + head / 2.0;
            k.text(g, title, &f.row, gfx::rect(tx, m - 19.0, right, m + 1.0), theme::FG, a);
            let bad = matches!(r.kind, Kind::Hotkey(key, ..) if self.busy == Some(key)) || hint.starts_with("Ошибка") || hint.starts_with("Не работает");
            let c = if bad { theme::status::ERROR } else { theme::MUTED };
            k.text(g, hint, &f.hint, gfx::rect(tx, m + 1.0, right, m + 19.0), c, a);
        }

        let knob = self.knobs.get(i).copied().unwrap_or(0.0);
        match &r.kind {
            Kind::Flag(..) | Kind::Autostart | Kind::Game(_) => self.switch(g, knob, y + h / 2.0, a),
            Kind::Tab(n) => {
                let home = panel::tab_order(&self.data)[*n] == 0;
                self.switch(g, knob, y + h / 2.0, if home { a * 0.45 } else { a });
            }
            Kind::Seg { opts, .. } => self.draw_seg(g, &parts, opts, knob, hover, y, a),
            Kind::Slide(key, min, max) => {
                let q = parts[0];
                let v = self.value(key, *min, *max);
                let (cy, l, w) = (y + h / 2.0, q.1 + 8.0, q.3 - 16.0);
                let x = l + w * ((knob - *min as f32) / (max - min) as f32).clamp(0.0, 1.0);
                k.fill_round(g, l, cy - 2.0, w, 4.0, 2.0, theme::TRACK, a);
                k.fill_round(g, l, cy - 2.0, (x - l).max(4.0), 4.0, 2.0, theme::accent(), a);
                let big = hover == Some(Part::Slider) || self.slide.is_some_and(|s| s.0 == *key);
                k.circle(g, x, cy, if big { 8.5 } else { 7.5 }, theme::accent(), a);
                let t = format!("{v}\u{a0}%");
                k.text(g, &t, &f.num, gfx::rect(CR - PAD - 46.0, y, CR - PAD, y + h), theme::FG, a);
            }
            Kind::Accent if knob >= 0.0 && !parts.is_empty() => {
                // кольцо переезжает к выбранному цвету
                let s = DOT + 8.0;
                let (cx, cy) = (parts[0].1 + DOT_STEP * (knob + 0.5), y + parts[0].2 + DOT_STEP / 2.0);
                k.stroke_round(g, cx - s / 2.0, cy - s / 2.0, s, s, s / 2.0, theme::FG, a);
            }
            _ => {}
        }
        for &(part, x, dy, w, ph) in &parts {
            let (py, hov) = (y + dy, hover == Some(part));
            let small = match part {
                Part::Up => UP,
                Part::Down => DOWN,
                Part::Reset => BACK,
                Part::Clear => CROSS,
                _ => "",
            };
            match (part, &r.kind) {
                (Part::Field, Kind::Text(key, _)) => {
                    if let Some(e) = self.edits.iter().find(|e| e.0 == *key) {
                        e.1.draw(g, k, x, py, a);
                    }
                }
                (Part::Button, Kind::Pick(p)) => {
                    self.plate(g, x, py, w, ph, hov, a);
                    k.text(g, p.label(&self.data), &f.side, gfx::rect(x + 12.0, py, x + w - 30.0, py + ph), theme::FG, a);
                    self.icon(g, CHEV, x + w - 26.0, py + 8.0, 16.0, theme::MUTED, a);
                }
                (Part::Button, Kind::Press(Press::GameScan)) if self.scan.is_some() => {
                    // лупа кружит по кнопке, снизу бежит полоска
                    let t = self.scan.map_or(0.0, |s| s.0.elapsed().as_secs_f32());
                    self.plate(g, x, py, w, ph, false, a);
                    let (sin, cos) = (t * 5.5).sin_cos();
                    self.icon(g, list::FIND, x + w / 2.0 - 8.0 + cos * 14.0, py + 7.0 + sin * 4.0, 16.0, theme::accent(), a);
                    let p = motion::both((t * 0.9).fract());
                    let bw = 34.0;
                    let from = x + 10.0 + (w - 20.0 - bw) * if (t * 0.9) as i32 % 2 == 0 { p } else { 1.0 - p };
                    k.fill_round(g, from, py + ph - 4.0, bw, 2.0, 1.0, theme::accent(), a);
                }
                (Part::Opt(n), Kind::Accent) => self.dot(g, n, (x + DOT_STEP / 2.0, py + DOT_STEP / 2.0), hov, a),
                (Part::Button, kind) => {
                    let p = match kind {
                        Kind::Press(p) => Some(*p),
                        Kind::Text(key, _) => Press::beside(key, &self.data),
                        _ => None,
                    };
                    if p == Some(Press::Update) && fresh {
                        k.fill_round(g, x, py, w, ph, 10.0, FRESH, a * if hov { 1.0 } else { 0.9 });
                    } else {
                        self.plate(g, x, py, w, ph, hov, a);
                    }
                    let c = if p == Some(Press::Update) && fresh {
                        BLACK
                    } else if matches!(p, Some(Press::DropKey | Press::VoiceDropKey | Press::SpicyDropKey)) && hov {
                        theme::status::ERROR
                    } else {
                        theme::FG
                    };
                    k.text(g, p.map_or("", Press::label), &f.key, gfx::rect(x + 6.0, py, x + w - 6.0, py + ph), c, a);
                }
                (Part::Opt(n), Kind::Outfits) => {
                    let on = self.worn.get(n).copied().unwrap_or(0.0);
                    let (bg, c) = if hov { (SEG_SEL, theme::FG) } else { (SEG, DIM) };
                    let (bg, c) = (theme::mix(bg, theme::accent(), on), theme::mix(c, BLACK, on));
                    k.fill_round(g, x, py, w, ph, ph / 2.0, bg, a);
                    k.text(g, OUTFITS[n].1, &f.key, gfx::rect(x + 2.0, py, x + w - 2.0, py + ph), c, a);
                }
                // стрелки и крестик видны, когда курсор на строке
                _ if !small.is_empty() && hover.is_some() => {
                    if hov {
                        k.fill_round(g, x, py, w, ph, 7.0, SEG_SEL, a);
                    }
                    let c = if hov { theme::FG } else { theme::MUTED };
                    self.icon(g, small, x + (w - 16.0) / 2.0, py + (ph - 16.0) / 2.0, 16.0, c, a);
                }
                _ => {}
            }
        }
    }

    fn accent(&self) -> &str {
        str_of(&self.data, "AccentHex", ACCENTS[0].0)
    }

    /// Кружок акцента: градиент — наискосок, выбранный — в кольце.
    fn dot(&self, g: &Gfx, n: usize, (cx, cy): (f32, f32), hover: bool, a: f32) {
        let on = ACCENTS[n].0.eq_ignore_ascii_case(self.accent());
        let r = DOT / 2.0 + if hover && !on { 1.0 } else { 0.0 };
        let (c0, c1) = theme::accent_ends(ACCENTS[n].0);
        let (c0, c1) = (theme::hex(c0, 1.0), theme::hex(c1, 1.0));
        let k = r * 0.7;
        if let Ok(b) = crate::weather_view::linear(g, &[(0.0, c0, a), (1.0, c1, a)], (cx - k, cy - k), (cx + k, cy + k)) {
            let e = D2D1_ELLIPSE {
                point: gfx::pt(cx, cy),
                radiusX: r,
                radiusY: r,
            };
            unsafe { g.ctx.FillEllipse(&e, &b) };
        }
    }

    /// Раскрытый список поверх окна.
    fn draw_menu(&self, g: &Gfx, m: &Menu) {
        let (k, f) = (&self.kit, &self.fonts);
        let t = motion::out(m.t);
        // список вырастает из кнопки, под которой открылся
        let from = if m.y > self.anchor.1 { m.y } else { m.y + m.h };
        let s = 0.94 + 0.06 * t;
        motion::placed(g, s, 0.0, (m.x + m.w, from), (0.0, 0.0), || {
            for i in 1..=6 {
                let d = i as f32 * 2.5;
                k.fill_round(g, m.x - d, m.y - d + 6.0, m.w + d * 2.0, m.h + d * 2.0, 12.0 + d, BLACK, t * 0.07);
            }
            k.fill_round(g, m.x, m.y, m.w, m.h, 12.0, theme::hex(0x1B1B20, 1.0), t);
            k.stroke_round(g, m.x, m.y, m.w, m.h, 12.0, theme::hex(0xFFFFFF, 0.11), t);
            let (top, low) = (m.y + MENU_PAD, m.y + m.h - MENU_PAD);
            unsafe {
                g.ctx.PushAxisAlignedClip(&gfx::rect(m.x, top, m.x + m.w, low), D2D1_ANTIALIAS_MODE_ALIASED);
            }
            for (n, (title, sub)) in m.items.iter().enumerate() {
                let y = top + n as f32 * m.row - m.scroll;
                if y > low || y + m.row < top {
                    continue;
                }
                if m.hover == Some(n) {
                    k.fill_round(g, m.x + 6.0, y + 1.0, m.w - 12.0, m.row - 2.0, 8.0, theme::hex(0xFFFFFF, 0.08), t);
                }
                let (mut l, r) = (m.x + 16.0, m.x + m.w - 36.0);
                if sub.is_empty() {
                    k.text(g, title, &f.side, gfx::rect(l, y, r, y + m.row), theme::FG, t);
                } else {
                    let key = match &m.ask {
                        Ask::Running(list) => list.get(n).map(|r| crate::icons::app(&r.process, "")),
                        _ => None,
                    };
                    if !key.is_some_and(|p| self.pics.draw(g, &p, l - 3.0, y + 9.0, 28.0, t)) {
                        // значка нет — плитка с первой буквой
                        k.fill_round(g, l - 4.0, y + 8.0, 30.0, 30.0, 8.0, theme::hex(0x2C2C34, 1.0), t);
                        let first: String = title.chars().next().into_iter().flat_map(char::to_uppercase).collect();
                        k.text(g, &first, &f.key, gfx::rect(l - 4.0, y + 8.0, l + 26.0, y + 38.0), theme::accent(), t);
                    }
                    l += 38.0;
                    k.text(g, title, &f.side, gfx::rect(l, y + 5.0, r, y + 24.0), theme::FG, t);
                    k.text(g, sub, &f.hint, gfx::rect(l, y + 23.0, r, y + 40.0), theme::MUTED, t);
                }
                if m.now == Some(n) {
                    k.circle(g, m.x + m.w - 20.0, y + m.row / 2.0, 3.5, theme::accent(), t);
                }
            }
            unsafe { g.ctx.PopAxisAlignedClip() };
            if m.max() > 0.0 {
                let view = m.h - MENU_PAD * 2.0;
                let len = (view * view / (view + m.max())).max(26.0);
                let y = top + (view - len) * (m.scroll / m.max());
                k.fill_round(g, m.x + m.w - 7.0, y, 3.0, len, 1.5, crate::edit::THUMB, t);
            }
        });
    }

    /// Растворить содержимое в фоне: у `from` его не видно, у `to` — видно полностью.
    fn fade(&self, g: &Gfx, from: f32, to: f32, a: f32) {
        if a <= 0.0 {
            return;
        }
        let clear = theme::hex(0x0C0C0E, 0.0);
        if let Ok(b) = crate::weather_view::linear(g, &[(0.0, BG, a), (1.0, clear, a)], (0.0, from), (0.0, to)) {
            unsafe { g.ctx.FillRectangle(&gfx::rect(CX - 1.0, from.min(to), CR + 1.0, from.max(to)), &b) };
        }
    }

    fn plate(&self, g: &Gfx, x: f32, y: f32, w: f32, h: f32, hover: bool, a: f32) {
        self.kit.fill_round(g, x, y, w, h, 10.0, if hover { theme::SEL_BG } else { TILE }, a);
        self.kit.stroke_round(g, x, y, w, h, 10.0, theme::CARD_BORDER, a);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_seg(&self, g: &Gfx, parts: &[(Part, f32, f32, f32, f32)], opts: &[(&str, &str)], knob: f32, hover: Option<Part>, y: f32, a: f32) {
        let k = &self.kit;
        let (first, last) = (parts[0], parts[parts.len() - 1]);
        let py = y + first.2;
        k.fill_round(g, first.1 - 2.0, py - 2.0, last.1 + last.3 - first.1 + 4.0, 32.0, 10.0, SEG, a);
        // «пилюля» едет от прежнего варианта к новому
        let n = (knob.max(0.0) as usize).min(parts.len() - 1);
        let (p, q, t) = (parts[n], parts[(n + 1).min(parts.len() - 1)], knob - n as f32);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        k.fill_round(g, mix(p.1, q.1), py, mix(p.3, q.3), 28.0, 8.0, SEG_SEL, a);
        for (n, (part, o)) in parts.iter().zip(opts).enumerate() {
            let near = (1.0 - (knob - n as f32).abs()).max(0.0);
            let c = if hover == Some(part.0) { theme::FG } else { theme::mix(DIM, theme::FG, near) };
            k.text(g, o.1, &self.fonts.key, gfx::rect(part.1, py, part.1 + part.3, py + 28.0), c, a);
        }
    }

    /// Левый край сочетания справа в строке.
    fn keys_left(&self, g: &Gfx, key: &str, def: &str) -> f32 {
        let r = CR - PAD;
        if self.recording.is_some_and(|k| k.0 == key) {
            return r - 190.0;
        }
        let gesture = str_of(&self.data, key, def);
        if gesture.trim().is_empty() {
            return r - measure(g, "не назначено", &self.fonts.num);
        }
        let caps = caps(gesture);
        let w: f32 = caps.iter().map(|c| cap_w(g, c, &self.fonts.key)).sum();
        r - w - 14.0 * (caps.len() - 1) as f32
    }

    /// Сочетание «фишками» справа.
    fn draw_keys(&self, g: &Gfx, key: &str, def: &str, cy: f32, a: f32) {
        let (k, f) = (&self.kit, &self.fonts);
        let mut x = CR - PAD;
        if self.recording.is_some_and(|r| r.0 == key) {
            k.fill_round(g, x - 190.0, cy - 15.0, 190.0, 30.0, 8.0, SEG, a);
            k.stroke_round(g, x - 190.0, cy - 15.0, 190.0, 30.0, 8.0, theme::accent(), 0.7 * a);
            k.text(g, "Нажми сочетание…", &f.key, gfx::rect(x - 190.0, cy - 15.0, x, cy + 15.0), theme::FG, a);
            return;
        }
        let gesture = str_of(&self.data, key, def);
        if gesture.trim().is_empty() {
            k.text(g, "не назначено", &f.num, gfx::rect(x - 190.0, cy - 15.0, x, cy + 15.0), theme::MUTED, a);
            return;
        }
        for (n, cap) in caps(gesture).iter().rev().enumerate() {
            if n > 0 {
                k.text(g, "+", &f.key, gfx::rect(x - 14.0, cy - 13.0, x, cy + 13.0), LABEL, a);
                x -= 14.0;
            }
            let w = cap_w(g, cap, &f.key);
            x -= w;
            // нижняя грань темнее — похоже на клавишу
            k.fill_round(g, x, cy - 13.0, w, 27.0, 7.0, theme::hex(0x0A0A0C, 1.0), a);
            k.fill_round(g, x, cy - 13.0, w, 25.0, 7.0, theme::hex(0x26262C, 1.0), a);
            k.text(g, cap, &f.key, gfx::rect(x, cy - 13.0, x + w, cy + 12.0), theme::FG, a);
        }
    }

    /// Переключатель-«таблетка» справа в строке; `p` — насколько включён.
    fn switch(&self, g: &Gfx, p: f32, cy: f32, a: f32) {
        let k = &self.kit;
        let mix = |x: f32, y: f32| x + (y - x) * p;
        let tint = |x: Rgba, y: Rgba| (mix(x.0, y.0), mix(x.1, y.1), mix(x.2, y.2), 1.0);
        let (x, r) = (CR - PAD - SWITCH_W, SWITCH_H / 2.0);
        k.fill_round(g, x, cy - r, SWITCH_W, SWITCH_H, r, tint(theme::TRACK, theme::accent()), a);
        k.circle(g, mix(x + r, x + SWITCH_W - r), cy, mix(6.5, 7.5), tint(theme::MUTED, BLACK), a);
    }

    /// Свёрнутая чёлка и полоса вкладок, как они сейчас настроены.
    fn draw_preview(&self, g: &Gfx, y: f32, a: f32) {
        let (k, f) = (&self.kit, &self.fonts);
        let cx = (CX + CR) / 2.0;
        let v = &self.view;
        let (size, black) = (v.size, v.black);
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(CX, y + 1.0, CR, y + PREVIEW_H), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        motion::placed(g, size, 0.0, (cx, y), (0.0, 0.0), || {
            let (w, h) = (168.0, 36.0);
            let l = cx - w / 2.0;
            k.fill_round(g, l, y - 16.0, w, h + 16.0, 14.0, BLACK, a * black);
            k.stroke_round(g, l, y - 16.0, w, h + 16.0, 14.0, theme::OUTLINE, a);
            match str_of(&self.data, "Character", "pixel") {
                "eyes" => self.eyes(g, l + 30.0, y + 18.0, 0.6 + 0.4 * v.face, a * v.face),
                "none" => {}
                _ => self.clawd_at(g, l + 30.0, y + 30.0, 1.2 + 0.8 * v.face, a * v.face),
            }
            let (hh, mm) = crate::caldata::now().hm();
            let time = if bool_of(&self.data, "Use24h", true) {
                format!("{hh:02}:{mm:02}")
            } else {
                format!("{}:{mm:02}", (hh + 11) % 12 + 1)
            };
            k.text(g, &time, &f.clock, gfx::rect(l + 62.0, y, l + 116.0, y + h), theme::FG, a);
            for (n, bar) in [7.0, 13.0, 10.0, 15.0, 8.0].iter().enumerate() {
                k.fill_round(g, l + 122.0 + n as f32 * 5.5, y + 18.0 - bar / 2.0, 3.0, *bar, 1.5, theme::accent(), a);
            }
        });
        let (w, t) = (v.wide, y + 74.0);
        k.fill_round(g, cx - w / 2.0, t, w, 42.0, 21.0, BLACK, a * black);
        k.stroke_round(g, cx - w / 2.0, t, w, 42.0, 21.0, theme::OUTLINE, a);
        for (i, &(x, seen)) in v.tabs.iter().enumerate().filter(|t| t.1.1 > 0.01) {
            let x = cx + x;
            if i == 0 {
                let cell = 34.0 + measure(g, panel::TABS[0].title, &f.key) + 10.0;
                k.fill_round(g, x, t + 5.0, cell, 32.0, 16.0, theme::TAB_INDICATOR, a);
                k.text(g, panel::TABS[0].title, &f.key, gfx::rect(x + 29.0, t, x + cell - 5.0, t + 42.0), theme::FG, a);
            }
            let c = if i == 0 { theme::FG } else { theme::MUTED };
            let d = 16.0 * (0.5 + 0.5 * seen);
            self.icon(g, panel::TABS[i].icon, x + 17.0 - d / 2.0, t + 21.0 - d / 2.0, d, c, a * seen);
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    fn eyes(&self, g: &Gfx, cx: f32, cy: f32, s: f32, a: f32) {
        for dx in [-6.0, 6.0] {
            let (w, h) = (6.0 * s, 12.0 * s);
            self.kit.fill_round(g, cx + dx * s - w / 2.0, cy - h / 2.0, w, h, w / 2.0, theme::accent(), a);
        }
    }

    /// Шесть чисел в два ряда; при открытии раздела пробегают от «было» до «стало».
    fn draw_stats(&self, g: &Gfx, y: f32, a: f32) {
        let (k, f) = (&self.kit, &self.fonts);
        let (w, h) = ((CR - CX - 20.0) / 3.0, (STATS_H - 20.0) / 2.0);
        for (i, (from, to, what)) in STATS.into_iter().enumerate() {
            let p = motion::out(((self.count - 0.1 * i as f32) / 1.3).clamp(0.0, 1.0));
            let n = from as f32 + (to as f32 - from as f32) * p;
            let (x, t) = (CX + 10.0 + (i % 3) as f32 * w, y + 10.0 + (i / 3) as f32 * h);
            k.fill_round(g, x + 4.0, t + 4.0, w - 8.0, h - 8.0, 10.0, TILE, a);
            let c = if from > 0 { theme::status::SUCCESS } else { theme::accent() };
            k.text(g, &grouped(n.round() as u32), &f.big, gfx::rect(x, t + 10.0, x + w, t + 44.0), c, a);
            let what = list::counted(to, what);
            let what = if from > 0 { format!("{what}, было {from}") } else { what };
            k.text(g, &what, &f.under, gfx::rect(x + 8.0, t + 44.0, x + w - 8.0, t + 64.0), DIM, a);
        }
    }

    fn draw_buddy(&self, g: &Gfx, y: f32, a: f32) {
        let cx = (CX + CR) / 2.0;
        match str_of(&self.data, "Character", "pixel") {
            "eyes" => self.eyes(g, cx, y + BUDDY_H / 2.0, 2.4 + 0.6 * self.view.face, a * self.view.face),
            "none" => {
                let r = gfx::rect(CX, y, CR, y + BUDDY_H);
                self.kit
                    .text(g, "В чёлке только часы и музыка", &self.fonts.key, r, theme::MUTED, a * self.view.face);
            }
            _ => self.clawd_at(g, cx, y + BUDDY_H - 26.0, 5.6 + 1.4 * self.view.face, a * self.view.face),
        }
    }
}

/// 64000 → «64 000».
fn grouped(n: u32) -> String {
    if n < 10_000 {
        n.to_string()
    } else {
        format!("{}\u{a0}{:03}", n / 1000, n % 1000)
    }
}

/// Подходит ли строка под поиск.
fn found(r: &Row, q: &str) -> bool {
    let has = |s: &str| s.to_lowercase().contains(q);
    let own = match &r.kind {
        Kind::Pick(p) => has(p.title()),
        Kind::Press(p) => has(p.title()),
        Kind::Tab(n) => has(panel::TABS[*n].title),
        Kind::Seg { opts, .. } => opts.iter().any(|o| has(o.1)),
        Kind::Outfits => OUTFITS.iter().any(|o| has(o.1)),
        Kind::Line(t) => has(t),
        _ => false,
    };
    own || has(r.title) || has(r.hint)
}

/// Снимки всех разделов для проверки вида.
#[cfg(test)]
pub fn shoot(dir: &std::path::Path) -> Result<()> {
    WIN.with(|w| {
        let mut w = w.borrow_mut();
        let w = w.as_mut().expect("окно настроек не открылось");
        let names = [
            "general", "games", "look", "buddy", "winter", "notch", "music", "notify", "clip", "record", "ai", "voice", "keys", "news", "about",
        ];
        assert_eq!(names.len(), w.sections.len());
        games::fake();
        w.data.insert("ManualGames".into(), json!([{"Name": "Моя игра", "Path": "D:\\my\\game.exe"}]));
        w.data.insert("DisabledGames".into(), json!(["epic:Sugar"]));
        w.games_changed();
        let shot = |w: &mut Win, name: &str| {
            w.page = 1.0;
            w.count = 2.0;
            w.settle();
            if let Some(n) = w.shown().iter().position(|&s| s == w.current) {
                w.nav = w.nav_y(n);
            }
            crate::snap::picture(&w.gfx, dir, &format!("settings-{name}"), |g| w.frame(g))
        };
        for (i, name) in names.iter().enumerate() {
            w.go(i);
            w.hover = Some(Hit::Row(1, Part::Row));
            shot(w, name)?;
            let max = w.max_scroll();
            if max > 0.0 {
                (w.scroll, w.scroll_to) = (max, max);
                shot(w, &format!("{name}-end"))?;
            }
        }
        // настройки сменили только что: всё на полпути
        w.go(2);
        shot(w, "look-still")?;
        for (k, v) in [
            ("AccentHex", json!("#F472B6")),
            ("Scale", json!(1.4)),
            ("HiddenTabs", json!(["chat", "clipboard"])),
        ] {
            w.data.insert(k.into(), v);
        }
        for i in 0..4 {
            w.ease(0.02);
            crate::snap::picture(&w.gfx, dir, &format!("settings-look-way{i}"), |g| w.frame(g))?;
        }
        for k in ["AccentHex", "Scale", "HiddenTabs"] {
            w.data.remove(k);
        }
        for outfit in ["Wizard", "Winter"] {
            w.go(3);
            w.data.insert("BuddyOutfit".into(), json!(outfit));
            for _ in 0..90 {
                w.dance(1.0 / 30.0);
            }
            shot(w, &format!("buddy-{}", outfit.to_lowercase()))?;
        }
        // найдено обновление
        crate::update::pretend(true);
        w.go(13);
        shot(w, "update")?;
        crate::update::pretend(false);
        for outfit in ["Astronaut", "Bee"] {
            w.go(3);
            w.data.insert("BuddyOutfit".into(), json!(outfit));
            for _ in 0..90 {
                w.dance(1.0 / 30.0);
            }
            shot(w, &format!("buddy-{}", outfit.to_lowercase()))?;
        }
        w.go(11);
        w.recording = Some(("HotkeyScreenshot", 0));
        w.busy = Some("HotkeyRecord");
        w.data.insert("HotkeyClipboard".into(), json!(""));
        w.data.insert("Hotkey".into(), json!("Ctrl+Shift+D1"));
        w.hover = Some(Hit::Row(1, Part::Reset));
        shot(w, "keys-rec")?;
        w.recording = None;
        if let Some(e) = w.edit(FIND) {
            e.set_text("обложк");
        }
        w.go(2);
        shot(w, "find")?;
        if let Some(e) = w.edit(FIND) {
            e.wipe();
        }
        // свой список, поиск игр и «Точно закрыть?»
        w.go(list::GAMES);
        w.anchor = w.button_at(2);
        let run = |t: &str, p: &str| crate::running::Running {
            title: t.into(),
            process: p.into(),
        };
        let apps = vec![run("Counter-Strike 2", "cs2"), run("Google Chrome", "chrome"), run("Telegram", "Telegram")];
        let items = apps.iter().map(|r| (r.title.clone(), format!("{}.exe", r.process))).collect();
        w.open_menu(Ask::Running(apps), items, None);
        if let Some(m) = &mut w.menu {
            (m.t, m.hover) = (1.0, Some(1));
        }
        w.sure = Some(Instant::now());
        shot(w, "menu")?;
        w.menu = None;
        w.sure = None;
        w.scan = Some((Instant::now(), 0));
        shot(w, "scan")?;
        w.scan = None;
        Ok(())
    })
}

/// Ширина «фишки» клавиши.
fn cap_w(g: &Gfx, cap: &str, f: &IDWriteTextFormat) -> f32 {
    (measure(g, cap, f) + 16.0).max(28.0)
}

/// Имя клавиши в формате WPF `Key` (как пишет C#-версия), которое понимает `hotkeys::parse`.
fn key_name(vk: u16) -> Option<String> {
    if vk < 0x80 {
        let c = vk as u8;
        if c.is_ascii_uppercase() {
            return Some((c as char).to_string());
        }
        if c.is_ascii_digit() {
            return Some(format!("D{}", c as char));
        }
    }
    if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&vk) {
        return Some(format!("NumPad{}", vk - VK_NUMPAD0.0));
    }
    if (VK_F1.0..=VK_F24.0).contains(&vk) {
        return Some(format!("F{}", vk - VK_F1.0 + 1));
    }
    let s = match VIRTUAL_KEY(vk) {
        VK_SPACE => "Space",
        VK_RETURN => "Enter",
        VK_TAB => "Tab",
        VK_INSERT => "Insert",
        VK_HOME => "Home",
        VK_END => "End",
        VK_PRIOR => "PageUp",
        VK_NEXT => "PageDown",
        VK_LEFT => "Left",
        VK_UP => "Up",
        VK_RIGHT => "Right",
        VK_DOWN => "Down",
        VK_OEM_3 => "OemTilde",
        VK_OEM_MINUS => "OemMinus",
        VK_OEM_PLUS => "OemPlus",
        VK_OEM_COMMA => "OemComma",
        VK_OEM_PERIOD => "OemPeriod",
        _ => return None,
    };
    Some(s.into())
}

/// Сочетание по клавишам для показа: «Ctrl», «Alt», «Пробел».
fn caps(gesture: &str) -> Vec<String> {
    gesture
        .split('+')
        .map(str::trim)
        .map(|p| match p {
            "Space" => "Пробел".to_string(),
            "Escape" => "Esc".to_string(),
            d if d.len() == 2 && d.starts_with('D') && d.as_bytes()[1].is_ascii_digit() => d[1..].to_string(),
            other => other.to_string(),
        })
        .collect()
}

// ── автозапуск: запись Run в реестре (запасной путь C#-версии) и задача планировщика «Isle» ──

fn run_entry_exists() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", "Isle"])
}

fn autostart_on() -> bool {
    run_entry_exists() || task_exists()
}

/// Осталась и запись Run, и задача планировщика — Isle запускался бы дважды.
pub fn tidy_autostart() {
    if run_entry_exists() && task_exists() {
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
        journal::info("settings", "двойной автозапуск убран");
    }
}

fn set_autostart(on: bool) {
    if on {
        let Ok(exe) = std::env::current_exe() else { return };
        let cmd = HSTRING::from(format!("\"{}\"", exe.display()));
        let bytes = ((cmd.len() + 1) * 2) as u32;
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, Some(cmd.as_ptr() as *const _), bytes) };
        if r != ERROR_SUCCESS {
            journal::warn("settings", &format!("автозапуск не записался ({})", r.0));
        }
    } else {
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
        if task_exists() {
            schtasks(&["/Delete", "/TN", "Isle", "/F"]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn разделы_не_налезают_на_выход() {
        let end = NAV_T + list::sections().len() as f32 * NAV_H + 14.0;
        assert!(end <= EXIT_T, "{end}");
    }

    #[test]
    fn имена_клавиш_понимает_разбор() {
        for vk in [b'K' as u16, b'1' as u16, VK_SPACE.0, VK_F5.0, VK_NUMPAD3.0, VK_PRIOR.0, VK_OEM_3.0] {
            let name = key_name(vk).unwrap();
            let (_, back) = hotkeys::parse(&format!("Ctrl+{name}"), false).unwrap();
            assert_eq!(back, vk as u32, "{name}");
        }
    }

    #[test]
    fn сочетание_для_показа() {
        assert_eq!(caps("Ctrl+Alt+Space"), ["Ctrl", "Alt", "Пробел"]);
        assert_eq!(caps("Ctrl+D1"), ["Ctrl", "1"]);
    }

    #[test]
    fn скрытые_вкладки_и_порядок() {
        let m: Map<String, Value> = serde_json::from_str(r#"{"HiddenTabs":["phone"],"TabOrder":["home","weather","clipboard"]}"#).unwrap();
        assert!(panel::tab_hidden(&m, "phone"));
        assert!(!panel::tab_hidden(&m, "home"));
        let ids: Vec<_> = panel::tab_order(&m).into_iter().map(|i| panel::TABS[i].id).collect();
        assert_eq!(ids.len(), panel::TABS.len());
        // новые вкладки встают после своей соседки по умолчанию
        assert_eq!(ids[..2], ["home", "weather"]);
        let at = |id| ids.iter().position(|i| *i == id).unwrap();
        assert_eq!(at("shelf"), at("clipboard") + 1);
    }

    #[test]
    fn значения_из_файла() {
        let m: Map<String, Value> = serde_json::from_str(r#"{"MaxFps":120,"Scale":1.25,"IslandOpacity":0.1}"#).unwrap();
        let fps = [("30", ""), ("60", ""), ("120", ""), ("0", "")];
        assert_eq!(chosen(&m, "MaxFps", "60", &fps), 2);
        assert_eq!(chosen(&m, "Нет", "60", &fps), 1);
        assert_eq!(percent(&m, "Scale", 70, 200), 125);
        assert_eq!(percent(&m, "IslandOpacity", 50, 100), 50);
        assert_eq!(percent(&m, "Нет", 50, 100), 100);
    }
}
