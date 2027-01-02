//! Данные календаря — те же файлы, что у C#-версии (`CalendarService`): `calendar\events.json` (свои события),
//! `calendar\feeds.json` и `calendar\feed-<id>.ics` (подключённые календари).
//! Здесь чтение и развёртка повторов; запись и обновление по ссылке — в `calsync.rs`, напоминания — в `agenda.rs`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::*;

// ---------- дата и время ----------

/// Местное «настенное» время с точностью до секунды: секунды от 1970-01-01 00:00 (как `DateTime` без пояса в C#).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Dt(pub i64);

pub const DAY: i64 = 86_400;

/// Номер дня от 1970-01-01 по году, месяцу, дню (григорианский календарь).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Dt {
    pub fn new(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Dt {
        Dt(days_from_civil(y, mo, d) * DAY + (h * 3600 + mi * 60 + s) as i64)
    }
    pub fn ymd(y: i64, mo: u32, d: u32) -> Dt {
        Dt::new(y, mo, d, 0, 0, 0)
    }
    pub fn days(self) -> i64 {
        self.0.div_euclid(DAY)
    }
    /// Начало дня.
    pub fn date(self) -> Dt {
        Dt(self.days() * DAY)
    }
    pub fn secs_of_day(self) -> i64 {
        self.0.rem_euclid(DAY)
    }
    /// Часы от начала дня (дробные).
    pub fn hours(self) -> f64 {
        self.secs_of_day() as f64 / 3600.0
    }
    pub fn ymd_parts(self) -> (i64, u32, u32) {
        civil_from_days(self.days())
    }
    pub fn year(self) -> i64 {
        self.ymd_parts().0
    }
    pub fn month(self) -> u32 {
        self.ymd_parts().1
    }
    pub fn day(self) -> u32 {
        self.ymd_parts().2
    }
    pub fn hm(self) -> (u32, u32) {
        let s = self.secs_of_day();
        ((s / 3600) as u32, (s / 60 % 60) as u32)
    }
    /// День недели как `DayOfWeek` в C#: 0 — воскресенье … 6 — суббота.
    pub fn dow(self) -> u32 {
        (self.days() + 4).rem_euclid(7) as u32
    }
    /// День недели от понедельника: 0 — понедельник … 6 — воскресенье.
    pub fn mon0(self) -> i64 {
        (self.dow() as i64 + 6) % 7
    }
    pub fn add_days(self, n: i64) -> Dt {
        Dt(self.0 + n * DAY)
    }
    pub fn add_secs(self, n: i64) -> Dt {
        Dt(self.0 + n)
    }
    /// Как `DateTime.AddMonths`: число месяца упирается в длину месяца (31 января + 1 = 28/29 февраля).
    pub fn add_months(self, n: i64) -> Option<Dt> {
        let (y, m, d) = self.ymd_parts();
        let t = y * 12 + (m as i64 - 1) + n;
        let (ny, nm) = (t.div_euclid(12), (t.rem_euclid(12) + 1) as u32);
        if !(1..=9999).contains(&ny) {
            return None;
        }
        let nd = d.min(days_in_month(ny, nm));
        Some(Dt(days_from_civil(ny, nm, nd) * DAY + self.secs_of_day()))
    }
    pub fn add_years(self, n: i64) -> Option<Dt> {
        self.add_months(n * 12)
    }
    /// Первое число месяца.
    pub fn month_start(self) -> Dt {
        let (y, m, _) = self.ymd_parts();
        Dt::ymd(y, m, 1)
    }

    fn to_st(self) -> SYSTEMTIME {
        let (y, m, d) = self.ymd_parts();
        let (h, mi) = self.hm();
        SYSTEMTIME {
            wYear: y.clamp(1601, 30827) as u16,
            wMonth: m as u16,
            wDayOfWeek: self.dow() as u16,
            wDay: d as u16,
            wHour: h as u16,
            wMinute: mi as u16,
            wSecond: (self.secs_of_day() % 60) as u16,
            wMilliseconds: 0,
        }
    }
    fn from_st(t: &SYSTEMTIME) -> Dt {
        Dt::new(
            t.wYear as i64,
            t.wMonth as u32,
            t.wDay as u32,
            t.wHour as u32,
            t.wMinute as u32,
            t.wSecond as u32,
        )
    }
}

/// Сейчас по часам компьютера.
pub fn now() -> Dt {
    Dt::from_st(&unsafe { GetLocalTime() })
}

pub fn today() -> Dt {
    now().date()
}

/// Время UTC → местное (с учётом летнего времени на ту дату). Не вышло — как есть.
pub fn utc_to_local(t: Dt) -> Dt {
    if !(1601..=30827).contains(&t.year()) {
        return t;
    }
    let mut out = SYSTEMTIME::default();
    match unsafe { SystemTimeToTzSpecificLocalTime(None, &t.to_st(), &mut out) } {
        Ok(()) => Dt::from_st(&out),
        Err(_) => t,
    }
}

