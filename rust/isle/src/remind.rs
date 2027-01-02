//! Напоминания обычными словами — как `ReminderService` в C#-версии: «позвонить маме завтра в 9», «через 20 минут выключить плиту».
//! Тот же файл `reminders.json`.

use crate::caldata::{self, Dt};
use serde::{Deserialize, Serialize};

const FILE: &str = "reminders.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Reminder {
    pub id: String,
    pub text: String,
    pub when: Dt,
    pub daily: bool,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "PascalCase", default)]
struct JItem {
    id: String,
    text: String,
    when: String,
    daily: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct JData {
    items: Vec<JItem>,
}

pub struct Reminders {
    pub items: Vec<Reminder>,
    seen: Option<std::time::SystemTime>,
    /// записи с непонятной датой: не показываем, но и не теряем
    odd: Vec<JItem>,
}

impl Reminders {
    pub fn load() -> Self {
        let seen = crate::storage::mtime(FILE);
        let data: JData = crate::storage::load(FILE);
        let (good, odd): (Vec<_>, Vec<_>) = data.items.into_iter().partition(|j| caldata::parse_json_dt(&j.when).is_some());
        let mut items: Vec<Reminder> = good
            .into_iter()
            .filter_map(|j| {
                Some(Reminder {
                    when: caldata::parse_json_dt(&j.when)?,
                    id: j.id,
                    text: j.text,
                    daily: j.daily,
                })
            })
            .collect();
        if !odd.is_empty() {
            crate::journal::error("remind", &format!("напоминаний с непонятной датой: {}", odd.len()));
        }
        items.sort_by_key(|r| r.when);
        Self { items, seen, odd }
    }

    /// Файл поменяла другая версия Isle, работающая рядом, — взять её список. Здесь несохранённого не бывает.
    pub fn sync(&mut self) -> bool {
        let now = crate::storage::mtime(FILE);
        let changed = now.is_some() && now != self.seen;
        if !changed {
            return false;
        }
        let new = Self::load();
        // файл занят: список в памяти прежний, в следующий раз попробуем снова
        if crate::storage::is_blocked(FILE) {
            return false;
        }
        *self = new;
        true
    }

    fn save(&mut self) {
        let items = self
            .items
            .iter()
            .map(|r| JItem {
                id: r.id.clone(),
                text: r.text.clone(),
                when: caldata::to_json_dt(r.when),
                daily: r.daily,
            })
            .chain(self.odd.iter().cloned())
            .collect();
        crate::storage::save(FILE, &JData { items });
        self.seen = crate::storage::mtime(FILE);
    }

    /// Добавить по фразе и сказать, когда напомнит: «завтра в 9:00».
    pub fn add_said(&mut self, input: &str, h24: bool) -> Option<String> {
        let now = caldata::now();
        let r = parse(input, now)?;
        self.add(input).then(|| when_text(&r, now, h24))
    }

    /// Добавить по фразе. `false` — не поняли, когда напомнить.
    pub fn add(&mut self, input: &str) -> bool {
        let Some(mut r) = parse(input, caldata::now()) else { return false };
        r.id = crate::clipimg::new_id();
        self.sync();
        self.items.push(r);
        self.items.sort_by_key(|r| r.when);
        self.save();
        true
    }

    /// Напомнить то же самое ещё раз через `secs` секунд. Возвращает, когда.
    pub fn again(&mut self, text: &str, secs: i64) -> Dt {
        let when = caldata::now().add_secs(secs);
        self.sync();
        self.items.push(Reminder {
            id: crate::clipimg::new_id(),
            text: text.into(),
            when,
            daily: false,
        });
        self.items.sort_by_key(|r| r.when);
        self.save();
        when
    }

    pub fn remove(&mut self, i: usize) {
        let Some(gone) = self.items.get(i).cloned() else { return };
        self.sync();
        self.items.retain(|r| r.id != gone.id || r.text != gone.text);
        self.save();
    }

    /// Вернуть удалённые; уже прошедшие не воскрешаем.
    pub fn restore(&mut self, list: Vec<Reminder>) {
        self.sync();
        let now = caldata::now();
        for r in list {
            if r.when > now && !self.items.iter().any(|o| o.id == r.id && o.text == r.text) {
                self.items.push(r);
            }
        }
        self.items.sort_by_key(|r| r.when);
        self.save();
    }

