//! Правая карточка «Календаря», когда в ней не список: форма своего события и подключённые календари.
//! Координаты — от левого верхнего угла содержимого карточки (внутри полей).

use std::time::Instant;

use crate::caldata::{self, Dt, Event, Freq, Rule, Store};
use crate::calendar::{SEG_FG, SEL_BORDER, WHITE, cap, day_long, day_name, hex_color, measure};
use crate::calsync;
use crate::edit::{Edit, Field};
use crate::gfx::{self, Gfx};
use crate::motion;
use crate::spring::Spring;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    List,
    Form,
    Feeds,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Title,
    From,
    To,
    Place,
    DayPrev,
    DayNext,
    All,
    Remind(u8),
    Repeat(u8),
    Delete,
    Cancel,
    Save,
    Import,
    Close,
    /// × у подключённого календаря
    Drop(u8),
    Url,
    Connect,
    Help(u8),
}

impl Hit {
    pub fn is_text(self) -> bool {
        matches!(self, Hit::Title | Hit::From | Hit::To | Hit::Place | Hit::Url)
    }
}

/// Чем кончилось нажатие.
#[derive(Debug)]
pub enum Out {
    None,
    /// вернуться к списку
    Close,
    /// в форме другой день
    Day(Dt),
    /// событие записано или удалено — показать этот день
    Saved(Dt),
    Connect(String),
    Import,
    /// список календарей поменялся
    Changed,
}

// размеры содержимого карточки, DIP
pub const W: f32 = 510.0;
pub const H: f32 = 328.0;
const TIME_W: f32 = 72.0;
const TO_X: f32 = W - TIME_W;
const FROM_X: f32 = TO_X - 20.0 - TIME_W;
const DATE_W: f32 = FROM_X - 8.0;
const ROW2: f32 = 46.0;
const ROW3: f32 = 88.0;
const REMIND_Y: f32 = 156.0;
const REPEAT_Y: f32 = 216.0;
const CHIP_H: f32 = 28.0;
const FOOT_Y: f32 = H - 32.0;
const FOOT_H: f32 = 32.0;
const GAP: f32 = 6.0;
/// Верх прокручиваемой части «Календарей».
const FEEDS_T: f32 = 38.0;
const FEED_H: f32 = 44.0;
const URL_H: f32 = 34.0;

const REMIND: [(&str, Option<i64>); 6] = [
    ("Нет", None),
    ("5 мин", Some(5)),
    ("10 мин", Some(10)),
    ("30 мин", Some(30)),
    ("1 ч", Some(60)),
    ("За день", Some(1440)),
];
const REPEAT: [(&str, Option<Freq>); 5] = [
    ("Нет", None),
    ("Каждый день", Some(Freq::Daily)),
    ("Каждую неделю", Some(Freq::Weekly)),
    ("Каждый месяц", Some(Freq::Monthly)),
    ("Каждый год", Some(Freq::Yearly)),
];
const HELP: [(&str, &str); 3] = [
    ("Google", "Настройки календаря → «Интеграция календаря» → «Секретный адрес в формате iCal»"),
    ("Outlook", "Параметры → Календарь → «Общие календари» → «Опубликовать календарь» → ссылка ICS"),
    (
        "Apple",
        "«Календарь» на iPhone или iCloud.com → «Поделиться» → «Публичный календарь» → скопировать ссылку",
    ),
];
const FOOT: [&str; 5] = ["Удалить", "Точно удалить?", "Отмена", "Сохранить", "Удалить всю серию?"];
const HEAD: [&str; 2] = ["Импорт .ics", "Подключить"];

const CROSS: &str = "M7 7l10 10M17 7L7 17";
const CHEV_L: &str = "M15 5.5l-6.5 6.5 6.5 6.5";
const CHEV_R: &str = "M9 5.5l6.5 6.5-6.5 6.5";

/// Поля формы по порядку Tab.
const TITLE: usize = 0;
const FROM: usize = 1;
const TO: usize = 2;
const PLACE: usize = 3;

struct Fonts {
    head: IDWriteTextFormat,
    chip: IDWriteTextFormat,
    label: IDWriteTextFormat,
    name: IDWriteTextFormat,
    date: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    wrap: IDWriteTextFormat,
}

/// Набранное, но не сохранённое событие: форму закрыли по Esc или ушли на другой вид.
struct Draft {
    title: String,
    place: String,
    start: i64,
    dur: i64,
    all: bool,
    remind: Option<i64>,
    repeat: Option<Freq>,
}

pub struct Side {
    draft: Option<Draft>,
    pub pane: Pane,
    /// закрытая форма ещё гаснет: какая и насколько видна
    gone: (Pane, f32),
    /// появление карточки, 0…1
    open: f32,
    f: Fonts,
    icons: [ID2D1PathGeometry; 3],
    remind_w: [f32; 6],
    repeat_w: [f32; 5],
    help_w: [f32; 3],
    foot_w: [f32; 5],
    head_w: [f32; 2],
    all_w: f32,

    // форма
    /// что правим; `None` — новое событие
    old: Option<Event>,
    fields: [Edit; 4],
    focus: usize,
    pub date: Dt,
    start: i64,
    /// длительность, минут: конец едет за началом
    dur: i64,
    all: bool,
    remind: Option<i64>,
    repeat: Option<Freq>,
    sure: bool,
    error: String,

    // подключённые календари
    url: Edit,
    said: (String, bool),
    busy: bool,
    help: u8,
    scroll: Spring,
}

