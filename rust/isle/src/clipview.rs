//! Вкладка «Буфер»: колонка папок слева, фильтр по типу, список записей с разделителями по дням.
//! Раскладка — как в `ClipboardView.xaml` C#-версии: панель с полями 8, колонка папок 168, строки-карточки 12/9.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::clipboard::{self, Category, Clip, Clipboard, Cmd, Kind};
use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::panel::CONTENT_W;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

// иконки — как `Icons` в C#-версии
const ICONS: [&str; 12] = [
    "M4.5 12a7.5 7.5 0 1 0 2.2-5.3L4.5 9M4.5 4.5V9H9M12 8v4l2.5 1.5",
    "M9 4h6l-1 5 3 3v1.5H7V12l3-3zM12 13.5V20",
    "M3.5 7A1.5 1.5 0 0 1 5 5.5h4l2 2h8A1.5 1.5 0 0 1 20.5 9v9a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18z",
    "M5 7.5V5h14v2.5M12 5v14M9.5 19h5",
    "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
    "M8.5 7.5L4 12l4.5 4.5M15.5 7.5L20 12l-4.5 4.5M13.5 5l-3 14",
    "M16.5 3.5a2.1 2.1 0 0 1 3 3L17 9l-3-3zM14 6l4 4M13.5 7.5L5 16v3h3l8.5-8.5",
    "M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5zM7.5 4.5v15M16.5 4.5v15M3.5 9h4M3.5 15h4M16.5 9h4M16.5 15h4",
    "M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5zM3.5 16l5-5 4 4 2.5-2.5 5.5 5.5M15.5 8.5h.01",
    "M6.5 3.5h7l4 4v12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1v-15a1 1 0 0 1 1-1zM13.5 3.5v4h4",
    "M6.5 6.5l11 11M17.5 6.5l-11 11",
    "M14 4.5h5.5V10M19.5 4.5L11 13M17 14v4.5a1 1 0 0 1-1 1H5.5a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1H10",
];
const I_HISTORY: usize = 0;
const I_PIN: usize = 1;
const I_FOLDER: usize = 2;
const I_TEXT: usize = 3;
const I_LINK: usize = 4;
const I_CODE: usize = 5;
const I_PIPETTE: usize = 6;
const I_FILM: usize = 7;
const I_IMAGE: usize = 8;
const I_FILE: usize = 9;
const I_CLOSE: usize = 10;
const I_EXTERNAL: usize = 11;

/// Фильтры по типу: порядок и подписи — как в C#.
const TYPES: [(Category, &str, usize); 7] = [
    (Category::Text, "Текст", I_TEXT),
    (Category::Link, "Ссылки", I_LINK),
    (Category::Image, "Фото", I_IMAGE),
    (Category::Video, "Видео", I_FILM),
    (Category::Files, "Файлы", I_FILE),
    (Category::Code, "Код", I_CODE),
    (Category::Color, "Цвета", I_PIPETTE),
];

const fn rgb(v: u32, a: f32) -> Rgba {
    (
        ((v >> 16) & 0xff) as f32 / 255.0,
        ((v >> 8) & 0xff) as f32 / 255.0,
        (v & 0xff) as f32 / 255.0,
        a,
    )
}
// цвета из `Themes/Styles.xaml`, которых пока нет в `theme.rs`
const PANE: Rgba = rgb(0x0B0B0D, 1.0);
const PANE_BORDER: Rgba = rgb(0xFFFFFF, 0x0D as f32 / 255.0);
const CARD_HOVER: Rgba = rgb(0x1B1B20, 1.0);
const DANGER: Rgba = rgb(0xF87171, 1.0);
const RECORD: Rgba = rgb(0xFF5A5F, 1.0);
const SWATCH_BORDER: Rgba = rgb(0x3A3A42, 1.0);
const SEPARATOR: Rgba = rgb(0x222228, 1.0);
const DAY_LINE: Rgba = rgb(0x2A2A33, 1.0);

// раскладка, DIP от левого верхнего угла содержимого вкладки
const W: f32 = CONTENT_W;
const H: f32 = 400.0;
const IN: f32 = 9.0; // рамка 1 + поля 8
const COL_W: f32 = 168.0;
const RX: f32 = IN + COL_W + 14.0;
const RW: f32 = W - IN - RX;
const FOLDER_T: f32 = IN + 24.0;
const FROW_H: f32 = 31.0;
const FROW_STEP: f32 = 33.0;
const CHIP_H: f32 = 28.0;
const BAR_H: f32 = 30.0;
const BOTTOM_H: f32 = 26.0;
const LIST_B: f32 = H - IN - BOTTOM_H - 8.0;
const ROW_GAP: f32 = 6.0;
const DAY_H: f32 = 37.0;
const BTN: f32 = 28.0;
const UNDO_FOR: Duration = Duration::from_secs(6);

/// Папки слева: 0 — вся история, 1 — закреплённые, дальше свои.
const ALL: u16 = 0;
const PINNED: u16 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    Action,
    Pin,
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Folder(u16),
    /// Фильтр: 0 — «Все», дальше номер в `TYPES` + 1.
    Type(u8),
    Row(u64),
    Act(u64, Btn),
    StopRecord,
    Undo,
}

/// Что сделать окну после нажатия.
pub enum Outcome {
    Nothing,
    /// Положить запись в буфер и свернуть остров; `paste` — сразу вставить в прежнее окно.
    Use {
        id: u64,
        paste: bool,
    },
    Collapse,
}