/// Местное время для JSON — со сдвигом от UTC, как пишет C#: «2026-11-05T09:00:00+03:00».
pub fn to_json_dt(t: Dt) -> String {
    let (y, mo, d) = t.ymd_parts();
    let (h, mi) = t.hm();
    let s = format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{:02}", t.secs_of_day() % 60);
    let mut utc = SYSTEMTIME::default();
    if unsafe { TzSpecificLocalTimeToSystemTime(None, &t.to_st(), &mut utc) }.is_err() {
        return s;
    }
    let off = (t.0 - Dt::from_st(&utc).0) / 60;
    format!("{s}{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, off.abs() / 60, off.abs() % 60)
}

/// Время в поясе `z` → местное.
fn zone_to_local(t: Dt, z: &DYNAMIC_TIME_ZONE_INFORMATION) -> Option<Dt> {
    if !(1601..=30827).contains(&t.year()) {
        return None;
    }
    let mut utc = SYSTEMTIME::default();
    unsafe { TzSpecificLocalTimeToSystemTimeEx(Some(z), &t.to_st(), &mut utc).ok()? };
    Some(utc_to_local(Dt::from_st(&utc)))
}

/// «2026-11-29T16:00:00», «…+03:00», «…Z», с долями секунды или без — как пишет `System.Text.Json`.
/// Время со сдвигом C# при чтении переводит в местное — делаем так же.
pub fn parse_json_dt(s: &str) -> Option<Dt> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<u32>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y as i64, mo) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let t = Dt::new(y as i64, mo, d, h, mi, se);
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    if rest.is_empty() {
        return Some(t);
    }
    if rest == "Z" {
        return Some(utc_to_local(t));
    }
    let sign = match rest.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let off = rest.get(1..)?;
    let (oh, om) = off.split_once(':')?;
    let off = (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60) * sign;
    Some(utc_to_local(t.add_secs(-off)))
}

// ---------- события ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
    /// Неизвестная частота: только само событие.
    Other,
}

