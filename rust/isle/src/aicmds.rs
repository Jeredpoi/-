//! Команды ИИ для календаря, напоминаний, заметок и погоды: разбор `[[event: …]]`, списки словами, удаление.
//! Списки Isle показывает сам — в сервис ИИ они заранее не уходят.

use crate::caldata::{self, Dt, Event, Freq, Rule, Store};
use crate::remind::{self, Reminder};
use crate::{calendar, calsync, weather};

const DAY: i64 = 86_400;

/// Что ИИ должен знать о «сейчас», иначе «завтра» и «в пятницу» он не посчитает.
pub fn context(now: Dt) -> String {
    let (y, m, d) = now.ymd_parts();
    let (h, mi) = now.hm();
    format!("\n\nСейчас {y:04}-{m:02}-{d:02} {h:02}:{mi:02}, {}.", calendar::day_long(now))
}

/// «2026-12-23», «23.12», «23.12.2026», «завтра», «пятница».
fn day(s: &str, today: Dt) -> Option<Dt> {
    let low = s.trim().to_lowercase();
    let shift = match low.as_str() {
        "today" | "сегодня" => Some(0),
        "tomorrow" | "завтра" => Some(1),
        "послезавтра" => Some(2),
        _ => None,
    };
    if let Some(n) = shift {
        return Some(today.add_days(n));
    }
    if let Some(d) = dow(&low) {
        let n = (d as i64 - today.dow() as i64).rem_euclid(7);
        return Some(today.add_days(if n == 0 { 7 } else { n }));
    }
    let n: Vec<&str> = low.split(['-', '.', '/']).collect();
    let num = |i: usize| n.get(i)?.parse::<i64>().ok();
    let (y, m, d) = match n.len() {
        3 if n[0].len() == 4 => (num(0)?, num(1)?, num(2)?),
        3 => (num(2)?, num(1)?, num(0)?),
        2 => (today.year(), num(1)?, num(0)?),
        _ => return None,
    };
    let ok = (2000..2200).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= caldata::days_in_month(y, m as u32) as i64;
    ok.then(|| Dt::ymd(y, m as u32, d as u32))
}

/// День недели, 0 — воскресенье.
fn dow(s: &str) -> Option<u32> {
    const NAMES: [(&[&str], u32); 7] = [
        (&["su", "sun", "sunday", "вс", "воскресенье"], 0),
        (&["mo", "mon", "monday", "пн", "понедельник"], 1),
        (&["tu", "tue", "tuesday", "вт", "вторник"], 2),
        (&["we", "wed", "wednesday", "ср", "среда", "среду"], 3),
        (&["th", "thu", "thursday", "чт", "четверг"], 4),
        (&["fr", "fri", "friday", "пт", "пятница", "пятницу"], 5),
        (&["sa", "sat", "saturday", "сб", "суббота", "субботу"], 6),
    ];
    NAMES.iter().find(|n| n.0.contains(&s)).map(|n| n.1)
}

/// «10:00» → секунды от начала дня.
fn clock(s: &str) -> Option<i64> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<i64>().ok()?, m.get(..2)?.parse::<i64>().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 3600 + m * 60)
}

/// «2026-12-23 10:00», «завтра 10:00», «10:00», «2026-12-23» (весь день): (начало, есть ли время).
fn moment(s: &str, now: Dt) -> Option<(Dt, bool)> {
    let s = s.trim().replace('T', " ");
    let mut words: Vec<&str> = s.split_whitespace().filter(|w| !matches!(*w, "в" | "at")).collect();
    let time = words.iter().position(|w| w.contains(':')).map(|i| words.remove(i));
    let time = match time {
        Some(t) => Some(clock(t)?),
        None => None,
    };
    let date = match words.as_slice() {
        [] => now.date(),
        [d] => day(d, now.date())?,
        _ => return None,
    };
    if words.is_empty() && time.is_none() {
        return None;
    }
    Some((date.add_secs(time.unwrap_or(0)), time.is_some()))
}