enum Visual {
    Letter(&'static str),
    Icon(usize),
    Swatch(Rgba),
    Thumb(Option<String>),
}

struct Item {
    id: u64,
    kind: Kind,
    cat: Category,
    preview: String,
    source: String,
    time: f64,
    pinned: bool,
    folder: Option<String>,
    visual: Visual,
    files: Vec<String>,
    text: String, // только у ссылок — для «открыть в браузере»
}

impl Item {
    fn from(c: &Clip, off: i64) -> Self {
        let kind = c.kind();
        let cat = c.category();
        let visual = match kind {
            Kind::Image => Visual::Thumb(c.thumb_source()),
            Kind::Files if cat == Category::Image && !c.files().is_empty() => Visual::Thumb(c.thumb_source()),
            Kind::Color if clipboard::parse_color(c.text.trim()).is_some() => {
                let (r, g, b, a) = clipboard::parse_color(c.text.trim()).unwrap_or_default();
                Visual::Swatch((r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0))
            }
            Kind::Text | Kind::Email | Kind::Phone => Visual::Letter(match kind {
                Kind::Email => "@",
                Kind::Phone => "☏",
                _ => "T",
            }),
            _ => Visual::Icon(match (kind, cat) {
                (Kind::Link, _) => I_LINK,
                (Kind::Code, _) => I_CODE,
                (Kind::Color, _) => I_PIPETTE,
                (Kind::Files, Category::Video) => I_FILM,
                (Kind::Files, Category::Image) => I_IMAGE,
                (Kind::Files, _) => I_FILE,
                _ => I_TEXT,
            }),
        };
        Self {
            id: c.id,
            kind,
            cat,
            preview: c.preview(),
            source: c.source.clone(),
            time: clipboard::parse_time(&c.time, off).unwrap_or(0.0),
            pinned: c.pinned,
            folder: c.folder.clone(),
            visual,
            files: if c.is_files() { c.files().to_vec() } else { Vec::new() },
            text: if kind == Kind::Link { c.text.trim().to_string() } else { String::new() },
        }
    }

    fn visual_w(&self) -> f32 {
        if matches!(self.visual, Visual::Thumb(_)) { 56.0 } else { 28.0 }
    }

    fn height(&self) -> f32 {
        // поля 9 + две строки текста (18 + 2 + 15) или миниатюра 36
        18.0 + if matches!(self.visual, Visual::Thumb(_)) { 36.0 } else { 35.0 }
    }

    /// Кнопки справа при наведении. Место под них занято всегда (как Visibility=Hidden в C#).
    fn buttons(&self) -> &'static [Btn] {
        match self.kind {
            Kind::Link | Kind::Files => &[Btn::Action, Btn::Pin, Btn::Delete],
            _ => &[Btn::Pin, Btn::Delete],
        }
    }

    fn kind_text(&self) -> Option<String> {
        let s = match self.kind {
            Kind::Link => "ссылка",
            Kind::Code => "код",
            Kind::Color => "цвет",
            Kind::Email => "почта",
            Kind::Phone => "телефон",
            Kind::Files => {
                let what = match self.cat {
                    Category::Video => "видео",
                    Category::Image => "фото",
                    _ => "файлы",
                };
                let n = self.files.len();
                return Some(if n > 1 { format!("{what} · {n} шт.") } else { what.into() });
            }
            _ => return None,
        };
        Some(s.into())
    }

    fn meta(&self, now: f64, off: i64) -> String {
        let day = |t: f64| ((t + off as f64) / 86400.0).floor() as i64;
        // дата уже в разделителе дня над записью — у старых записей здесь только время
        let time = if day(self.time) == day(now) || now - self.time < 86400.0 {
            ago(self.time, now, off)
        } else {
            let l = (self.time + off as f64).rem_euclid(86400.0) as i64;
            format!("{:02}:{:02}", l / 3600, l / 60 % 60)
        };
        let mut parts = Vec::new();
        parts.extend(self.kind_text());
        if !self.source.is_empty() {
            parts.push(self.source.clone());
        }
        parts.push(time);
        if self.pinned {
            parts.push("закреплено".into());
        }
        if let Some(f) = &self.folder {
            parts.push(format!("в «{f}»"));
        }
        parts.join(" · ")
    }
}

/// «сейчас», «5 мин», «3 ч», «14.11 09:30».
fn ago(t: f64, now: f64, off: i64) -> String {
    let d = now - t;
    if d < 45.0 {
        "сейчас".into()
    } else if d < 3600.0 {
        format!("{} мин", (d / 60.0) as i64)
    } else if d < 86400.0 {
        format!("{} ч", (d / 3600.0) as i64)
    } else {
        let l = t + off as f64;
        let day = (l / 86400.0).floor();
        let (_, m, dd) = clipboard::civil_from_days(day as i64);
        let s = (l - day * 86400.0) as i64;
        format!("{dd:02}.{m:02} {:02}:{:02}", s / 3600, s / 60 % 60)
    }
}