impl Freq {
    /// Имя из iCalendar — так частота записана в `events.json`.
    pub fn name(self) -> &'static str {
        match self {
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
            Freq::Other => "",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub freq: Freq,
    pub interval: i64,
    pub count: Option<i64>,
    pub until: Option<Dt>,
    /// Дни недели для еженедельного повтора, как `DayOfWeek`: 0 — воскресенье.
    pub by_day: Vec<u32>,
    /// «Второй понедельник», «последний четверг» месяца: (номер, день недели); с конца — отрицательный.
    pub nth: Vec<(i64, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct Event {
    pub id: String,
    pub uid: Option<String>,
    pub title: String,
    pub location: Option<String>,
    pub start: Dt,
    pub end: Dt,
    pub all_day: bool,
    pub rule: Option<Rule>,
    pub ex: Vec<Dt>,
    pub rid: Option<Dt>,
    /// «local» — своё событие, иначе id подключённого календаря.
    pub source: String,
    pub color: Option<String>,
    /// За сколько минут напомнить; `None` — только в момент начала.
    pub reminder: Option<i64>,
}

impl Event {
    pub fn local(&self) -> bool {
        self.source == "local"
    }
}

/// Цвета событий — `CalendarService.Palette`.
pub const PALETTE: [&str; 8] = ["#4ADE80", "#60A5FA", "#F472B6", "#FBBF24", "#A78BFA", "#2DD4BF", "#FB923C", "#F87171"];
const LOCAL_COLOR: &str = "#4ADE80";

/// Цвет события: свой, а у событий из подключённых календарей — по названию (как `CalendarService.ColorOf`).
pub fn color_of(e: &Event) -> &str {
    if let Some(c) = e.color.as_deref().filter(|c| !c.is_empty()) {
        return c;
    }
    if e.local() {
        return LOCAL_COLOR;
    }
    // FNV-1a по символам UTF-16, как в C#
    let mut h: u32 = 2_166_136_261;
    let key = e.uid.as_deref().unwrap_or(&e.title);
    for ch in key.encode_utf16() {
        h = (h ^ ch as u32).wrapping_mul(16_777_619);
    }
    PALETTE[(h % PALETTE.len() as u32) as usize]
}

/// Конкретное появление события (повторы уже развёрнуты).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Occ {
    pub ev: usize,
    pub start: Dt,
    pub end: Dt,
}

/// Повторы события в окне [from, to) — перенос `CalendarService.Expand`.
pub fn expand(e: &Event, from: Dt, to: Dt) -> Vec<(Dt, Dt)> {
    let len = (e.end.0 - e.start.0).max(0);
    let mut out = Vec::new();
    let Some(r) = e.rule.as_ref() else {
        out.push((e.start, e.start.add_secs(len)));
        return out;
    };
    let interval = r.interval.max(1);
    let mut made = 0i64;
    // недели: в каждую «свою» неделю — все дни из BYDAY
    if r.freq == Freq::Weekly && !r.by_day.is_empty() {
        let week_start = e.start.date().add_days(-e.start.mon0());
        for w in 0..5000 {
            let ws = week_start.add_days(7 * interval * w);
            if ws > to || r.until.is_some_and(|u| ws > u) {
                return out;
            }
            for d in 0..7 {
                let day = ws.add_days(d);
                if !r.by_day.contains(&day.dow()) {
                    continue;
                }
                let s = day.add_secs(e.start.secs_of_day());
                if s < e.start {
                    continue;
                }
                if r.until.is_some_and(|u| s > u) || r.count.is_some_and(|c| made >= c) {
                    return out;
                }
                made += 1;
                if e.ex.contains(&s) {
                    continue;
                }
                if s.add_secs(len) >= from && s < to {
                    out.push((s, s.add_secs(len)));
                }
            }
        }
        return out;
    }
    // «второй понедельник», «последний четверг»: каждый месяц ищем свой день
    if matches!(r.freq, Freq::Monthly | Freq::Yearly) && !r.nth.is_empty() {
        let first = e.start.date().add_days(1 - e.start.day() as i64);
        let step = if r.freq == Freq::Yearly { 12 } else { 1 } * interval;
        for i in 0..5000 {
            let Some((m, next)) = first.add_months(i * step).and_then(|m| Some((m, m.add_months(1)?))) else {
                break;
            };
            if m > to || r.until.is_some_and(|u| m > u) {
                break;
            }
            let len_m = next.days() - m.days();
            let mut days: Vec<i64> = r.nth.iter().filter_map(|&(n, dow)| nth_day(m, len_m, n, dow)).collect();
            days.sort_unstable();
            days.dedup();
            for d in days {
                let s = m.add_days(d).add_secs(e.start.secs_of_day());
                if s < e.start {
                    continue;
                }
                if r.until.is_some_and(|u| s > u) || r.count.is_some_and(|c| made >= c) {
                    return out;
                }
                made += 1;
                if !e.ex.contains(&s) && s.add_secs(len) >= from && s < to {
                    out.push((s, s.add_secs(len)));
                }
            }
        }
        return out;
    }
    // без счётчика повторов можно сразу перескочить к окну (ежедневное событие с 2015 года — не 4000 шагов)
    let mut first = 0i64;
    if r.count.is_none() && from > e.start {
        let step = match r.freq {
            Freq::Daily => 1,
            Freq::Weekly => 7,
            Freq::Monthly => 31,
            Freq::Yearly => 366,
            Freq::Other => 0,
        } * interval;
        if step > 0 {
            let days = (from.0 - e.start.0 - len) as f64 / DAY as f64;
            first = ((days / step as f64) as i64 - 2).max(0);
        }
        if matches!(r.freq, Freq::Monthly | Freq::Yearly) {
            first = (first - 2).max(0);
        }
    }
    for i in first..first + 20_000 {
        let s = match r.freq {
            Freq::Daily => Some(e.start.add_days(i * interval)),
            Freq::Weekly => Some(e.start.add_days(7 * i * interval)),
            Freq::Monthly => e.start.add_months(i * interval),
            Freq::Yearly => e.start.add_years(i * interval),
            Freq::Other if i == 0 => Some(e.start),
            Freq::Other => None,
        };
        let Some(s) = s else { break };
        if s > to || r.until.is_some_and(|u| s > u) {
            break;
        }
        // «каждый день по будням»: остальные дни не повтор, в счёт COUNT не входят
        if r.freq == Freq::Daily && !r.by_day.is_empty() && !r.by_day.contains(&s.dow()) {
            continue;
        }
        // 31-е число в коротком месяце пропускаем, как делают календари (и в счёт COUNT оно не входит)
        if r.freq == Freq::Monthly && s.day() != e.start.day() {
            continue;
        }
        if r.count.is_some_and(|c| made >= c) {
            break;
        }
        made += 1;
        if e.ex.contains(&s) {
            continue;
        }
        if s.add_secs(len) >= from {
            out.push((s, s.add_secs(len)));
        }
    }
    out
}

/// Какой по счёту день месяца (с нуля) — `n`-й такой день недели; `None` — в этом месяце его нет.
fn nth_day(month: Dt, len: i64, n: i64, dow: u32) -> Option<i64> {
    let d = if n > 0 {
        (dow as i64 - month.dow() as i64).rem_euclid(7) + 7 * (n - 1)
    } else {
        let last = month.add_days(len - 1).dow() as i64;
        len - 1 - (last - dow as i64).rem_euclid(7) + 7 * (n + 1)
    };
    (n != 0 && (0..len).contains(&d)).then_some(d)
}

const DAY_CODES: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

/// «2MO», «-1TH» → номер и день недели.
pub fn parse_nth(s: &str) -> Option<(i64, u32)> {
    let (n, d) = s.split_at_checked(s.len().checked_sub(2)?)?;
    let dow = DAY_CODES.iter().position(|c| c.eq_ignore_ascii_case(d))? as u32;
    let n: i64 = n.parse().ok()?;
    (n != 0 && n.abs() <= 5).then_some((n, dow))
}

pub fn nth_name(&(n, dow): &(i64, u32)) -> String {
    format!("{n}{}", DAY_CODES[dow as usize % 7])
}

// ---------- чтение events.json ----------

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct JRule {
    freq: Option<String>,
    interval: Option<i64>,
    count: Option<i64>,
    until: Option<String>,
    by_day: Option<Vec<Value>>,
    by_day_nth: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct JEvent {
    id: Option<String>,
    uid: Option<String>,
    title: Option<String>,
    location: Option<String>,
    start: Option<String>,
    end: Option<String>,
    all_day: Option<bool>,
    rule: Option<JRule>,
    ex_dates: Option<Vec<String>>,
    recurrence_id: Option<String>,
    source: Option<String>,
    color: Option<String>,
    reminder: Option<i64>,
}

/// Подключённый календарь — строка `feeds.json` (`CalFeed`).
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Feed {
    pub id: Option<String>,
    pub name: Option<String>,
    pub url: Option<String>,
    pub color: Option<String>,
    pub last_sync: Option<String>,
    pub error: Option<String>,
    pub count: i64,
}

impl Feed {
    /// Когда календарь последний раз скачался.
    pub fn synced(&self) -> Option<Dt> {
        parse_json_dt(self.last_sync.as_deref()?)
    }
}

#[cfg(test)]
pub fn from_value(v: Value, n: usize) -> Option<Event> {
    from_json(serde_json::from_value(v).ok()?, n)
}

fn freq(s: &str) -> Freq {
    match s.to_ascii_uppercase().as_str() {
        "DAILY" => Freq::Daily,
        "WEEKLY" => Freq::Weekly,
        "MONTHLY" => Freq::Monthly,
        "YEARLY" => Freq::Yearly,
        _ => Freq::Other,
    }
}

/// `DayOfWeek` из JSON: числом (0 — воскресенье) или именем («Monday»).
fn dow_value(v: &Value) -> Option<u32> {
    if let Some(n) = v.as_u64() {
        return (n < 7).then_some(n as u32);
    }
    let s = v.as_str()?.to_ascii_lowercase();
    ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"]
        .iter()
        .position(|d| *d == s)
        .map(|i| i as u32)
}

fn from_json(j: JEvent, n: usize) -> Option<Event> {
    let start = parse_json_dt(j.start.as_deref()?)?;
    let end = j.end.as_deref().and_then(parse_json_dt).unwrap_or(start);
    let rule = j.rule.and_then(|r| {
        let f = r.freq.filter(|f| !f.is_empty())?;
        Some(Rule {
            freq: freq(&f),
            interval: r.interval.unwrap_or(1).max(1),
            count: r.count,
            until: r.until.as_deref().and_then(parse_json_dt),
            by_day: r.by_day.unwrap_or_default().iter().filter_map(dow_value).collect(),
            nth: r.by_day_nth.unwrap_or_default().iter().filter_map(|s| parse_nth(s)).collect(),
        })
    });
    Some(Event {
        id: j.id.unwrap_or_else(|| format!("json-{n}")),
        uid: j.uid,
        title: j.title.unwrap_or_default(),
        location: j.location,
        start,
        end,
        all_day: j.all_day.unwrap_or(false),
        rule,
        ex: j.ex_dates.unwrap_or_default().iter().filter_map(|s| parse_json_dt(s)).collect(),
        rid: j.recurrence_id.as_deref().and_then(parse_json_dt),
        source: j.source.unwrap_or_else(|| "local".into()),
        color: j.color,
        reminder: j.reminder,
    })
}

/// Прочитать список. Здесь файл только показывается: битый `calsync` не перезапишет.
fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path, what: &str) -> T {
    let Ok(text) = crate::storage::read(path) else { return T::default() };
    let (v, whole) = crate::storage::parse(&text);
    if whole && let Some(v) = v {
        return v;
    }
    crate::journal::warn("calendar", &format!("{what} повреждён, показано то, что читается"));
    // совсем не разобрать — прошлая удачная запись лежит рядом
    v.or_else(|| crate::storage::parse(&crate::storage::read(&path.with_extension("json.bak")).ok()?).0)
        .unwrap_or_default()
}

// ---------- хранилище ----------

pub struct Store {
    pub events: Vec<Event>,
    /// Группы «мастер + изменённые повторы»: (источник, UID или Id) — в порядке первого появления, как `GroupBy` в C#.
    groups: Vec<Vec<usize>>,
    /// Подключённые календари.
    pub feeds: Vec<Feed>,
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
}

pub fn dir() -> PathBuf {
    crate::storage::dir().join("calendar")
}

fn mtime(p: &PathBuf) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Store {
    pub fn load() -> Store {
        let d = dir();
        let local_path = d.join("events.json");
        let feeds_path = d.join("feeds.json");
        let mut events = Vec::new();
        let list: Vec<JEvent> = read_json(&local_path, "events.json");
        for (n, j) in list.into_iter().enumerate() {
            if let Some(e) = from_json(j, n) {
                events.push(e);
            }
        }
        let local = events.len();
        let feeds: Vec<Feed> = read_json(&feeds_path, "feeds.json");
        let mut stamps = vec![(local_path.clone(), mtime(&local_path)), (feeds_path.clone(), mtime(&feeds_path))];
        let mut n = 0usize;
        for f in &feeds {
            let Some(id) = f.id.as_deref() else { continue };
            let p = d.join(format!("feed-{id}.ics"));
            stamps.push((p.clone(), mtime(&p)));
            if let Ok(text) = fs::read_to_string(&p) {
                let mut evs = ics::parse(&text, id);
                for e in &mut evs {
                    n += 1;
                    e.id = format!("ics-{n}");
                }
                events.extend(evs);
            }
        }
        let mut index: HashMap<(String, String), usize> = HashMap::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (i, e) in events.iter().enumerate() {
            let key = (e.source.clone(), e.uid.clone().unwrap_or_else(|| e.id.clone()));
            let g = *index.entry(key).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[g].push(i);
        }
        crate::journal::debug(
            "calendar",
            &format!(
                "своих событий {local}, подключённых календарей {}, событий из них {}",
                feeds.len(),
                events.len() - local
            ),
        );
        Store { events, groups, feeds, stamps }
    }

    /// Файлы поменялись (C#-версия или синхронизация записали новое).
    pub fn changed(&self) -> bool {
        self.stamps.iter().any(|(p, t)| mtime(p) != *t)
    }

    /// Все появления событий, пересекающие [from, to), по времени начала; «весь день» — раньше остальных.
    pub fn between(&self, from: Dt, to: Dt) -> Vec<Occ> {
        let mut res = Vec::new();
        let mut add = |ev: usize, s: Dt, en: Dt| {
            if s < to && (en > from || (en == s && s >= from)) {
                res.push(Occ { ev, start: s, end: en });
            }
        };
        for g in &self.groups {
            let overrides: Vec<Dt> = g.iter().filter_map(|&i| self.events[i].rid).collect();
            for &i in g {
                let e = &self.events[i];
                if e.rid.is_some() {
                    add(i, e.start, e.end);
                    continue;
                }
                for (s, en) in expand(e, from, to) {
                    if !overrides.contains(&s) {
                        add(i, s, en);
                    }
                }
            }
        }
        res.sort_by_key(|o| (o.start, !self.events[o.ev].all_day));
        res
    }

    pub fn on(&self, day: Dt) -> Vec<Occ> {
        self.between(day.date(), day.date().add_days(1))
    }

    /// Цвета событий этого дня, кроме события `but`.
    pub fn colors_on(&self, day: Dt, but: Option<&str>) -> Vec<String> {
        let list = self.on(day).into_iter().map(|o| &self.events[o.ev]);
        list.filter(|e| but != Some(e.id.as_str())).map(|e| color_of(e).to_string()).collect()
    }
}

// ---------- iCalendar ----------

/// Чтение .ics (RFC 5545) — только то, что нужно для показа: даты, пояса, повторы, исключения, изменённые повторы.
pub mod ics {
    use super::*;

    type Params = HashMap<String, String>;

    pub fn parse(text: &str, source: &str) -> Vec<Event> {
        let mut list: Vec<Event> = Vec::new();
        let mut cur: Option<Event> = None;
        let mut has_start = false;
        let mut in_alarm = false;
        let mut cancelled = false;
        // день начала в поясе самого календаря: по нему считаны дни недели в повторе
        let mut raw_day: Option<i64> = None;
        let mut end: Option<Dt> = None;
        let mut duration: Option<i64> = None;
        for (name, prms, value) in lines(text) {
            if name == "BEGIN" && value == "VEVENT" {
                cur = Some(Event {
                    source: source.to_string(),
                    ..Default::default()
                });
                has_start = false;
                cancelled = false;
                raw_day = None;
                end = None;
                duration = None;
                continue;
            }
            let Some(e) = cur.as_mut() else { continue };
            if name == "BEGIN" && value == "VALARM" {
                in_alarm = true;
                continue;
            }
            if name == "END" && value == "VALARM" {
                in_alarm = false;
                continue;
            }
            if name == "END" && value == "VEVENT" {
                if has_start {
                    let mut e = cur.take().unwrap_or_default();
                    e.end = end.unwrap_or_else(|| match duration {
                        Some(d) => e.start.add_secs(d),
                        None if e.all_day => e.start.add_days(1),
                        None => e.start,
                    });
                    if e.end < e.start {
                        e.end = e.start;
                    }
                    // своего напоминания в календаре нет — за 10 минут
                    if !e.all_day && e.reminder.is_none() {
                        e.reminder = Some(10);
                    }
                    // STATUS бывает и раньше SUMMARY — помечаем, когда прочитано всё
                    if cancelled {
                        e.title = format!("✕ {}", e.title);
                    }
                    // «вторник 19:00» в Нью-Йорке — здесь уже среда
                    if let (Some(r), Some(raw)) = (&mut e.rule, raw_day) {
                        let shift = e.start.days() - raw;
                        r.by_day.iter_mut().for_each(|d| *d = (*d as i64 + shift).rem_euclid(7) as u32);
                    }
                    list.push(e);
                }
                cur = None;
                in_alarm = false;
                continue;
            }
            if in_alarm {
                if name == "TRIGGER"
                    && !prms.contains_key("VALUE")
                    && let Some(d) = parse_duration(&value).filter(|d| *d <= 0)
                {
                    e.reminder = Some(e.reminder.unwrap_or(0).max((-d + 30) / 60));
                }
                continue;
            }
            match name.as_str() {
                "UID" => e.uid = Some(value),
                "SUMMARY" => e.title = unescape(&value),
                "LOCATION" => e.location = Some(unescape(&value)),
                "DTSTART" => {
                    if let Some((s, all)) = date(&value, &prms) {
                        e.start = s;
                        e.all_day = all;
                        raw_day = value.trim().get(..8).and_then(|d| date(d, &Params::new())).map(|d| d.0.days());
                        has_start = true;
                    }
                }
                "DTEND" => {
                    if let Some((s, _)) = date(&value, &prms) {
                        end = Some(s);
                    }
                }
                "DURATION" => duration = parse_duration(&value),
                "RRULE" => e.rule = rule(&value),
                "EXDATE" => {
                    for part in value.split(',') {
                        if let Some((x, _)) = date(part, &prms) {
                            e.ex.push(x);
                        }
                    }
                }
                "RECURRENCE-ID" => e.rid = date(&value, &prms).map(|d| d.0),
                "STATUS" if value == "CANCELLED" => cancelled = true,
                _ => {}
            }
        }
        // отменённые повторы приходят отдельным VEVENT с RECURRENCE-ID и STATUS:CANCELLED — просто исключаем
        let mut i = 0;
        while i < list.len() {
            let c = &list[i];
            if let Some(rid) = c.rid
                && c.title.starts_with("✕ ")
            {
                let uid = c.uid.clone();
                if let Some(m) = list.iter().position(|m| m.uid == uid && m.rid.is_none()) {
                    list[m].ex.push(rid);
                    list.remove(i);
                    continue;
                }
            }
            i += 1;
        }
        list
    }

    /// Строки с учётом переноса (продолжение начинается с пробела или табуляции): имя, параметры, значение.
    fn lines(text: &str) -> Vec<(String, Params, String)> {
        let mut joined: Vec<String> = Vec::new();
        for l in text.split('\n') {
            let l = l.strip_suffix('\r').unwrap_or(l);
            if (l.starts_with(' ') || l.starts_with('\t'))
                && let Some(last) = joined.last_mut()
            {
                last.push_str(&l[1..]);
            } else {
                joined.push(l.to_string());
            }
        }
        let mut out = Vec::new();
        for line in joined {
            let Some(colon) = find_colon(&line) else { continue };
            if colon == 0 {
                continue;
            }
            let mut head = line[..colon].split(';');
            let name = head.next().unwrap_or("").to_ascii_uppercase();
            let mut prms = Params::new();
            for p in head {
                if let Some(eq) = p.find('=')
                    && eq > 0
                {
                    prms.insert(p[..eq].to_ascii_uppercase(), p[eq + 1..].trim_matches('"').to_string());
                }
            }
            out.push((name, prms, line[colon + 1..].to_string()));
        }
        out
    }

    /// Двоеточие, отделяющее значение (в кавычках параметров двоеточие бывает: TZID="…").
    fn find_colon(line: &str) -> Option<usize> {
        let mut q = false;
        for (i, c) in line.char_indices() {
            if c == '"' {
                q = !q;
            } else if c == ':' && !q {
                return Some(i);
            }
        }
        None
    }

    fn unescape(v: &str) -> String {
        v.replace("\\n", "\n")
            .replace("\\N", "\n")
            .replace("\\,", ",")
            .replace("\\;", ";")
            .replace("\\\\", "\\")
            .trim()
            .to_string()
    }

    fn digits(s: &str) -> Option<u32> {
        if s.bytes().all(|b| b.is_ascii_digit()) { s.parse().ok() } else { None }
    }

    /// Дата/время в местное время компьютера: 20261108 (весь день), …T180000Z (UTC), TZID=… или «плавающее» местное.
    pub fn date(v: &str, prms: &Params) -> Option<(Dt, bool)> {
        let v = v.trim();
        if prms.get("VALUE").is_some_and(|t| t == "DATE") || v.len() == 8 {
            let s = v.get(..8.min(v.len()))?;
            let (y, m, d) = (digits(s.get(0..4)?)?, digits(s.get(4..6)?)?, digits(s.get(6..8)?)?);
            if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y as i64, m) {
                return None;
            }
            return Some((Dt::ymd(y as i64, m, d), true));
        }
        let utc = v.ends_with('Z');
        let s = v.trim_end_matches('Z');
        if s.len() != 15 || s.as_bytes()[8] != b'T' {
            return None;
        }
        let n = |r: std::ops::Range<usize>| s.get(r).and_then(digits);
        let (y, mo, d, h, mi, se) = (n(0..4)?, n(4..6)?, n(6..8)?, n(9..11)?, n(11..13)?, n(13..15)?);
        if !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y as i64, mo) || h > 23 || mi > 59 || se > 59 {
            return None;
        }
        let t = Dt::new(y as i64, mo, d, h, mi, se);
        if utc {
            return Some((utc_to_local(t), false));
        }
        if let Some(tz) = prms.get("TZID")
            && let Some(z) = zones::find(tz)
            && let Some(l) = zone_to_local(t, &z)
        {
            return Some((l, false));
        }
        Some((t, false)) // «плавающее» время — как есть, по часам компьютера
    }