fn repeat(s: &str) -> Option<Option<Rule>> {
    let s = s.trim().to_lowercase();
    let rule = |freq, by_day| {
        Some(Some(Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
            by_day,
            nth: vec![],
        }))
    };
    match s.as_str() {
        "" | "no" | "none" | "нет" => Some(None),
        "daily" | "каждый день" | "ежедневно" => rule(Freq::Daily, vec![]),
        "weekdays" | "будни" | "по будням" => rule(Freq::Weekly, vec![1, 2, 3, 4, 5]),
        "weekly" | "каждую неделю" | "еженедельно" => rule(Freq::Weekly, vec![]),
        "monthly" | "каждый месяц" | "ежемесячно" => rule(Freq::Monthly, vec![]),
        "yearly" | "каждый год" | "ежегодно" => rule(Freq::Yearly, vec![]),
        _ => {
            let days: Vec<u32> = s.split([',', ' ']).filter(|d| !d.is_empty()).map(dow).collect::<Option<_>>()?;
            rule(Freq::Weekly, days)
        }
    }
}

/// «10m», «1h», «1 день» → минуты.
fn mins(s: &str) -> Option<i64> {
    let s = s.trim().to_lowercase();
    if matches!(s.as_str(), "0" | "no" | "none" | "нет") {
        return Some(0);
    }
    if let Some(d) = s.strip_suffix('d').or_else(|| s.strip_suffix("day")) {
        return d.trim().parse::<i64>().ok().filter(|d| (0..=30).contains(d)).map(|d| d * 1440);
    }
    crate::timer::parse(&s.replace(' ', "")).map(|d| (d.as_secs() / 60) as i64)
}

/// Разобрать «Отчёт | 2026-12-23 10:00 | repeat=daily | remind=10m | for=30m | place=…».
pub fn event(arg: &str, now: Dt) -> Result<Event, &'static str> {
    let mut parts = arg.split('|').map(str::trim);
    let title = parts.next().unwrap_or("").trim_matches(['"', '«', '»']).trim();
    if title.is_empty() {
        return Err("Не понял название события");
    }
    let (mut start, timed) = parts.next().and_then(|w| moment(w, now)).ok_or("Не понял дату события")?;
    let mut e = Event {
        title: title.into(),
        all_day: !timed,
        source: "local".into(),
        ..Default::default()
    };
    let mut len = 30;
    for p in parts.filter(|p| !p.is_empty()) {
        let (k, v) = p.split_once('=').ok_or("Не понял команду календаря")?;
        match k.trim().to_lowercase().as_str() {
            "repeat" => e.rule = repeat(v).ok_or("Не понял, как повторять событие")?,
            "remind" => e.reminder = Some(mins(v).ok_or("Не понял, за сколько напомнить")?).filter(|m| *m > 0),
            "for" => len = mins(v).ok_or("Не понял длительность события")?.max(5),
            "place" => e.location = Some(v.trim().to_string()).filter(|v| !v.is_empty()),
            _ => {}
        }
    }
    // «по будням» с субботы: первое событие — в ближайший подходящий день
    if let Some(r) = e.rule.as_ref().filter(|r| !r.by_day.is_empty()) {
        for _ in 0..7 {
            if r.by_day.contains(&start.dow()) {
                break;
            }
            start = start.add_days(1);
        }
    }
    e.start = start;
    e.end = start.add_secs(if e.all_day { DAY } else { len * 60 });
    // «весь день» напоминает только накануне
    let all = e.all_day;
    e.reminder = e.reminder.filter(|m| !all || *m >= 1440);
    Ok(e)
}

fn repeat_text(r: &Rule) -> String {
    const SHORT: [&str; 7] = ["вс", "пн", "вт", "ср", "чт", "пт", "сб"];
    match r.freq {
        Freq::Daily => "каждый день".into(),
        Freq::Weekly if r.by_day == [1, 2, 3, 4, 5] => "по будням".into(),
        Freq::Weekly if !r.by_day.is_empty() => {
            let days: Vec<&str> = r.by_day.iter().map(|&d| SHORT[d as usize % 7]).collect();
            format!("по {}", days.join(", "))
        }
        Freq::Weekly => "каждую неделю".into(),
        Freq::Monthly => "каждый месяц".into(),
        Freq::Yearly => "каждый год".into(),
        Freq::Other => String::new(),
    }
}

/// «Отчёт — каждый день в 10:00, напомню за 10 мин».
fn event_text(e: &Event, h24: bool) -> String {
    let when = e.rule.as_ref().map_or_else(|| calendar::day_name(e.start), repeat_text);
    let mut s = format!("{} — {when}", e.title);
    if e.all_day {
        s.push_str(", весь день");
    } else {
        s.push_str(&format!(" в {}", remind::time(e.start, h24)));
    }
    if let Some(m) = e.reminder {
        s.push_str(&format!(", напомню за {}", calendar::minutes(m)));
    }
    s
}