/// «18:00», «9:30», «9.30», «18» → минуты от полуночи.
fn try_time(s: &str) -> Option<i64> {
    let s = s.trim().replace(['.', '-'], ":");
    let (h, m) = s.split_once(':').unwrap_or((&s, "00"));
    let num = |t: &str, max: i64| -> Option<i64> {
        let digits = (1..=2).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit());
        t.parse().ok().filter(|v| digits && *v < max)
    };
    if m.len() != 2 {
        return None;
    }
    Some(num(h, 24)? * 60 + num(m, 60)?)
}

fn clock(m: i64) -> String {
    let m = m.rem_euclid(1440);
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// Двоеточие ставится само: «1830» → «18:30», «930» → «9:30».
fn typed_time(s: &str) -> String {
    let d: String = s.chars().filter(char::is_ascii_digit).take(4).collect();
    match d.len() {
        0..=2 => d,
        3 if d.as_bytes()[0] > b'2' => format!("{}:{}", &d[..1], &d[1..]),
        _ => format!("{}:{}", &d[..2], &d[2..]),
    }
}

/// Конец события со временем. Конец раньше начала — через полночь; событие на несколько дней при правке остаётся таким же длинным.
fn timed_end(start: Dt, end: i64, old: Option<&Event>) -> Dt {
    let days = old
        .filter(|o| !o.all_day && o.end.0 - o.start.0 >= caldata::DAY)
        .map_or(0, |o| o.end.days() - o.start.days());
    let res = start.date().add_days(days).add_secs(end * 60);
    if res <= start { res.add_days(1) } else { res }
}

/// «1 событие», «2 события», «5 событий».
fn events(n: i64) -> String {
    let w = match (n % 10, n % 100) {
        (1, m) if m != 11 => "событие",
        (2..=4, m) if !(12..=14).contains(&m) => "события",
        _ => "событий",
    };
    format!("{n} {w}")
}

/// Плашки в ряд: (x, ширина) каждой.
fn flow(w: &[f32]) -> impl Iterator<Item = (f32, f32)> + '_ {
    w.iter().scan(0.0, |x, w| {
        let at = *x;
        *x += w + GAP;
        Some((at, *w))
    })
}

fn within(x: f32, y: f32, l: f32, t: f32, w: f32, h: f32) -> bool {
    (l..l + w).contains(&x) && (t..t + h).contains(&y)
}

impl Side {
    pub fn new(g: &Gfx) -> Result<Self> {
        let (lead, center) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let (semi, normal) = (DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_WEIGHT_NORMAL);
        let f = Fonts {
            head: ui::one_line(g, 14.0, semi, lead)?,
            chip: ui::one_line(g, 12.0, semi, center)?,
            label: ui::one_line(g, 11.0, normal, lead)?,
            name: ui::one_line(g, 13.0, semi, lead)?,
            date: ui::one_line(g, 13.0, semi, center)?,
            btn: ui::one_line(g, 12.0, semi, center)?,
            wrap: g.text_format(11.5, normal)?,
        };
        let w = |s: &str| measure(g, s, &f.chip).unwrap_or(60.0) + 24.0;
        let time = |hint| Edit::new(g, false, 13.0, TIME_W, URL_H, (15.0, 6.0), hint);
        let all_w = w("Весь день");
        Ok(Self {
            pane: Pane::List,
            gone: (Pane::List, 0.0),
            open: 1.0,
            icons: [ui::geo(g, CROSS)?, ui::geo(g, CHEV_L)?, ui::geo(g, CHEV_R)?],
            remind_w: REMIND.map(|r| w(r.0)),
            repeat_w: REPEAT.map(|r| w(r.0)),
            help_w: HELP.map(|r| w(r.0)),
            foot_w: FOOT.map(|s| w(s) + 6.0),
            head_w: HEAD.map(w),
            all_w,
            old: None,
            draft: None,
            fields: [
                Edit::new(g, false, 14.0, W, 38.0, (10.0, 6.0), "Что будет?")?,
                time("18:00")?,
                time("19:00")?,
                Edit::new(g, false, 13.0, W - all_w - 8.0, URL_H, (10.0, 6.0), "Где (необязательно)")?,
            ],
            focus: TITLE,
            date: caldata::today(),
            start: 600,
            dur: 60,
            all: false,
            remind: Some(10),
            repeat: None,
            sure: false,
            error: String::new(),
            url: Edit::new(
                g,
                false,
                13.0,
                W - w(HEAD[1]) - 8.0,
                URL_H,
                (10.0, 6.0),
                "Ссылка iCal: https://… или webcal://…",
            )?,
            said: Default::default(),
            busy: false,
            help: 0,
            scroll: Spring::new(0.0),
            f,
        })
    }

    fn show(&mut self, p: Pane) {
        if self.pane != p {
            self.gone = if p == Pane::List { (self.pane, 1.0) } else { (p, 0.0) };
            self.open = 0.0;
        }
        self.pane = p;
        self.url.focus(p == Pane::Feeds);
        self.fields.iter_mut().for_each(|f| f.focus(false));
    }

    /// Набранное новое событие не пропадает: «+» вернёт его. Правку существующего не бережём — Esc её отменяет.
    pub fn close(&mut self) {
        if self.pane == Pane::Form && self.old.is_none() {
            self.commit();
            let text = |i: usize| self.fields[i].text().trim().to_string();
            let (title, place) = (text(TITLE), text(PLACE));
            self.draft = (!title.is_empty() || !place.is_empty()).then_some(Draft {
                title,
                place,
                start: self.start,
                dur: self.dur,
                all: self.all,
                remind: self.remind,
                repeat: self.repeat,
            });
        }
        self.show(Pane::List);
    }

    /// Закрыть, ничего не запоминая: сохранили, удалили или нажали ✕.
    fn finish(&mut self) {
        self.show(Pane::List);
    }

