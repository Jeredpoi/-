//! Напоминания о событиях календаря — `CalendarService.CheckReminders`: заранее, в момент начала и утром о событиях на весь день.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};
use windows::core::{HSTRING, w};

use crate::caldata::{self, Dt, Event, Occ, Store};
use crate::{calendar, remind};

/// Окна напоминаний — минуты, такой частоты хватает.
const EVERY: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Day,
    Before,
    Start,
}

pub struct Note {
    pub kind: Kind,
    pub title: String,
    pub sub: String,
    /// ссылка на встречу из поля «место»
    pub link: Option<String>,
}

pub struct Agenda {
    store: Store,
    next: Instant,
    /// Уже показанные: событие, его начало и вид. Начало — чтобы убирать прошедшие.
    fired: HashSet<(String, Dt, Kind)>,
}

impl Agenda {
    pub fn new() -> Self {
        Self {
            store: Store::load(),
            next: Instant::now(),
            fired: HashSet::new(),
        }
    }

    /// О чём пора напомнить. Файлы календаря перечитываются, если изменились.
    pub fn tick(&mut self, on: bool, h24: bool) -> Vec<Note> {
        if !on || Instant::now() < self.next {
            return Vec::new();
        }
        self.next = Instant::now() + EVERY;
        if self.store.changed() {
            self.store = Store::load();
        }
        self.due(caldata::now(), h24)
    }

    fn due(&mut self, now: Dt, h24: bool) -> Vec<Note> {
        self.fired.retain(|k| k.1 >= now.add_days(-2));
        let mut out = Vec::new();
        for o in self.store.between(now.add_secs(-60), now.add_secs(25 * 3600)) {
            let e = &self.store.events[o.ev];
            for (kind, when) in due_of(e, &o, now) {
                let id = format!("{}|{}", e.source, e.uid.as_deref().unwrap_or(&e.id));
                if !self.fired.insert((id, o.start, kind)) {
                    continue;
                }
                let mut sub = format!("{when} · {}", time_text(e, &o, h24));
                let link = calendar::meet_link(e.location.as_deref()).map(String::from);
                if let Some(l) = e.location.as_deref().filter(|l| !l.trim().is_empty() && link.is_none()) {
                    sub.push_str(&format!(" · {l}"));
                }
                out.push(Note {
                    kind,
                    title: e.title.clone(),
                    sub,
                    link,
                });
            }
        }
        out
    }
}

/// Какие напоминания этого события сейчас уместны.
fn due_of(e: &Event, o: &Occ, now: Dt) -> Vec<(Kind, String)> {
    if e.all_day {
        // одна плашка утром: в 9:00 или сразу, если Isle запустили позже; «за день» — ещё и накануне
        if now.hm().0 < 9 {
            return Vec::new();
        }
        if o.start.date() == now.date() {
            return vec![(Kind::Day, "Сегодня".into())];
        }
        let eve = e.reminder >= Some(1440) && o.start.date() == now.date().add_days(1);
        return if eve { vec![(Kind::Before, "Завтра".into())] } else { Vec::new() };
    }
    let mut v = Vec::new();
    if let Some(m) = e.reminder.filter(|m| *m > 0)
        && now >= o.start.add_secs(-m * 60)
        && now < o.start
    {
        let left = (o.start.0 - now.0 + 59) / 60;
        v.push((Kind::Before, format!("Через {}", calendar::minutes(left))));
    }
    // в момент начала — всегда: «Нет» отключает только предупреждение заранее
    if now >= o.start && now < o.start.add_secs(120) {
        v.push((Kind::Start, "Начинается сейчас".into()));
    }
    v
}

fn time_text(e: &Event, o: &Occ, h24: bool) -> String {
    let t = |d| remind::time(d, h24);
    if e.all_day {
        "Весь день".into()
    } else if o.end.date() == o.start.date() {
        format!("{}–{}", t(o.start), t(o.end))
    } else {
        format!("{} – {}, {}", t(o.start), calendar::day_name(o.end), t(o.end))
    }
}

/// Звук «Календаря» Windows один раз; нет файла — обычный системный.
pub fn chime() {
    let media = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()) + "\\Media\\";
    let names = ["Windows Notify Calendar.wav", "Windows Notify System Generic.wav", "notify.wav"];
    let file = names.iter().map(|n| format!("{media}{n}")).find(|p| std::path::Path::new(p).exists());
    let ok = unsafe {
        match file {
            Some(p) => PlaySoundW(&HSTRING::from(p), None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT),
            None => PlaySoundW(w!("SystemAsterisk"), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT),
        }
    };
    if !ok.as_bool() {
        crate::journal::debug("calendar", "звук напоминания не заиграл");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u32, m: u32) -> Dt {
        Dt::new(2026, 12, 22, h, m, 0)
    }

    fn event(start: Dt, reminder: Option<i64>, all_day: bool) -> (Event, Occ) {
        let end = start.add_secs(1800);
        let e = Event {
            start,
            end,
            reminder,
            all_day,
            ..Default::default()
        };
        (e, Occ { ev: 0, start, end })
    }

    fn kinds(x: &(Event, Occ), now: Dt) -> Vec<Kind> {
        due_of(&x.0, &x.1, now).into_iter().map(|k| k.0).collect()
    }

    #[test]
    fn заранее_и_в_начале() {
        let x = event(at(15, 0), Some(10), false);
        assert!(kinds(&x, at(14, 49)).is_empty());
        assert_eq!(kinds(&x, at(14, 50)), [Kind::Before]);
        assert_eq!(due_of(&x.0, &x.1, at(14, 50).add_secs(1))[0].1, "Через 10 мин");
        assert_eq!(kinds(&x, at(15, 1)), [Kind::Start]);
        assert!(kinds(&x, at(15, 2)).is_empty());
        // «Нет» — только в момент начала
        let x = event(at(15, 0), None, false);
        assert!(kinds(&x, at(14, 55)).is_empty());
        assert_eq!(kinds(&x, at(15, 0)), [Kind::Start]);
        assert_eq!(time_text(&x.0, &x.1, true), "15:00–15:30");
    }

    #[test]
    fn напоминание_из_ics() {
        let ics = |alarm: &str| {
            let text = format!("BEGIN:VEVENT\r\nUID:1\r\nDTSTART:20261222T150000\r\n{alarm}END:VEVENT\r\n");
            caldata::ics::parse(&text, "x")[0].reminder
        };
        assert_eq!(ics(""), Some(10));
        assert_eq!(ics("BEGIN:VALARM\r\nTRIGGER:-PT30M\r\nEND:VALARM\r\n"), Some(30));
    }

    #[test]
    fn весь_день_утром() {
        let x = event(at(0, 0), None, true);
        assert!(kinds(&x, at(8, 59)).is_empty());
        assert_eq!(kinds(&x, at(9, 0)), [Kind::Day]);
        assert!(kinds(&x, at(9, 0).add_days(1)).is_empty());
        assert!(kinds(&x, at(9, 0).add_days(-1)).is_empty());
        // «за день» — накануне утром
        let x = event(at(0, 0), Some(1440), true);
        assert!(kinds(&x, at(8, 59).add_days(-1)).is_empty());
        assert_eq!(kinds(&x, at(9, 0).add_days(-1)), [Kind::Before]);
        assert!(kinds(&x, at(9, 0).add_days(-2)).is_empty());
    }
}