/// Записать событие в свой календарь.
pub fn add_event(arg: &str, h24: bool) -> String {
    let mut e = match event(arg, caldata::now()) {
        Ok(e) => e,
        Err(why) => return format!("✗ {why}"),
    };
    let store = Store::load();
    let text = event_text(&e, h24);
    let same = |o: &&Event| o.local() && o.title == e.title && o.start == e.start && o.rule.is_some() == e.rule.is_some();
    if store.events.iter().any(|o| same(&o)) {
        return format!("✓ Уже в календаре: {text}");
    }
    e.color = Some(calsync::pick_color(&store.colors_on(e.start, None)).into());
    match calsync::save_event(e) {
        Ok(()) => format!("✓ В календаре: {text}"),
        Err(why) => format!("✗ Календарь: {why}"),
    }
}

/// Дела за период словами.
pub fn agenda(store: &Store, arg: &str, now: Dt, h24: bool) -> String {
    let today = now.date();
    let low = arg.trim().to_lowercase();
    let (from, days) = match low.as_str() {
        "" => (today, 1),
        "week" | "неделя" => (today, 7),
        "month" | "месяц" => (today, 30),
        d => match day(d, today) {
            Some(d) => (d, 1),
            None => return "✗ Не понял, за какой день показать календарь".into(),
        },
    };
    const MAX: usize = 30;
    let mut out = String::new();
    let mut last = None;
    let list = store.between(from, from.add_days(days));
    for o in list.iter().take(MAX) {
        let d = o.start.date().max(from);
        if last != Some(d) {
            let gap = if last.is_some() { "\n\n" } else { "" };
            out.push_str(&format!("{gap}{}:", calendar::cap(&calendar::day_long(d))));
            last = Some(d);
        }
        let e = &store.events[o.ev];
        let t = if e.all_day {
            "весь день".into()
        } else {
            format!("{}–{}", remind::time(o.start, h24), remind::time(o.end, h24))
        };
        out.push_str(&format!("\n• {t} — {}", e.title));
    }
    if list.len() > MAX {
        out.push_str(&format!("\n… и ещё {}", list.len() - MAX));
    }
    match out.is_empty() {
        true if days > 1 => "✓ В календаре на это время ничего нет".into(),
        true => format!("✓ {}: в календаре ничего нет", calendar::cap(&calendar::day_name(from))),
        false => out,
    }
}

pub fn reminders(items: &[Reminder], today: Dt, h24: bool) -> String {
    if items.is_empty() {
        return "✓ Напоминаний нет".into();
    }
    let list = items.iter().take(30).map(|r| format!("\n• {} — {}", remind::when_text(r, today, h24), r.text));
    format!("Напоминания:{}", list.collect::<String>())
}

/// Что удалять: название и уточнение — время «10:00» или `all`.
fn target(arg: &str) -> (String, Option<i64>, bool) {
    let (name, more) = arg.split_once('|').unwrap_or((arg, ""));
    let more = more.trim().to_lowercase();
    let name = name.trim().trim_matches(['"', '«', '»']).trim().to_lowercase();
    (name, clock(&more), matches!(more.as_str(), "all" | "все" | "всё"))
}

/// Номера подходящих: точное название важнее похожего.
fn found<'a>(name: &str, at: Option<i64>, list: impl Iterator<Item = (usize, &'a str, Dt)> + Clone) -> Vec<usize> {
    let pick = |f: &dyn Fn(&str) -> bool| -> Vec<usize> {
        let it = list.clone().filter(|(_, t, w)| f(&t.to_lowercase()) && at.is_none_or(|a| w.secs_of_day() == a));
        it.map(|x| x.0).collect()
    };
    if name.is_empty() {
        return Vec::new();
    }
    let exact = pick(&|t| t == name);
    if exact.is_empty() { pick(&|t| t.contains(name)) } else { exact }
}

/// Свои события под команду удаления; несколько без `all` — тоже все: решает тот, кто спросил.
fn event_hits(store: &Store, arg: &str) -> (Vec<usize>, bool) {
    let (name, at, all) = target(arg);
    let own = store.events.iter().enumerate().filter(|(_, e)| e.local());
    (found(&name, at, own.map(|(i, e)| (i, e.title.as_str(), e.start))), all)
}