    /// Пора напомнить? Заголовок и текст плашки; ежедневные переносятся на следующий день, остальные убираются.
    pub fn due(&mut self, now: Dt) -> Option<(String, String)> {
        // список отсортирован: ближайшее — первое, и чаще всего ему ещё рано
        if self.items.first().is_none_or(|r| r.when > now) {
            return None;
        }
        self.sync();
        let out = take_due(&mut self.items, now)?;
        self.save();
        Some(out)
    }
}

fn take_due(items: &mut Vec<Reminder>, now: Dt) -> Option<(String, String)> {
    let texts: Vec<&str> = items.iter().filter(|r| r.when <= now).map(|r| r.text.as_str()).collect();
    // несколько сразу (компьютер был выключен) — одной плашкой, а не затирая друг друга
    let out = match texts.len() {
        0 => return None,
        1 => ("Напоминание".to_string(), texts[0].to_string()),
        n => (format!("Напоминания · {n}"), texts.join(" · ")),
    };
    items.retain_mut(|r| {
        while r.daily && r.when <= now {
            r.when = r.when.add_days(1);
        }
        r.when > now
    });
    items.sort_by_key(|r| r.when);
    Some(out)
}

pub fn time(t: Dt, h24: bool) -> String {
    let (h, m) = t.hm();
    if h24 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{}:{m:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
    }
}

/// «сегодня в 18:30», «завтра в 9:00», «05.11 в 09:00», «каждый день в 23:00».
pub fn when_text(r: &Reminder, today: Dt, h24: bool) -> String {
    let t = time(r.when, h24);
    let day = r.when.date();
    if r.daily {
        format!("каждый день в {t}")
    } else if day == today {
        format!("сегодня в {t}")
    } else if day == today.add_days(1) {
        format!("завтра в {t}")
    } else {
        format!("{:02}.{:02} в {t}", day.day(), day.month())
    }
}

// ---------- разбор фразы ----------

/// Фраза и она же строчными буквами, символ к символу.
struct Phrase {
    text: Vec<char>,
    low: Vec<char>,
}

impl Phrase {
    fn new(s: &str) -> Self {
        let text: Vec<char> = format!(" {} ", s.trim()).chars().collect();
        let low = text.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
        Self { text, low }
    }

    /// Вырезать кусок, оставив вместо него пробел.
    fn cut(&mut self, a: usize, b: usize) {
        self.text.splice(a..b, [' ']);
        self.low.splice(a..b, [' ']);
    }

    fn is(&self, i: usize, w: &str) -> Option<usize> {
        let mut at = i;
        for c in w.chars() {
            if self.low.get(at) != Some(&c) {
                return None;
            }
            at += 1;
        }
        Some(at)
    }

    /// Первое из слов, что стоит в позиции `i`: (номер, конец).
    fn any(&self, i: usize, words: &[&str]) -> Option<(usize, usize)> {
        words.iter().enumerate().find_map(|(n, w)| Some((n, self.is(i, w)?)))
    }

    fn wordy(&self, i: usize) -> bool {
        self.low.get(i).is_some_and(|c| c.is_alphanumeric() || *c == '_')
    }

    /// Граница слова перед позицией `i`.
    fn edge(&self, i: usize) -> bool {
        (i > 0 && self.wordy(i - 1)) != self.wordy(i)
    }

    fn spaces(&self, mut i: usize) -> usize {
        while self.low.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        i
    }

    fn digit(&self, i: usize) -> bool {
        self.low.get(i).is_some_and(char::is_ascii_digit)
    }

    fn digits(&self, mut i: usize) -> usize {
        while self.digit(i) {
            i += 1;
        }
        i
    }

    fn num(&self, a: usize, b: usize) -> f64 {
        let s: String = self.low[a..b].iter().map(|&c| if c == ',' { '.' } else { c }).collect();
        s.parse().unwrap_or(f64::INFINITY)
    }

    fn find<T>(&self, f: impl Fn(usize) -> Option<T>) -> Option<(usize, T)> {
        (0..self.low.len()).find_map(|i| Some((i, f(i)?)))
    }

    /// «через 20 минут», «через полчаса», «через 2 часа»: (сколько, секунд в единице, конец).
    fn after(&self, i: usize) -> Option<(f64, f64, usize)> {
        let p = self.is(i, "через")?;
        let mut at = self.spaces(p);
        if at == p {
            return None;
        }
        let mut n = 1.0;
        if self.digit(at) {
            let a = at;
            at = self.digits(at);
            if matches!(self.low.get(at), Some('.' | ',')) && self.digit(at + 1) {
                at = self.digits(at + 1);
            }
            n = self.num(a, at);
            at = self.spaces(at);
        }
        if let Some(e) = self.is(at, "полчаса") {
            return Some((1.0, 1800.0, e));
        }
        // длинные формы раньше коротких; `true` — после слова обязательна граница («с», «м», «ч», «дня»)
        const UNITS: [(&[&str], f64, bool); 7] = [
            (&["секунды", "секунду", "секунд", "сек"], 1.0, false),
            (&["с"], 1.0, true),
            (&["минуты", "минуту", "минут", "мин"], 60.0, false),
            (&["м"], 60.0, true),
            (&["часа", "часов", "час"], 3600.0, false),
            (&["ч"], 3600.0, true),
            (&["день", "дня", "дней"], 86400.0, true),
        ];
        UNITS.iter().find_map(|(words, secs, strict)| {
            let (_, e) = self.any(at, words)?;
            (!strict || self.edge(e)).then_some((n, *secs, e))
        })
    }