    /// Длительность в секундах: P1D, PT1H30M, -PT15M, P1W.
    pub fn parse_duration(v: &str) -> Option<i64> {
        let v = v.trim();
        if v.len() < 2 {
            return None;
        }
        let neg = v.starts_with('-');
        let v = v.trim_start_matches(['+', '-']);
        let v = v.strip_prefix('P')?;
        let (mut d, mut num, mut time, mut any) = (0i64, 0i64, false, false);
        for c in v.chars() {
            if let Some(x) = c.to_digit(10) {
                num = num * 10 + x as i64;
                any = true;
                continue;
            }
            match c {
                'T' => time = true,
                'W' => d += 7 * DAY * num,
                'D' => d += DAY * num,
                'H' => d += 3600 * num,
                'M' if time => d += 60 * num,
                'M' => {}
                'S' => d += num,
                _ => return None,
            }
            num = 0;
        }
        any.then_some(if neg { -d } else { d })
    }

    fn rule(v: &str) -> Option<Rule> {
        let mut r = Rule {
            freq: Freq::Other,
            interval: 1,
            count: None,
            until: None,
            by_day: Vec::new(),
            nth: Vec::new(),
        };
        let mut has_freq = false;
        let (mut month, mut pos) = (false, None);
        for part in v.split(';') {
            let Some((k, val)) = part.split_once('=') else { continue };
            if k.is_empty() {
                continue;
            }
            match k.to_ascii_uppercase().as_str() {
                "FREQ" => {
                    r.freq = freq(val);
                    has_freq = true;
                }
                "INTERVAL" => {
                    if let Ok(i) = val.parse::<i64>() {
                        r.interval = i.max(1);
                    }
                }
                "COUNT" => r.count = val.parse().ok(),
                "UNTIL" => {
                    if let Some((u, all)) = date(val, &Params::new()) {
                        r.until = Some(if all { u.add_days(1).add_secs(-1) } else { u });
                    }
                }
                "BYDAY" => {
                    r.nth = val.split(',').filter_map(|dd| parse_nth(dd.trim())).collect();
                    let days: Vec<u32> = val
                        .split(',')
                        .filter(|dd| dd.len() == 2)
                        .filter_map(|dd| DAY_CODES.iter().position(|c| c.eq_ignore_ascii_case(dd)).map(|i| i as u32))
                        .collect();
                    if !days.is_empty() {
                        r.by_day = days;
                    }
                }
                "BYMONTH" => month = true,
                "BYSETPOS" => pos = val.parse::<i64>().ok().filter(|p| *p != 0 && p.abs() <= 5),
                _ => {}
            }
        }
        // Outlook пишет «второй понедельник» как BYDAY=MO;BYSETPOS=2
        if let (Some(p), [d]) = (pos, r.by_day.as_slice()) {
            r.nth = vec![(p, *d)];
        }
        // раз в год без месяца номер считается по году — такое показываем по дате
        if !(r.freq == Freq::Monthly || r.freq == Freq::Yearly && month) {
            r.nth.clear();
        }
        has_freq.then_some(r)
    }
}