const WEEKDAYS: [&str; 7] = ["Воскресенье", "Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота"];
const MONTHS: [&str; 12] = [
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

/// Подпись разделителя дня: «Сегодня», «Вчера», «Пятница, 13 ноября» (неделя), «14 ноября», «3 марта 2025».
fn day_label(day: i64, today: i64) -> String {
    if day == today {
        return "Сегодня".into();
    }
    if day == today - 1 {
        return "Вчера".into();
    }
    let (y, m, d) = clipboard::civil_from_days(day);
    let month = MONTHS[(m - 1) as usize];
    if day > today - 7 {
        let wd = WEEKDAYS[(day + 4).rem_euclid(7) as usize];
        format!("{wd}, {d} {month}")
    } else if y == clipboard::civil_from_days(today).0 {
        format!("{d} {month}")
    } else {
        format!("{d} {month} {y}")
    }
}

enum Row {
    Day { y: f32, label: String, w: f32 },
    Item { y: f32, h: f32, i: usize },
}

struct Chip {
    code: u8,
    x: f32,
    w: f32,
    name: &'static str,
    name_w: f32,
    count: usize,
    icon: Option<usize>,
}

/// Строка колонки папок: (ключ, y, название, иконка, число записей).
type FolderRow<'a> = (u16, f32, &'a str, usize, usize);

pub struct ClipView {
    items: Vec<Item>,
    folders: Vec<String>,
    counts: Vec<usize>, // вся история, закреплённые, свои папки
    active: Option<String>,
    history: bool,
    folder: u16,
    ty: u8,
    chips: Vec<Chip>,
    rows: Vec<Row>,
    shown: usize,
    content_h: f32,
    scroll: f32,
    thumbs: HashMap<String, (ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    requested: HashSet<String>,
    undo: Option<(Vec<(usize, Clip)>, Instant)>,
    undo_geom: Option<(f32, f32, f32)>,
    icons: Vec<ID2D1PathGeometry>,
    head_fmt: IDWriteTextFormat,
    folder_fmt: IDWriteTextFormat,
    folder_sel_fmt: IDWriteTextFormat,
    count_fmt: IDWriteTextFormat,
    chip_fmt: IDWriteTextFormat,
    preview_fmt: IDWriteTextFormat,
    meta_fmt: IDWriteTextFormat,
    day_fmt: IDWriteTextFormat,
    letter_fmt: IDWriteTextFormat,
    small_fmt: IDWriteTextFormat,
    bar_fmt: IDWriteTextFormat,
    undo_btn_fmt: IDWriteTextFormat,
    empty_fmt: IDWriteTextFormat,
}

fn measure(g: &Gfx, s: &str, fmt: &IDWriteTextFormat) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let Ok(lay) = g.dwrite.CreateTextLayout(&wide, fmt, 10000.0, 100.0) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        if lay.GetMetrics(&mut m).is_err() {
            return 0.0;
        }
        m.widthIncludingTrailingWhitespace.ceil()
    }
}

fn type_cat(code: u8) -> Option<Category> {
    code.checked_sub(1).and_then(|i| TYPES.get(i as usize)).map(|t| t.0)
}

