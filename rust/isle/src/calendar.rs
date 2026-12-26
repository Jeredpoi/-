//! Вкладка «Календарь»: слева месяц с точками событий, справа — события выбранного дня, недели или почасовая лента дня.
//! Раскладка — как в `CalendarView.xaml` C#-версии: шапка (стрелки, месяц, «Сегодня», переключатель вида),
//! карточка месяца 318 DIP, промежуток 12, справа список — или форма события, или подключённые календари (`calform.rs`).

use std::time::Instant;

use crate::caldata::{self, Dt, Event, Occ, Store};
use crate::calform::{self, Out, Pane, Side, Twice};
use crate::calsync;
use crate::gfx::{self, Gfx};
use crate::motion;
use crate::panel::CONTENT_W;
use crate::spring::Spring;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Result, w};

const CHEV_L: &str = "M15 5.5l-6.5 6.5 6.5 6.5";
const PLUS: &str = "M12 5.5v13M5.5 12h13";
const CHEV_R: &str = "M9 5.5l6.5 6.5-6.5 6.5";
pub const CAL: &str = "M8 2.5v4M16 2.5v4M3.5 9.5h17M5.5 4.5h13a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-12a2 2 0 0 1 2-2z";

// цвета из `Styles.xaml`, которых пока нет в общей теме
const CARD_HOVER: Rgba = (0x1B as f32 / 255.0, 0x1B as f32 / 255.0, 0x20 as f32 / 255.0, 1.0);
pub const SEL_BORDER: Rgba = (1.0, 1.0, 1.0, 0x1A as f32 / 255.0);
pub const SEG_FG: Rgba = (0xB9 as f32 / 255.0, 0xB9 as f32 / 255.0, 0xC3 as f32 / 255.0, 1.0);
const NOW_LINE: Rgba = (0xF8 as f32 / 255.0, 0x71 as f32 / 255.0, 0x71 as f32 / 255.0, 1.0);
pub const WHITE: Rgba = (1.0, 1.0, 1.0, 1.0);

const MONTHS: [&str; 12] = [
    "Январь",
    "Февраль",
    "Март",
    "Апрель",
    "Май",
    "Июнь",
    "Июль",
    "Август",
    "Сентябрь",
    "Октябрь",
    "Ноябрь",
    "Декабрь",
];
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
const MONTHS_SHORT: [&str; 12] = ["янв", "февр", "мар", "апр", "мая", "июн", "июл", "авг", "сент", "окт", "нояб", "дек"];
const WEEKDAYS: [&str; 7] = ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
const WD_SHORT: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
const MODES: [&str; 3] = ["День", "Неделя", "Месяц"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Day,
    Week,
    Month,
}

/// Что под курсором на вкладке.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Prev,
    Next,
    Today,
    Mode(u8),
    /// Клетка месяца, 0…41.
    Day(u8),
    /// Элемент списка справа (карточка, заголовок дня недели, блок ленты).
    Item(u16),
    /// «Календари» и «+» в шапке.
    Feeds,
    Add,
    /// Форма события или подключённые календари.
    Side(calform::Hit),
}

/// Что сделать приложению.
pub enum Act {
    /// запомнить вид в настройках
    Mode(&'static str),
    Connect(String),
    Import,
    /// свернуть остров: открыли ссылку встречи
    Collapse,
}

// раскладка, DIP от левого верхнего угла содержимого вкладки
const HEAD_H: f32 = 38.0;
const BODY_Y: f32 = HEAD_H + 10.0;
const BODY_H: f32 = 352.0;
const MONTH_W: f32 = 318.0;
const LIST_X: f32 = MONTH_W + 12.0;
const LIST_W: f32 = CONTENT_W - LIST_X;
// сетка месяца: рамка 1 и поля 10,8
const GRID_L: f32 = 11.0;
const GRID_T: f32 = BODY_Y + 9.0;
const GRID_W: f32 = MONTH_W - 22.0;
const WD_H: f32 = 20.0;
const ROW_H: f32 = (BODY_H - 18.0 - WD_H) / 6.0;
// список: рамка 1, поля 14,12,6,10; заголовок дня 15 + отступ 8; у прокрутки справа 8
const VIEW_L: f32 = LIST_X + 15.0;
const TITLE_T: f32 = BODY_Y + 13.0;
const VIEW_T: f32 = TITLE_T + 15.0 + 8.0;
const VIEW_B: f32 = BODY_Y + BODY_H - 11.0;
const VIEW_R: f32 = LIST_X + LIST_W - 7.0;
const VIEW_W: f32 = VIEW_R - VIEW_L - 8.0;
// форма и подключённые календари — в той же карточке
const SIDE_X: f32 = LIST_X + (LIST_W - calform::W) / 2.0;
const SIDE_Y: f32 = BODY_Y + (BODY_H - calform::H) / 2.0;
// кнопки справа в шапке
const HEAD_BTN: f32 = 34.0;
const ADD_X: f32 = CONTENT_W - HEAD_BTN;
const FEEDS_X: f32 = ADD_X - 6.0 - HEAD_BTN;
/// Высота часа в ленте дня.
const HOUR: f32 = 44.0;

#[derive(Clone, Debug)]
enum Item {
    /// Заголовок дня в «Неделе»: клик — этот день в «Дне».
    Head {
        y: f32,
        day: Dt,
        text: String,
        muted: bool,
        today: bool,
    },
    Card {
        y: f32,
        h: f32,
        occ: Occ,
        compact: bool,
    },
    Empty {
        y: f32,
    },
    /// Сетка часов ленты дня.
    Hours {
        y: f32,
    },
    Block {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        occ: Occ,
    },
}

impl Item {
    /// (верх, высота) в координатах прокручиваемого списка.
    fn span(&self) -> (f32, f32) {
        match self {
            Item::Head { y, .. } => (*y, 22.0),
            Item::Card { y, h, .. } | Item::Block { y, h, .. } => (*y, *h),
            Item::Empty { y } => (*y, 140.0),
            Item::Hours { y } => (*y, 24.0 * HOUR),
        }
    }
}

struct Fonts {
    title: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    seg: IDWriteTextFormat,
    wd: IDWriteTextFormat,
    num: IDWriteTextFormat,
    num_bold: IDWriteTextFormat,
    cap: IDWriteTextFormat,
    t14: IDWriteTextFormat,
    t13: IDWriteTextFormat,
    t12: IDWriteTextFormat,
    small: IDWriteTextFormat,
    tiny: IDWriteTextFormat,
    empty: IDWriteTextFormat,
    hint: IDWriteTextFormat,
}

pub struct Calendar {
    store: Store,
    month: Dt,
    /// что показано сейчас: сменилось — сетка и список проявляются
    seen: (Dt, Dt, Mode),
    /// доля и сторона листания месяца
    turn: (f32, f32),
    fresh: f32,
    day: Dt,
    pub mode: Mode,
    use24: bool,
    shown_today: Dt,
    grid_start: Dt,
    dots: Vec<Vec<Rgba>>,
    items: Vec<Item>,
    content_h: f32,
    scroll: Spring,
    listed: Option<(Mode, Dt)>,
    wheel: i32,
    wheel_at: Option<Instant>,
    checked_at: Instant,
    f: Fonts,
    icons: [ID2D1PathGeometry; 5],
    side: Side,
    twice: Twice,
    acts: Vec<Act>,
    seg_w: [f32; 3],
    today_w: f32,
}

pub fn measure(g: &Gfx, s: &str, fmt: &IDWriteTextFormat) -> Result<f32> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    let layout = unsafe { g.dwrite.CreateTextLayout(&wide, fmt, 1000.0, 100.0)? };
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe { layout.GetMetrics(&mut m)? };
    Ok(m.widthIncludingTrailingWhitespace.ceil())
}

