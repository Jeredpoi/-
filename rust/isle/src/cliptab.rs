//! Вкладка «Буфер» — как `ClipboardView.xaml` C#-версии: слева папки (вся история, закреплённые, свои),
//! справа поиск и «Ещё», фильтр по типам, полосы «сохраняется в папку» и «снимки из приложений», список
//! с разделителями по дням, внизу подсказка или «Отменить». Картинки — миниатюры и просмотр поверх вкладки.
//! Запись можно утащить мышью: на папку слева или в другую программу (файлом или текстом).

use crate::caldata::{self, Dt};
use crate::clip::{self, Cat, FolderUndo, History, Item, Kind};
use crate::clipimg::{Out, Worker};
use crate::edit::{Edit, Field};
use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::media::Cover;
use crate::menu::popup;
use crate::motion;
use crate::panel::CONTENT_W;
use crate::spring::Spring;
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_GRADIENT_STOP};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Matrix3x2;

// иконки — `Icons` C#-версии, порядок как в `Ic`
const ICONS: [&str; 18] = [
    "M4 12a8 8 0 1 0 2.6-5.9L4 8.5M4 4v4.5h4.5M12 7.5V12l3 2",
    "M9 4h6l-1 5 3 3v1.5H7V12l3-3zM12 13.5V20",
    "M3.5 7A1.5 1.5 0 0 1 5 5.5h4l2 2h8A1.5 1.5 0 0 1 20.5 9v9a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18z",
    "M12 5v14M5 12h14",
    "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M15.5 15.5L20 20",
    "M5.5 12h.01M12 12h.01M18.5 12h.01",
    "M6.5 6.5l11 11M17.5 6.5l-11 11",
    "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
    "M8.5 7.5L4 12l4.5 4.5M15.5 7.5L20 12l-4.5 4.5M13.5 5l-3 14",
    "M5 7.5V5h14v2.5M12 5v14M9.5 19h5",
    "M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5zM3.5 16l5-5 4 4 2.5-2.5 5.5 5.5M15.5 8.5h.01",
    "M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5zM7.5 4.5v15M16.5 4.5v15M3.5 9h4M3.5 15h4M16.5 9h4M16.5 15h4",
    "M6.5 3.5h7l4 4v12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1v-15a1 1 0 0 1 1-1zM13.5 3.5v4h4",
    "M12 3.5a8.5 8.5 0 1 0 0 17c1.2 0 1.9-.8 1.9-1.7c0-1.3-1-1.6-1-2.7c0-.9.8-1.6 1.8-1.6H17a3.5 3.5 0 0 0 3.5-3.5C20.5 6.7 16.7 3.5 12 3.5zM7.8 12h.01M9.3 8h.01M13.8 7.3h.01",
    "M14 4.5h5.5V10M19.5 4.5L11 13M17 14v4.5a1 1 0 0 1-1 1H5.5a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1H10",
    "M12 4v11M7.5 10.5L12 15l4.5-4.5M5 19.5h14",
    "M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15M9.5 12h5M12 9.5v5",
    "M9.5 8.5h9A1.5 1.5 0 0 1 20 10v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 8 19v-9a1.5 1.5 0 0 1 1.5-1.5zM16 8.5v-3A1.5 1.5 0 0 0 14.5 4h-9A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8",
];
#[derive(Clone, Copy)]
enum Ic {
    History,
    Pin,
    Folder,
    Plus,
    Search,
    More,
    Close,
    Link,
    Code,
    Text,
    Image,
    Film,
    File,
    Palette,
    External,
    Download,
    Crop,
    Copy,
}

// цвета `Styles.xaml`
const PANE: Rgba = hex(0x0B0B0D, 1.0);
const PANE_BORDER: Rgba = hex(0xFFFFFF, 0x0D as f32 / 255.0);
const CARD_HOVER: Rgba = hex(0x1B1B20, 1.0);
const SEL_BORDER: Rgba = hex(0xFFFFFF, 0x1A as f32 / 255.0);
const FOCUS_BORDER: Rgba = hex(0x4A4A55, 1.0);
const DANGER: Rgba = hex(0xF87171, 1.0);
const REC_DOT: Rgba = hex(0xFF5A5F, 1.0);
const SEP: Rgba = hex(0x222228, 1.0);
const SWATCH_BORDER: Rgba = hex(0x3A3A42, 1.0);
const LINE: Rgba = hex(0x2A2A33, 1.0);
const VIEW_BACK: Rgba = hex(0x050507, 0xF2 as f32 / 255.0);
const VIEW_FRAME: Rgba = hex(0x0E0E10, 1.0);
const VIEW_BAR: Rgba = hex(0x141418, 0xE6 as f32 / 255.0);

// раскладка, DIP от левого верхнего угла содержимого вкладки
const H: f32 = 400.0;
const PAD: f32 = 8.0;
const COL_W: f32 = 168.0;
const RX: f32 = PAD + COL_W + 14.0; // левый край правой колонки
const RR: f32 = CONTENT_W - PAD; // правый край
const FOLDER_T: f32 = PAD + 2.0 + 13.0 + 8.0;
const FOLDER_H: f32 = 31.0;
const FOLDER_STEP: f32 = FOLDER_H + 2.0;
const NEW_H: f32 = 30.0;
const SEARCH_H: f32 = 34.0;
/// текст поиска: левый край и ширина
const SEARCH_X: f32 = RX + 32.0;
const SEARCH_W: f32 = RR - SEARCH_H - 6.0 - RX - 40.0;
const CHIP_H: f32 = 28.0;
const BAR_H: f32 = 30.0;
const HEAD_H: f32 = 36.0;
const ROW_GAP: f32 = 6.0;

const TYPES: [(Cat, &str, Ic); 7] = [
    (Cat::Text, "Текст", Ic::Text),
    (Cat::Link, "Ссылки", Ic::Link),
    (Cat::Image, "Фото", Ic::Image),
    (Cat::Video, "Видео", Ic::Film),
    (Cat::Files, "Файлы", Ic::File),
    (Cat::Code, "Код", Ic::Code),
    (Cat::Color, "Цвета", Ic::Palette),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// 0 — вся история, 1 — закреплённые, 2+ — свои папки
    Folder(u16),
    NewFolder,
    NameBox,
    Search,
    More,
    /// 0 — «Все», 1… — `TYPES`
    Chip(u8),
    StopRecord,
    Row(u16),
    Thumb(u16),
    Act(u16),
    ToFolder(u16),
    Pin(u16),
    Del(u16),
    Undo,
    EmptyBtn,
    /// «Изменить» — приложения папки
    Apps,
    /// просмотр: 0 — фон, 1 — копировать, 2 — сохранить, 3 — открыть, 4 — закрыть, 5 — картинка
    View(u8),
}

impl Hit {
    /// Нажатие только открывает меню, больше ничего.
    pub fn opens_menu(self) -> bool {
        matches!(self, Self::More | Self::Apps | Self::ToFolder(_))
    }
}

/// Что сделать снаружи после нажатия.
pub enum Act {
    None,
    /// вставить запись (true — только скопировать)
    Use(usize, bool),
    Collapse,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Sel {
    All,
    Pinned,
    User(String),
}

enum Undo {
    Items(Vec<(usize, Item)>),
    Folder(FolderUndo),
}

/// Строка списка: разделитель дня или запись (индекс в истории) и её высота с отступом.
#[derive(Clone, Copy)]
enum Line {
    Head(Dt, f32),
    Item(usize, f32),
}

type Bmp = (ID2D1Bitmap1, u32, u32);
/// Просмотр: рамка картинки, кнопки (код, x, ширина), левый край панели.
type ViewRects = (D2D_RECT_F, Vec<(u8, f32, f32)>, f32);

pub struct ClipTab {
    pub history: History,
    sel: Sel,
    cat: Option<Cat>,
    /// поиск: обычное поле ввода, всегда с курсором
    query: Edit,
    /// Some(None) — новая папка, Some(Some(имя)) — переименование
    naming: Option<Option<String>>,
    name_buf: String,
    cursor: Option<usize>,
    undo: Option<(Undo, String, Instant)>,
    /// где нарисована кнопка пустой папки
    empty_at: Cell<D2D_RECT_F>,
    viewer: Option<usize>,
    /// насколько картинка выросла из своей миниатюры и где та стоит
    view_t: f32,
    view_from: D2D_RECT_F,
    /// список сменился — строки проявляются волной
    list_t: f32,
    view_bmp: Option<(String, Bmp)>,
    scroll: Spring,
    thumbs: HashMap<String, Option<Bmp>>,
    asked: RefCell<HashSet<String>>,
    /// «Запоминать историю» — обновляет main при смене настроек
    pub history_on: bool,
    /// картинка для вставки грузится в фоне: (ключ, только скопировать)
    pending_put: Option<(String, bool)>,
    /// нажатая запись: (что нажато, запись, x, y, Shift)
    down: Option<(Hit, usize, f32, f32, bool)>,
    /// запись тащат: (запись, x, y)
    ghost: Option<(usize, f32, f32)>,
    worker: Option<Worker>,
    icons: Vec<ID2D1PathGeometry>,
    f_caps: IDWriteTextFormat,
    f_folder: IDWriteTextFormat,
    f_folder_b: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    f_small_r: IDWriteTextFormat,
    f_12: IDWriteTextFormat,
    f_12b: IDWriteTextFormat,
    f_13m: IDWriteTextFormat,
    f_chip: IDWriteTextFormat,
    f_head: IDWriteTextFormat,
    f_empty: IDWriteTextFormat,
    f_letter: IDWriteTextFormat,
}

/// Ширина строки текста в DIP.
pub fn measure(g: &Gfx, s: &str, f: &IDWriteTextFormat) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let Ok(l) = g.dwrite.CreateTextLayout(&wide, f, 4000.0, 100.0) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = l.GetMetrics(&mut m);
        m.widthIncludingTrailingWhitespace
    }
}

fn secs(t: Dt) -> i64 {
    t.days() * 86_400 + t.secs_of_day()
}