fn bullets(list: impl ExactSizeIterator<Item = String>) -> String {
    const MAX: usize = 10;
    let more = list.len().saturating_sub(MAX);
    let mut s: String = list.take(MAX).map(|l| format!("\n• {l}")).collect();
    if more > 0 {
        s.push_str(&format!("\n… и ещё {more}"));
    }
    s
}

/// Что именно удалится — для кнопки «Выполнить». `None` — удалять нечего или неясно что.
pub fn what_event(arg: &str, h24: bool) -> Option<String> {
    let store = Store::load();
    let (hits, all) = event_hits(&store, arg);
    let text = |i: &usize| {
        let e = &store.events[*i];
        event_text(e, h24) + if e.rule.is_some() { " (вся серия)" } else { "" }
    };
    match hits.as_slice() {
        [] => None,
        [i] => Some(format!("Удалить из календаря: {}", text(i))),
        _ if all => Some(format!("Удалить из календаря, событий — {}:{}", hits.len(), bullets(hits.iter().map(text)))),
        _ => None,
    }
}

pub fn what_reminders(items: &[Reminder], arg: &str, today: Dt, h24: bool) -> Option<String> {
    let hits = drop_reminders(items, arg, today, h24).ok()?;
    let text = |i: &usize| format!("{} — {}", remind::when_text(&items[*i], today, h24), items[*i].text);
    Some(match hits.as_slice() {
        [i] => format!("Удалить напоминание: {}", text(i)),
        _ => format!("Удалить напоминания:{}", bullets(hits.iter().map(text))),
    })
}

/// Удалить свои события: отчёт и сами события, чтобы их можно было вернуть. Подошло несколько без `all` — не гадаем.
pub fn drop_event(arg: &str, h24: bool) -> (String, Vec<Event>) {
    let store = Store::load();
    let (hits, all) = event_hits(&store, arg);
    if hits.is_empty() {
        return ("✗ Не нашёл такого события в «Моём календаре»".into(), Vec::new());
    }
    if hits.len() > 1 && !all {
        let list = bullets(hits.iter().map(|&i| event_text(&store.events[i], h24)));
        return (format!("✗ Подходит несколько — уточни время или скажи «все»:{list}"), Vec::new());
    }
    let mut gone = Vec::new();
    for e in hits.iter().map(|&i| &store.events[i]) {
        match calsync::delete_event(&e.id) {
            Ok(()) => gone.push(e.clone()),
            Err(why) => return (format!("✗ Календарь: {why}"), gone),
        }
    }
    let said = match gone.as_slice() {
        [e] => format!("✓ Удалил из календаря: {}", e.title),
        _ => format!("✓ Удалил из календаря событий: {}", gone.len()),
    };
    (said, gone)
}

/// Какие напоминания удалить: номера по списку или готовый ответ.
pub fn drop_reminders(items: &[Reminder], arg: &str, today: Dt, h24: bool) -> Result<Vec<usize>, String> {
    let (name, at, all) = target(arg);
    let hits = found(&name, at, items.iter().enumerate().map(|(i, r)| (i, r.text.as_str(), r.when)));
    match hits.len() {
        0 => Err("✗ Не нашёл такого напоминания".into()),
        n if n > 1 && !all => {
            let list = hits.iter().take(10);
            let list = list.map(|&i| format!("\n• {} — {}", remind::when_text(&items[i], today, h24), items[i].text));
            Err(format!("✗ Подходит несколько — уточни время или скажи «все»:{}", list.collect::<String>()))
        }
        _ => Ok(hits),
    }
}

/// Погода словами: сейчас, завтра или на все дни прогноза.
pub fn weather(d: Option<&weather::Data>, arg: &str) -> String {
    let Some(d) = d else {
        return "✗ Погода ещё не загрузилась".into();
    };
    let line = |i: usize| {
        let x = d.days.get(i)?;
        let rain = if x.prob > 0 {
            format!(", осадки {}\u{a0}%", x.prob)
        } else {
            String::new()
        };
        Some(format!("{} {}: от {}° до {}°{rain}", x.name, x.date, weather::deg(x.min), weather::deg(x.max)))
    };
    let none = || "✗ Прогноза на этот день нет".to_string();
    match arg.trim().to_lowercase().as_str() {
        "tomorrow" | "завтра" => line(1).unwrap_or_else(none),
        "week" | "неделя" => {
            let all: Vec<String> = (0..d.days.len()).filter_map(line).collect();
            if all.is_empty() { none() } else { all.join("\n") }
        }
        _ => {
            let (t, f) = (weather::deg(d.temp), weather::deg(d.feels));
            let mut s = format!("Сейчас {t}°, ощущается как {f}°. {}.", weather::describe(d.code));
            s.push_str(&format!(" Днём до {}°, ветер {} м/с.", weather::deg(d.today_max), weather::num1(d.wind)));
            if !d.summary.is_empty() {
                s.push_str(&format!("\n{}", d.summary));
            }
            s
        }
    }
}