/// «#RRGGBB» (или «#AARRGGBB») → цвет; не разобрался — серый, как в C#.
pub fn hex_color(s: &str) -> Rgba {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).ok();
    match (h.len(), v) {
        (6, Some(v)) => ((v >> 16 & 0xff) as f32 / 255.0, (v >> 8 & 0xff) as f32 / 255.0, (v & 0xff) as f32 / 255.0, 1.0),
        (8, Some(v)) => (
            (v >> 16 & 0xff) as f32 / 255.0,
            (v >> 8 & 0xff) as f32 / 255.0,
            (v & 0xff) as f32 / 255.0,
            (v >> 24) as f32 / 255.0,
        ),
        _ => (0.5, 0.5, 0.5, 1.0),
    }
}

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    (c.0, c.1, c.2, c.3 * a)
}

pub fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// «понедельник, 21 декабря».
pub fn day_long(d: Dt) -> String {
    format!("{}, {} {}", WEEKDAYS[d.mon0() as usize], d.day(), MONTHS_GEN[d.month() as usize - 1])
}

/// «Сегодня», «завтра», «вчера» или «14 дек» (с годом, если он не текущий) — `TextTools.DayName`.
pub fn day_name(d: Dt) -> String {
    let today = caldata::today();
    match d.days() - today.days() {
        0 => "сегодня".into(),
        1 => "завтра".into(),
        -1 => "вчера".into(),
        _ if d.year() == today.year() => format!("{} {}", d.day(), MONTHS_SHORT[d.month() as usize - 1]),
        _ => format!("{} {} {}", d.day(), MONTHS_SHORT[d.month() as usize - 1], d.year()),
    }
}

/// «15 мин», «1 ч», «1 ч 30 мин» — `CalendarService.Minutes`.
pub fn minutes(m: i64) -> String {
    if m >= 60 && m % 60 == 0 {
        format!("{} ч", m / 60)
    } else if m >= 60 {
        format!("{} ч {} мин", m / 60, m % 60)
    } else {
        format!("{} мин", m.max(1))
    }
}

/// Ссылка встречи из поля «место» (если там http/https).
pub fn meet_link(loc: Option<&str>) -> Option<&str> {
    let l = loc?.trim();
    let low = l.get(..8).unwrap_or(l).to_ascii_lowercase();
    (low.starts_with("http://") || low.starts_with("https://")).then_some(l)
}