impl ClipView {
    pub fn new(g: &Gfx) -> Result<Self> {
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let empty_fmt = g.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            empty_fmt.SetTextAlignment(center)?;
            empty_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        Ok(Self {
            items: Vec::new(),
            folders: Vec::new(),
            counts: vec![0, 0],
            active: None,
            history: true,
            folder: ALL,
            ty: 0,
            chips: Vec::new(),
            rows: Vec::new(),
            shown: 0,
            content_h: 0.0,
            scroll: 0.0,
            thumbs: HashMap::new(),
            requested: HashSet::new(),
            undo: None,
            undo_geom: None,
            icons: ICONS.iter().map(|d| ui::geo(g, d)).collect::<Result<Vec<_>>>()?,
            head_fmt: ui::one_line(g, 10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            folder_fmt: ui::one_line(g, 12.5, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            folder_sel_fmt: ui::one_line(g, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            count_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            chip_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            preview_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_MEDIUM, lead)?,
            meta_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            day_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, center)?,
            letter_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, center)?,
            small_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, center)?,
            bar_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            undo_btn_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, center)?,
            empty_fmt,
        })
    }

    /// История или миниатюры изменились: пересобрать список, заказать недостающие миниатюры.
    pub fn refresh(&mut self, g: &Gfx, svc: &Clipboard) {
        let off = clipboard::now().1;
        let mut ready = Vec::new();
        let mut want = Vec::new();
        {
            let st = svc.lock();
            let d = &st.data;
            self.history = svc.opts.history;
            self.items = d.items.iter().map(|c| Item::from(c, off)).collect();
            self.folders = d.folders.clone();
            self.active = d.active_folder.clone();
            self.counts = vec![d.items.len(), d.items.iter().filter(|x| x.pinned).count()];
            for f in &self.folders {
                self.counts.push(d.items.iter().filter(|x| x.folder.as_ref() == Some(f)).count());
            }
            for it in &self.items {
                let Visual::Thumb(Some(p)) = &it.visual else { continue };
                if self.thumbs.contains_key(p) {
                    continue;
                }
                match st.thumbs.get(p) {
                    Some(Some(c)) => ready.push((p.clone(), c.clone())),
                    Some(None) => {}
                    None => {
                        if self.requested.insert(p.clone()) {
                            want.push(p.clone());
                        }
                    }
                }
            }
        }
        for p in want {
            svc.send(Cmd::Thumb(p));
        }
        for (p, c) in ready {
            match cover_bitmap(g, &c) {
                Ok(b) => {
                    let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    };
                    if let Ok(br) = unsafe { g.ctx.CreateBitmapBrush(&b, Some(&props), None) } {
                        self.thumbs.insert(p, (b, br));
                    }
                }
                Err(e) => crate::journal::debug("clipboard", &format!("миниатюра не легла в кадр: {e}")),
            }
        }
        // миниатюры ушедших записей больше не держим
        let alive: HashSet<&str> = self
            .items
            .iter()
            .filter_map(|i| match &i.visual {
                Visual::Thumb(Some(p)) => Some(p.as_str()),
                _ => None,
            })
            .collect();
        self.thumbs.retain(|k, _| alive.contains(k.as_str()));
        if self.folder as usize >= 2 + self.folders.len() {
            self.folder = ALL;
        }
        self.relayout(g);
    }

    /// Сменилась яркость белого (HDR) — миниатюры пересобрать.
    pub fn rebuild(&mut self, g: &Gfx, svc: &Clipboard) {
        self.thumbs.clear();
        self.refresh(g, svc);
    }

    fn in_folder(&self, it: &Item) -> bool {
        match self.folder {
            ALL => true,
            PINNED => it.pinned,
            k => self.folders.get(k as usize - 2).is_some_and(|f| it.folder.as_ref() == Some(f)),
        }
    }

    fn relayout(&mut self, g: &Gfx) {
        let in_folder: Vec<usize> = (0..self.items.len()).filter(|&i| self.in_folder(&self.items[i])).collect();

        // фильтры по типу — только когда есть из чего выбирать
        self.chips.clear();
        let count = |c: Category| in_folder.iter().filter(|&&i| self.items[i].cat == c).count();
        let kinds = TYPES.iter().filter(|t| count(t.0) > 0).count();
        if kinds >= 2 || self.ty != 0 {
            let mut x = 0.0;
            let mut push = |code: u8, name: &'static str, icon: Option<usize>, n: usize, chips: &mut Vec<Chip>| {
                let name_w = measure(g, name, &self.chip_fmt);
                let count_w = if n > 0 { 6.0 + measure(g, &n.to_string(), &self.chip_fmt) } else { 0.0 };
                let w = 11.0 + if icon.is_some() { 18.0 } else { 0.0 } + name_w + count_w + 11.0;
                chips.push(Chip {
                    code,
                    x,
                    w,
                    name,
                    name_w,
                    count: n,
                    icon,
                });
                x += w + 6.0;
            };
            let mut chips = Vec::new();
            push(0, "Все", None, in_folder.len(), &mut chips);
            for (k, (cat, name, icon)) in TYPES.iter().enumerate() {
                let n = count(*cat);
                if n > 0 || self.ty == k as u8 + 1 {
                    push(k as u8 + 1, name, Some(*icon), n, &mut chips);
                }
            }
            self.chips = chips;
        }

        // записи по дням: день — группа на месте первой записи этого дня
        let ty = type_cat(self.ty);
        let (now, off) = clipboard::now();
        let day = |t: f64| ((t + off as f64) / 86400.0).floor() as i64;
        let today = day(now);
        let mut groups: Vec<(i64, Vec<usize>)> = Vec::new();
        for &i in &in_folder {
            if ty.is_some_and(|c| self.items[i].cat != c) {
                continue;
            }
            let d = day(self.items[i].time);
            match groups.iter_mut().find(|g| g.0 == d) {
                Some(g) => g.1.push(i),
                None => groups.push((d, vec![i])),
            }
        }
        self.rows.clear();
        self.shown = 0;
        let mut y = 0.0;
        for (d, list) in groups {
            let label = day_label(d, today);
            let w = measure(g, &label, &self.day_fmt);
            self.rows.push(Row::Day { y, label, w });
            y += DAY_H;
            for i in list {
                let h = self.items[i].height();
                self.rows.push(Row::Item { y, h, i });
                self.shown += 1;
                y += h + ROW_GAP;
            }
        }
        self.content_h = (y - ROW_GAP).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
        self.undo_geom = self.undo_rects(g);
    }

    fn list_top(&self) -> f32 {
        let mut y = IN;
        if !self.chips.is_empty() {
            y += CHIP_H + 8.0;
        }
        if self.active.is_some() {
            y += BAR_H + 8.0;
        }
        y
    }

    fn max_scroll(&self) -> f32 {
        (self.content_h - (LIST_B - self.list_top())).max(0.0)
    }

    /// Колёсико мыши. true — список сдвинулся.
    pub fn scroll(&mut self, delta: i16) -> bool {
        let old = self.scroll;
        self.scroll = (self.scroll - delta as f32 / 120.0 * 64.0).clamp(0.0, self.max_scroll());
        old != self.scroll
    }

    /// Раз в секунду: «Отменить» живёт 6 секунд, потом картинки удалённых записей удаляются насовсем.
    pub fn tick(&mut self, svc: &Clipboard) -> bool {
        match &self.undo {
            Some((_, t)) if t.elapsed() >= UNDO_FOR => {
                self.undo_geom = None;
                if let Some((list, _)) = self.undo.take() {
                    svc.send(Cmd::Purge(list.into_iter().map(|x| x.1).collect()));
                }
                true
            }
            _ => false,
        }
    }

    /// Строки папок: (ключ, y, название, иконка, число); и y разделителя перед своими папками.
    fn folder_rows(&self) -> (Vec<FolderRow<'_>>, Option<f32>) {
        let mut v = vec![
            (ALL, FOLDER_T, "Вся история", I_HISTORY, self.counts[0]),
            (PINNED, FOLDER_T + FROW_STEP, "Закреплённые", I_PIN, self.counts[1]),
        ];
        let mut y = FOLDER_T + 2.0 * FROW_STEP;
        let sep = (!self.folders.is_empty()).then(|| {
            let s = y;
            y += 13.0;
            s
        });
        for (k, f) in self.folders.iter().enumerate() {
            v.push((k as u16 + 2, y, f.as_str(), I_FOLDER, self.counts.get(k + 2).copied().unwrap_or(0)));
            y += FROW_STEP;
        }
        (v, sep)
    }

    fn stop_rect(&self) -> (f32, f32, f32, f32) {
        let y = IN + if self.chips.is_empty() { 0.0 } else { CHIP_H + 8.0 };
        (RX + RW - 10.0 - 76.0, y + 3.0, 76.0, 24.0)
    }

    /// Плашка «Отменить»: (ширина плашки, x кнопки, ширина кнопки) от левого края правой колонки.
    fn undo_rects(&self, g: &Gfx) -> Option<(f32, f32, f32)> {
        let (list, _) = self.undo.as_ref()?;
        let tw = measure(g, &undo_text(list.len()), &self.bar_fmt);
        let bw = measure(g, "Отменить", &self.undo_btn_fmt) + 16.0;
        let bx = 12.0 + tw + 10.0;
        Some((bx + bw + 12.0, bx, bw))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(0.0..W).contains(&x) || !(0.0..H).contains(&y) {
            return None;
        }
        if (IN..IN + COL_W).contains(&x) {
            let (rows, _) = self.folder_rows();
            return rows
                .into_iter()
                .find(|r| (r.1..r.1 + FROW_H).contains(&y) && r.1 + FROW_H <= H - IN)
                .map(|r| Hit::Folder(r.0));
        }
        if !(RX..RX + RW).contains(&x) {
            return None;
        }
        if !self.chips.is_empty() && (IN..IN + CHIP_H).contains(&y) {
            return self.chips.iter().find(|c| (RX + c.x..RX + c.x + c.w).contains(&x)).map(|c| Hit::Type(c.code));
        }
        if self.active.is_some() {
            let (bx, by, bw, bh) = self.stop_rect();
            if (bx..bx + bw).contains(&x) && (by..by + bh).contains(&y) {
                return Some(Hit::StopRecord);
            }
        }
        let top = self.list_top();
        if (top..LIST_B).contains(&y) {
            let ly = y - top + self.scroll;
            for r in &self.rows {
                let Row::Item { y: ry, h, i } = *r else { continue };
                if !(ry..ry + h).contains(&ly) {
                    continue;
                }
                let it = &self.items[i];
                let btns = it.buttons();
                let right = RX + RW - 12.0;
                let by = ry + (h - BTN) / 2.0;
                if (by..by + BTN).contains(&ly) {
                    for (j, b) in btns.iter().enumerate() {
                        let bx = right - BTN * (btns.len() - j) as f32;
                        if (bx..bx + BTN).contains(&x) {
                            return Some(Hit::Act(it.id, *b));
                        }
                    }
                }
                return Some(Hit::Row(it.id));
            }
            return None;
        }
        let bt = H - IN - BOTTOM_H;
        if let Some((_, bx, bw)) = self.undo_geom
            && (bt..bt + BOTTOM_H).contains(&y)
            && (RX + bx..RX + bx + bw).contains(&x)
        {
            return Some(Hit::Undo);
        }
        None
    }

    pub fn press(&mut self, g: &Gfx, h: Hit, shift: bool, svc: &Clipboard) -> Outcome {
        match h {
            Hit::Folder(k) => {
                if self.folder != k {
                    self.folder = k;
                    self.scroll = 0.0;
                    self.relayout(g);
                }
            }
            Hit::Type(code) => {
                self.ty = if self.ty == code { 0 } else { code };
                self.scroll = 0.0;
                self.relayout(g);
            }
            Hit::Row(id) => return Outcome::Use { id, paste: !shift },
            Hit::Act(id, Btn::Pin) => {
                {
                    let mut st = svc.lock();
                    if let Some(c) = st.data.items.iter_mut().find(|c| c.id == id) {
                        c.pinned = !c.pinned;
                    }
                }
                svc.send(Cmd::Save);
                self.refresh(g, svc);
            }
            Hit::Act(id, Btn::Delete) => {
                let removed = {
                    let mut st = svc.lock();
                    st.data.items.iter().position(|c| c.id == id).map(|i| (i, st.data.items.remove(i)))
                };
                if let Some(r) = removed {
                    if let Some((old, _)) = self.undo.take() {
                        svc.send(Cmd::Purge(old.into_iter().map(|x| x.1).collect()));
                    }
                    self.undo = Some((vec![r], Instant::now()));
                    svc.send(Cmd::Save);
                    self.refresh(g, svc);
                }
            }
            Hit::Act(id, Btn::Action) => {
                let Some(it) = self.items.iter().find(|i| i.id == id) else {
                    return Outcome::Nothing;
                };
                if it.kind == Kind::Link {
                    let mut url = it.text.clone();
                    if !url.to_ascii_lowercase().starts_with("http") {
                        url = format!("https://{url}");
                    }
                    let low = url.to_ascii_lowercase();
                    if low.starts_with("http://") || low.starts_with("https://") {
                        unsafe {
                            ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
                        }
                        return Outcome::Collapse;
                    }
                } else if let Some(first) = it.files.iter().find(|f| std::path::Path::new(f).exists()) {
                    let args = HSTRING::from(format!("/select,\"{first}\""));
                    unsafe {
                        ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
                    }
                    return Outcome::Collapse;
                } else {
                    crate::journal::debug("clipboard", "файлов записи больше нет");
                }
            }
            Hit::StopRecord => {
                svc.lock().data.active_folder = None;
                svc.send(Cmd::Save);
                self.refresh(g, svc);
            }
            Hit::Undo => {
                if let Some((mut list, _)) = self.undo.take() {
                    list.sort_by_key(|x| x.0);
                    {
                        let mut st = svc.lock();
                        for (i, c) in list {
                            let i = i.min(st.data.items.len());
                            st.data.items.insert(i, c);
                        }
                    }
                    svc.send(Cmd::Save);
                    self.refresh(g, svc);
                }
            }
        }
        Outcome::Nothing
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        k.fill_round(g, ox, oy, W, H, 16.0, PANE, alpha);
        k.stroke_round(g, ox, oy, W, H, 16.0, PANE_BORDER, alpha);
        self.draw_folders(g, k, ox, oy, hover, alpha);
        self.draw_top(g, k, ox, oy, hover, alpha);
        self.draw_list(g, k, ox, oy, hover, alpha);
        self.draw_bottom(g, k, ox, oy, hover, alpha);
    }

    fn draw_folders(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let l = ox + IN;
        k.text(
            g,
            "ПАПКИ",
            &self.head_fmt,
            gfx::rect(l + 10.0, oy + IN + 2.0, l + COL_W, oy + IN + 16.0),
            theme::MUTED,
            alpha,
        );
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(l, oy + IN, l + COL_W, oy + H - IN), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let (rows, sep) = self.folder_rows();
        if let Some(s) = sep {
            k.fill_round(g, l + 10.0, oy + s + 6.0, COL_W - 20.0, 1.0, 0.0, SEPARATOR, alpha);
        }
        for (key, y, title, icon, count) in rows {
            let t = oy + y;
            let sel = key == self.folder;
            if sel {
                k.fill_round(g, l, t, COL_W, FROW_H, 9.0, theme::SEL_BG, alpha);
            } else if hover == Some(Hit::Folder(key)) {
                k.fill_round(g, l, t, COL_W, FROW_H, 9.0, theme::CHIP_HOVER, alpha);
            }
            let fg = if sel { theme::FG } else { theme::MUTED };
            k.icon(g, &self.icons[icon], l + 10.0, t + (FROW_H - 14.0) / 2.0, 14.0, 1.75, fg, alpha);
            let right = l + COL_W - 10.0;
            let rec = key >= 2 && self.active.as_deref() == Some(title);
            let fmt = if sel { &self.folder_sel_fmt } else { &self.folder_fmt };
            k.text(g, title, fmt, gfx::rect(l + 33.0, t, right - 30.0, t + FROW_H), fg, alpha);
            if rec {
                // сюда сейчас сохраняются копии — красная точка, как «идёт запись»
                k.circle(g, right - 3.5, t + FROW_H / 2.0, 3.5, RECORD, alpha);
            } else if count > 0 {
                k.text(
                    g,
                    &count.to_string(),
                    &self.count_fmt,
                    gfx::rect(right - 40.0, t, right, t + FROW_H),
                    theme::MUTED,
                    alpha,
                );
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    fn draw_top(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let mut y = oy + IN;
        if !self.chips.is_empty() {
            for c in &self.chips {
                let x = ox + RX + c.x;
                let on = self.ty == c.code;
                let bg = if on {
                    theme::SEL_BG
                } else if hover == Some(Hit::Type(c.code)) {
                    theme::CHIP_HOVER
                } else {
                    theme::CHIP_BG
                };
                k.fill_round(g, x, y, c.w, CHIP_H, 13.0, bg, alpha);
                let fg = if on { theme::ACCENT } else { theme::CHIP_FG };
                let mut tx = x + 11.0;
                if let Some(i) = c.icon {
                    k.icon(g, &self.icons[i], tx, y + (CHIP_H - 12.0) / 2.0, 12.0, 1.75, fg, alpha);
                    tx += 18.0;
                }
                k.text(g, c.name, &self.chip_fmt, gfx::rect(tx, y, tx + c.name_w + 2.0, y + CHIP_H), fg, alpha);
                if c.count > 0 {
                    let cx = tx + c.name_w + 6.0;
                    k.text(
                        g,
                        &c.count.to_string(),
                        &self.chip_fmt,
                        gfx::rect(cx, y, cx + 40.0, y + CHIP_H),
                        fg,
                        alpha * 0.55,
                    );
                }
            }
            y += CHIP_H + 8.0;
        }
        if let Some(f) = &self.active {
            // куда сейчас сохраняются копии
            let l = ox + RX;
            k.fill_round(g, l, y, RW, BAR_H, 10.0, theme::CHIP_BG, alpha);
            k.stroke_round(g, l, y, RW, BAR_H, 10.0, theme::CARD_BORDER, alpha);
            k.circle(g, l + 14.0, y + BAR_H / 2.0, 4.0, DANGER, alpha);
            let (bx, by, bw, bh) = self.stop_rect();
            let text = format!("Всё, что копируешь, сохраняется в «{f}»");
            k.text(g, &text, &self.bar_fmt, gfx::rect(l + 26.0, y, ox + bx - 8.0, y + BAR_H), theme::FG, alpha);
            if hover == Some(Hit::StopRecord) {
                k.fill_round(g, ox + bx, oy + by, bw, bh, 8.0, theme::CHIP_HOVER, alpha);
            }
            k.text(
                g,
                "Выключить",
                &self.small_fmt,
                gfx::rect(ox + bx, oy + by, ox + bx + bw, oy + by + bh),
                theme::FG,
                alpha,
            );
        }
    }

    fn draw_list(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let top = self.list_top();
        let (l, r) = (ox + RX, ox + RX + RW);
        let (lt, lb) = (oy + top, oy + LIST_B);
        if self.shown == 0 {
            let msg = self.empty_text();
            k.text(g, &msg, &self.empty_fmt, gfx::rect(l + 40.0, lt, r - 40.0, lb), theme::MUTED, alpha);
            return;
        }
        let (now, off) = clipboard::now();
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(l - 1.0, lt, r + 8.0, lb), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
        };
        for row in &self.rows {
            match row {
                Row::Day { y, label, w } => {
                    let ry = lt + y - self.scroll;
                    if ry > lb || ry + DAY_H < lt {
                        continue;
                    }
                    let cw = w + 24.0;
                    let cx = l + RW / 2.0;
                    let (cl, ct) = (cx - cw / 2.0, ry + 6.0);
                    let mid = ct + 11.5;
                    self.fade_line(g, l + 4.0, cl - 10.0, mid, false, alpha);
                    self.fade_line(g, cl + cw + 10.0, r - 4.0, mid, true, alpha);
                    k.fill_round(g, cl, ct, cw, 23.0, 10.0, theme::CHIP_BG, alpha);
                    k.stroke_round(g, cl, ct, cw, 23.0, 10.0, theme::CARD_BORDER, alpha);
                    k.text(g, label, &self.day_fmt, gfx::rect(cl, ct, cl + cw, ct + 23.0), theme::MUTED, alpha);
                }
                Row::Item { y, h, i } => {
                    let ry = lt + y - self.scroll;
                    if ry > lb || ry + h < lt {
                        continue;
                    }
                    self.draw_item(g, k, &self.items[*i], l, ry, *h, hover, now, off, alpha);
                }
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        // полоса прокрутки — только когда список не помещается
        let list_h = lb - lt;
        if self.content_h > list_h {
            let th = (list_h * list_h / self.content_h).max(24.0);
            let ty = lt + self.scroll / self.max_scroll() * (list_h - th);
            k.fill_round(g, r + 3.0, ty, 3.0, th, 1.5, theme::FG, alpha * 0.18);
        }
    }

    fn draw_item(&self, g: &Gfx, k: &Kit, it: &Item, l: f32, ry: f32, h: f32, hover: Option<Hit>, now: f64, off: i64, alpha: f32) {
        let hov = matches!(hover, Some(Hit::Row(id)) | Some(Hit::Act(id, _)) if id == it.id);
        k.fill_round(g, l, ry, RW, h, 12.0, if hov { CARD_HOVER } else { theme::CARD }, alpha);
        let (vx, vy) = (l + 12.0, ry + 9.0);
        match &it.visual {
            Visual::Letter(s) => {
                k.fill_round(g, vx, vy, 28.0, 28.0, 8.0, theme::PLATE, alpha);
                k.text(g, s, &self.letter_fmt, gfx::rect(vx, vy, vx + 28.0, vy + 28.0), theme::MUTED, alpha);
            }
            Visual::Icon(i) => {
                k.fill_round(g, vx, vy, 28.0, 28.0, 8.0, theme::PLATE, alpha);
                k.icon(g, &self.icons[*i], vx + 6.5, vy + 6.5, 15.0, 1.75, theme::MUTED, alpha);
            }
            Visual::Swatch(c) => {
                k.fill_round(g, vx, vy, 28.0, 28.0, 8.0, *c, alpha);
                k.stroke_round(g, vx, vy, 28.0, 28.0, 8.0, SWATCH_BORDER, alpha);
            }
            Visual::Thumb(p) => {
                let rr = D2D1_ROUNDED_RECT {
                    rect: gfx::rect(vx, vy, vx + 56.0, vy + 36.0),
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                unsafe { g.ctx.FillRoundedRectangle(&rr, k.color(g, theme::PLATE, alpha)) };
                if let Some((b, br)) = p.as_ref().and_then(|p| self.thumbs.get(p)) {
                    unsafe {
                        // как UniformToFill: короткая сторона во всю миниатюру, лишнее обрезается по центру
                        let sz = b.GetSize();
                        let s = (56.0 / sz.width).max(36.0 / sz.height);
                        let m = Matrix3x2 {
                            m11: s,
                            m12: 0.0,
                            m21: 0.0,
                            m22: s,
                            m31: vx + (56.0 - sz.width * s) / 2.0,
                            m32: vy + (36.0 - sz.height * s) / 2.0,
                        };
                        br.SetTransform(&m);
                        br.SetOpacity(alpha);
                        g.ctx.FillRoundedRectangle(&rr, br);
                    }
                }
            }
        }
        let btns = it.buttons();
        let right = l + RW - 12.0;
        let tx = vx + it.visual_w() + 12.0;
        let tr = right - 8.0 - BTN * btns.len() as f32;
        k.text(g, &it.preview, &self.preview_fmt, gfx::rect(tx, vy, tr, vy + 18.0), theme::FG, alpha);
        k.text(
            g,
            &it.meta(now, off),
            &self.meta_fmt,
            gfx::rect(tx, vy + 20.0, tr, vy + 35.0),
            theme::MUTED,
            alpha,
        );
        if !hov {
            return;
        }
        let by = ry + (h - BTN) / 2.0;
        for (j, b) in btns.iter().enumerate() {
            let bx = right - BTN * (btns.len() - j) as f32;
            if hover == Some(Hit::Act(it.id, *b)) {
                k.fill_round(g, bx, by, BTN, BTN, 8.0, theme::CHIP_HOVER, alpha);
            }
            let (icon, fg) = match b {
                Btn::Action => (if it.kind == Kind::Link { I_EXTERNAL } else { I_FOLDER }, theme::FG),
                Btn::Pin => (I_PIN, if it.pinned { theme::ACCENT } else { theme::CHIP_FG }),
                Btn::Delete => (I_CLOSE, theme::FG),
            };
            k.icon(g, &self.icons[icon], bx + 7.0, by + 7.0, 14.0, 1.75, fg, alpha);
        }
    }

    /// Тонкая линия у разделителя дня, к дальнему от подписи концу гаснет.
    fn fade_line(&self, g: &Gfx, x0: f32, x1: f32, y: f32, to_right: bool, alpha: f32) {
        if x1 <= x0 {
            return;
        }
        let c = DAY_LINE;
        let (a, b) = (g.srgb(c.0, c.1, c.2, 0.0), g.srgb(c.0, c.1, c.2, alpha));
        let (s0, s1) = if to_right { (b, a) } else { (a, b) };
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: s0 }, D2D1_GRADIENT_STOP { position: 1.0, color: s1 }];
        unsafe {
            let Ok(coll) = g.ctx.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SCRGB,
                D2D1_COLOR_SPACE_SCRGB,
                D2D1_BUFFER_PRECISION_16BPC_FLOAT,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            ) else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { x: x0, y },
                endPoint: Vector2 { x: x1, y },
            };
            if let Ok(br) = g.ctx.CreateLinearGradientBrush(&props, None, &coll) {
                g.ctx.FillRectangle(&gfx::rect(x0, y - 0.5, x1, y + 0.5), &br);
            }
        }
    }

    fn draw_bottom(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let (l, t) = (ox + RX, oy + H - IN - BOTTOM_H);
        if let (Some((list, _)), Some((bw_all, bx, bw))) = (&self.undo, self.undo_geom) {
            k.fill_round(g, l, t, bw_all, BOTTOM_H, 10.0, theme::CHIP_HOVER, alpha);
            k.text(
                g,
                &undo_text(list.len()),
                &self.bar_fmt,
                gfx::rect(l + 12.0, t, l + bx, t + BOTTOM_H),
                theme::FG,
                alpha,
            );
            if hover == Some(Hit::Undo) {
                k.fill_round(g, l + bx, t + 2.0, bw, BOTTOM_H - 4.0, 8.0, theme::SEL_BG, alpha);
            }
            k.text(
                g,
                "Отменить",
                &self.undo_btn_fmt,
                gfx::rect(l + bx, t, l + bx + bw, t + BOTTOM_H),
                theme::FG,
                alpha,
            );
            return;
        }
        k.text(
            g,
            "Клик — вставить · Shift+клик — только скопировать",
            &self.meta_fmt,
            gfx::rect(l + 2.0, t, l + RW, t + BOTTOM_H),
            theme::MUTED,
            alpha,
        );
    }

    fn empty_text(&self) -> String {
        if !self.history {
            return "История буфера выключена".into();
        }
        if let Some(t) = type_cat(self.ty).and_then(|c| TYPES.iter().find(|t| t.0 == c)) {
            return format!("Здесь пока нет: {}", t.1.to_lowercase());
        }
        match self.folder {
            ALL => "Пока пусто — скопируй что-нибудь (Ctrl+C)".into(),
            PINNED => "Закреплённых пока нет — наведи на запись и нажми булавку".into(),
            k => format!("Папка «{}» пустая.", self.folders.get(k as usize - 2).map(String::as_str).unwrap_or("")),
        }
    }
}

fn undo_text(n: usize) -> String {
    if n > 1 { format!("Удалено: {n}") } else { "Удалено".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn подписи_дней() {
        let today = 20443; // 2025-12-21, воскресенье
        assert_eq!(day_label(today, today), "Сегодня");
        assert_eq!(day_label(today - 1, today), "Вчера");
        assert_eq!(day_label(today - 2, today), "Пятница, 19 декабря");
        assert_eq!(day_label(today - 30, today), "21 ноября");
        assert_eq!(day_label(today - 400, today), "16 ноября 2024");
    }

    #[test]
    fn сколько_прошло() {
        assert_eq!(ago(1000.0, 1010.0, 0), "сейчас");
        assert_eq!(ago(0.0, 600.0, 0), "10 мин");
        assert_eq!(ago(0.0, 7300.0, 0), "2 ч");
    }
}