    /// Новое событие (`None`) на день `day` или правка своего.
    pub fn open_form(&mut self, ev: Option<Event>, day: Dt) {
        self.show(Pane::Form);
        for f in &mut self.fields {
            f.wipe();
        }
        (self.sure, self.error) = (false, String::new());
        match &ev {
            None => {
                // ближайший ровный час, если сегодня, иначе 10:00
                let now = caldata::now();
                let h = if day.date() == now.date() { (now.hm().0 as i64 + 1).min(23) } else { 10 };
                (self.date, self.start, self.dur) = (day.date(), h * 60, 60);
                (self.all, self.remind, self.repeat) = (false, Some(10), None);
                if let Some(d) = self.draft.take() {
                    self.fields[TITLE].set_text(&d.title);
                    self.fields[PLACE].set_text(&d.place);
                    (self.start, self.dur, self.all) = (d.start, d.dur, d.all);
                    (self.remind, self.repeat) = (d.remind, d.repeat);
                }
            }
            Some(e) => {
                self.fields[TITLE].set_text(&e.title);
                self.fields[PLACE].set_text(e.location.as_deref().unwrap_or(""));
                self.date = e.start.date();
                self.start = e.start.secs_of_day() / 60;
                self.dur = match ((e.end.0 - e.start.0) / 60).rem_euclid(1440) {
                    0 if e.end == e.start => 0, // событие без длительности
                    0 => 1440,
                    d => d,
                };
                (self.all, self.remind) = (e.all_day, e.reminder);
                self.repeat = e.rule.as_ref().map(|r| r.freq);
                // у «весь день» времени нет: сняли галочку — обычный час с утра
                if e.all_day {
                    (self.start, self.dur) = (600, 60);
                }
            }
        }
        self.old = ev;
        self.show_time();
        self.go(TITLE);
    }

    pub fn open_feeds(&mut self) {
        self.show(Pane::Feeds);
        self.said = Default::default();
        self.scroll = Spring::new(0.0);
    }

    fn show_time(&mut self) {
        self.fields[FROM].set_text(&clock(self.start));
        self.fields[TO].set_text(&clock(self.start + self.dur));
    }

    /// Курсор — в поле `i`, текст выделен.
    fn go(&mut self, i: usize) {
        self.commit();
        self.fields[self.focus].focus(false);
        self.focus = i;
        self.fields[i].focus(true);
        self.fields[i].buf.select_all();
    }

    /// Набранное руками время вступает в силу: сдвинули начало — конец едет следом.
    fn commit(&mut self) {
        match (self.focus, try_time(&self.fields[self.focus].text())) {
            (FROM, Some(t)) => self.start = t,
            (TO, Some(t)) => {
                self.dur = match (t - self.start).rem_euclid(1440) {
                    0 if self.dur == 0 => 0,
                    0 => 1440,
                    d => d,
                }
            }
            _ => return,
        }
        // нечитаемое соседнее поле не трогаем: ошибку покажет сохранение
        let other = if self.focus == FROM { TO } else { FROM };
        self.fields[self.focus].set_text(&clock(if self.focus == FROM { self.start } else { self.start + self.dur }));
        if other == TO {
            self.fields[TO].set_text(&clock(self.start + self.dur));
        }
    }

    /// Колёсико и стрелки: к ближайшей четверти часа.
    fn step_time(&mut self, i: usize, up: bool) {
        self.commit();
        let was = if i == FROM { self.start } else { (self.start + self.dur).rem_euclid(1440) };
        let to = if up { (was / 15 + 1) * 15 } else { ((was + 14) / 15 - 1) * 15 }.rem_euclid(1440);
        if i == FROM {
            self.start = to;
        } else {
            self.dur = match (to - self.start).rem_euclid(1440) {
                0 => 1440,
                d => d,
            };
        }
        self.show_time();
        self.fields[self.focus].buf.select_all();
    }

    fn save(&mut self, store: &Store) -> Out {
        self.commit();
        let old = self.old.as_ref();
        let (mut start, mut end) = (self.date, self.date);
        if self.all {
            // отпуск на пять дней при правке остаётся на пять дней
            let days = old
                .filter(|o| o.all_day && o.end > o.start)
                .map_or(1, |o| ((o.end.0 - o.start.0 + caldata::DAY / 2) / caldata::DAY).max(1));
            end = end.add_days(days);
        } else {
            let Some(a) = try_time(&self.fields[FROM].text()) else {
                self.error = "Время начала — в виде 18:00".into();
                return Out::None;
            };
            let b = try_time(&self.fields[TO].text()).unwrap_or((a + 60) % 1440);
            start = start.add_secs(a * 60);
            end = if self.dur == 0 && a == b { start } else { timed_end(start, b, old) };
        }
        let text = |i: usize| Some(self.fields[i].text().trim().to_string()).filter(|t| !t.is_empty());
        let mut e = old.cloned().unwrap_or_default();
        e.title = text(TITLE).unwrap_or("Событие".into());
        e.location = text(PLACE);
        (e.start, e.end, e.all_day) = (start, end, self.all);
        e.source = "local".into();
        // «весь день» напоминает только накануне
        e.reminder = self.remind.filter(|m| !self.all || *m >= 1440);
        // повтор не меняли — прежнее правило целиком: дни недели, «до», число раз
        e.rule = match (self.repeat, e.rule.take()) {
            (None, _) => None,
            (Some(f), Some(mut r)) if r.freq == f => {
                // перенесли на другой день — «второй понедельник» уже не он: повтор по числу
                if old.is_none_or(|o| o.start.date() != start.date()) {
                    r.nth.clear();
                }
                Some(r)
            }
            (Some(freq), _) => Some(Rule {
                freq,
                interval: 1,
                count: None,
                until: None,
                by_day: Vec::new(),
                nth: Vec::new(),
            }),
        };
        // цвет — сам: которого в этот день ещё нет; дата прежняя — прежний
        if e.color.is_none() || old.is_none_or(|o| o.start.date() != start.date()) {
            e.color = Some(calsync::pick_color(&store.colors_on(start, Some(&e.id))).into());
        }
        let repeat = e.rule.as_ref().map_or("", |r| r.freq.name());
        match calsync::save_event(e) {
            Ok(()) => {
                let what = if self.old.is_some() { "изменено" } else { "добавлено" };
                crate::journal::info("calendar", &format!("событие {what} {repeat}"));
                self.finish();
                Out::Saved(start.date())
            }
            Err(e) => {
                self.error = e;
                Out::None
            }
        }
    }