/// «сейчас», «5 мин», «3 ч», «21.12 14:05» — `ClipItem.Ago`.
fn ago(t: Dt) -> String {
    let d = secs(caldata::now()) - secs(t);
    let (h, m) = t.hm();
    match d {
        ..45 => "сейчас".into(),
        45..3600 => format!("{} мин", d / 60),
        3600..86400 => format!("{} ч", d / 3600),
        _ => format!("{:02}.{:02} {h:02}:{m:02}", t.day(), t.month()),
    }
}

const MONTHS_GEN: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];
const WEEKDAYS: [&str; 7] = ["Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота", "Воскресенье"];

/// Подпись разделителя дня — `DayTitleConverter`.
fn day_title(d: Dt) -> String {
    let today = caldata::today();
    let dm = format!("{} {}", d.day(), MONTHS_GEN[d.month() as usize - 1]);
    match today.days() - d.days() {
        0 => "Сегодня".into(),
        1 => "Вчера".into(),
        2..7 => format!("{}, {dm}", WEEKDAYS[d.mon0() as usize]),
        _ if d.year() == today.year() => dm,
        _ => format!("{dm} {}", d.year()),
    }
}

fn file_name(p: &str) -> String {
    std::path::Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.into())
}

/// Первая строка — `ClipItem.Preview`.
fn preview(it: &Item) -> String {
    if it.kind() == Kind::Files {
        let f = it.files();
        let names = f.iter().take(3).map(|p| file_name(p)).collect::<Vec<_>>().join(", ");
        return if f.len() > 3 { format!("{names} и ещё {}", f.len() - 3) } else { names };
    }
    let t: String = it.text().chars().take(140).collect();
    let more = it.text().chars().count() > 140;
    format!("{}{}", t.replace(['\r', '\n'], " "), if more { "…" } else { "" })
}

/// Вторая строка — `ClipItem.Meta`: тип, откуда, когда, закреплено, папка.
fn meta(it: &Item) -> String {
    let n = it.files().len();
    let kind = match it.kind() {
        Kind::Link => Some("ссылка".to_string()),
        Kind::Code => Some("код".into()),
        Kind::Color => Some("цвет".into()),
        Kind::Email => Some("почта".into()),
        Kind::Phone => Some("телефон".into()),
        Kind::Files => {
            let w = match it.cat() {
                Cat::Video => "видео",
                Cat::Image => "фото",
                _ => "файлы",
            };
            Some(if n > 1 { format!("{w} · {n} шт.") } else { w.into() })
        }
        _ => None,
    };
    let when = it.time().map(|t| {
        if t.days() == caldata::today().days() || secs(caldata::now()) - secs(t) < 86400 {
            ago(t)
        } else {
            let (h, m) = t.hm();
            format!("{h:02}:{m:02}")
        }
    });
    let src = (!it.source().is_empty()).then(|| it.source().to_string());
    let pin = it.pinned().then(|| "закреплено".to_string());
    let fold = it.folder().map(|f| format!("в «{f}»"));
    [kind, src, when, pin, fold].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Цвет записи «#rgb», «#rrggbb», «#aarrggbb», «rgb(…)».
fn swatch(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.into() };
        let v = u32::from_str_radix(&h, 16).ok()?;
        let c = |sh: u32| (v >> sh & 0xff) as f32 / 255.0;
        return match h.len() {
            6 => Some((c(16), c(8), c(0), 1.0)),
            8 => Some((c(16), c(8), c(0), c(24))),
            _ => None,
        };
    }
    let open = s.find('(')?;
    let n: Vec<f32> = s[open + 1..].trim_end_matches(')').split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (n.len() >= 3).then(|| (n[0] / 255.0, n[1] / 255.0, n[2] / 255.0, n.get(3).copied().unwrap_or(1.0)))
}

/// За столько секунд проявляются строки нового списка.
const LIST_IN: f32 = 0.45;

/// Откуда брать миниатюру (картинка или все файлы — фото).
fn thumb_src(it: &Item) -> Option<std::path::PathBuf> {
    match it.kind() {
        Kind::Image => it.thumb_path().or_else(|| it.image_path()),
        Kind::Files if it.cat() == Cat::Image => it.files().first().map(std::path::PathBuf::from),
        _ => None,
    }
}

pub fn shell(file: &str, args: Option<&str>) -> bool {
    let a = args.map(HSTRING::from);
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(file),
            a.as_ref().map(|a| PCWSTR(a.as_ptr())).unwrap_or(PCWSTR::null()),
            None,
            SW_SHOWNORMAL,
        )
    };
    r.0 as isize > 32
}

/// «Сохранить как…» для картинки: системный диалог, копия PNG.
/// Окно — в своём потоке: остров, пока оно открыто, не замирает.
fn save_as(hwnd: HWND, src: &std::path::Path) {
    let (owner, src) = (hwnd.0 as isize, src.to_path_buf());
    std::thread::spawn(move || {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        save_dialog(HWND(owner as *mut _), &src);
    });
}

fn save_dialog(hwnd: HWND, src: &std::path::Path) {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut buf = [0u16; 520];
    for (i, c) in "Снимок.png".encode_utf16().enumerate() {
        buf[i] = c;
    }
    let filter: Vec<u16> = "PNG\0*.png\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrDefExt: w!("png"),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if let Err(e) = std::fs::copy(src, String::from_utf16_lossy(&buf[..n])) {
            crate::journal::error("clipboard", &format!("картинка не сохранилась: {e}"));
        }
    }
}

fn limit_of(s: &crate::settings::Settings) -> usize {
    s.rest.get("ClipboardLimit").and_then(serde_json::Value::as_u64).unwrap_or(50) as usize
}