    fn every_day(&self, i: usize) -> Option<usize> {
        if let Some(e) = self.is(i, "ежедневно") {
            return Some(e);
        }
        let p = self.is(i, "каждый")?;
        let s = self.spaces(p);
        if s == p { None } else { self.is(s, "день") }
    }

    /// «сегодня» / «завтра» / «послезавтра»: (сдвиг дней, конец).
    fn day(&self, i: usize) -> Option<(i64, usize)> {
        let (n, e) = self.any(i, &["сегодня", "завтра", "послезавтра"])?;
        (self.edge(i) && self.edge(e)).then_some((n as i64, e))
    }

    /// «в пятницу»: (день недели, 0 — воскресенье, конец).
    fn week(&self, i: usize) -> Option<(i64, usize)> {
        if !self.edge(i) {
            return None;
        }
        let p = self.is(i, "во").filter(|&p| !self.wordy(p)).or_else(|| self.is(i, "в"))?;
        let s = self.spaces(p);
        const DAYS: [&str; 7] = ["воскресенье", "понедельник", "вторник", "среду", "четверг", "пятницу", "субботу"];
        let (n, e) = self.any(s, &DAYS)?;
        (s > p && self.edge(e)).then_some((n as i64, e))
    }

    /// «в 9», «в 18:30», «в 7 вечера»: (часы, минуты, часть дня, конец).
    fn at(&self, i: usize) -> Option<(u32, u32, &'static str, usize)> {
        let p = self.is(i, "в")?;
        let s = self.spaces(p);
        if s == p || !self.edge(i) {
            return None;
        }
        let run = self.digits(s) - s;
        if !(1..=2).contains(&run) {
            return None;
        }
        let h = self.num(s, s + run) as u32;
        let end = s + run;
        let minutes = matches!(self.low.get(end), Some(':' | '.')) && self.digit(end + 1) && self.digit(end + 2);
        let tail = |at: usize| {
            let part = self.any(self.spaces(at), &PARTS);
            part.map(|(n, e)| (PARTS[n], e)).filter(|p| !self.digit(p.1)).unwrap_or(("", at))
        };
        const PARTS: [&str; 4] = ["утра", "дня", "вечера", "ночи"];
        if minutes {
            let (part, e) = tail(end + 3);
            if !self.digit(e) {
                return Some((h, self.num(end + 1, end + 3) as u32, part, e));
            }
        }
        let (part, e) = tail(end);
        Some((h, 0, part, e))
    }
}

pub fn parse(input: &str, now: Dt) -> Option<Reminder> {
    if input.trim().is_empty() {
        return None;
    }
    let mut p = Phrase::new(input);
    let mut when = None;

    if let Some((i, (n, unit, e))) = p.find(|i| p.after(i)) {
        // огромный срок не разбираем
        if n > 1_000_000.0 {
            return None;
        }
        when = Some(now.add_secs((n * unit).round() as i64));
        p.cut(i, e);
    }

    let mut daily = false;
    while let Some((i, e)) = p.find(|i| p.every_day(i)) {
        daily = true;
        p.cut(i, e);
    }

    let today = now.date();
    let mut day = None;
    if let Some((i, (n, e))) = p.find(|i| p.day(i)) {
        day = Some(today.add_days(n));
        p.cut(i, e);
    }
    if let Some((i, (dow, e))) = p.find(|i| p.week(i)) {
        let add = (dow - now.dow() as i64).rem_euclid(7);
        day = Some(today.add_days(if add == 0 { 7 } else { add }));
        p.cut(i, e);
    }

    if when.is_none() {
        if let Some((i, (mut h, min, part, e))) = p.find(|i| p.at(i)) {
            if matches!(part, "дня" | "вечера") && h < 12 {
                h += 12;
            }
            if part == "ночи" && h == 12 {
                h = 0;
            }
            if h > 23 || min > 59 {
                return None;
            }
            let mut t = day.unwrap_or(today).add_secs((h * 3600 + min * 60) as i64);
            if t <= now && day.is_none_or(|d| d == today) {
                // «сегодня в 9», а уже 15:00 — значит, вечером, а не звонок прямо сейчас
                let evening = t.add_secs(12 * 3600);
                t = if day.is_some() && part.is_empty() && h < 12 && evening > now {
                    evening
                } else {
                    t.add_days(1)
                };
            }
            when = Some(t);
            p.cut(i, e);
        } else if let Some(d) = day {
            let t = d.add_secs(9 * 3600);
            when = Some(if t <= now { now.add_secs(60) } else { t });
        }
    }

    let when = when?;
    let text: String = p.text.iter().collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_matches([' ', ',', '.', '-', '—']);
    let mut c = text.chars();
    let text = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => "Напоминание".to_string(),
    };
    Some(Reminder {
        id: String::new(),
        text,
        when,
        daily,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// среда, 4 ноября 2026, 14:00
    fn now() -> Dt {
        Dt::new(2026, 11, 4, 14, 0, 0)
    }

    fn at(d: u32, h: u32, m: u32) -> Dt {
        Dt::new(2026, 11, d, h, m, 0)
    }

    #[test]
    fn фразы() {
        for (s, when, text) in [
            ("позвонить маме завтра в 9", at(5, 9, 0), "Позвонить маме"),
            ("через 20 минут выключить плиту", at(4, 14, 20), "Выключить плиту"),
            ("через полчаса чай", at(4, 14, 30), "Чай"),
            ("через час встреча", at(4, 15, 0), "Встреча"),
            ("через 2 часа встреча", at(4, 16, 0), "Встреча"),
            ("через 1,5 часа встреча", at(4, 15, 30), "Встреча"),
            ("Через 3 дня отчёт", at(7, 14, 0), "Отчёт"),
            ("в 9 зарядка", at(5, 9, 0), "Зарядка"),
            ("сегодня в 7 вечера кино", at(4, 19, 0), "Кино"),
            ("в пятницу в 18:30 футбол", at(6, 18, 30), "Футбол"),
            ("во вторник врач", at(10, 9, 0), "Врач"),
            ("в среду врач", at(11, 9, 0), "Врач"),
            ("сегодня в 9 созвон", at(4, 21, 0), "Созвон"),
            ("сегодня в 13:30 обед", at(5, 13, 30), "Обед"),
            ("послезавтра, в 10.15 — банк", at(6, 10, 15), "Банк"),
            ("завтра", at(5, 9, 0), "Напоминание"),
            ("сегодня полить цветы", at(4, 14, 1), "Полить цветы"),
            ("завтра в 12 ночи салют", at(5, 0, 0), "Салют"),
        ] {
            let r = parse(s, now()).unwrap_or_else(|| panic!("не понял: {s}"));
            assert_eq!((r.when, r.text.as_str(), r.daily), (when, text, false), "{s}");
        }
    }

    #[test]
    fn каждый_день() {
        let r = parse("таблетки каждый день в 23:00", now()).unwrap();
        assert_eq!((r.when, r.text.as_str(), r.daily), (at(4, 23, 0), "Таблетки", true));
        assert_eq!(when_text(&r, now().date(), true), "каждый день в 23:00");
    }

    #[test]
    fn непонятное() {
        for s in ["", "  ", "купить хлеб", "в 25 часов", "в 123 кабинет", "через 99999999999 минут", "завтракать"] {
            assert!(parse(s, now()).is_none(), "{s}");
        }
    }

    #[test]
    fn пора() {
        let mut v = vec![parse("в 15 чай", now()).unwrap()];
        v.push(parse("вода каждый день в 14:30", now()).unwrap());
        assert_eq!(take_due(&mut v, at(4, 14, 10)), None);
        assert_eq!(take_due(&mut v, at(4, 14, 30)), Some(("Напоминание".into(), "Вода".into())));
        assert_eq!(v.len(), 2);
        // компьютер включили через два дня
        let (title, text) = take_due(&mut v, at(6, 16, 0)).unwrap();
        assert_eq!((title.as_str(), text.as_str()), ("Напоминания · 2", "Чай · Вода"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].when, at(7, 14, 30));
    }

    #[test]
    fn когда_словами() {
        let t = now().date();
        let r = |w| Reminder {
            id: String::new(),
            text: String::new(),
            when: w,
            daily: false,
        };
        assert_eq!(when_text(&r(at(4, 9, 5)), t, true), "сегодня в 09:05");
        assert_eq!(when_text(&r(at(5, 0, 5)), t, false), "завтра в 12:05 AM");
        assert_eq!(when_text(&r(at(9, 15, 0)), t, false), "09.11 в 3:00 PM");
    }
}