    /// Надпись на кнопке удаления: повторяющееся событие удаляется целиком — предупреждаем.
    fn del_text(&self) -> usize {
        match &self.old {
            Some(e) if self.sure && e.rule.is_some() => 4,
            _ => self.sure as usize,
        }
    }

    fn delete(&mut self) -> Out {
        if !std::mem::replace(&mut self.sure, true) {
            return Out::None;
        }
        let Some(e) = &self.old else { return Out::None };
        match calsync::delete_event(&e.id) {
            Ok(()) => {
                self.finish();
                Out::Saved(self.date)
            }
            Err(e) => {
                self.error = e;
                Out::None
            }
        }
    }

    fn connect(&mut self) -> Out {
        if self.busy {
            return Out::None; // прошлое подключение ещё идёт
        }
        let url = self.url.text().trim().to_string();
        if url.len() < 8 {
            self.said = ("Вставь ссылку iCal — где её взять, написано ниже".into(), true);
            return Out::None;
        }
        self.busy = true;
        self.said = ("Подключаю…".into(), false);
        Out::Connect(url)
    }

    /// Ответ потока календарей.
    pub fn done(&mut self, d: calsync::Done) {
        use calsync::Done;
        match d {
            Done::Connected(r) => {
                self.busy = false;
                self.said = match r {
                    Ok((name, n)) => {
                        self.url.wipe();
                        (format!("Подключено: {name}, {}", events(n)), false)
                    }
                    Err(e) => (format!("Не получилось: {e}"), true),
                };
            }
            Done::Imported(r) => {
                self.said = match r {
                    Ok(0) => ("Новых событий в файле нет".into(), false),
                    Ok(n) => (format!("Перенесено: {} — теперь в «Мой календарь»", events(n as i64)), false),
                    Err(e) => (e, true),
                }
            }
            Done::Refreshed => {}
        }
    }

    // ---------- ввод ----------

    /// Верх поля ссылки в прокручиваемой части.
    fn url_y(store: &Store) -> f32 {
        (store.feeds.len() + 1) as f32 * (FEED_H + GAP) + 4.0
    }

    fn help_y(&self, store: &Store) -> f32 {
        Self::url_y(store) + URL_H + if self.said.0.is_empty() { 14.0 } else { 36.0 }
    }

    fn max_scroll(&self, store: &Store) -> f32 {
        (self.help_y(store) + 20.0 + CHIP_H + 8.0 + 34.0 - (H - FEEDS_T)).max(0.0)
    }

    pub fn hit(&self, x: f32, y: f32, store: &Store) -> Option<Hit> {
        let row = |w: &[f32], top: f32| {
            (top..top + CHIP_H)
                .contains(&y)
                .then(|| flow(w).position(|(l, w)| (l..l + w).contains(&x)))
                .flatten()
                .map(|i| i as u8)
        };
        match self.pane {
            Pane::List => None,
            Pane::Form => {
                let [.., cancel, save, _] = self.foot_w;
                let del = self.foot_w[self.del_text()];
                Some(match () {
                    _ if within(x, y, 0.0, 0.0, W, 38.0) => Hit::Title,
                    _ if within(x, y, 0.0, ROW2, 34.0, URL_H) => Hit::DayPrev,
                    _ if within(x, y, DATE_W - 34.0, ROW2, 34.0, URL_H) => Hit::DayNext,
                    _ if !self.all && within(x, y, FROM_X, ROW2, TIME_W, URL_H) => Hit::From,
                    _ if !self.all && within(x, y, TO_X, ROW2, TIME_W, URL_H) => Hit::To,
                    _ if within(x, y, W - self.all_w, ROW3 + 3.0, self.all_w, CHIP_H) => Hit::All,
                    _ if within(x, y, 0.0, ROW3, W - self.all_w - 8.0, URL_H) => Hit::Place,
                    _ if within(x, y, W - save, FOOT_Y, save, FOOT_H) => Hit::Save,
                    _ if within(x, y, W - save - 8.0 - cancel, FOOT_Y, cancel, FOOT_H) => Hit::Cancel,
                    _ if self.old.is_some() && within(x, y, 0.0, FOOT_Y, del, FOOT_H) => Hit::Delete,
                    _ => {
                        return row(&self.remind_w, REMIND_Y)
                            .map(Hit::Remind)
                            .or_else(|| row(&self.repeat_w, REPEAT_Y).map(Hit::Repeat));
                    }
                })
            }
            Pane::Feeds => {
                if within(x, y, W - 28.0, 0.0, 28.0, 28.0) {
                    return Some(Hit::Close);
                }
                if within(x, y, W - 34.0 - self.head_w[0], 0.0, self.head_w[0], CHIP_H) {
                    return Some(Hit::Import);
                }
                if !(FEEDS_T..H).contains(&y) {
                    return None;
                }
                let sy = y - FEEDS_T + self.scroll.x as f32;
                let (uy, hy) = (Self::url_y(store), self.help_y(store) + 20.0);
                if within(x, sy, 0.0, uy, W - self.head_w[1] - 8.0, URL_H) {
                    return Some(Hit::Url);
                }
                if within(x, sy, W - self.head_w[1], uy, self.head_w[1], URL_H) {
                    return Some(Hit::Connect);
                }
                if (hy..hy + CHIP_H).contains(&sy) {
                    return flow(&self.help_w).position(|(l, w)| (l..l + w).contains(&x)).map(|i| Hit::Help(i as u8));
                }
                let (i, into) = ((sy / (FEED_H + GAP)) as usize, sy % (FEED_H + GAP));
                (i >= 1 && i <= store.feeds.len() && within(x, into, W - 38.0, 8.0, 28.0, 28.0)).then(|| Hit::Drop(i as u8 - 1))
            }
        }
    }