/// Чат показывает простой текст: `**жирный**`, `# заголовки` и `* списки` превращаем в обычные строки, код не трогаем.
pub fn plain(s: &str) -> String {
    let mut code = false;
    let line = |l: &str| {
        if l.trim_start().starts_with("```") {
            code = !code;
            return l.to_string();
        }
        if code {
            return l.to_string();
        }
        let pad = l.len() - l.trim_start().len();
        let (pad, body) = l.split_at(pad);
        let head = body.trim_start_matches('#');
        let hashes = body.len() - head.len();
        let body = if (1..=6).contains(&hashes) && head.starts_with(' ') {
            head.trim_start()
        } else {
            body
        };
        let body = match body.strip_prefix("* ").or_else(|| body.strip_prefix("- ")) {
            Some(b) => format!("• {b}"),
            None => body.into(),
        };
        format!("{pad}{}", unbold(&body))
    };
    s.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// Убрать пары `**`; «2**3» и то, что внутри `кода`, остаётся.
fn unbold(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(a) = rest.find("**") {
        let (before, tail) = (&rest[..a], &rest[a + 2..]);
        let fresh = !before.ends_with(char::is_alphanumeric) && (out.matches('`').count() + before.matches('`').count()) % 2 == 0;
        let end = tail
            .find("**")
            .filter(|&e| fresh && e > 0 && !tail.starts_with(' ') && !tail[..e].ends_with(' '));
        out.push_str(before);
        match end {
            Some(e) => {
                out.push_str(&tail[..e]);
                rest = &tail[e + 2..];
            }
            None => {
                out.push_str("**");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// вторник, 22 декабря 2026, 14:00
    fn now() -> Dt {
        Dt::new(2026, 12, 22, 14, 0, 0)
    }

    fn at(d: u32, h: u32, m: u32) -> Dt {
        Dt::new(2026, 12, d, h, m, 0)
    }

    #[test]
    fn отчёт_каждый_день_с_напоминанием() {
        let e = event("Отчёт | 2026-12-22 19:00 | repeat=daily | remind=10m", now()).unwrap();
        assert_eq!((e.title.as_str(), e.start, e.end), ("Отчёт", at(22, 19, 0), at(22, 19, 30)));
        assert_eq!((e.reminder, e.all_day, e.rule.as_ref().unwrap().freq), (Some(10), false, Freq::Daily));
        assert_eq!(event_text(&e, true), "Отчёт — каждый день в 19:00, напомню за 10 мин");
    }

    /// Просьба целиком, через настоящий файл календаря: четыре отчёта в день, список, удаление.
    #[test]
    fn отчёты_записались_и_удалились() {
        let _ = std::fs::create_dir_all(caldata::dir());
        for h in [10, 13, 16, 19] {
            let said = add_event(&format!("Отчёт ИИ | 2030-01-07 {h}:00 | repeat=daily | remind=10m"), true);
            assert_eq!(said, format!("✓ В календаре: Отчёт ИИ — каждый день в {h}:00, напомню за 10 мин"));
        }
        assert!(add_event("Отчёт ИИ | 2030-01-07 10:00 | repeat=daily", true).starts_with("✓ Уже в календаре"));
        let show = |d: &str| agenda(&Store::load(), d, Dt::new(2030, 1, 1, 12, 0, 0), true);
        assert_eq!(show("2030-01-09").matches("Отчёт ИИ").count(), 4);
        assert!(show("2030-01-09").starts_with("Среда, 9 января:\n• 10:00–10:30 — Отчёт ИИ\n• 13:00"));
        assert!(!show("tomorrow").contains("Отчёт ИИ"));
        assert!(drop_event("отчёт ии", true).0.starts_with("✗ Подходит несколько"));
        assert_eq!(what_event("отчёт ии", true), None);
        let what = "Удалить из календаря: Отчёт ИИ — каждый день в 13:00, напомню за 10 мин (вся серия)";
        assert_eq!(what_event("отчёт ии | 13:00", true).as_deref(), Some(what));
        let (said, gone) = drop_event("отчёт ии | 13:00", true);
        assert!(said.starts_with("✓ Удалил") && gone.len() == 1);
        // вернули — и удалили ещё раз
        gone.into_iter().for_each(|e| calsync::save_event(e).unwrap());
        assert_eq!(show("2030-01-09").matches("Отчёт ИИ").count(), 4);
        assert_eq!(drop_event("отчёт ии | 13:00", true).1.len(), 1);
        assert_eq!(show("2030-01-09").matches("Отчёт ИИ").count(), 3);
        assert_eq!(drop_event("отчёт ии | all", true).0, "✓ Удалил из календаря событий: 3");
        assert!(!show("2030-01-09").contains("Отчёт ИИ"));
    }

    #[test]
    fn даты_события() {
        let start = |w: &str| event(&format!("А | {w}"), now()).map(|e| (e.start, e.all_day));
        assert_eq!(start("завтра 9:00"), Ok((at(23, 9, 0), false)));
        assert_eq!(start("10:00"), Ok((at(22, 10, 0), false)));
        assert_eq!(start("2026-12-25"), Ok((at(25, 0, 0), true)));
        assert_eq!(start("25.12 18:30"), Ok((at(25, 18, 30), false)));
        assert_eq!(start("2026-12-25T18:30"), Ok((at(25, 18, 30), false)));
        assert_eq!(start("пятница 12:00"), Ok((at(25, 12, 0), false)));
        for bad in ["", "когда-нибудь", "2026-02-30 10:00", "25:00", "завтра в обед 10:00"] {
            assert!(start(bad).is_err(), "{bad}");
        }
        assert!(event(" | 10:00", now()).is_err() && event("А | 10:00 | repeat=иногда", now()).is_err());
    }

    #[test]
    fn повтор_начинается_с_подходящего_дня() {
        // суббота → понедельник
        let e = event("Планёрка | 2026-12-26 10:00 | repeat=weekdays | for=1h", now()).unwrap();
        assert_eq!((e.start, e.end), (at(28, 10, 0), at(28, 11, 0)));
        let e = event("Зал | 2026-12-22 18:00 | repeat=mo,th", now()).unwrap();
        assert_eq!((e.start, repeat_text(e.rule.as_ref().unwrap())), (at(24, 18, 0), "по пн, чт".into()));
        // «весь день»: за 10 минут напоминать не о чем, за день — можно
        assert_eq!(event("ДР | 2026-12-30 | remind=10m", now()).unwrap().reminder, None);
        assert_eq!(event("ДР | 2026-12-30 | repeat=yearly | remind=1d", now()).unwrap().reminder, Some(1440));
    }

    #[test]
    fn удаление_не_гадает() {
        let r = |text: &str, h: u32| Reminder {
            id: String::new(),
            text: text.into(),
            when: at(23, h, 0),
            daily: false,
        };
        let list = [r("Отчёт", 10), r("Отчёт", 13), r("Отчёт за год", 15), r("Позвонить маме", 9)];
        let go = |a: &str| drop_reminders(&list, a, now().date(), true);
        assert_eq!(go("маме"), Ok(vec![3]));
        assert_eq!(go("отчёт | 13:00"), Ok(vec![1]));
        assert_eq!(go("«Отчёт» | all"), Ok(vec![0, 1]));
        assert!(go("отчёт").unwrap_err().contains("завтра в 10:00"));
        assert!(go("").is_err() && go("| all").is_err() && go("зарядка").is_err());
    }

    #[test]
    fn разметка_превращается_в_текст() {
        assert_eq!(
            plain("1. **Дата**: на какой день?\n## Итог\n* раз\n- два"),
            "1. Дата: на какой день?\nИтог\n• раз\n• два"
        );
        for same in ["2**3 = 8 и 3**2", "```\n# a\nx = **y**\n```", "код `**kw**`", "#тег", "a ** b ** c", "**"] {
            assert_eq!(plain(same), same);
        }
    }

    #[test]
    fn сейчас_словами() {
        assert_eq!(context(now()).trim(), "Сейчас 2026-12-22 14:00, вторник, 22 декабря.");
    }
}