impl ClipTab {
    pub fn new(g: &Gfx) -> Result<Self> {
        let l = DWRITE_TEXT_ALIGNMENT_LEADING;
        let f = |s, wt, a| ui::one_line(g, s, wt, a);
        let empty = g.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            empty.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            empty.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        Ok(Self {
            history: History::load(),
            sel: Sel::All,
            cat: None,
            query: {
                let mut e = Edit::new(g, false, 13.0, SEARCH_W, SEARCH_H, (0.0, 0.0), "Поиск по истории")?;
                e.focus(true);
                e
            },
            naming: None,
            name_buf: String::new(),
            cursor: None,
            undo: None,
            empty_at: Cell::default(),
            viewer: None,
            view_t: 0.0,
            view_from: Default::default(),
            list_t: LIST_IN,
            view_bmp: None,
            scroll: Spring::new(0.0),
            thumbs: HashMap::new(),
            asked: RefCell::new(HashSet::new()),
            history_on: true,
            pending_put: None,
            down: None,
            ghost: None,
            worker: None,
            icons: ICONS.iter().map(|d| ui::geo(g, d)).collect::<Result<_>>()?,
            f_caps: f(10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?,
            f_folder: f(12.5, DWRITE_FONT_WEIGHT_NORMAL, l)?,
            f_folder_b: f(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?,
            f_small: f(11.0, DWRITE_FONT_WEIGHT_NORMAL, l)?,
            f_small_r: f(11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            f_12: f(12.0, DWRITE_FONT_WEIGHT_NORMAL, l)?,
            f_12b: f(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?,
            f_13m: f(13.0, DWRITE_FONT_WEIGHT_MEDIUM, l)?,
            f_chip: f(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?,
            f_head: f(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            f_empty: empty,
            f_letter: f(12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        })
    }

    /// Фоновый поток картинок; `msg` — сообщение окну «готово».
    pub fn attach(&mut self, hwnd: HWND, msg: u32) {
        self.worker = Some(Worker::start(hwnd, msg));
    }

    pub fn worker(&self) -> Option<&Worker> {
        self.worker.as_ref()
    }

    fn icon(&self, i: Ic) -> &ID2D1PathGeometry {
        &self.icons[i as usize]
    }

    // ---------- что показывать ----------

    fn in_folder(&self, it: &Item) -> bool {
        match &self.sel {
            Sel::All => true,
            Sel::Pinned => it.pinned(),
            Sel::User(f) => it.folder() == Some(f.as_str()),
        }
    }

    fn sought(&self) -> String {
        self.query.text().trim().to_string()
    }

    /// `q` — как набрано и, если похоже на забытую раскладку, как хотели.
    fn matches(it: &Item, q: &[String]) -> bool {
        let (text, from) = (it.text().to_lowercase(), it.source().to_lowercase());
        q.iter().any(|q| q.is_empty() || text.contains(q.as_str()) || from.contains(q.as_str()))
    }

    fn visible(&self) -> Vec<usize> {
        let h = &self.history.items;
        let q = self.sought().to_lowercase();
        let q: Vec<String> = [Some(q.clone()), crate::appcatalog::slipped(&q)].into_iter().flatten().collect();
        (0..h.len())
            .filter(|&i| self.in_folder(&h[i]) && self.cat.is_none_or(|c| h[i].cat() == c) && Self::matches(&h[i], &q))
            .collect()
    }

    /// Фильтры: (0 — «Все» или номер в TYPES + 1, число). Пусто — полоса не показывается.
    fn chips(&self) -> Vec<(u8, usize)> {
        let inf: Vec<&Item> = self.history.items.iter().filter(|x| self.in_folder(x)).collect();
        let mut out = vec![(0u8, inf.len())];
        let mut kinds = 0;
        for (k, (c, _, _)) in TYPES.iter().enumerate() {
            let n = inf.iter().filter(|x| x.cat() == *c).count();
            kinds += (n > 0) as usize;
            if n > 0 || self.cat == Some(*c) {
                out.push((k as u8 + 1, n));
            }
        }
        if kinds < 2 && self.cat.is_none() { Vec::new() } else { out }
    }

    fn folder_keys(&self) -> Vec<Sel> {
        let mut v = vec![Sel::All, Sel::Pinned];
        v.extend(self.history.folders().into_iter().map(Sel::User));
        v
    }

    fn row_h(it: &Item) -> f32 {
        if thumb_src(it).is_some() { 54.0 } else { 52.0 }
    }

    /// Список строк: разделитель перед первой записью каждого дня.
    fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let mut day = None;
        for i in self.visible() {
            let it = &self.history.items[i];
            let d = it.time().map(|t| t.date());
            if d != day {
                day = d;
                if let Some(d) = d {
                    out.push(Line::Head(d, HEAD_H));
                }
            }
            out.push(Line::Item(i, Self::row_h(it) + ROW_GAP));
        }
        out
    }

    fn apps_bar(&self) -> Option<String> {
        let Sel::User(f) = &self.sel else { return None };
        let apps = self.history.apps_of(f);
        (!apps.is_empty()).then(|| format!("Снимки из {} сами попадают сюда", apps.join(", ")))
    }

    /// Верх списка (под поиском, типами и полосами) и низ (над подсказкой).
    fn list_box(&self) -> (f32, f32) {
        let mut t = PAD + SEARCH_H + 8.0;
        if !self.chips().is_empty() {
            t += CHIP_H + 8.0;
        }
        if self.history.active_folder().is_some() {
            t += BAR_H + 8.0;
        }
        if self.apps_bar().is_some() {
            t += BAR_H + 8.0;
        }
        (t, H - PAD - if self.undo.is_some() { 28.0 } else { 15.0 } - 8.0)
    }

    fn max_scroll(&self) -> f32 {
        let (t, b) = self.list_box();
        let total: f32 = self
            .lines()
            .iter()
            .map(|l| match l {
                Line::Head(_, h) | Line::Item(_, h) => *h,
            })
            .sum();
        (total - (b - t)).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        let max = self.max_scroll() as f64;
        if self.scroll.target > max {
            self.scroll = Spring::new(max);
        }
    }

    // ---------- жизнь вкладки ----------

    pub fn shown(&mut self) {
        self.clamp_scroll();
    }

    pub fn animating(&self) -> bool {
        !self.scroll.settled() || self.list_t < LIST_IN || self.view_t != self.view_to() || self.undo.as_ref().is_some_and(|u| u.2.elapsed().as_millis() < 220)
    }

    fn view_to(&self) -> f32 {
        (self.viewer.is_some() && self.view_bmp.is_some()) as u8 as f32
    }

    pub fn step(&mut self, dt: f64) {
        let d = dt as f32;
        self.list_t = (self.list_t + d).min(LIST_IN);
        self.view_t = if self.view_to() > 0.0 {
            (self.view_t + d / 0.26).min(1.0)
        } else {
            (self.view_t - d / 0.17).max(0.0)
        };
        self.scroll.step(dt);
        if self.scroll.settled() {
            self.scroll.snap();
        }
    }

    /// Раз в секунду: время на отмену вышло — удаляем окончательно. `true` — перерисовать.
    pub fn tick(&mut self, settings: &crate::settings::Settings) -> bool {
        if self.undo.as_ref().is_some_and(|u| u.2.elapsed().as_secs() >= 6) {
            self.finish_undo(limit_of(settings));
            return true;
        }
        false
    }

    /// Пора мигнуть курсором в поиске.
    pub fn blink(&self) -> bool {
        self.query.tick()
    }

    fn finish_undo(&mut self, limit: usize) {
        if let Some((u, _, _)) = self.undo.take() {
            match u {
                Undo::Items(r) => self.history.purge(&r),
                Undo::Folder(_) => {
                    // записи из удалённой папки снова подчиняются лимиту
                    self.history.trim(limit);
                    self.history.save();
                }
            }
        }
    }

    fn delete_with_undo(&mut self, idx: Vec<usize>, verb: &str, limit: usize) {
        self.finish_undo(limit);
        let r = self.history.soft_remove(idx);
        if r.is_empty() {
            return;
        }
        let text = if r.len() > 1 { format!("{verb}: {}", r.len()) } else { verb.into() };
        self.undo = Some((Undo::Items(r), text, Instant::now()));
        self.cursor = None;
        self.clamp_scroll();
    }

    // ---------- клавиатура ----------

    /// Буква с клавиатуры: в имя папки или в поиск.
    pub fn char(&mut self, c: char) -> bool {
        if c.is_control() || self.viewer.is_some() {
            return false;
        }
        if self.naming.is_some() {
            self.name_buf.push(c);
        } else {
            self.query.char(c);
            self.after_query();
        }
        true
    }

    fn after_query(&mut self) {
        self.cursor = None;
        self.scroll = Spring::new(0.0);
    }

    /// Esc: закрыть просмотр, отменить имя папки, очистить поиск. `false` — пусть остров свернётся.
    pub fn escape(&mut self) -> bool {
        if self.viewer.take().is_some() || self.naming.take().is_some() {
            return true;
        }
        if !self.query.buf.is_empty() {
            self.query.wipe();
            self.after_query();
            return true;
        }
        false
    }

    /// Панель открыли заново: прошлый поиск уже не нужен.
    pub fn opened(&mut self) {
        if !self.query.buf.is_empty() {
            self.query.wipe();
            self.after_query();
        }
    }

    /// Клавиши поля поиска: правка, курсор, Ctrl+A, C, V, X, Z. Остальное (стрелки по списку, Enter) — в `key`.
    pub fn type_key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        const DEL: u16 = 0x2E;
        if self.viewer.is_some() {
            return false;
        }
        if self.naming.is_some() {
            // имя папки — простая строка: хватит вставки и стирания целиком
            match (vk, ctrl) {
                (0x56, true) => {
                    let t = clip::paste_text(hwnd).unwrap_or_default();
                    self.name_buf
                        .extend(t.lines().next().unwrap_or("").chars().filter(|c| !c.is_control()).take(60));
                }
                (0x08, true) => self.name_buf.clear(),
                _ => return false,
            }
            return true;
        }
        // пустой поиск: Delete удаляет выбранную запись, а стрелкам и стиранию делать нечего
        if self.query.buf.is_empty() && !(ctrl || shift) || vk == DEL && self.cursor.is_some() && !ctrl {
            return false;
        }
        let was = self.query.buf.rev;
        let done = self.query.key(vk, ctrl, shift, hwnd);
        if self.query.buf.rev != was {
            self.after_query();
        }
        done
    }

    /// Клавиши без Ctrl. (обработано, что сделать снаружи)
    pub fn key(&mut self, vk: u16, shift: bool, settings: &crate::settings::Settings) -> (bool, Act) {
        const BACK: u16 = 0x08;
        const ENTER: u16 = 0x0D;
        const UP: u16 = 0x26;
        const DOWN: u16 = 0x28;
        const DEL: u16 = 0x2E;
        if self.naming.is_some() {
            match vk {
                BACK => {
                    self.name_buf.pop();
                }
                ENTER => self.end_naming(true),
                _ => return (false, Act::None),
            }
            return (true, Act::None);
        }
        let vis = self.visible();
        match vk {
            DOWN | UP if !vis.is_empty() => {
                let c = self.cursor.and_then(|i| vis.iter().position(|&x| x == i));
                let k = match (c, vk) {
                    (None, _) => 0,
                    (Some(k), DOWN) => (k + 1).min(vis.len() - 1),
                    (Some(k), _) => k.saturating_sub(1),
                };
                self.cursor = Some(vis[k]);
                self.scroll_into_view(vis[k]);
            }
            ENTER if !vis.is_empty() => {
                let i = self.cursor.filter(|i| vis.contains(i)).unwrap_or(vis[0]);
                return (true, Act::Use(i, shift));
            }
            DEL => {
                let Some(i) = self.cursor else { return (false, Act::None) };
                let k = vis.iter().position(|&x| x == i);
                self.delete_with_undo(vec![i], "Удалено", limit_of(settings));
                let vis = self.visible();
                self.cursor = k.and_then(|k| vis.get(k.min(vis.len().saturating_sub(1))).copied());
            }
            _ => return (false, Act::None),
        }
        (true, Act::None)
    }

    fn scroll_into_view(&mut self, i: usize) {
        let (t, b) = self.list_box();
        let mut y = 0.0;
        for l in self.lines() {
            match l {
                Line::Head(_, h) => y += h,
                Line::Item(j, h) => {
                    if j == i {
                        let s = self.scroll.target as f32;
                        let to = if y < s {
                            y
                        } else if y + h > s + (b - t) {
                            y + h - (b - t)
                        } else {
                            s
                        };
                        self.scroll.retarget(to.clamp(0.0, self.max_scroll()) as f64, 600.0, 1.0, 1.0);
                        return;
                    }
                    y += h;
                }
            }
        }
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        if self.viewer.is_some() {
            return false;
        }
        let (t, b) = self.list_box();
        let max = self.max_scroll() as f64;
        if x < RX || !(t..b).contains(&y) || max <= 0.0 {
            return false;
        }
        let to = (self.scroll.target - delta as f64).clamp(0.0, max);
        if to == self.scroll.target {
            return false;
        }
        self.scroll.retarget(to, 600.0, 1.0, 1.0);
        true
    }

    fn end_naming(&mut self, commit: bool) {
        let Some(old) = self.naming.take() else { return };
        let name = std::mem::take(&mut self.name_buf);
        if !commit || name.trim().is_empty() {
            return;
        }
        let ok = match &old {
            None => self.history.add_folder(&name),
            Some(o) => self.history.rename_folder(o, &name),
        };
        if ok && (old.is_none() || old.as_ref().is_some_and(|o| self.sel == Sel::User(o.clone()))) {
            self.sel = Sel::User(name.trim().into());
        }
    }

    // ---------- попадания ----------

    fn new_folder_y(&self) -> f32 {
        H - PAD - NEW_H
    }

    /// Просмотр: рамка картинки, кнопки (код, x, ширина), левый край панели.
    fn view_rects(&self) -> Option<ViewRects> {
        let (_, bmp) = self.view_bmp.as_ref()?;
        let (iw, ih) = (bmp.1 as f32, bmp.2 as f32);
        let (aw, ah) = ((CONTENT_W - 24.0).max(50.0), (H - 24.0 - 58.0).max(50.0));
        let k = (aw / iw).min(ah / ih).min(2.0);
        let (w, h) = (iw * k, ih * k);
        let img = gfx::rect((CONTENT_W - w) / 2.0, 12.0 + (ah - h) / 2.0, (CONTENT_W + w) / 2.0, 12.0 + (ah + h) / 2.0);
        let widths = [(1u8, 112.0), (2, 106.0), (3, 98.0), (4, 30.0)];
        let info_w = 110.0;
        let bar_w = 6.0 + info_w + widths.iter().map(|w| w.1).sum::<f32>() + 4.0 + 6.0;
        let bx = (CONTENT_W - bar_w) / 2.0;
        let mut x = bx + 6.0 + info_w;
        let mut btns = Vec::new();
        for (c, w) in widths {
            if c == 4 {
                x += 4.0;
            }
            btns.push((c, x, w));
            x += w;
        }
        Some((img, btns, bx))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(0.0..CONTENT_W).contains(&x) || !(0.0..H).contains(&y) {
            return None;
        }
        if self.viewer.is_some() {
            if let Some((img, btns, _)) = self.view_rects() {
                let bt = H - 10.0 - 42.0;
                if (bt + 6.0..bt + 36.0).contains(&y) {
                    for (c, bx, w) in btns {
                        if (bx..bx + w).contains(&x) {
                            return Some(Hit::View(c));
                        }
                    }
                }
                if (img.left..img.right).contains(&x) && (img.top..img.bottom).contains(&y) {
                    return Some(Hit::View(5));
                }
            }
            return Some(Hit::View(0));
        }
        // колонка папок
        if x < PAD + COL_W {
            if y >= self.new_folder_y() {
                return Some(if self.naming.is_some() { Hit::NameBox } else { Hit::NewFolder });
            }
            let mut fy = FOLDER_T;
            for k in 0..self.folder_keys().len() {
                if k == 2 {
                    fy += 13.0;
                }
                if (fy..fy + FOLDER_H).contains(&y) {
                    return Some(Hit::Folder(k as u16));
                }
                fy += FOLDER_STEP;
            }
            return None;
        }
        if x < RX {
            return None;
        }
        if (PAD..PAD + SEARCH_H).contains(&y) {
            return Some(if x >= RR - SEARCH_H { Hit::More } else { Hit::Search });
        }
        let mut t = PAD + SEARCH_H + 8.0;
        let chips = self.chips();
        if !chips.is_empty() {
            if (t..t + CHIP_H).contains(&y) {
                let mut cx = RX;
                for (k, n) in &chips {
                    let w = Self::chip_w(*k, *n);
                    if (cx..cx + w).contains(&x) {
                        return Some(Hit::Chip(*k));
                    }
                    cx += w + 6.0;
                }
                return None;
            }
            t += CHIP_H + 8.0;
        }
        if self.history.active_folder().is_some() {
            if (t..t + BAR_H).contains(&y) {
                return (x >= RR - 80.0).then_some(Hit::StopRecord);
            }
            t += BAR_H + 8.0;
        }
        if self.apps_bar().is_some() && (t..t + BAR_H).contains(&y) {
            return (x >= RR - 80.0).then_some(Hit::Apps);
        }
        let (lt, lb) = self.list_box();
        if y >= lb + 8.0 {
            return self.undo.as_ref().and_then(|u| {
                let ux = RX + 14.0 + u.1.chars().count() as f32 * 6.6 + 10.0;
                (ux..ux + 80.0).contains(&x).then_some(Hit::Undo)
            });
        }
        if !(lt..lb).contains(&y) {
            return None;
        }
        if self.visible().is_empty() {
            let b = self.empty_at.get();
            let on = (b.left..b.right).contains(&x) && (b.top..b.bottom).contains(&y);
            return (on && self.empty_btn().is_some()).then_some(Hit::EmptyBtn);
        }
        let cy = y - lt + self.scroll.x as f32;
        let mut ly = 0.0;
        for l in self.lines() {
            match l {
                Line::Head(_, h) => ly += h,
                Line::Item(i, h) => {
                    let rh = h - ROW_GAP;
                    if (ly..ly + rh).contains(&cy) {
                        let it = &self.history.items[i];
                        let n = i as u16;
                        let by = ly + (rh - 28.0) / 2.0;
                        if (by..by + 28.0).contains(&cy) {
                            let mut bx = RR - 12.0 - 28.0;
                            for b in [Hit::Del(n), Hit::Pin(n), Hit::ToFolder(n)] {
                                if (bx..bx + 28.0).contains(&x) {
                                    return Some(b);
                                }
                                bx -= 28.0;
                            }
                            if matches!(it.kind(), Kind::Link | Kind::Image | Kind::Files) && (bx..bx + 28.0).contains(&x) {
                                return Some(Hit::Act(n));
                            }
                        }
                        if thumb_src(it).is_some() && (RX + 12.0..RX + 68.0).contains(&x) {
                            return Some(Hit::Thumb(n));
                        }
                        return Some(Hit::Row(n));
                    }
                    ly += h;
                }
            }
        }
        None
    }

    fn chip_label(k: u8) -> (&'static str, Option<Ic>) {
        if k == 0 {
            ("Все", None)
        } else {
            (TYPES[k as usize - 1].1, Some(TYPES[k as usize - 1].2))
        }
    }

    /// Ширина чипа: оценка по числу знаков (11 SemiBold ≈ 6.6 DIP на букву).
    fn chip_w(k: u8, n: usize) -> f32 {
        let (name, ic) = Self::chip_label(k);
        let mut w = 22.0 + name.chars().count() as f32 * 6.6;
        if ic.is_some() {
            w += 18.0;
        }
        if n > 0 {
            w += 6.0 + n.to_string().len() as f32 * 6.6;
        }
        w
    }

    fn empty_text(&self, history_on: bool) -> String {
        let q = self.sought();
        if !history_on {
            "История буфера выключена".into()
        } else if !q.is_empty() {
            format!("Ничего не найдено по «{q}»")
        } else if let Some(c) = self.cat {
            format!(
                "Здесь пока нет: {}",
                TYPES.iter().find(|t| t.0 == c).map(|t| t.1.to_lowercase()).unwrap_or_default()
            )
        } else {
            match &self.sel {
                Sel::Pinned => "Закреплённых пока нет — наведи на запись и нажми булавку".into(),
                Sel::User(f) => {
                    format!("Папка «{f}» пустая.\nПеренеси сюда записи кнопкой с папкой или включи сохранение — тогда всё скопированное попадёт сюда.")
                }
                Sel::All => "Пока пусто — скопируй что-нибудь (Ctrl+C)".into(),
            }
        }
    }

    fn empty_btn(&self) -> Option<&'static str> {
        match &self.sel {
            Sel::User(f) if self.query.buf.is_empty() && self.cat.is_none() && self.history.active_folder().as_deref() != Some(f) => {
                Some("Сохранять сюда новые копии")
            }
            _ => None,
        }
    }

    // ---------- нажатия ----------

    pub fn pressed(&self) -> bool {
        self.down.is_some()
    }

    /// Мышь с нажатой кнопкой. `Some` — запись вытащили за край острова: дальше её тащит Windows (файлы, текст).
    pub fn drag(&mut self, x: f32, y: f32) -> (bool, Option<(Vec<String>, String)>) {
        let Some((_, i, dx, dy, _)) = self.down else { return (false, None) };
        if self.ghost.is_none() && (x - dx).abs() < 6.0 && (y - dy).abs() < 6.0 {
            return (false, None);
        }
        if (-20.0..CONTENT_W + 20.0).contains(&x) && (-60.0..H + 16.0).contains(&y) {
            self.ghost = Some((i, x, y));
            return (true, None);
        }
        self.down = None;
        self.ghost = None;
        let Some(it) = self.history.items.get(i) else { return (true, None) };
        let files = match it.kind() {
            Kind::Image => it.image_path().map(|p| p.to_string_lossy().into_owned()).into_iter().collect(),
            Kind::Files => it.files(),
            _ => Vec::new(),
        };
        (true, Some((files, it.text().to_string())))
    }

    /// Папка под записью, которую тащат.
    fn drop_folder(&self) -> Option<usize> {
        let (_, x, y) = self.ghost?;
        match self.hit(x, y) {
            Some(Hit::Folder(k)) => Some(k as usize),
            _ => None,
        }
    }

    /// Кнопку отпустили: обычный щелчок или запись бросили на папку.
    pub fn up(&mut self) -> Act {
        let to = self.drop_folder().and_then(|k| self.folder_keys().get(k).cloned());
        let Some((h, i, _, _, shift)) = self.down.take() else { return Act::None };
        if self.ghost.take().is_some() {
            match to {
                Some(Sel::Pinned) if self.history.items.get(i).is_some_and(|x| !x.pinned()) => self.history.toggle_pin(i),
                Some(Sel::All) => self.history.move_to_folder(i, None),
                Some(Sel::User(f)) => self.history.move_to_folder(i, Some(&f)),
                _ => {}
            }
            self.clamp_scroll();
            return Act::None;
        }
        if matches!(h, Hit::Thumb(_)) {
            self.open_viewer(i);
            return Act::None;
        }
        Act::Use(i, shift)
    }

    pub fn press(&mut self, h: Hit, (x, y): (f32, f32), hwnd: HWND, shift: bool, settings: &mut crate::settings::Settings) -> Act {
        self.down = None;
        self.ghost = None;
        let limit = limit_of(settings);
        if self.naming.is_some() && h != Hit::NameBox {
            self.end_naming(true);
        }
        match h {
            Hit::Folder(k) => {
                if let Some(s) = self.folder_keys().get(k as usize)
                    && *s != self.sel
                {
                    self.sel = s.clone();
                    self.cat = None;
                    self.cursor = None;
                    self.scroll = Spring::new(0.0);
                    self.list_t = 0.0;
                }
            }
            Hit::NewFolder => {
                self.naming = Some(None);
                self.name_buf.clear();
            }
            Hit::NameBox => {}
            Hit::Search => {
                self.query.down(x - SEARCH_X, y - PAD, shift);
                self.query.up();
            }
            Hit::More => self.more_menu(hwnd, settings, limit),
            Hit::Chip(k) => {
                let c = if k == 0 { None } else { Some(TYPES[k as usize - 1].0) };
                self.cat = if self.cat == c { None } else { c };
                self.cursor = None;
                self.scroll = Spring::new(0.0);
                self.list_t = 0.0;
            }
            Hit::StopRecord => self.history.set_active(None),
            // щелчок по записи срабатывает на отпускании: вдруг её потащат
            Hit::Row(i) | Hit::Thumb(i) => self.down = Some((h, i as usize, x, y, shift)),
            Hit::Apps => {
                if let Sel::User(f) = self.sel.clone() {
                    self.apps_menu(&f, hwnd);
                }
            }
            Hit::Act(i) => return self.action(i as usize, hwnd),
            Hit::ToFolder(i) => self.folder_menu(i as usize, hwnd),
            Hit::Pin(i) => self.history.toggle_pin(i as usize),
            Hit::Del(i) => self.delete_with_undo(vec![i as usize], "Удалено", limit),
            Hit::Undo => {
                if let Some((u, _, _)) = self.undo.take() {
                    match u {
                        Undo::Items(r) => self.history.restore(r),
                        Undo::Folder(f) => self.history.undo_delete_folder(f),
                    }
                }
            }
            Hit::EmptyBtn => {
                if let Sel::User(f) = self.sel.clone() {
                    self.history.set_active(Some(&f));
                }
            }
            Hit::View(c) => return self.viewer_press(c, hwnd),
        }
        self.clamp_scroll();
        Act::None
    }

    /// Правый клик: у своей папки — её меню.
    pub fn right(&mut self, h: Hit, hwnd: HWND, settings: &crate::settings::Settings) {
        let Hit::Folder(k) = h else { return };
        let Some(Sel::User(f)) = self.folder_keys().get(k as usize).cloned() else {
            return;
        };
        let rec = self.history.active_folder().as_deref() == Some(f.as_str());
        let n = self.history.items.iter().filter(|x| x.folder() == Some(f.as_str())).count();
        let items = [
            (
                1,
                if rec {
                    "Перестать сохранять сюда"
                } else {
                    "Сохранять сюда новые копии"
                }
                .to_string(),
                MF_ENABLED,
            ),
            (
                4,
                match self.history.apps_of(&f).len() {
                    0 => "Снимки из приложений…".into(),
                    n => format!("Снимки из приложений ({n})…"),
                },
                MF_ENABLED,
            ),
            (2, "Переименовать".into(), MF_ENABLED),
            (0, String::new(), MF_ENABLED),
            (
                3,
                if n > 0 {
                    "Удалить папку (записи останутся в истории)"
                } else {
                    "Удалить папку"
                }
                .into(),
                MF_ENABLED,
            ),
        ];
        match popup(hwnd, &items) {
            1 => self.history.set_active(if rec { None } else { Some(&f) }),
            4 => self.apps_menu(&f, hwnd),
            2 => {
                self.name_buf = f.clone();
                self.naming = Some(Some(f));
            }
            3 => {
                self.finish_undo(limit_of(settings));
                if let Some(u) = self.history.delete_folder(&f) {
                    if self.sel == Sel::User(f.clone()) {
                        self.sel = Sel::All;
                    }
                    self.undo = Some((Undo::Folder(u), format!("Папка «{f}» удалена"), Instant::now()));
                }
            }
            _ => {}
        }
    }

    /// Приложения с окнами и уже выбранные: снимки, сделанные в отмеченных, сами попадают в папку.
    /// Меню остаётся открытым — отметить можно несколько подряд.
    fn apps_menu(&mut self, folder: &str, hwnd: HWND) {
        let mut all: Vec<(String, String)> = crate::running::list().into_iter().map(|r| (r.process, r.title)).collect();
        for a in self.history.apps_of(folder) {
            if !all.iter().any(|x| x.0.eq_ignore_ascii_case(&a)) {
                all.push((a.clone(), a));
            }
        }
        let is_on = |h: &History, p: &str| h.apps_of(folder).iter().any(|a| a.eq_ignore_ascii_case(p));
        let list = |h: &History| {
            let mut items = vec![
                (1, format!("Снимки из этих приложений попадут в «{}»", folder.replace('&', "&&")), MF_GRAYED),
                (0, String::new(), MF_ENABLED),
            ];
            if all.is_empty() {
                items.push((2, "Открой нужное приложение — оно появится здесь".into(), MF_GRAYED));
            }
            for (n, (process, title)) in all.iter().enumerate() {
                let mut t = title.replace('&', "&&");
                if let Some(o) = h.folder_for(process).filter(|o| o != folder) {
                    t += &format!("  · сейчас в «{}»", o.replace('&', "&&"));
                }
                items.push((10 + n as u32, t, if is_on(h, process) { MF_CHECKED } else { MF_UNCHECKED }));
            }
            items
        };
        let first = list(&self.history);
        let h = &mut self.history;
        let pics = all.iter().enumerate().map(|(n, (p, _))| (10 + n as u32, crate::icons::app(p, ""))).collect();
        crate::menu::popup_marks(hwnd, first, pics, |id| {
            if let Some((process, _)) = all.get(id as usize - 10) {
                let on = is_on(h, process);
                h.set_folder_app(folder, process, !on);
            }
            list(h)
        });
    }

    fn folder_menu(&mut self, i: usize, hwnd: HWND) {
        let Some(it) = self.history.items.get(i) else { return };
        let cur = it.folder().map(String::from);
        let folders = self.history.folders();
        let mut items: Vec<(u32, String, MENU_ITEM_FLAGS)> = folders
            .iter()
            .enumerate()
            .map(|(k, f)| {
                (
                    10 + k as u32,
                    f.clone(),
                    if cur.as_deref() == Some(f.as_str()) { MF_CHECKED } else { MF_UNCHECKED },
                )
            })
            .collect();
        if !folders.is_empty() {
            items.push((0, String::new(), MF_ENABLED));
        }
        if cur.is_some() {
            items.push((1, "Убрать из папки".into(), MF_ENABLED));
        }
        items.push((2, "Новая папка…".into(), MF_ENABLED));
        match popup(hwnd, &items) {
            1 => self.history.move_to_folder(i, None),
            2 => {
                self.naming = Some(None);
                self.name_buf.clear();
            }
            id @ 10.. => {
                if let Some(f) = folders.get((id - 10) as usize) {
                    let to = if cur.as_deref() == Some(f.as_str()) { None } else { Some(f.as_str()) };
                    self.history.move_to_folder(i, to);
                }
            }
            _ => {}
        }
    }

    fn more_menu(&mut self, hwnd: HWND, settings: &mut crate::settings::Settings, limit: usize) {
        let user = matches!(self.sel, Sel::User(_));
        let victims: Vec<usize> = self
            .visible()
            .into_iter()
            .filter(|&i| {
                let it = &self.history.items[i];
                !it.pinned() && (user || it.folder().is_none())
            })
            .collect();
        let what = match &self.sel {
            Sel::User(f) => format!("папку «{f}»"),
            _ if self.cat.is_some() || !self.sought().is_empty() => "найденное".into(),
            _ => "историю".into(),
        };
        let images: Vec<usize> = (0..self.history.items.len())
            .filter(|&i| {
                let it = &self.history.items[i];
                it.kind() == Kind::Image && !it.pinned() && it.folder().is_none()
            })
            .collect();
        let on = crate::clip::history_on(settings);
        let count = if victims.is_empty() { String::new() } else { format!(" ({})", victims.len()) };
        let mut items = vec![(1, format!("Очистить {what}{count}"), if victims.is_empty() { MF_GRAYED } else { MF_ENABLED })];
        if !images.is_empty() && !user {
            items.push((2, format!("Удалить только картинки ({})", images.len()), MF_ENABLED));
        }
        if self.sel == Sel::All {
            items.push((9, "Закреплённые и папки не трогаются".into(), MF_GRAYED));
        }
        items.push((0, String::new(), MF_ENABLED));
        items.push((3, "Запоминать историю".into(), if on { MF_CHECKED } else { MF_UNCHECKED }));
        match popup(hwnd, &items) {
            1 => self.delete_with_undo(victims, "Очищено", limit),
            2 => self.delete_with_undo(images, "Удалены картинки", limit),
            3 => {
                crate::clip::set_history_on(settings, !on);
                self.history_on = !on;
            }
            _ => {}
        }
    }

    /// Быстрое действие: ссылка — открыть, файлы — показать в Проводнике, картинка — сохранить как.
    /// Подсказка у курсора: что делает кнопка без подписи.
    pub fn tip(&self, h: Hit) -> &'static str {
        let it = |i: u16| self.history.items.get(i as usize);
        match h {
            Hit::Del(_) => "Удалить",
            Hit::Pin(i) if it(i).is_some_and(|x| x.pinned()) => "Открепить",
            Hit::Pin(_) => "Закрепить",
            Hit::ToFolder(_) => "Положить в папку",
            Hit::Act(i) => match it(i).map(|x| x.kind()) {
                Some(Kind::Link) => "Открыть ссылку",
                Some(Kind::Image) => "Сохранить картинку",
                Some(Kind::Files) => "Показать в Проводнике",
                _ => "",
            },
            Hit::NewFolder => "Новая папка",
            _ => "",
        }
    }

    fn action(&mut self, i: usize, hwnd: HWND) -> Act {
        let Some(it) = self.history.items.get(i).cloned() else { return Act::None };
        match it.kind() {
            Kind::Link => {
                let mut url = it.text().trim().to_string();
                if !url.to_ascii_lowercase().starts_with("http") {
                    url = format!("https://{url}");
                }
                if shell(&url, None) {
                    return Act::Collapse;
                }
                crate::journal::debug("clipboard", "ссылка не открылась");
            }
            Kind::Files => {
                if let Some(f) = it.files().into_iter().find(|f| std::path::Path::new(f).exists()) {
                    shell("explorer.exe", Some(&format!("/select,\"{f}\"")));
                    return Act::Collapse;
                }
            }
            Kind::Image => {
                if let Some(p) = it.image_path() {
                    save_as(hwnd, &p);
                }
            }
            _ => {}
        }
        Act::None
    }

    // ---------- просмотр картинки ----------

    fn view_path(&self, i: usize) -> Option<std::path::PathBuf> {
        let it = self.history.items.get(i)?;
        it.image_path().or_else(|| it.files().first().map(std::path::PathBuf::from))
    }

    /// Где в списке миниатюра записи.
    fn thumb_at(&self, i: usize) -> D2D_RECT_F {
        let mut y = self.list_box().0 - self.scroll.x as f32;
        for l in self.lines() {
            match l {
                Line::Item(n, _) if n == i => break,
                Line::Head(_, h) | Line::Item(_, h) => y += h,
            }
        }
        gfx::rect(RX + 12.0, y + 9.0, RX + 68.0, y + 45.0)
    }

    pub fn open_viewer(&mut self, i: usize) {
        let Some(path) = self.view_path(i) else { return };
        self.view_from = self.thumb_at(i);
        self.view_t = 0.0;
        self.viewer = Some(i);
        let key = format!("view:{}", path.display());
        if self.view_bmp.as_ref().is_none_or(|v| v.0 != key)
            && let Some(w) = &self.worker
        {
            self.view_bmp = None;
            w.load(key, path, 2400, 1600, false);
        }
    }

    fn viewer_press(&mut self, c: u8, hwnd: HWND) -> Act {
        let Some(i) = self.viewer else { return Act::None };
        let path = self.view_path(i);
        match c {
            0 | 4 => self.viewer = None,
            1 => return Act::Use(i, true),
            2 => {
                if let Some(p) = path {
                    save_as(hwnd, &p);
                }
            }
            3 => {
                if let Some(p) = path
                    && shell(&p.to_string_lossy(), None)
                {
                    self.viewer = None;
                    return Act::Collapse;
                }
            }
            _ => {}
        }
        Act::None
    }

    /// Запись-картинку положить в буфер: пиксели грузятся в фоне, итог — в `on_worker`.
    pub fn put_image(&mut self, i: usize, copy_only: bool) -> bool {
        let Some(p) = self.history.items.get(i).and_then(Item::image_path) else {
            return false;
        };
        let Some(w) = &self.worker else { return false };
        let key = format!("put:{}", p.display());
        w.load(key.clone(), p, 0, 0, true);
        self.pending_put = Some((key, copy_only));
        true
    }

    /// Фон что-то закончил. Возвращает картинку для вставки: (пиксели, PNG-файл, только скопировать).
    pub fn on_worker(&mut self, g: &Gfx, settings: &crate::settings::Settings) -> Option<(Cover, std::path::PathBuf, bool)> {
        let outs = self.worker.as_ref()?.take();
        let mut put = None;
        for o in outs {
            match o {
                Out::Saved(Some(s)) => self.history.add_image(s, limit_of(settings)),
                Out::Saved(None) => {}
                Out::Loaded(d) => {
                    if let Some(path) = d.key.strip_prefix("put:") {
                        if self.pending_put.as_ref().is_some_and(|p| p.0 == d.key) {
                            let only = self.pending_put.take().is_some_and(|p| p.1);
                            if let Some(c) = d.cover {
                                put = Some((c, std::path::PathBuf::from(path), only));
                            }
                        }
                    } else {
                        let b = d.cover.as_ref().and_then(|c| cover_bitmap(g, c).ok().map(|b| (b, c.w, c.h)));
                        if d.key.starts_with("view:") {
                            if let Some(b) = b {
                                self.view_bmp = Some((d.key, b));
                            }
                        } else {
                            self.thumbs.insert(d.key, b);
                        }
                    }
                }
            }
        }
        put
    }

    /// Белый SDR поменялся — картинки пересоздать.
    pub fn rebuild(&mut self) {
        self.thumbs.clear();
        self.asked.borrow_mut().clear();
        self.view_bmp = None;
    }

    // ---------- отрисовка ----------

    /// Картинка «заполнить и обрезать» со скруглением — через кисть.
    fn img(&self, g: &Gfx, b: &Bmp, r: D2D_RECT_F, radius: f32, alpha: f32) {
        let (bw, bh) = (b.1 as f32, b.2 as f32);
        let (rw, rh) = (r.right - r.left, r.bottom - r.top);
        let k = (rw / bw).max(rh / bh);
        let (dx, dy) = (r.left + (rw - bw * k) / 2.0, r.top + (rh - bh * k) / 2.0);
        unsafe {
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let Ok(brush) = g.ctx.CreateBitmapBrush(&b.0, Some(&props), None) else {
                return;
            };
            brush.SetTransform(&Matrix3x2 {
                m11: k,
                m12: 0.0,
                m21: 0.0,
                m22: k,
                m31: dx,
                m32: dy,
            });
            brush.SetOpacity(alpha);
            let rr = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            };
            g.ctx.FillRoundedRectangle(&rr, &brush);
        }
    }

    /// Тонкая линия разделителя дня, тающая к краю.
    fn line_grad(&self, g: &Gfx, x0: f32, x1: f32, y: f32, to_right: bool, alpha: f32) {
        let c0 = g.srgb(0x22 as f32 / 255.0, 0x22 as f32 / 255.0, 0x2A as f32 / 255.0, 0.0);
        let c1 = g.srgb(LINE.0, LINE.1, LINE.2, alpha);
        let (s0, s1) = if to_right { (c0, c1) } else { (c1, c0) };
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: s0 }, D2D1_GRADIENT_STOP { position: 1.0, color: s1 }];
        unsafe {
            let Ok(col) = g.ctx.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            ) else {
                return;
            };
            let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: gfx::pt(x0, y),
                endPoint: gfx::pt(x1, y),
            };
            if let Ok(b) = g.ctx.CreateLinearGradientBrush(&p, None, &col) {
                g.ctx.FillRectangle(&gfx::rect(x0, y, x1, y + 1.0), &b);
            }
        }
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let a = alpha;
        let r = |l: f32, t: f32, rr: f32, b: f32| gfx::rect(ox + l, oy + t, ox + rr, oy + b);
        k.fill_round(g, ox, oy, CONTENT_W, H, 16.0, PANE, a);
        k.stroke_round(g, ox, oy, CONTENT_W, H, 16.0, PANE_BORDER, a);

        // ----- папки -----
        k.text(g, "ПАПКИ", &self.f_caps, r(PAD + 10.0, PAD + 2.0, PAD + COL_W, PAD + 15.0), theme::MUTED, a);
        let active = self.history.active_folder();
        let drop = self.drop_folder();
        let mut fy = FOLDER_T;
        for (i, key) in self.folder_keys().iter().enumerate() {
            if i == 2 {
                k.fill_round(g, ox + PAD + 10.0, oy + fy + 6.0, COL_W - 20.0, 1.0, 0.0, SEP, a);
                fy += 13.0;
            }
            let (title, ic, count) = match key {
                Sel::All => ("Вся история".to_string(), Ic::History, self.history.items.len()),
                Sel::Pinned => ("Закреплённые".into(), Ic::Pin, self.history.items.iter().filter(|x| x.pinned()).count()),
                Sel::User(f) => (
                    f.clone(),
                    Ic::Folder,
                    self.history.items.iter().filter(|x| x.folder() == Some(f.as_str())).count(),
                ),
            };
            let sel = *key == self.sel;
            if sel {
                k.fill_round(g, ox + PAD, oy + fy, COL_W, FOLDER_H, 9.0, theme::SEL_BG, a);
            } else if hover == Some(Hit::Folder(i as u16)) && self.ghost.is_none() {
                k.fill_round(g, ox + PAD, oy + fy, COL_W, FOLDER_H, 9.0, theme::CHIP_HOVER, a);
            }
            if drop == Some(i) {
                k.fill_round(g, ox + PAD, oy + fy, COL_W, FOLDER_H, 9.0, LINE, a);
                k.stroke_round(g, ox + PAD, oy + fy, COL_W, FOLDER_H, 9.0, theme::accent(), a);
            }
            let fg = if sel { theme::FG } else { theme::MUTED };
            k.icon(g, self.icon(ic), ox + PAD + 10.0, oy + fy + 8.5, 14.0, 1.75, fg, a);
            let f = if sel { &self.f_folder_b } else { &self.f_folder };
            k.text(g, &title, f, r(PAD + 33.0, fy, PAD + COL_W - 44.0, fy + FOLDER_H), fg, a);
            let user = matches!(key, Sel::User(_));
            if user && active.as_deref() == Some(title.as_str()) {
                k.circle(g, ox + PAD + COL_W - 13.5, oy + fy + FOLDER_H / 2.0, 3.5, REC_DOT, a);
            } else {
                let cs = if count > 0 { count.to_string() } else { String::new() };
                k.text(
                    g,
                    &cs,
                    &self.f_small_r,
                    r(PAD + COL_W - 44.0, fy, PAD + COL_W - 10.0, fy + FOLDER_H),
                    theme::MUTED,
                    a,
                );
                if user && !self.history.apps_of(&title).is_empty() {
                    let cx = PAD + COL_W - 10.0 - measure(g, &cs, &self.f_small_r) - if count > 0 { 6.0 } else { 0.0 } - 11.0;
                    k.icon(g, self.icon(Ic::Crop), ox + cx, oy + fy + 10.0, 11.0, 1.6, theme::MUTED, a);
                }
            }
            fy += FOLDER_STEP;
        }
        let ny = self.new_folder_y();
        if self.naming.is_some() {
            k.fill_round(g, ox + PAD, oy + ny - 1.0, COL_W, 32.0, 12.0, theme::CARD, a);
            k.stroke_round(g, ox + PAD, oy + ny - 1.0, COL_W, 32.0, 12.0, FOCUS_BORDER, a);
            let tr = r(PAD + 10.0, ny - 1.0, PAD + COL_W - 10.0, ny + 31.0);
            if self.name_buf.is_empty() {
                k.text(g, "Название и Enter", &self.f_12, tr, theme::MUTED, a * 0.8);
            } else {
                k.text(g, &self.name_buf, &self.f_12, tr, theme::FG, a);
            }
            let cx = (PAD + 10.0 + measure(g, &self.name_buf, &self.f_12)).min(PAD + COL_W - 10.0);
            k.fill_round(g, ox + cx + 1.0, oy + ny + 8.0, 1.0, 14.0, 0.0, theme::FG, a);
        } else {
            if hover == Some(Hit::NewFolder) {
                k.fill_round(g, ox + PAD, oy + ny, COL_W, NEW_H, 12.0, CARD_HOVER, a);
            }
            k.icon(g, self.icon(Ic::Plus), ox + PAD + 10.0, oy + ny + 8.5, 13.0, 1.75, theme::MUTED, a);
            k.text(g, "Новая папка", &self.f_12, r(PAD + 31.0, ny, PAD + COL_W, ny + NEW_H), theme::MUTED, a);
        }

        // ----- поиск и «Ещё» -----
        let sw = RR - SEARCH_H - 6.0 - RX;
        k.fill_round(g, ox + RX, oy + PAD, sw, SEARCH_H, 12.0, theme::CARD, a);
        let focus = self.naming.is_none() && self.viewer.is_none();
        k.stroke_round(
            g,
            ox + RX,
            oy + PAD,
            sw,
            SEARCH_H,
            12.0,
            if focus { FOCUS_BORDER } else { theme::CARD_BORDER },
            a,
        );
        k.icon(g, self.icon(Ic::Search), ox + RX + 12.0, oy + PAD + 10.0, 14.0, 1.75, theme::MUTED, a);
        self.query.draw_bare(g, k, ox + SEARCH_X, oy + PAD, a);
        if hover == Some(Hit::More) {
            k.fill_round(g, ox + RR - SEARCH_H, oy + PAD, SEARCH_H, SEARCH_H, 12.0, CARD_HOVER, a);
        }
        k.icon(g, self.icon(Ic::More), ox + RR - SEARCH_H + 9.0, oy + PAD + 9.0, 16.0, 2.6, theme::FG, a);

        // ----- типы -----
        let mut t = PAD + SEARCH_H + 8.0;
        let chips = self.chips();
        if !chips.is_empty() {
            let mut cx = RX;
            for (kk, n) in &chips {
                let w = Self::chip_w(*kk, *n);
                let (name, ic) = Self::chip_label(*kk);
                let on = if *kk == 0 {
                    self.cat.is_none()
                } else {
                    self.cat == Some(TYPES[*kk as usize - 1].0)
                };
                let bg = if on {
                    theme::SEL_BG
                } else if hover == Some(Hit::Chip(*kk)) {
                    theme::CHIP_HOVER
                } else {
                    theme::CHIP_BG
                };
                k.fill_round(g, ox + cx, oy + t, w, CHIP_H, 13.0, bg, a);
                let fg = if on { theme::accent() } else { theme::CHIP_FG };
                let mut tx = cx + 11.0;
                if let Some(ic) = ic {
                    k.icon(g, self.icon(ic), ox + tx, oy + t + 8.0, 12.0, 1.75, fg, a);
                    tx += 18.0;
                }
                let nw = measure(g, name, &self.f_chip);
                k.text(g, name, &self.f_chip, r(tx, t, tx + nw + 2.0, t + CHIP_H), fg, a);
                if *n > 0 {
                    k.text(g, &n.to_string(), &self.f_chip, r(tx + nw + 6.0, t, cx + w, t + CHIP_H), fg, a * 0.55);
                }
                cx += w + 6.0;
            }
            t += CHIP_H + 8.0;
        }

        // ----- «сохраняется в папку» и «снимки из приложений» -----
        let bar = |t: f32| {
            k.fill_round(g, ox + RX, oy + t, RR - RX, BAR_H, 10.0, theme::CHIP_BG, a);
            k.stroke_round(g, ox + RX, oy + t, RR - RX, BAR_H, 10.0, theme::CARD_BORDER, a);
        };
        if let Some(f) = &active {
            bar(t);
            k.circle(g, ox + RX + 14.0, oy + t + BAR_H / 2.0, 4.0, DANGER, a);
            let s = format!("Всё, что копируешь, сохраняется в «{f}»");
            k.text(g, &s, &self.f_12, r(RX + 26.0, t, RR - 90.0, t + BAR_H), theme::FG, a);
            if hover == Some(Hit::StopRecord) {
                k.fill_round(g, ox + RR - 78.0, oy + t + 4.0, 70.0, BAR_H - 8.0, 8.0, CARD_HOVER, a);
            }
            k.text(g, "Выключить", &self.f_small, r(RR - 70.0, t, RR - 8.0, t + BAR_H), theme::FG, a);
            t += BAR_H + 8.0;
        }
        if let Some(s) = self.apps_bar() {
            bar(t);
            k.icon(g, self.icon(Ic::Crop), ox + RX + 10.0, oy + t + 8.5, 13.0, 1.75, theme::MUTED, a);
            k.text(g, &s, &self.f_12, r(RX + 31.0, t, RR - 86.0, t + BAR_H), theme::FG, a);
            if hover == Some(Hit::Apps) {
                k.fill_round(g, ox + RR - 78.0, oy + t + 4.0, 70.0, BAR_H - 8.0, 8.0, CARD_HOVER, a);
            }
            k.text(g, "Изменить", &self.f_small, r(RR - 68.0, t, RR - 8.0, t + BAR_H), theme::FG, a);
        }

        // ----- низ: подсказка или «Отменить» -----
        let (lt, lb) = self.list_box();
        let by = lb + 8.0;
        if let Some((_, text, at)) = &self.undo {
            let p = if cfg!(test) {
                1.0
            } else {
                motion::out((at.elapsed().as_secs_f32() / 0.18).min(1.0))
            };
            let (by, a) = (by + 8.0 * (1.0 - p), a * p);
            let tw = measure(g, text, &self.f_12);
            k.fill_round(g, ox + RX + 2.0, oy + by, 12.0 + tw + 10.0 + 80.0 + 12.0, 28.0, 10.0, theme::CHIP_HOVER, a);
            k.text(g, text, &self.f_12, r(RX + 14.0, by, RX + 14.0 + tw + 2.0, by + 28.0), theme::FG, a);
            let ux = RX + 14.0 + tw + 10.0;
            if hover == Some(Hit::Undo) {
                k.fill_round(g, ox + ux, oy + by + 3.0, 80.0, 22.0, 8.0, CARD_HOVER, a);
            }
            k.text(g, "Отменить", &self.f_12b, r(ux + 8.0, by, ux + 80.0, by + 28.0), theme::FG, a);
        } else {
            let hint = "Клик — вставить · Shift+клик — только скопировать · перетащи запись в папку слева или в другую программу";
            k.text(g, hint, &self.f_small, r(RX + 2.0, by, RR, by + 15.0), theme::MUTED, a);
        }

        // ----- список -----
        if self.visible().is_empty() {
            let msg = self.empty_text(self.history_on);
            let btn = self.empty_btn();
            let cy = (lt + lb) / 2.0 - if btn.is_some() { 22.0 } else { 0.0 };
            let half = 210.0;
            let mid = (RX + RR) / 2.0;
            k.text(g, &msg, &self.f_empty, r(mid - half, cy - 30.0, mid + half, cy + 30.0), theme::MUTED, a);
            if let Some(b) = btn {
                let w = measure(g, b, &self.f_12) + 28.0;
                let x = mid - w / 2.0;
                self.empty_at.set(gfx::rect(x, cy + 34.0, x + w, cy + 64.0));
                let bg = if hover == Some(Hit::EmptyBtn) { CARD_HOVER } else { theme::CARD };
                k.fill_round(g, ox + x, oy + cy + 34.0, w, 30.0, 12.0, bg, a);
                k.stroke_round(g, ox + x, oy + cy + 34.0, w, 30.0, 12.0, theme::CARD_BORDER, a);
                k.text(g, b, &self.f_12, r(x + 14.0, cy + 34.0, x + w, cy + 64.0), theme::FG, a);
            }
        } else {
            let view = ui::view(g, r(RX - 1.0, lt, RR + 1.0, lb), self.scroll.x as f32, self.max_scroll());
            let top = lt - self.scroll.x as f32;
            let mut at = 0.0;
            // папка и раздел — отдельные списки: у них своё появление
            let list = motion::key(("clip", &self.sel, self.cat));
            let mut want = Vec::new();
            let mut nth = 0;
            for l in self.lines() {
                let h = match l {
                    Line::Head(_, h) | Line::Item(_, h) => h,
                };
                let id = match l {
                    Line::Head(d, _) => motion::key(d),
                    Line::Item(i, _) => self.history.items[i].key(),
                };
                let (_, y, seen) = k.flow.at(list, id, (0.0, at), 130.0);
                let (y, a) = (top + y, a * seen);
                at += h;
                if y + h >= lt && y <= lb {
                    match l {
                        Line::Head(d, _) => {
                            let s = day_title(d);
                            let cw = measure(g, &s, &self.f_head) + 24.0;
                            let cx = RX + (RR - RX - cw) / 2.0;
                            let cy = y + 6.0;
                            self.line_grad(g, ox + RX + 4.0, ox + cx - 10.0, oy + cy + 11.0, true, a);
                            self.line_grad(g, ox + cx + cw + 10.0, ox + RR - 4.0, oy + cy + 11.0, false, a);
                            k.fill_round(g, ox + cx, oy + cy, cw, 22.0, 10.0, theme::CHIP_BG, a);
                            k.stroke_round(g, ox + cx, oy + cy, cw, 22.0, 10.0, theme::CARD_BORDER, a);
                            k.text(g, &s, &self.f_head, r(cx, cy, cx + cw, cy + 22.0), theme::MUTED, a);
                        }
                        Line::Item(i, h) => {
                            let p = motion::out(motion::span(self.list_t, nth as f32 * 0.028, 0.22));
                            nth += 1;
                            if let Some(w) = self.row(g, k, i, ox, oy + y + 10.0 * (1.0 - p), h - ROW_GAP, hover, a * p) {
                                want.push(w);
                            }
                        }
                    }
                }
            }
            std::mem::drop(view);
            // миниатюр, которых ещё нет, просим у фона
            for (key, p) in want {
                self.ask(key, p);
            }
        }

        // ----- запись, которую тащат -----
        if let Some((i, x, y)) = self.ghost
            && let Some(it) = self.history.items.get(i)
        {
            let s = preview(it);
            let w = (measure(g, &s, &self.f_12) + 24.0).clamp(80.0, 240.0);
            let (gx, gy) = (x + 12.0, y + 8.0);
            k.fill_round(g, ox + gx, oy + gy, w, 30.0, 10.0, LINE, a * 0.96);
            k.stroke_round(g, ox + gx, oy + gy, w, 30.0, 10.0, FOCUS_BORDER, a);
            k.text(g, &s, &self.f_12, r(gx + 12.0, gy, gx + w - 12.0, gy + 30.0), theme::FG, a);
        }

        // ----- просмотр: картинка вырастает из своей миниатюры и в неё же возвращается -----
        if self.viewer.is_some() || self.view_t > 0.0 {
            let p = if self.viewer.is_some() {
                motion::out(self.view_t)
            } else {
                motion::both(self.view_t)
            };
            k.fill_round(g, ox - 6.0, oy - 6.0, CONTENT_W + 12.0, H + 12.0, 14.0, VIEW_BACK, a * p);
            if let Some((img, btns, bx)) = self.view_rects().filter(|_| p > 0.0) {
                let f = &self.view_from;
                let mix = |from: f32, to: f32| from + (to - from) * p;
                let ir = gfx::rect(
                    ox + mix(f.left, img.left),
                    oy + mix(f.top, img.top),
                    ox + mix(f.right, img.right),
                    oy + mix(f.bottom, img.bottom),
                );
                k.fill_round(g, ir.left, ir.top, ir.right - ir.left, ir.bottom - ir.top, 12.0, VIEW_FRAME, a * p);
                if let Some((_, b)) = &self.view_bmp {
                    self.img(g, b, ir, 8.0 + 4.0 * p, a * (p * 4.0).min(1.0));
                }
                let a = a * motion::span(p, 0.55, 0.45);
                let barw = btns.last().map(|b| b.1 + b.2 + 6.0 - bx).unwrap_or(0.0);
                let bt = H - 10.0 - 42.0;
                k.fill_round(g, ox + bx, oy + bt, barw, 42.0, 16.0, VIEW_BAR, a);
                k.stroke_round(g, ox + bx, oy + bt, barw, 42.0, 16.0, LINE, a);
                if let Some((_, b)) = &self.view_bmp {
                    k.text(
                        g,
                        &format!("{}×{}", b.1, b.2),
                        &self.f_small,
                        r(bx + 16.0, bt, bx + 110.0, bt + 42.0),
                        theme::MUTED,
                        a,
                    );
                }
                for (c, x, w) in btns {
                    if hover == Some(Hit::View(c)) {
                        k.fill_round(g, ox + x, oy + bt + 6.0, w, 30.0, 12.0, CARD_HOVER, a);
                    }
                    let (ic, label) = match c {
                        1 => (Ic::Copy, "Копировать"),
                        2 => (Ic::Download, "Сохранить"),
                        3 => (Ic::External, "Открыть"),
                        _ => (Ic::Close, ""),
                    };
                    let ix = if label.is_empty() { x + 8.0 } else { x + 10.0 };
                    k.icon(g, self.icon(ic), ox + ix, oy + bt + 14.0, 14.0, 1.75, theme::FG, a);
                    if !label.is_empty() {
                        k.text(g, label, &self.f_12, r(ix + 21.0, bt, x + w, bt + 42.0), theme::FG, a);
                    }
                }
            }
        }
    }

    fn ask(&self, key: String, p: std::path::PathBuf) {
        if let Some(w) = &self.worker
            && self.asked.borrow_mut().insert(key.clone())
        {
            w.load(key, p, 168, 108, false);
        }
    }

    /// Миниатюра записи в рамке `r`; ещё не прочитана — попросить. `false` — рисовать нечего.
    pub fn thumb(&self, g: &Gfx, it: &Item, r: D2D_RECT_F, radius: f32, alpha: f32) -> bool {
        let Some(src) = thumb_src(it) else { return false };
        let key = src.to_string_lossy().into_owned();
        match self.thumbs.get(&key) {
            Some(Some(b)) => {
                self.img(g, b, r, radius, alpha);
                true
            }
            Some(None) => false,
            None => {
                self.ask(key, src);
                false
            }
        }
    }

    /// Плитка 28×28 с тем, что в записи: цвет, ссылка, код, файл, текст.
    pub fn glyph(&self, g: &Gfx, k: &Kit, it: &Item, lx: f32, ly: f32, a: f32) {
        k.fill_round(g, lx, ly, 28.0, 28.0, 8.0, theme::PLATE, a);
        match (it.kind(), swatch(it.text())) {
            (Kind::Color, Some(c)) => {
                k.fill_round(g, lx, ly, 28.0, 28.0, 8.0, c, a);
                k.stroke_round(g, lx, ly, 28.0, 28.0, 8.0, SWATCH_BORDER, a);
            }
            (Kind::Text | Kind::Email | Kind::Phone, _) => {
                let l = match it.kind() {
                    Kind::Email => "@",
                    Kind::Phone => "☏",
                    _ => "T",
                };
                k.text(g, l, &self.f_letter, gfx::rect(lx, ly, lx + 28.0, ly + 28.0), theme::MUTED, a);
            }
            (kind, _) => {
                let ic = match (kind, it.cat()) {
                    (Kind::Link, _) => Ic::Link,
                    (Kind::Code, _) => Ic::Code,
                    (Kind::Color, _) => Ic::Palette,
                    (Kind::Image, _) => Ic::Image,
                    (Kind::Files, Cat::Video) => Ic::Film,
                    (Kind::Files, Cat::Image) => Ic::Image,
                    (Kind::Files, _) => Ic::File,
                    _ => Ic::Text,
                };
                k.icon(g, self.icon(ic), lx + 6.5, ly + 6.5, 15.0, 1.75, theme::MUTED, a);
            }
        }
    }

    /// Одна запись. Возвращает миниатюру, которую надо загрузить.
    fn row(&self, g: &Gfx, k: &Kit, i: usize, ox: f32, y: f32, h: f32, hover: Option<Hit>, a: f32) -> Option<(String, std::path::PathBuf)> {
        let it = &self.history.items[i];
        let n = i as u16;
        let over = matches!(hover, Some(Hit::Row(j) | Hit::Thumb(j) | Hit::Act(j) | Hit::ToFolder(j) | Hit::Pin(j) | Hit::Del(j)) if j == n);
        let sel = self.cursor == Some(i);
        let (x, w) = (ox + RX, RR - RX);
        k.fill_round(g, x, y, w, h, 12.0, if over || sel { CARD_HOVER } else { theme::CARD }, a);
        if sel {
            k.stroke_round(g, x, y, w, h, 12.0, SEL_BORDER, a);
        }
        let mut need = None;
        let (lx, ly) = (x + 12.0, y + 9.0);
        let text_x;
        if let Some(src) = thumb_src(it) {
            let key = src.to_string_lossy().into_owned();
            k.fill_round(g, lx, ly, 56.0, 36.0, 8.0, theme::PLATE, a);
            match self.thumbs.get(&key) {
                Some(Some(b)) => self.img(g, b, gfx::rect(lx, ly, lx + 56.0, ly + 36.0), 8.0, a),
                Some(None) => {}
                None => need = Some((key, src)),
            }
            text_x = lx + 56.0 + 12.0;
        } else {
            self.glyph(g, k, it, lx, ly, a);
            text_x = lx + 28.0 + 12.0;
        }
        let right = if over { RR - 12.0 - 28.0 * 4.0 - 8.0 } else { RR - 12.0 - 8.0 };
        k.text(g, &preview(it), &self.f_13m, gfx::rect(text_x, y + 9.0, ox + right, y + 27.0), theme::FG, a);
        k.text(g, &meta(it), &self.f_small, gfx::rect(text_x, y + 28.0, ox + right, y + 43.0), theme::MUTED, a);

        if over {
            let by = y + (h - 28.0) / 2.0;
            let btn = |hit: Hit, ic: Ic, bx: f32| {
                if hover == Some(hit) {
                    k.fill_round(g, bx, by, 28.0, 28.0, 12.0, CARD_HOVER, a);
                }
                k.icon(g, self.icon(ic), bx + 7.0, by + 7.0, 14.0, 1.75, theme::FG, a);
            };
            let bx = ox + RR - 12.0 - 28.0;
            btn(Hit::Del(n), Ic::Close, bx);
            btn(Hit::Pin(n), Ic::Pin, bx - 28.0);
            btn(Hit::ToFolder(n), Ic::Folder, bx - 56.0);
            match it.kind() {
                Kind::Link => btn(Hit::Act(n), Ic::External, bx - 84.0),
                Kind::Image => btn(Hit::Act(n), Ic::Download, bx - 84.0),
                Kind::Files => btn(Hit::Act(n), Ic::Folder, bx - 84.0),
                _ => {}
            }
        }
        need
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn подписи() {
        assert_eq!(swatch("#fff"), Some((1.0, 1.0, 1.0, 1.0)));
        assert!(swatch("rgb(255, 0, 0)").is_some_and(|c| c.0 == 1.0 && c.1 == 0.0));
        assert_eq!(day_title(caldata::today()), "Сегодня");
        assert_eq!(day_title(caldata::today().add_days(-1)), "Вчера");
    }
}