    /// Где поле на экране: (x, y).
    fn spot(&self, h: Hit, store: &Store) -> (f32, f32) {
        match h {
            Hit::From => (FROM_X, ROW2),
            Hit::To => (TO_X, ROW2),
            Hit::Place => (0.0, ROW3),
            Hit::Url => (0.0, FEEDS_T + Self::url_y(store) - self.scroll.x as f32),
            _ => (0.0, 0.0),
        }
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool, store: &Store) -> Out {
        if h != Hit::Delete {
            self.sure = false;
        }
        if h != Hit::Save {
            self.error.clear();
        }
        let (fx, fy) = self.spot(h, store);
        let field = match h {
            Hit::Title => Some(TITLE),
            Hit::From => Some(FROM),
            Hit::To => Some(TO),
            Hit::Place => Some(PLACE),
            _ => None,
        };
        if let Some(i) = field {
            // первый клик по времени выделяет его целиком: сразу набирай новое
            let time = i == FROM || i == TO;
            if i != self.focus {
                self.go(i);
                if time {
                    return Out::None;
                }
            }
            self.fields[i].down(x - fx, y - fy, shift);
            return Out::None;
        }
        match h {
            Hit::Url => {
                self.url.down(x - fx, y - fy, shift);
                Out::None
            }
            Hit::DayPrev | Hit::DayNext => {
                self.date = self.date.add_days(if h == Hit::DayNext { 1 } else { -1 });
                Out::Day(self.date)
            }
            Hit::All => {
                self.commit();
                self.all = !self.all;
                if self.all && matches!(self.focus, FROM | TO) {
                    self.go(TITLE);
                }
                Out::None
            }
            Hit::Remind(i) => {
                self.remind = REMIND[i as usize].1;
                Out::None
            }
            Hit::Repeat(i) => {
                self.repeat = REPEAT[i as usize].1;
                Out::None
            }
            Hit::Save => self.save(store),
            Hit::Delete => self.delete(),
            Hit::Cancel | Hit::Close => {
                self.finish();
                Out::Close
            }
            Hit::Import => Out::Import,
            Hit::Connect => self.connect(),
            Hit::Help(i) => {
                self.help = i;
                Out::None
            }
            Hit::Drop(i) => {
                let Some(id) = store.feeds.get(i as usize).and_then(|f| f.id.as_deref()) else {
                    return Out::None;
                };
                match calsync::drop_feed(id) {
                    Ok(()) => {
                        self.said = Default::default();
                        Out::Changed
                    }
                    Err(e) => {
                        self.said = (e, true);
                        Out::None
                    }
                }
            }
            Hit::Title | Hit::From | Hit::To | Hit::Place => Out::None,
        }
    }

    fn field(&mut self) -> Option<&mut Edit> {
        match self.pane {
            Pane::List => None,
            Pane::Form => Some(&mut self.fields[self.focus]),
            Pane::Feeds => Some(&mut self.url),
        }
    }

    pub fn right(&mut self, h: Hit, hwnd: HWND) {
        let i = match h {
            Hit::Title => TITLE,
            Hit::From => FROM,
            Hit::To => TO,
            Hit::Place => PLACE,
            Hit::Url => return self.url.menu(hwnd),
            _ => return,
        };
        if i != self.focus {
            self.go(i);
        }
        self.fields[i].menu(hwnd);
        self.tidy(true);
    }

    pub fn char(&mut self, c: char) -> bool {
        let time = self.pane == Pane::Form && matches!(self.focus, FROM | TO);
        if time && !c.is_ascii_digit() {
            return true; // в поле времени — только цифры
        }
        (self.sure, self.error) = (false, String::new());
        let done = self.field().is_some_and(|f| f.char(c));
        self.tidy(false);
        done
    }

    /// После правки поля времени — двоеточие на месте.
    fn tidy(&mut self, pasted: bool) {
        if self.pane != Pane::Form || !matches!(self.focus, FROM | TO) {
            return;
        }
        let f = &mut self.fields[self.focus];
        let text = f.text();
        let want = match try_time(&text) {
            Some(t) if pasted => clock(t),
            _ => typed_time(&text),
        };
        if want != text {
            f.set_text(&want);
            // `set_text` ставит курсор в начало, а набирают с конца
            f.buf.go(want.len(), false);
        }
    }