impl Calendar {
    pub fn new(g: &Gfx) -> Result<Self> {
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let semi = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let hint = g.text_format(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe { hint.SetTextAlignment(center)? };
        let f = Fonts {
            title: ui::one_line(g, 16.0, semi, center)?,
            btn: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, center)?,
            seg: ui::one_line(g, 12.0, semi, center)?,
            wd: ui::one_line(g, 10.5, semi, center)?,
            num: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_MEDIUM, center)?,
            num_bold: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_BOLD, center)?,
            cap: ui::one_line(g, 11.0, semi, lead)?,
            t14: ui::one_line(g, 14.0, semi, lead)?,
            t13: ui::one_line(g, 13.0, semi, lead)?,
            t12: ui::one_line(g, 12.0, semi, lead)?,
            small: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            tiny: ui::one_line(g, 10.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            empty: ui::one_line(g, 13.0, semi, center)?,
            hint,
        };
        let seg_w = [
            measure(g, MODES[0], &f.seg)? + 26.0,
            measure(g, MODES[1], &f.seg)? + 26.0,
            measure(g, MODES[2], &f.seg)? + 26.0,
        ];
        let today_w = measure(g, "Сегодня", &f.btn)? + 20.0;
        let icons = [
            ui::geo(g, CHEV_L)?,
            ui::geo(g, CHEV_R)?,
            ui::geo(g, CAL)?,
            ui::geo(g, crate::phoneview::LINK)?,
            ui::geo(g, PLUS)?,
        ];
        // вид и формат времени — из общих настроек C#-версии (`CalendarMode`, `Use24h`)
        let s: serde_json::Value = crate::storage::load("settings.json");
        let mode = match s.get("CalendarMode").and_then(|v| v.as_str()) {
            Some("day") => Mode::Day,
            Some("week") => Mode::Week,
            _ => Mode::Month,
        };
        let use24 = s.get("Use24h").and_then(|v| v.as_bool()).unwrap_or(true);
        let today = caldata::today();
        let mut c = Self {
            store: Store::load(),
            month: today.month_start(),
            seen: (today.month_start(), today, mode),
            turn: (1.0, 1.0),
            fresh: 1.0,
            day: today,
            mode,
            use24,
            shown_today: today,
            grid_start: today,
            dots: Vec::new(),
            items: Vec::new(),
            content_h: 0.0,
            scroll: Spring::new(0.0),
            listed: None,
            wheel: 0,
            wheel_at: None,
            checked_at: Instant::now(),
            f,
            icons,
            side: Side::new(g)?,
            twice: Twice::default(),
            acts: Vec::new(),
            seg_w,
            today_w,
        };
        c.relayout();
        Ok(c)
    }

    // ---------- состояние ----------

    /// Вкладку открыли: свежие данные, после полуночи — один раз перескок на сегодня, лента снова к «сейчас».
    pub fn shown(&mut self) {
        if self.store.changed() {
            self.store = Store::load();
        }
        let today = caldata::today();
        if self.day != today && self.shown_today != today && self.side.pane != Pane::Form {
            self.month = today.month_start();
            self.day = today;
        }
        self.shown_today = today;
        self.listed = None;
        self.relayout();
    }

    /// Раз в пару секунд, пока вкладка на экране: поменялись файлы или наступил новый день — перестроить.
    pub fn tick(&mut self) -> bool {
        let blink = self.side.tick();
        if self.checked_at.elapsed().as_secs_f32() < 2.0 {
            return blink;
        }
        self.checked_at = Instant::now();
        let mut dirty = false;
        if self.store.changed() {
            self.store = Store::load();
            dirty = true;
        }
        if self.shown_today != caldata::today() {
            dirty = true;
        }
        if dirty {
            self.relayout();
        }
        dirty || blink
    }

    pub fn animating(&self) -> bool {
        !self.scroll.settled() || self.side.animating() || self.turn.0 < 1.0 || self.fresh < 1.0
    }

    pub fn step(&mut self, dt: f64) {
        self.turn.0 = (self.turn.0 + dt as f32 / 0.24).min(1.0);
        self.fresh = (self.fresh + dt as f32 / 0.2).min(1.0);
        let now = (self.month, self.day, self.mode);
        let was = std::mem::replace(&mut self.seen, now);
        if was.0 != now.0 {
            self.turn = (0.0, if now.0 > was.0 { 1.0 } else { -1.0 });
        }
        if was != now {
            self.fresh = 0.0;
        }
        self.side.step(dt);
        self.scroll.step(dt);
        if self.scroll.settled() {
            self.scroll.snap();
        }
    }

    /// Файлы поменялись — перечитать и перестроить.
    pub fn reload(&mut self) {
        self.store = Store::load();
        self.side.refit(&self.store);
        self.relayout();
    }

    pub fn take_acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    /// Ответ потока календарей.
    pub fn synced(&mut self, d: calsync::Done) {
        self.side.done(d);
        self.reload();
    }

    fn select(&mut self, d: Dt) {
        self.day = d.date();
        if self.day.month_start() != self.month {
            self.month = self.day.month_start();
        }
        self.relayout();
    }

    fn go_today(&mut self) {
        let t = caldata::today();
        self.shown_today = t;
        self.month = t.month_start();
        self.select(t);
    }

    /// Стрелки шапки: в «Месяце» листают месяцы, в «Неделе» — недели, в «Дне» — дни.
    fn shift(&mut self, dir: i64) {
        match self.mode {
            _ if self.side.pane == Pane::Form => self.shift_month(dir),
            Mode::Day => self.select(self.day.add_days(dir)),
            Mode::Week => self.select(self.day.add_days(7 * dir)),
            Mode::Month => self.shift_month(dir),
        }
    }

    /// Другой месяц; выбранный день — сегодня, если вернулись в текущий месяц, иначе первое число.
    fn shift_month(&mut self, dir: i64) {
        let Some(m) = self.month.add_months(dir) else { return };
        self.month = m;
        let today = caldata::today();
        // форма держит свой день: листаем только сетку
        if self.side.pane != Pane::Form {
            self.day = if today.month_start() == m { today } else { m };
        }
        self.relayout();
    }

    fn week_start(&self) -> Dt {
        self.day.add_days(-self.day.mon0())
    }

    /// Пересчитать точки месяца и список справа.
    fn relayout(&mut self) {
        let start = self.month.add_days(-self.month.mon0());
        self.grid_start = start;
        let end = start.add_days(42);
        self.dots = vec![Vec::new(); 42];
        for o in self.store.between(start, end) {
            // событие на несколько дней — точка в каждом его дне
            let last = if o.end > o.start { o.end.add_secs(-1).date() } else { o.start.date() };
            let mut d = o.start.date();
            while d <= last && d < end {
                if d >= start {
                    let c = hex_color(caldata::color_of(&self.store.events[o.ev]));
                    self.dots[(d.days() - start.days()) as usize].push(c);
                }
                d = d.add_days(1);
            }
        }

        self.items.clear();
        let mut y = 0.0;
        let mut first_timed: Option<Dt> = None;
        match self.mode {
            Mode::Month => {
                let occ = self.store.on(self.day);
                if occ.is_empty() {
                    self.items.push(Item::Empty { y: 30.0 });
                    y = 30.0 + 140.0;
                }
                for o in occ {
                    y = self.push_card(y, o, false);
                }
            }
            Mode::Week => {
                let ws = self.week_start();
                let occ = self.store.between(ws, ws.add_days(7));
                let today = caldata::today();
                for i in 0..7 {
                    let d = ws.add_days(i);
                    let day_occ: Vec<Occ> = occ
                        .iter()
                        .copied()
                        .filter(|o| o.start.date() <= d && (o.end > d || o.start.date() == d))
                        .collect();
                    if i > 0 {
                        y += 10.0;
                    }
                    self.items.push(Item::Head {
                        y,
                        day: d,
                        text: cap(&day_long(d)),
                        muted: day_occ.is_empty(),
                        today: d == today,
                    });
                    y += 16.0 + 6.0;
                    for o in day_occ {
                        y = self.push_card(y, o, true);
                    }
                }
            }
            Mode::Day => {
                let day = self.day;
                let occ = self.store.on(day);
                let top_cards: Vec<Occ> = occ
                    .iter()
                    .copied()
                    .filter(|o| self.store.events[o.ev].all_day || o.start.date() < day)
                    .collect();
                for o in top_cards {
                    y = self.push_card(y, o, true);
                }
                y += 8.0;
                let top = y;
                self.items.push(Item::Hours { y: top });
                let timed: Vec<Occ> = occ
                    .iter()
                    .copied()
                    .filter(|o| !self.store.events[o.ev].all_day && o.start.date() == day)
                    .collect();
                first_timed = timed.first().map(|o| o.start);
                // пересекающиеся события — рядом, в своих колонках
                let mut cols: Vec<Dt> = Vec::new();
                let mut col_of = Vec::new();
                for o in &timed {
                    let c = match cols.iter().position(|end| *end <= o.start) {
                        Some(c) => {
                            cols[c] = o.end;
                            c
                        }
                        None => {
                            cols.push(o.end);
                            cols.len() - 1
                        }
                    };
                    col_of.push(c);
                }
                let w = (VIEW_W - 44.0).max(50.0);
                let n = cols.len().max(1) as f32;
                for (o, c) in timed.into_iter().zip(col_of) {
                    let t = o.start.hours() as f32 * HOUR;
                    let b = if o.end.date() > day { 24.0 } else { o.end.hours() as f32 } * HOUR;
                    self.items.push(Item::Block {
                        x: 44.0 + c as f32 * (w / n),
                        y: top + t + 1.0,
                        w: (w / n - 4.0).max(20.0),
                        h: (b - t - 2.0).max(22.0),
                        occ: o,
                    });
                }
                y = top + 24.0 * HOUR + 8.0;
            }
        }
        self.content_h = y;

        // прокрутку сбрасываем, только когда показываем другой день или вид
        let key = (self.mode, if self.mode == Mode::Week { self.week_start() } else { self.day });
        let max = self.max_scroll() as f64;
        if self.listed != Some(key) {
            self.listed = Some(key);
            let to = if self.mode == Mode::Day {
                // к ближайшему событию или на час раньше «сейчас»
                let now = caldata::now();
                let h = match first_timed {
                    Some(s) => s.hours(),
                    None if self.day == now.date() => now.hours(),
                    None => 8.0,
                };
                ((h - 1.0) * HOUR as f64).max(0.0)
            } else {
                0.0
            };
            self.scroll = Spring::new(to.min(max));
        } else if self.scroll.target > max {
            self.scroll = Spring::new(max);
        }
    }

    fn push_card(&mut self, y: f32, o: Occ, compact: bool) -> f32 {
        let has_loc = self.store.events[o.ev].location.as_deref().is_some_and(|l| !l.trim().is_empty());
        let h = if compact {
            45.0
        } else if has_loc {
            68.0
        } else {
            53.0
        };
        self.items.push(Item::Card { y, h, occ: o, compact });
        y + h + 6.0
    }

    fn max_scroll(&self) -> f32 {
        (self.content_h - (VIEW_B - VIEW_T)).max(0.0)
    }

    fn time(&self, t: Dt) -> String {
        let (h, m) = t.hm();
        if self.use24 {
            format!("{h:02}:{m:02}")
        } else {
            let h12 = if h % 12 == 0 { 12 } else { h % 12 };
            format!("{h12}:{m:02} {}", if h < 12 { "AM" } else { "PM" })
        }
    }

    /// «18:00–19:00», «22:00 – завтра, 02:00» или «Весь день», плюс «идёт сейчас» / «через 5 мин» и значок повтора.
    fn time_line(&self, o: &Occ) -> String {
        let e = &self.store.events[o.ev];
        let mut s = if e.all_day {
            "Весь день".to_string()
        } else if o.end.date() == o.start.date() {
            format!("{}–{}", self.time(o.start), self.time(o.end))
        } else {
            format!("{} – {}, {}", self.time(o.start), day_name(o.end), self.time(o.end))
        };
        if !e.all_day {
            let now = caldata::now();
            if now >= o.start && now < o.end {
                s += " · идёт сейчас";
            } else if now < o.start && o.start.0 - now.0 <= 3600 {
                s += &format!(" · через {}", minutes((o.start.0 - now.0 + 59) / 60));
            }
        }
        if e.rule.is_some() {
            s += "  ↻";
        }
        s
    }

    fn title_of(&self, o: &Occ) -> &str {
        let t = &self.store.events[o.ev].title;
        if t.trim().is_empty() { "(без названия)" } else { t }
    }

    /// Ссылку встречи открывает только событие из подключённого календаря (свои по клику правятся).
    fn link_of(&self, o: &Occ) -> Option<&str> {
        let e = &self.store.events[o.ev];
        if e.local() { None } else { meet_link(e.location.as_deref()) }
    }

    /// По клику что-то откроется: своё — форма, чужое — ссылка встречи.
    fn opens(&self, o: &Occ) -> bool {
        self.store.events[o.ev].local() || self.link_of(o).is_some()
    }

    // ---------- ввод ----------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if y < HEAD_H {
            if (4.0..34.0).contains(&y) {
                if (0.0..30.0).contains(&x) {
                    return Some(Hit::Prev);
                }
                if (180.0..210.0).contains(&x) {
                    return Some(Hit::Next);
                }
                if self.today_visible() && (216.0..216.0 + self.today_w).contains(&x) {
                    return Some(Hit::Today);
                }
            }
            for (h, bx) in [(Hit::Feeds, FEEDS_X), (Hit::Add, ADD_X)] {
                if (bx..bx + HEAD_BTN).contains(&x) && (2.0..2.0 + HEAD_BTN).contains(&y) {
                    return Some(h);
                }
            }
            let mut sx = self.seg_x();
            for (i, w) in self.seg_w.iter().enumerate() {
                if (sx..sx + w).contains(&x) && (3.0..35.0).contains(&y) {
                    return Some(Hit::Mode(i as u8));
                }
                sx += w + 4.0;
            }
            return None;
        }
        let cw = GRID_W / 7.0;
        let gy = GRID_T + WD_H;
        if (GRID_L..GRID_L + GRID_W).contains(&x) && (gy..gy + 6.0 * ROW_H).contains(&y) {
            let c = ((x - GRID_L) / cw) as u8;
            let r = ((y - gy) / ROW_H) as u8;
            return Some(Hit::Day(r.min(5) * 7 + c.min(6)));
        }
        if self.side.pane != Pane::List {
            return self.side.hit(x - SIDE_X, y - SIDE_Y, &self.store).map(Hit::Side);
        }
        if (VIEW_L..VIEW_L + VIEW_W).contains(&x) && (VIEW_T..VIEW_B).contains(&y) {
            let cy = y - VIEW_T + self.scroll.x as f32;
            for (i, it) in self.items.iter().enumerate() {
                let (t, h) = it.span();
                if !(t..t + h).contains(&cy) {
                    continue;
                }
                match it {
                    Item::Head { .. } | Item::Card { .. } => return Some(Hit::Item(i as u16)),
                    Item::Block { x: bx, w, .. } if (VIEW_L + bx..VIEW_L + bx + w).contains(&x) => {
                        return Some(Hit::Item(i as u16));
                    }
                    _ => {}
                }
            }
        }
        None
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool) {
        match h {
            Hit::Prev => self.shift(-1),
            Hit::Next => self.shift(1),
            Hit::Today if self.side.pane == Pane::Form => self.form_day(caldata::today()),
            Hit::Today => self.go_today(),
            Hit::Mode(i) => {
                let i = i.min(2) as usize;
                self.mode = [Mode::Day, Mode::Week, Mode::Month][i];
                self.acts.push(Act::Mode(["day", "week", "month"][i]));
                self.side.close();
                self.relayout();
            }
            Hit::Day(i) => {
                let d = self.grid_start.add_days(i as i64);
                match self.side.pane {
                    Pane::Form => self.form_day(d),
                    p => {
                        if p == Pane::Feeds {
                            self.side.close();
                        }
                        self.select(d);
                        if self.twice.hit(d) {
                            self.side.open_form(None, d);
                        }
                    }
                }
            }
            Hit::Add => self.side.open_form(None, self.day),
            Hit::Feeds if self.side.pane == Pane::Feeds => self.side.close(),
            Hit::Feeds => self.side.open_feeds(),
            Hit::Side(h) => {
                let out = self.side.press(h, x - SIDE_X, y - SIDE_Y, shift, &self.store);
                self.follow(out);
            }
            Hit::Item(i) => match self.items.get(i as usize).cloned() {
                Some(Item::Head { day, .. }) => {
                    self.mode = Mode::Day;
                    self.select(day);
                }
                Some(Item::Card { occ, .. } | Item::Block { occ, .. }) => self.open(&occ),
                _ => {}
            },
        }
    }

    /// Клик по событию: своё — в форму, из подключённого календаря — ссылка встречи.
    fn open(&mut self, o: &Occ) {
        let e: &Event = &self.store.events[o.ev];
        if e.local() {
            let e = e.clone();
            // в форме у повтора — дата первого события серии, месяц слева показывает её
            let d = e.start;
            self.side.open_form(Some(e), d);
            self.select(d);
        } else if let Some(url) = self.link_of(o) {
            let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
            if r.0 as isize > 32 {
                self.acts.push(Act::Collapse);
            } else {
                crate::journal::debug("calendar", &format!("ссылка встречи не открылась: код {}", r.0 as isize));
            }
        }
    }

    /// Другой день в форме.
    fn form_day(&mut self, d: Dt) {
        self.side.date = d;
        self.select(d);
    }

    fn follow(&mut self, out: Out) {
        match out {
            Out::None | Out::Close => {}
            Out::Day(d) => self.select(d),
            Out::Saved(d) => {
                self.reload();
                self.select(d);
            }
            Out::Connect(url) => self.acts.push(Act::Connect(url)),
            Out::Import => self.acts.push(Act::Import),
            Out::Changed => self.reload(),
        }
    }

    pub fn right(&mut self, h: Hit, hwnd: HWND) {
        if let Hit::Side(h) = h {
            self.side.right(h, hwnd);
        }
    }

    pub fn char(&mut self, c: char) -> bool {
        self.side.pane != Pane::List && self.side.char(c)
    }

    /// Клавиша полю ввода формы. `true` — обработана.
    pub fn type_key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        let Some(out) = self.side.key(vk, ctrl, shift, hwnd, &self.store) else {
            return false;
        };
        self.follow(out);
        true
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        self.side.drag(x - SIDE_X, y - SIDE_Y, &self.store)
    }

    pub fn dragging(&self) -> bool {
        self.side.dragging()
    }

    pub fn up(&mut self) {
        self.side.up();
    }

    /// Esc: из формы и «Календарей» — к списку.
    pub fn escape(&mut self) -> bool {
        let was = self.side.pane != Pane::List;
        self.side.close();
        was
    }

    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::Feeds => "Календари: Google, Outlook, Apple, файл .ics".into(),
            Hit::Add => "Новое событие — или двойной клик по дню".into(),
            Hit::Side(h) => self.side.tip(h).into(),
            Hit::Item(i) => match self.items.get(i as usize) {
                Some(Item::Card { occ, .. } | Item::Block { occ, .. }) => self.source_tip(occ),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }

    /// Из какого календаря событие.
    fn source_tip(&self, o: &Occ) -> String {
        let e = &self.store.events[o.ev];
        if e.local() {
            return String::new();
        }
        let name = |id: &str| self.store.feeds.iter().find(|f| f.id.as_deref() == Some(id))?.name.clone();
        let name = name(&e.source).unwrap_or_else(|| "?".into());
        if self.link_of(o).is_some() {
            format!("Клик — открыть ссылку встречи · из календаря «{name}»")
        } else {
            format!("Из календаря «{name}» — изменить можно там")
        }
    }

    /// Колёсико: над месяцем — листать месяцы (вниз — следующий), над списком — прокрутка.
    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        if (0.0..MONTH_W).contains(&x) && (BODY_Y..BODY_Y + BODY_H).contains(&y) {
            // тачпад шлёт много мелких шагов — копим до одного «щелчка», и не чаще раза в 120 мс
            self.wheel += delta;
            if self.wheel.abs() < 120 || self.wheel_at.is_some_and(|t| t.elapsed().as_millis() < 120) {
                return false;
            }
            let dir = if self.wheel < 0 { 1 } else { -1 };
            self.wheel = 0;
            self.wheel_at = Some(Instant::now());
            match self.mode {
                Mode::Month => self.shift_month(dir),
                // в «Дне» и «Неделе» выбранный день остаётся
                _ => {
                    if let Some(m) = self.month.add_months(dir) {
                        self.month = m;
                        self.relayout();
                    }
                }
            }
            return true;
        }
        if (LIST_X..CONTENT_W).contains(&x) && (BODY_Y..BODY_Y + BODY_H).contains(&y) {
            if self.side.pane != Pane::List {
                return self.side.wheel(x - SIDE_X, y - SIDE_Y, delta, &self.store);
            }
            let max = self.max_scroll() as f64;
            if max <= 0.0 {
                return false;
            }
            let to = (self.scroll.target - delta as f64 / 120.0 * 48.0).clamp(0.0, max);
            if to == self.scroll.target {
                return false;
            }
            self.scroll.retarget(to, 600.0, 1.0, 1.0);
            return true;
        }
        false
    }

    /// Клавиши: стрелки — день/неделя, PgUp/PgDn — месяц, T — сегодня.
    pub fn key(&mut self, vk: u16) -> bool {
        if self.side.pane != Pane::List {
            return false;
        }
        match vk {
            0x25 => self.select(self.day.add_days(-1)),
            0x27 => self.select(self.day.add_days(1)),
            0x26 => self.select(self.day.add_days(-7)),
            0x28 => self.select(self.day.add_days(7)),
            0x21 => {
                if let Some(d) = self.day.add_months(-1) {
                    self.select(d)
                }
            }
            0x22 => {
                if let Some(d) = self.day.add_months(1) {
                    self.select(d)
                }
            }
            0x54 => self.go_today(),
            _ => return false,
        }
        true
    }

    fn today_visible(&self) -> bool {
        let t = caldata::today();
        !(self.day == t && self.month == t.month_start())
    }

    fn seg_x(&self) -> f32 {
        let w: f32 = self.seg_w.iter().sum::<f32>() + 8.0 + 6.0;
        FEEDS_X - 8.0 - w + 3.0
    }

    // ---------- отрисовка ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let a = alpha;
        let r = |l: f32, t: f32, w: f32, h: f32| gfx::rect(ox + l, oy + t, ox + l + w, oy + t + h);

        // шапка: стрелки и месяц
        for (h, x, ic) in [(Hit::Prev, 0.0, 0), (Hit::Next, 180.0, 1)] {
            if hover == Some(h) {
                k.fill_round(g, ox + x, oy + 4.0, 30.0, 30.0, 12.0, CARD_HOVER, a);
            }
            k.icon(g, &self.icons[ic], ox + x + 7.5, oy + 11.5, 15.0, 1.75, theme::FG, a);
        }
        let title = format!("{} {}", MONTHS[self.month.month() as usize - 1], self.month.year());
        k.text(g, &title, &self.f.title, r(30.0, 0.0, 150.0, HEAD_H), theme::FG, a);
        if self.today_visible() {
            if hover == Some(Hit::Today) {
                k.fill_round(g, ox + 216.0, oy + 5.0, self.today_w, 28.0, 12.0, CARD_HOVER, a);
            }
            k.text(g, "Сегодня", &self.f.btn, r(216.0, 5.0, self.today_w, 28.0), theme::FG, a);
        }

        // подключённые календари и новое событие
        let on = self.side.pane == Pane::Feeds;
        let bg = if on {
            theme::SEL_BG
        } else if hover == Some(Hit::Feeds) {
            theme::CHIP_HOVER
        } else {
            theme::CHIP_BG
        };
        k.fill_round(g, ox + FEEDS_X, oy + 2.0, HEAD_BTN, HEAD_BTN, 12.0, bg, a);
        k.icon(g, &self.icons[3], ox + FEEDS_X + 9.0, oy + 11.0, 16.0, 1.75, theme::FG, a);
        let ha = if hover == Some(Hit::Add) { 0.88 } else { 1.0 };
        k.fill_round(g, ox + ADD_X, oy + 2.0, HEAD_BTN, HEAD_BTN, 12.0, theme::accent(), a * ha);
        k.icon(g, &self.icons[4], ox + ADD_X + 9.0, oy + 11.0, 16.0, 2.0, theme::BG, a);

        // переключатель вида
        let sx0 = self.seg_x();
        let cont_w = self.seg_w.iter().sum::<f32>() + 8.0 + 6.0;
        k.fill_round(g, ox + sx0 - 3.0, oy, cont_w, HEAD_H, 12.0, theme::CHIP_BG, a);
        let mut sx = sx0;
        for i in 0..3 {
            let on = self.mode == [Mode::Day, Mode::Week, Mode::Month][i];
            let bg = if on {
                theme::SEL_BG
            } else if hover == Some(Hit::Mode(i as u8)) {
                theme::CHIP_HOVER
            } else {
                theme::CHIP_BG
            };
            k.fill_round(g, ox + sx, oy + 3.0, self.seg_w[i], 32.0, 10.0, bg, a);
            k.stroke_round(
                g,
                ox + sx,
                oy + 3.0,
                self.seg_w[i],
                32.0,
                10.0,
                if on { SEL_BORDER } else { theme::CARD_BORDER },
                a,
            );
            k.text(g, MODES[i], &self.f.seg, r(sx, 3.0, self.seg_w[i], 32.0), if on { WHITE } else { SEG_FG }, a);
            sx += self.seg_w[i] + 4.0;
        }

        self.draw_month(g, k, ox, oy, hover, a);
        self.draw_list(g, k, ox, oy, hover, a);
    }

    fn draw_month(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        k.fill_round(g, ox, oy + BODY_Y, MONTH_W, BODY_H, 16.0, theme::CARD, a);
        k.stroke_round(g, ox, oy + BODY_Y, MONTH_W, BODY_H, 16.0, theme::CARD_BORDER, a);
        let cw = GRID_W / 7.0;
        for (i, wd) in WD_SHORT.iter().enumerate() {
            let x = ox + GRID_L + i as f32 * cw;
            k.text(g, wd, &self.f.wd, gfx::rect(x, oy + GRID_T, x + cw, oy + GRID_T + 14.0), theme::MUTED, a);
        }
        // листаем — новый месяц въезжает с той стороны, куда пошли
        let p = motion::out(self.turn.0);
        let (a, ox) = (a * p, ox + 10.0 * self.turn.1 * (1.0 - p));
        let today = caldata::today();
        let gy = oy + GRID_T + WD_H;
        for i in 0..42usize {
            let d = self.grid_start.add_days(i as i64);
            let (in_month, sel, is_today) = (d.month_start() == self.month, d == self.day, d == today);
            let x = ox + GRID_L + (i % 7) as f32 * cw;
            let y = gy + (i / 7) as f32 * ROW_H;
            if sel {
                k.fill_round(g, x + 1.5, y + 1.5, cw - 3.0, ROW_H - 3.0, 10.0, theme::SEL_BG, a);
            } else if hover == Some(Hit::Day(i as u8)) {
                k.fill_round(g, x + 1.5, y + 1.5, cw - 3.0, ROW_H - 3.0, 10.0, theme::CHIP_HOVER, a);
            }
            // число и точки — блоком по центру клетки: 17 + 2 + 6
            let top = y + (ROW_H - 25.0) / 2.0;
            let fmt = if is_today || sel { &self.f.num_bold } else { &self.f.num };
            let fg = if is_today && !sel { theme::accent() } else { theme::FG };
            let na = if in_month { 1.0 } else { 0.35 };
            k.text(g, &d.day().to_string(), fmt, gfx::rect(x, top, x + cw, top + 17.0), fg, a * na);
            let dots = &self.dots[i];
            let n = dots.len().min(3);
            if n > 0 {
                let da = if in_month { 1.0 } else { 0.4 };
                let total = n as f32 * 6.5;
                let mut dx = x + (cw - total) / 2.0 + 1.0 + 2.25;
                for c in dots.iter().take(3) {
                    k.circle(g, dx, top + 19.0 + 2.25, 2.25, *c, a * da);
                    dx += 6.5;
                }
            }
        }
    }

    fn draw_list(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        k.fill_round(g, ox + LIST_X, oy + BODY_Y, LIST_W, BODY_H, 16.0, theme::CARD, a);
        k.stroke_round(g, ox + LIST_X, oy + BODY_Y, LIST_W, BODY_H, 16.0, theme::CARD_BORDER, a);
        let (ea, dy) = self.side.enter();
        let (a, oy) = (a * ea, oy + dy);
        if self.side.shown() != Pane::List {
            let h = match hover {
                Some(Hit::Side(h)) => Some(h),
                _ => None,
            };
            return self.side.draw(g, k, ox + SIDE_X, oy + SIDE_Y, h, &self.store, a);
        }
        // другой день — список проявляется
        let q = motion::out(self.fresh);
        let (a, oy) = (a * q, oy + 8.0 * (1.0 - q));
        let head = match self.mode {
            Mode::Week => {
                let ws = self.week_start();
                let we = ws.add_days(6);
                format!(
                    "Неделя · {} {} – {} {}",
                    ws.day(),
                    MONTHS_GEN[ws.month() as usize - 1],
                    we.day(),
                    MONTHS_GEN[we.month() as usize - 1]
                )
            }
            _ => day_long(self.day),
        };
        let tr = gfx::rect(ox + VIEW_L + 2.0, oy + TITLE_T, ox + VIEW_R, oy + TITLE_T + 15.0);
        k.text(g, &head.to_uppercase(), &self.f.cap, tr, theme::MUTED, a);

        let clip = gfx::rect(ox + VIEW_L - 2.0, oy + VIEW_T, ox + VIEW_R, oy + VIEW_B);
        let view = ui::view(g, clip, self.scroll.x as f32, self.max_scroll());
        let sy = self.scroll.x as f32;
        let base = oy + VIEW_T - sy;
        let x0 = ox + VIEW_L;
        // другой день и другой вид — другой список: в нём всё сразу на местах
        let list = motion::key(("events", self.mode as u8, day_long(self.day)));
        for (i, it) in self.items.iter().enumerate() {
            let (t, h) = it.span();
            let mut a = a;
            let mut base = base;
            if let Item::Card { occ, .. } = it {
                let id = motion::key((self.store.events.get(occ.ev).map(|e| &e.title), occ.start.0, occ.end.0));
                let (_, y, seen) = k.flow.at(list, id, (0.0, t), 260.0);
                base += y - t;
                a *= seen;
            }
            if t + h < sy - 20.0 || t > sy + (VIEW_B - VIEW_T) + 20.0 {
                continue;
            }
            let hov = hover == Some(Hit::Item(i as u16));
            match it {
                Item::Head { y, text, muted, today, .. } => {
                    let fg = if *today {
                        theme::accent()
                    } else if *muted {
                        theme::MUTED
                    } else {
                        theme::FG
                    };
                    let r = gfx::rect(x0 + 2.0, base + y, x0 + VIEW_W, base + y + 16.0);
                    k.text(g, text, &self.f.t12, r, fg, a * if hov { 0.8 } else { 1.0 });
                }
                Item::Card { y, h, occ, compact } => self.draw_card(g, k, x0, base + y, *h, occ, *compact, hov, a),
                Item::Empty { y } => self.draw_empty(g, k, x0, base + y, a),
                Item::Hours { y } => self.draw_hours(g, k, x0, base + y, a),
                Item::Block { x, y, w, h, occ } => self.draw_block(g, k, gfx::rect(x0 + x, base + y, x0 + x + w, base + y + h), occ, hov, a),
            }
        }
        // красная линия «сейчас» — поверх блоков ленты сегодняшнего дня
        let now = caldata::now();
        if self.mode == Mode::Day
            && self.day == now.date()
            && let Some(Item::Hours { y }) = self.items.iter().find(|i| matches!(i, Item::Hours { .. }))
        {
            let ny = base + y + now.hours() as f32 * HOUR;
            k.fill_round(g, x0 + 40.0, ny, (VIEW_W - 44.0).max(50.0), 2.0, 1.0, NOW_LINE, a);
        }
        drop(view);

        // тонкая полоса прокрутки, когда список длиннее окна
        let max = self.max_scroll();
        if max > 0.0 {
            let vh = VIEW_B - VIEW_T;
            let th = (vh * vh / self.content_h).max(24.0);
            let ty = oy + VIEW_T + (vh - th) * (sy / max).clamp(0.0, 1.0);
            k.fill_round(g, ox + VIEW_R - 5.0, ty, 4.0, th, 2.0, (1.0, 1.0, 1.0, 0.16), a);
        }
    }

    /// Карточка события: цветная полоска, время, название, место.
    fn draw_card(&self, g: &Gfx, k: &Kit, x: f32, y: f32, h: f32, o: &Occ, compact: bool, hov: bool, a: f32) {
        let e = &self.store.events[o.ev];
        let bg = if hov && self.opens(o) { theme::CHIP_HOVER } else { theme::PLATE };
        k.fill_round(g, x, y, VIEW_W, h, 12.0, bg, a);
        let pad = if compact { 6.0 } else { 9.0 };
        let color = hex_color(caldata::color_of(e));
        k.fill_round(g, x + 12.0, y + pad + 1.0, 3.0, h - 2.0 * pad - 2.0, 1.5, color, a);
        let (l, r) = (x + 25.0, x + VIEW_W - 12.0);
        let mut ty = y + pad;
        k.text(g, &self.time_line(o), &self.f.cap, gfx::rect(l, ty, r, ty + 15.0), theme::MUTED, a);
        ty += 16.0;
        let (fmt, th) = if compact { (&self.f.t13, 17.0) } else { (&self.f.t14, 19.0) };
        k.text(g, self.title_of(o), fmt, gfx::rect(l, ty, r, ty + th), theme::FG, a);
        ty += th;
        if !compact && let Some(loc) = e.location.as_deref().filter(|l| !l.trim().is_empty()) {
            k.text(g, loc, &self.f.small, gfx::rect(l, ty, r, ty + 15.0), theme::MUTED, a);
        }
    }

    /// Свободный день: значок и подсказка.
    fn draw_empty(&self, g: &Gfx, k: &Kit, x: f32, y: f32, a: f32) {
        let cx = x + VIEW_W / 2.0;
        k.fill_round(g, cx - 23.0, y, 46.0, 46.0, 14.0, theme::PLATE, a);
        k.icon(g, &self.icons[2], cx - 10.0, y + 13.0, 20.0, 1.75, theme::MUTED, a);
        let text = if self.day == caldata::today() {
            "Сегодня ничего не запланировано"
        } else {
            "В этот день ничего нет"
        };
        k.text(g, text, &self.f.empty, gfx::rect(x, y + 58.0, x + VIEW_W, y + 76.0), theme::FG, a);
        let hint = if self.store.feeds.is_empty() {
            "Добавь событие или подключи Google, Outlook, Apple — кнопка со звеньями сверху"
        } else {
            "Двойной клик по дню — новое событие"
        };
        k.text(g, hint, &self.f.hint, gfx::rect(cx - 150.0, y + 80.0, cx + 150.0, y + 112.0), theme::MUTED, a);
    }

    /// Сетка часов ленты дня и красная линия «сейчас».
    fn draw_hours(&self, g: &Gfx, k: &Kit, x: f32, y: f32, a: f32) {
        let w = (VIEW_W - 44.0).max(50.0);
        for h in 0..24 {
            let hy = y + h as f32 * HOUR;
            k.text(
                g,
                &format!("{h:02}:00"),
                &self.f.tiny,
                gfx::rect(x, hy - 6.0, x + 40.0, hy + 7.0),
                theme::MUTED,
                a,
            );
            k.fill_round(g, x + 40.0, hy, w, 1.0, 0.0, with_alpha(theme::CARD_BORDER, 0.5), a);
        }
    }

    fn draw_block(&self, g: &Gfx, k: &Kit, r: D2D_RECT_F, o: &Occ, hov: bool, a: f32) {
        let c = hex_color(caldata::color_of(&self.store.events[o.ev]));
        let fill = if hov && self.opens(o) { 0x66 } else { 0x40 };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        k.fill_round(g, r.left, r.top, w, h, 8.0, with_alpha(c, fill as f32 / 255.0), a);
        // левая кромка цвета календаря, 2 DIP, со скруглением как у блока
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(r.left, r.top, r.left + 2.0, r.bottom), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        k.fill_round(g, r.left, r.top, w, h, 8.0, c, a);
        unsafe {
            g.ctx.PopAxisAlignedClip();
            g.ctx.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let (l, rr) = (r.left + 10.0, r.right - 8.0);
        // низкому блоку (короче 45 минут) вторая строка не по росту — чуть теснее, а совсем низкому и вовсе только название
        let up = ((h - 34.0) / 2.0).clamp(1.0, 4.0);
        let t = if h < 28.0 { r.top + ((h - 16.0) / 2.0).max(0.0) } else { r.top + up };
        k.text(g, self.title_of(o), &self.f.t12, gfx::rect(l, t, rr, t + 16.0), theme::FG, a);
        if h >= 28.0 {
            let time = self.time_line_short(o);
            k.text(g, &time, &self.f.tiny, gfx::rect(l, t + 15.0, rr, t + 28.0), theme::MUTED, a);
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    /// Время в блоке ленты — без «идёт сейчас» и значка повтора (как `TimeText` в C#).
    fn time_line_short(&self, o: &Occ) -> String {
        if o.end.date() == o.start.date() {
            format!("{}–{}", self.time(o.start), self.time(o.end))
        } else {
            format!("{} – {}, {}", self.time(o.start), day_name(o.end), self.time(o.end))
        }
    }
}