/// Часовые пояса по имени из TZID: Windows («Russian Standard Time») или IANA («Europe/Moscow», через ICU системы).
mod zones {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::Foundation::{ERROR_SUCCESS, FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{s, w};

    thread_local! {
        static CACHE: RefCell<HashMap<String, Option<DYNAMIC_TIME_ZONE_INFORMATION>>> = RefCell::new(HashMap::new());
    }

    pub fn find(id: &str) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
        let key = id.to_ascii_lowercase();
        if let Some(z) = CACHE.with(|c| c.borrow().get(&key).copied()) {
            return z;
        }
        let z = by_windows_id(id).or_else(|| iana_to_windows(id).and_then(|w| by_windows_id(&w)));
        if z.is_none() {
            crate::journal::debug("calendar", "часовой пояс из календаря не найден — время как есть");
        }
        CACHE.with(|c| c.borrow_mut().insert(key, z));
        z
    }

    fn by_windows_id(id: &str) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
        for i in 0..1000 {
            let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
            if unsafe { EnumDynamicTimeZoneInformation(i, &mut z) } != ERROR_SUCCESS.0 {
                return None;
            }
            let n = z.TimeZoneKeyName.iter().position(|&c| c == 0).unwrap_or(z.TimeZoneKeyName.len());
            if String::from_utf16_lossy(&z.TimeZoneKeyName[..n]).eq_ignore_ascii_case(id) {
                return Some(z);
            }
        }
        None
    }

    type WinId = unsafe extern "C" fn(*const u16, i32, *mut u16, i32, *mut i32) -> i32;

    /// IANA → Windows через `ucal_getWindowsTimeZoneID` из системной ICU (Windows 10 1903+: icu.dll, раньше icuin.dll).
    /// Грузим сами: если библиотеки нет, просто не переводим.
    fn iana_to_windows(id: &str) -> Option<String> {
        unsafe {
            let lib: HMODULE = LoadLibraryW(w!("icu.dll")).or_else(|_| LoadLibraryW(w!("icuin.dll"))).ok()?;
            let res = (|| {
                let f: WinId = std::mem::transmute(GetProcAddress(lib, s!("ucal_getWindowsTimeZoneID"))?);
                let wide: Vec<u16> = id.encode_utf16().collect();
                let mut buf = [0u16; 128];
                let mut status = 0i32;
                let n = f(wide.as_ptr(), wide.len() as i32, buf.as_mut_ptr(), buf.len() as i32, &mut status);
                (status <= 0 && n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
            })();
            let _ = FreeLibrary(lib);
            res
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn дни_и_даты() {
        assert_eq!(Dt::ymd(1970, 1, 1).0, 0);
        assert_eq!(Dt::ymd(2026, 12, 21).ymd_parts(), (2026, 12, 21));
        assert_eq!(Dt::ymd(2026, 12, 21).dow(), 1); // понедельник
        assert_eq!(Dt::ymd(2026, 12, 27).mon0(), 6);
        assert_eq!(Dt::ymd(2026, 1, 31).add_months(1), Some(Dt::ymd(2026, 2, 28)));
        assert_eq!(Dt::ymd(2024, 2, 29).add_years(1), Some(Dt::ymd(2025, 2, 28)));
        assert_eq!(Dt::ymd(2026, 12, 1).add_months(1), Some(Dt::ymd(2027, 1, 1)));
    }

    #[test]
    fn json_дата_туда_и_обратно() {
        let t = Dt::new(2026, 11, 5, 9, 30, 15);
        assert_eq!(parse_json_dt(&to_json_dt(t)), Some(t));
    }

    #[test]
    fn json_дата_без_пояса() {
        assert_eq!(parse_json_dt("2026-11-29T17:00:00"), Some(Dt::new(2026, 11, 29, 17, 0, 0)));
        assert_eq!(parse_json_dt("2026-11-29T17:00:00.0000000"), Some(Dt::new(2026, 11, 29, 17, 0, 0)));
        assert_eq!(parse_json_dt("мусор"), None);
    }

    #[test]
    fn длительность() {
        assert_eq!(ics::parse_duration("PT1H30M"), Some(5400));
        assert_eq!(ics::parse_duration("-PT15M"), Some(-900));
        assert_eq!(ics::parse_duration("P1W"), Some(7 * DAY));
        assert_eq!(ics::parse_duration("X"), None);
    }

    fn ev(start: Dt, rule: Option<Rule>) -> Event {
        Event {
            id: "a".into(),
            title: "t".into(),
            start,
            end: start.add_secs(1800),
            rule,
            source: "local".into(),
            ..Default::default()
        }
    }

    #[test]
    fn повторы() {
        let weekly = Rule {
            freq: Freq::Weekly,
            interval: 1,
            count: None,
            until: None,
            by_day: vec![],
            nth: vec![],
        };
        let e = ev(Dt::new(2026, 11, 29, 16, 0, 0), Some(weekly));
        let occ = expand(&e, Dt::ymd(2026, 12, 1), Dt::ymd(2027, 1, 1));
        assert_eq!(occ.len(), 4); // 6, 13, 20, 27 декабря
        assert_eq!(occ[0].0, Dt::new(2026, 12, 6, 16, 0, 0));

        let monthly = Rule {
            freq: Freq::Monthly,
            interval: 1,
            count: Some(3),
            until: None,
            by_day: vec![],
            nth: vec![],
        };
        let e = ev(Dt::new(2026, 1, 31, 10, 0, 0), Some(monthly));
        let occ = expand(&e, Dt::ymd(2026, 1, 1), Dt::ymd(2027, 1, 1));
        // 31-е бывает только в длинных месяцах: январь, март, май
        let months: Vec<u32> = occ.iter().map(|o| o.0.month()).collect();
        assert_eq!(months, vec![1, 3, 5]);

        let byday = Rule {
            freq: Freq::Weekly,
            interval: 1,
            count: None,
            until: Some(Dt::ymd(2026, 12, 13)),
            by_day: vec![1, 3], // пн, ср
            nth: vec![],
        };
        let e = ev(Dt::new(2026, 12, 2, 9, 0, 0), Some(byday)); // среда
        let occ = expand(&e, Dt::ymd(2026, 11, 1), Dt::ymd(2027, 1, 1));
        let days: Vec<u32> = occ.iter().map(|o| o.0.day()).collect();
        assert_eq!(days, vec![2, 7, 9]);
    }

    /// «Последний четверг» и «второй понедельник» — по дню недели, а не по числу.
    #[test]
    fn номер_дня_недели_в_месяце() {
        let days = |start: &str, rule: &str| -> Vec<(u32, u32)> {
            let text = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:n\r\nDTSTART:{start}\r\nRRULE:{rule}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
            let e = ics::parse(&text, "f").remove(0);
            let occ = expand(&e, Dt::ymd(2026, 12, 1), Dt::ymd(2027, 4, 1));
            occ.iter().map(|o| (o.0.month(), o.0.day())).collect()
        };
        assert_eq!(days("20261231T100000", "FREQ=MONTHLY;BYDAY=-1TH"), [(12, 31), (1, 28), (2, 25), (3, 25)]);
        assert_eq!(days("20261214T100000", "FREQ=MONTHLY;BYDAY=2MO;COUNT=3"), [(12, 14), (1, 11), (2, 8)]);
        assert_eq!(days("20261214T100000", "FREQ=MONTHLY;BYDAY=MO;BYSETPOS=2;COUNT=2"), [(12, 14), (1, 11)]);
        // пятый четверг есть не в каждом месяце
        assert_eq!(days("20261231T100000", "FREQ=MONTHLY;BYDAY=5TH"), [(12, 31)]);
        assert_eq!(days("20250330T100000", "FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU"), [(3, 28)]);
    }

    #[test]
    fn ics_разбор() {
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:x1\r\nSUMMARY:Встреча\\, важная\r\nDTSTART;VALUE=DATE:20261224\r\n\
                    RRULE:FREQ=YEARLY\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:x2\r\nSUMMARY:Дол\r\n гая\r\nDTSTART:20261221T090000\r\n\
                    DURATION:PT45M\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let list = ics::parse(text, "f1");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title, "Встреча, важная");
        assert!(list[0].all_day);
        assert_eq!(list[0].end, Dt::ymd(2026, 12, 25));
        assert_eq!(list[0].rule.as_ref().map(|r| r.freq), Some(Freq::Yearly));
        assert_eq!(list[1].title, "Долгая");
        assert_eq!(list[1].end, Dt::new(2026, 12, 21, 9, 45, 0));
    }

    #[test]
    fn отменённый_повтор_и_дни_недели() {
        let head = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261201T233000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=TU\r\nSUMMARY:x\r\nEND:VEVENT\r\n";
        // STATUS раньше SUMMARY — так пишет Google
        let gone = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261208T233000Z\r\nRECURRENCE-ID:20261208T233000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:x\r\nEND:VEVENT\r\n";
        let l = ics::parse(&format!("{head}{gone}"), "f");
        assert_eq!((l.len(), l[0].ex.len(), l[0].title.as_str()), (1, 1, "x"));
        // в каком бы поясе ни стоял ПК, день повтора — день самого события
        assert_eq!(l[0].rule.as_ref().unwrap().by_day, [l[0].start.dow()]);
    }
}