    /// Клавиша. Enter — сохранить или подключить, Tab — следующее поле, ↑↓ во времени — по 15 минут.
    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND, store: &Store) -> Option<Out> {
        if self.pane == Pane::List {
            return None;
        }
        let form = self.pane == Pane::Form;
        let time = form && matches!(self.focus, FROM | TO);
        match VIRTUAL_KEY(vk) {
            VK_RETURN => return Some(if form { self.save(store) } else { self.connect() }),
            VK_TAB if form && !ctrl => {
                let order: &[usize] = if self.all { &[TITLE, PLACE] } else { &[TITLE, FROM, TO, PLACE] };
                let at = order.iter().position(|i| *i == self.focus).unwrap_or(0);
                let n = order.len();
                self.go(order[(at + if shift { n - 1 } else { 1 }) % n]);
                return Some(Out::None);
            }
            VK_UP | VK_DOWN if time => {
                self.step_time(self.focus, vk == VK_UP.0);
                return Some(Out::None);
            }
            _ => {}
        }
        let done = self.field()?.key(vk, ctrl, shift, hwnd);
        if done && matches!(VIRTUAL_KEY(vk), VK_BACK | VK_DELETE | VK_V | VK_X | VK_Z | VK_Y | VK_INSERT) {
            self.tidy(vk == VK_V.0 || vk == VK_INSERT.0);
        }
        done.then_some(Out::None)
    }

    pub fn drag(&mut self, x: f32, y: f32, store: &Store) -> bool {
        let h = match (self.pane, self.focus) {
            (Pane::Feeds, _) => Hit::Url,
            (_, FROM) => Hit::From,
            (_, TO) => Hit::To,
            (_, PLACE) => Hit::Place,
            _ => Hit::Title,
        };
        let (fx, fy) = self.spot(h, store);
        self.field().is_some_and(|f| f.drag(x - fx, y - fy))
    }

    pub fn dragging(&self) -> bool {
        self.url.dragging() || self.fields.iter().any(Edit::dragging)
    }

    pub fn up(&mut self) {
        self.url.up();
        self.fields.iter_mut().for_each(Edit::up);
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32, store: &Store) -> bool {
        match self.pane {
            Pane::Form => match self.hit(x, y, store) {
                Some(h @ (Hit::From | Hit::To)) => {
                    self.step_time(if h == Hit::From { FROM } else { TO }, delta > 0);
                    true
                }
                _ => false,
            },
            Pane::Feeds => {
                let to = (self.scroll.target - delta as f64 / 120.0 * 48.0).clamp(0.0, self.max_scroll(store) as f64);
                if to == self.scroll.target {
                    return false;
                }
                self.scroll.retarget(to, 600.0, 1.0, 1.0);
                true
            }
            Pane::List => false,
        }
    }

    /// Календарей стало меньше — прокрутка не дальше конца.
    pub fn refit(&mut self, store: &Store) {
        let max = self.max_scroll(store) as f64;
        if self.scroll.target > max {
            self.scroll = Spring::new(max);
        }
    }

    pub fn tick(&self) -> bool {
        match self.pane {
            Pane::List => false,
            Pane::Form => self.fields[self.focus].tick(),
            Pane::Feeds => self.url.tick(),
        }
    }

    pub fn animating(&self) -> bool {
        self.open < 1.0 || self.gone.1 > 0.0 || !self.scroll.settled()
    }

    pub fn step(&mut self, dt: f64) {
        if self.gone.1 > 0.0 {
            self.gone.1 = (self.gone.1 - dt as f32 / 0.13).max(0.0);
        } else {
            self.open = (self.open + dt as f32 / 0.18).min(1.0);
        }
        self.scroll.step(dt);
        if self.scroll.settled() {
            self.scroll.snap();
        }
    }

    pub fn tip(&self, h: Hit) -> &'static str {
        match h {
            Hit::DayPrev | Hit::DayNext => "Стрелки — день назад и вперёд, или кликни день слева",
            Hit::From => "Начало: набери 1830 или крути колёсико",
            Hit::To => "Конец: набери 1930 или крути колёсико",
            Hit::Import => "Перенести события из файла .ics в свой календарь",
            Hit::Drop(_) => "Отключить календарь",
            Hit::Close => "Закрыть",
            Hit::Delete if self.old.as_ref().is_some_and(|o| o.rule.is_some()) => "Удалятся все повторы",
            _ => "",
        }
    }

    // ---------- отрисовка ----------

    /// Появление: (прозрачность, сдвиг вниз).
    pub fn enter(&self) -> (f32, f32) {
        if self.gone.1 > 0.0 {
            let t = motion::both(self.gone.1);
            return (t, (1.0 - t) * 8.0);
        }
        let t = motion::out(self.open);
        (t, (1.0 - t) * 8.0)
    }

    /// Что сейчас рисовать: закрытая форма сначала гаснет.
    pub fn shown(&self) -> Pane {
        if self.gone.1 > 0.0 { self.gone.0 } else { self.pane }
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, x: f32, y: f32, hover: Option<Hit>, store: &Store, a: f32) {
        match self.shown() {
            Pane::List => {}
            Pane::Form => self.draw_form(g, k, x, y, hover, a),
            Pane::Feeds => self.draw_feeds(g, k, x, y, hover, store, a),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn chip(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, text: &str, on: bool, hov: bool, a: f32) {
        let bg = if on {
            theme::SEL_BG
        } else if hov {
            theme::CHIP_HOVER
        } else {
            theme::CHIP_BG
        };
        k.fill_round(g, x, y, w, CHIP_H, 10.0, bg, a);
        k.stroke_round(g, x, y, w, CHIP_H, 10.0, if on { SEL_BORDER } else { theme::CARD_BORDER }, a);
        k.text(g, text, &self.f.chip, gfx::rect(x, y, x + w, y + CHIP_H), if on { WHITE } else { SEG_FG }, a);
    }

    /// Главная кнопка: светлая, с тёмным текстом.
    #[allow(clippy::too_many_arguments)]
    fn primary(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, h: f32, text: &str, hov: bool, a: f32) {
        k.fill_round(g, x, y, w, h, 12.0, theme::accent(), a * if hov { 0.88 } else { 1.0 });
        k.text(g, text, &self.f.btn, gfx::rect(x, y, x + w, y + h), theme::BG, a);
    }

    fn draw_form(&self, g: &Gfx, k: &Kit, x: f32, y: f32, hover: Option<Hit>, a: f32) {
        let is = |h: Hit| hover == Some(h);
        self.fields[TITLE].draw(g, k, x, y, a);

        // дата: стрелки по краям
        let dy = y + ROW2;
        k.fill_round(g, x, dy, DATE_W, URL_H, 12.0, theme::CARD, a);
        k.stroke_round(g, x, dy, DATE_W, URL_H, 12.0, theme::CARD_BORDER, a);
        for (h, bx, ic) in [(Hit::DayPrev, x, 1), (Hit::DayNext, x + DATE_W - 34.0, 2)] {
            if is(h) {
                k.fill_round(g, bx + 2.0, dy + 2.0, 30.0, 30.0, 10.0, theme::CHIP_HOVER, a);
            }
            k.icon(g, &self.icons[ic], bx + 10.5, dy + 10.5, 13.0, 1.75, theme::FG, a);
        }
        let mut day = cap(&day_long(self.date));
        if self.date.year() != caldata::today().year() {
            day += &format!(" {}", self.date.year());
        }
        k.text(g, &day, &self.f.date, gfx::rect(x + 36.0, dy, x + DATE_W - 36.0, dy + URL_H), theme::FG, a);

        let ta = a * if self.all { 0.35 } else { 1.0 };
        self.fields[FROM].draw(g, k, x + FROM_X, dy, ta);
        self.fields[TO].draw(g, k, x + TO_X, dy, ta);
        let mid = x + FROM_X + TIME_W + 10.0;
        k.line(g, (mid - 4.0, dy + 17.0), (mid + 4.0, dy + 17.0), 1.5, theme::MUTED, ta);

        self.fields[PLACE].draw(g, k, x, y + ROW3, a);
        self.chip(g, k, x + W - self.all_w, y + ROW3 + 3.0, self.all_w, "Весь день", self.all, is(Hit::All), a);

        let label = |s: &str, top: f32| k.text(g, s, &self.f.label, gfx::rect(x + 2.0, y + top, x + W, y + top + 14.0), theme::MUTED, a);
        label("Напомнить заранее", REMIND_Y - 20.0);
        for (i, (l, w)) in flow(&self.remind_w).enumerate() {
            // «весь день» напоминает только накануне
            let off = self.all && REMIND[i].1.is_some_and(|m| m < 1440);
            let on = !off && (self.remind == REMIND[i].1 || (self.all && i == 0 && self.remind.is_some_and(|m| m < 1440)));
            self.chip(
                g,
                k,
                x + l,
                y + REMIND_Y,
                w,
                REMIND[i].0,
                on,
                is(Hit::Remind(i as u8)),
                a * if off { 0.35 } else { 1.0 },
            );
        }
        label("Повторять", REPEAT_Y - 20.0);
        for (i, (l, w)) in flow(&self.repeat_w).enumerate() {
            self.chip(
                g,
                k,
                x + l,
                y + REPEAT_Y,
                w,
                REPEAT[i].0,
                self.repeat == REPEAT[i].1,
                is(Hit::Repeat(i as u8)),
                a,
            );
        }
        if !self.error.is_empty() {
            let r = gfx::rect(x + 2.0, y + REPEAT_Y + CHIP_H + 10.0, x + W, y + REPEAT_Y + CHIP_H + 26.0);
            k.text(g, &self.error, &self.f.label, r, theme::status::ERROR, a);
        }

        let fy = y + FOOT_Y;
        let ghost = |l: f32, w: f32, text: &str, c: Rgba, hov: bool| {
            k.fill_round(g, l, fy, w, FOOT_H, 12.0, if hov { theme::CHIP_HOVER } else { theme::CHIP_BG }, a);
            k.text(g, text, &self.f.btn, gfx::rect(l, fy, l + w, fy + FOOT_H), c, a);
        };
        let [.., cancel, save, _] = self.foot_w;
        if self.old.is_some() {
            let i = self.del_text();
            ghost(x, self.foot_w[i], FOOT[i], theme::status::ERROR, is(Hit::Delete));
        }
        ghost(x + W - save - 8.0 - cancel, cancel, FOOT[2], theme::FG, is(Hit::Cancel));
        self.primary(g, k, x + W - save, fy, save, FOOT_H, FOOT[3], is(Hit::Save), a);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_feeds(&self, g: &Gfx, k: &Kit, x: f32, y: f32, hover: Option<Hit>, store: &Store, a: f32) {
        let is = |h: Hit| hover == Some(h);
        k.text(g, "Календари", &self.f.head, gfx::rect(x + 2.0, y, x + 200.0, y + 28.0), theme::FG, a);
        let iw = self.head_w[0];
        self.chip(g, k, x + W - 34.0 - iw, y, iw, HEAD[0], false, is(Hit::Import), a);
        let cross = |cx: f32, cy: f32, hov: bool| {
            if hov {
                k.fill_round(g, cx, cy, 28.0, 28.0, 10.0, theme::CHIP_HOVER, a);
            }
            k.icon(g, &self.icons[0], cx + 7.0, cy + 7.0, 14.0, 1.75, theme::MUTED, a);
        };
        cross(x + W - 28.0, y, is(Hit::Close));

        let clip = gfx::rect(x - 2.0, y + FEEDS_T, x + W + 2.0, y + H);
        let view = ui::view(g, clip, self.scroll.x as f32, self.max_scroll(store));
        let base = y + FEEDS_T - self.scroll.x as f32;
        let row = |i: usize, color: &str, name: &str, sub: &str, bad: bool| {
            let t = base + i as f32 * (FEED_H + GAP);
            k.fill_round(g, x, t, W, FEED_H, 12.0, theme::PLATE, a);
            k.circle(g, x + 17.0, t + FEED_H / 2.0, 4.5, hex_color(color), a);
            let r = x + W - 44.0;
            k.text(g, name, &self.f.name, gfx::rect(x + 32.0, t + 5.0, r, t + 23.0), theme::FG, a);
            let c = if bad { theme::status::ERROR } else { theme::MUTED };
            k.text(g, sub, &self.f.label, gfx::rect(x + 32.0, t + 23.0, r, t + 38.0), c, a);
        };
        let own = store.events.iter().filter(|e| e.local()).count() as i64;
        row(0, "#4ADE80", "Мой календарь", &events(own), false);
        for (i, f) in store.feeds.iter().enumerate() {
            let sub = match (&f.error, f.synced()) {
                (Some(e), _) => format!("Не обновился: {e}"),
                (None, Some(t)) => {
                    let (h, m) = t.hm();
                    let day = if t.date() == caldata::today() {
                        String::new()
                    } else {
                        format!("{}, ", day_name(t))
                    };
                    format!("{} · обновлён {day}{h:02}:{m:02}", events(f.count))
                }
                _ => events(f.count),
            };
            let color = f.color.as_deref().unwrap_or("#60A5FA");
            row(i + 1, color, f.name.as_deref().unwrap_or("Календарь"), &sub, f.error.is_some());
            cross(x + W - 38.0, base + (i + 1) as f32 * (FEED_H + GAP) + 8.0, is(Hit::Drop(i as u8)));
        }

        let uy = base + Self::url_y(store);
        self.url.draw(g, k, x, uy, a);
        let w = self.head_w[1];
        self.primary(g, k, x + W - w, uy, w, URL_H, HEAD[1], is(Hit::Connect), a * if self.busy { 0.5 } else { 1.0 });
        if !self.said.0.is_empty() {
            let c = if self.said.1 { theme::status::ERROR } else { theme::MUTED };
            k.text(
                g,
                &self.said.0,
                &self.f.label,
                gfx::rect(x + 2.0, uy + URL_H + 6.0, x + W, uy + URL_H + 22.0),
                c,
                a,
            );
        }

        let hy = base + self.help_y(store);
        let line = "Где взять ссылку — входить в аккаунт не нужно";
        k.text(g, line, &self.f.label, gfx::rect(x + 2.0, hy, x + W, hy + 14.0), theme::MUTED, a);
        for (i, (l, w)) in flow(&self.help_w).enumerate() {
            self.chip(g, k, x + l, hy + 20.0, w, HELP[i].0, self.help == i as u8, is(Hit::Help(i as u8)), a);
        }
        let t = hy + 20.0 + CHIP_H + 8.0;
        k.text(
            g,
            HELP[self.help as usize].1,
            &self.f.wrap,
            gfx::rect(x + 2.0, t, x + W, t + 34.0),
            theme::FG,
            a * 0.85,
        );
        drop(view);
        let max = self.max_scroll(store);
        if max > 0.0 {
            crate::edit::bar(g, k, x + W + 4.0, y + FEEDS_T, H - FEEDS_T, self.scroll.x as f32, max, a);
        }
    }
}

/// Двойной клик по дню: второй такой же не позже системного срока.
#[derive(Default)]
pub struct Twice(Option<(Dt, Instant)>);

impl Twice {
    pub fn hit(&mut self, d: Dt) -> bool {
        let limit = unsafe { GetDoubleClickTime() } as u128;
        let again = self.0.is_some_and(|(p, t)| p == d && t.elapsed().as_millis() < limit);
        self.0 = (!again).then(|| (d, Instant::now()));
        again
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn время_из_поля() {
        assert_eq!(try_time("18:30"), Some(18 * 60 + 30));
        assert_eq!(try_time("9.05"), Some(9 * 60 + 5));
        assert_eq!(try_time("7"), Some(420));
        for bad in ["", "24:00", "12:60", "12:3", "123", "+1:00"] {
            assert_eq!(try_time(bad), None, "{bad}");
        }
        assert_eq!(typed_time("1830"), "18:30");
        assert_eq!(typed_time("930"), "9:30");
        assert_eq!(typed_time("18:"), "18");
        assert_eq!(clock(1500), "01:00");
    }

    #[test]
    fn конец_события() {
        let s = Dt::new(2026, 12, 20, 23, 0, 0);
        assert_eq!(timed_end(s, 60, None), Dt::new(2026, 12, 21, 1, 0, 0));
        assert_eq!(timed_end(s, 23 * 60 + 30, None), Dt::new(2026, 12, 20, 23, 30, 0));
        // поездка на три дня остаётся на три дня
        let trip = Event {
            start: Dt::new(2026, 12, 1, 9, 0, 0),
            end: Dt::new(2026, 12, 4, 18, 0, 0),
            ..Default::default()
        };
        assert_eq!(timed_end(Dt::new(2026, 12, 10, 9, 0, 0), 18 * 60, Some(&trip)), Dt::new(2026, 12, 13, 18, 0, 0));
    }

    #[test]
    fn склонение() {
        let l = [
            (1, "событие"),
            (3, "события"),
            (5, "событий"),
            (11, "событий"),
            (12, "событий"),
            (21, "событие"),
            (22, "события"),
        ];
        for (n, w) in l {
            assert_eq!(events(n), format!("{n} {w}"));
        }
    }
}
