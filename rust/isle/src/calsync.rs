//! Запись календаря и подключённые календари по ссылке iCal (Google, Outlook, Apple) — без входа в аккаунты и ключей.
//! Файлы общие с C#-версией: `calendar\events.json`, `calendar\feeds.json`, `calendar\feed-<id>.ics`.
//! Перед записью файл читается заново и меняется только своё: другая версия Isle могла его обновить.

use std::collections::HashMap;
use std::fs;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::caldata::{self, Dt, Event, Feed, Freq, PALETTE, Store, ics, to_json_dt};
use crate::http::Session;
use crate::journal;

const EVENTS: &str = "events.json";
const FEEDS: &str = "feeds.json";
/// Подключённые календари обновляются раз в полчаса.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// Свежее этого не трогаем: календарь только что скачала C#-версия или его только что подключили.
const FRESH: i64 = 25 * 60;
const FEED_COLORS: [&str; 6] = ["#60A5FA", "#F472B6", "#FBBF24", "#A78BFA", "#2DD4BF", "#FB923C"];
const AGENT: &str = concat!("Isle/", env!("CARGO_PKG_VERSION"), " (+https://github.com/Jeredpoi/-)");

/// Правки файлов по очереди: пишут и окно, и поток обновления.
static WRITE: Mutex<()> = Mutex::new(());

// ---------- файлы ----------

/// Список из файла. Нет файла — пусто; не прочитался — ошибка: пустым его затирать нельзя.
fn read<T: DeserializeOwned>(file: &str) -> Result<Vec<T>, String> {
    let text = match fs::read_to_string(caldata::dir().join(file)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(failed(file, &format!("{:?}", e.kind()))),
    };
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text).or_else(|e| {
        // место ошибки, а не её текст: в нём бывают куски названий событий
        let err = failed(file, &format!("строка {}, столбец {}", e.line(), e.column()));
        // прошлая удачная запись лежит рядом
        let saved = fs::read_to_string(caldata::dir().join(format!("{file}.bak"))).map_err(|_| err.clone())?;
        serde_json::from_str(&saved).map_err(|_| err)
    })
}

fn failed(file: &str, why: &str) -> String {
    journal::warn("calendar", &format!("{file}: {why}"));
    "Файл календаря не прочитался".into()
}

fn write(file: &str, text: &str) -> Result<(), String> {
    let path = caldata::dir().join(file);
    let tmp = caldata::dir().join(format!("{file}.tmp"));
    // прежняя версия — рядом: целая в .bak, испорченная в .bad (копию она затереть не должна)
    if file.ends_with(".json")
        && let Ok(was) = fs::read_to_string(&path)
    {
        let whole = serde_json::from_str::<Value>(was.trim_start_matches('\u{feff}')).is_ok();
        let _ = fs::copy(&path, caldata::dir().join(format!("{file}.{}", if whole { "bak" } else { "bad" })));
    }
    fs::create_dir_all(caldata::dir())
        .and_then(|_| fs::write(&tmp, text))
        .and_then(|_| fs::rename(&tmp, &path))
        .map_err(|e| {
            journal::warn("calendar", &format!("{file} не записался: {:?}", e.kind()));
            "Не получилось сохранить — диск занят или нет места".into()
        })
}

/// Прочитать список, поменять и записать. `change` вернула `false` — менять нечего.
fn edit<T: DeserializeOwned + Serialize>(file: &str, change: impl FnOnce(&mut Vec<T>) -> bool) -> Result<(), String> {
    let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = read(file)?;
    if !change(&mut list) {
        return Ok(());
    }
    write(file, &serde_json::to_string(&list).unwrap_or_default())
}

// ---------- свои события ----------

fn opt_dt(d: Option<Dt>) -> Value {
    d.map(|d| json!(to_json_dt(d))).unwrap_or(Value::Null)
}

/// Событие в виде `CalEvent`; незнакомые поля прежней записи остаются.
fn to_value(e: &Event, old: Option<&Value>) -> Value {
    let mut m: Map<String, Value> = old.and_then(Value::as_object).cloned().unwrap_or_default();
    let rule = match &e.rule {
        None => Value::Null,
        // частоту, которой здесь не знают, не портим
        Some(r) if r.freq == Freq::Other => m.get("Rule").cloned().unwrap_or(Value::Null),
        Some(r) => json!({
            "Freq": r.freq.name(),
            "Interval": r.interval,
            "Count": r.count,
            "Until": opt_dt(r.until),
            "ByDayNth": if r.nth.is_empty() { Value::Null } else { json!(r.nth.iter().map(caldata::nth_name).collect::<Vec<_>>()) },
            "ByDay": if r.by_day.is_empty() { Value::Null } else { json!(r.by_day) },
        }),
    };
    let ex: Vec<String> = e.ex.iter().map(|d| to_json_dt(*d)).collect();
    for (k, v) in [
        ("Id", json!(e.id)),
        ("Uid", json!(e.uid)),
        ("Title", json!(e.title)),
        ("Location", json!(e.location)),
        ("Start", json!(to_json_dt(e.start))),
        ("End", json!(to_json_dt(e.end))),
        ("AllDay", json!(e.all_day)),
        ("Reminder", json!(e.reminder)),
        ("Rule", rule),
        ("ExDates", if ex.is_empty() { Value::Null } else { json!(ex) }),
        ("RecurrenceId", opt_dt(e.rid)),
        ("Source", json!("local")),
        ("Color", json!(e.color)),
    ] {
        m.insert(k.into(), v);
    }
    Value::Object(m)
}

/// Где событие в файле. У записи без `Id` номер стоит в самом id («json-3»).
fn place(list: &[Value], id: &str) -> Option<usize> {
    let bare = |v: &Value| v.get("Id").and_then(Value::as_str).is_none();
    list.iter()
        .position(|v| v.get("Id").and_then(Value::as_str) == Some(id))
        .or_else(|| id.strip_prefix("json-")?.parse().ok().filter(|&n: &usize| list.get(n).is_some_and(bare)))
}

/// Записать своё событие: новое (пустой id) или изменённое.
pub fn save_event(mut e: Event) -> Result<(), String> {
    edit(EVENTS, |list: &mut Vec<Value>| {
        let at = if e.id.is_empty() { None } else { place(list, &e.id) };
        if e.id.is_empty() || e.id.starts_with("json-") {
            e.id = crate::clipimg::new_id();
        }
        match at {
            Some(i) => list[i] = to_value(&e, Some(&list[i])),
            None => list.push(to_value(&e, None)),
        }
        true
    })
}

pub fn delete_event(id: &str) -> Result<(), String> {
    edit(EVENTS, |list: &mut Vec<Value>| match place(list, id) {
        Some(i) => {
            list.remove(i);
            true
        }
        None => false,
    })
}

/// Цвет, которого в дне ещё нет, — случайный из свободных; все заняты — самый редкий.
pub fn pick_color<S: AsRef<str>>(used: &[S]) -> &'static str {
    let count = |c: &str| used.iter().filter(|u| u.as_ref().eq_ignore_ascii_case(c)).count();
    let free: Vec<&str> = PALETTE.into_iter().filter(|c| count(c) == 0).collect();
    if free.is_empty() {
        return PALETTE.into_iter().min_by_key(|c| count(c)).unwrap_or(PALETTE[0]);
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    free[(now / 100 % free.len() as u128) as usize]
}

/// Перенести события из файла .ics в свой календарь; уже перенесённые не повторяются. Возвращает, сколько добавлено.
pub fn import(path: &str) -> Result<usize, String> {
    let raw = fs::read(path).map_err(|_| "Файл не открылся".to_string())?;
    let text = String::from_utf8_lossy(&raw);
    if !text.contains("BEGIN:VCALENDAR") {
        return Err("Это не файл календаря (.ics)".into());
    }
    let found = ics::parse(&text, "local");
    let total = found.len();
    let store = Store::load();
    let mut known: Vec<(String, Option<Dt>)> = store
        .events
        .iter()
        .filter(|e| e.local())
        .filter_map(|e| Some((e.uid.clone()?, e.rid)))
        .collect();
    let mut days: HashMap<i64, Vec<String>> = HashMap::new();
    let mut fresh = Vec::new();
    for mut e in found {
        if let Some(uid) = &e.uid {
            let key = (uid.clone(), e.rid);
            if known.contains(&key) {
                continue;
            }
            known.push(key);
        }
        let used = days.entry(e.start.days()).or_insert_with(|| store.colors_on(e.start, None));
        let color = pick_color(used).to_string();
        used.push(color.clone());
        e.color = Some(color);
        e.id = crate::clipimg::new_id();
        fresh.push(to_value(&e, None));
    }
    let n = fresh.len();
    edit(EVENTS, |list: &mut Vec<Value>| {
        list.append(&mut fresh);
        n > 0
    })?;
    journal::info("calendar", &format!("импорт файла: добавлено {n} из {total}"));
    Ok(n)
}

// ---------- подключённые календари ----------

/// `webcal://` (так даёт ссылку Apple) и адрес без начала — это обычный https.
fn normalize(url: &str) -> String {
    let (url, low) = (url.trim(), url.trim().to_ascii_lowercase());
    for (from, to) in [
        ("webcal://", "https://"),
        ("webcals://", "https://"),
        ("https://", "https://"),
        ("http://", "http://"),
    ] {
        if low.starts_with(from) {
            return format!("{to}{}", &url[from.len()..]);
        }
    }
    format!("https://{url}")
}

fn guess_name(url: &str) -> &'static str {
    let u = url.to_ascii_lowercase();
    let has = |s: &str| u.contains(s);
    if has("google.com") {
        "Google"
    } else if has("outlook") || has("office365") || has("live.com") {
        "Outlook"
    } else if has("icloud.com") {
        "Apple"
    } else if has("yandex") {
        "Яндекс"
    } else {
        "Календарь"
    }
}

fn download(http: &Session, url: &str, id: &str) -> Result<(String, i64), String> {
    // адрес календаря секретный — в журнал только код ошибки
    let text = http.get(url).map_err(|e| {
        journal::warn("calendar", &format!("подключённый календарь не скачался: {}", e.code()));
        "нет связи или ссылка закрыта".to_string()
    })?;
    if !text.contains("BEGIN:VCALENDAR") {
        journal::warn("calendar", "по ссылке не календарь");
        return Err("по ссылке не календарь — нужна ссылка iCal (.ics)".into());
    }
    let n = ics::parse(&text, id).len() as i64;
    Ok((text, n))
}

fn ics_file(id: &str) -> String {
    format!("feed-{id}.ics")
}

fn connect(http: &Session, url: &str) -> Result<(String, i64), String> {
    let url = normalize(url);
    if read::<Feed>(FEEDS)?.iter().any(|f| f.url.as_deref() == Some(url.as_str())) {
        return Err("этот календарь уже подключён".into());
    }
    let id = crate::clipimg::new_id()[..10].to_string();
    let (text, n) = download(http, &url, &id)?;
    let name = guess_name(&url).to_string();
    write(&ics_file(&id), &text)?;
    edit(FEEDS, |list: &mut Vec<Feed>| {
        list.push(Feed {
            color: Some(FEED_COLORS[list.len() % FEED_COLORS.len()].into()),
            id: Some(id),
            name: Some(name.clone()),
            url: Some(url),
            last_sync: Some(to_json_dt(caldata::now())),
            error: None,
            count: n,
        });
        true
    })?;
    journal::info("calendar", &format!("календарь подключён: {n} событий"));
    Ok((name, n))
}

/// Отключить календарь: убрать из списка и удалить скачанное.
pub fn drop_feed(id: &str) -> Result<(), String> {
    edit(FEEDS, |list: &mut Vec<Feed>| {
        let n = list.len();
        list.retain(|f| f.id.as_deref() != Some(id));
        list.len() != n
    })?;
    let _ = fs::remove_file(caldata::dir().join(ics_file(id)));
    Ok(())
}

fn stale(f: &Feed, now: Dt) -> bool {
    f.error.is_some() || f.synced().is_none_or(|t| !(0..FRESH).contains(&(now.0 - t.0)))
}

/// Скачать всё, что устарело. `true` — что-то менялось.
fn refresh(http: &Session) -> bool {
    let Ok(list) = read::<Feed>(FEEDS) else { return false };
    let now = caldata::now();
    let mut any = false;
    for f in list.iter().filter(|f| stale(f, now)) {
        let (Some(id), Some(url)) = (f.id.as_deref(), f.url.as_deref()) else {
            continue;
        };
        let got = download(http, url, id);
        // пока качали, календарь могли отключить — тогда его не возвращаем
        let res = edit(FEEDS, |list: &mut Vec<Feed>| {
            let Some(f) = list.iter_mut().find(|f| f.id.as_deref() == Some(id)) else {
                return false;
            };
            match &got {
                Ok((text, n)) => {
                    if let Err(e) = write(&ics_file(id), text) {
                        f.error = Some(e);
                        return true;
                    }
                    journal::info("calendar", &format!("подключённый календарь обновлён: {n} событий"));
                    (f.count, f.error, f.last_sync) = (*n, None, Some(to_json_dt(caldata::now())));
                }
                Err(e) => f.error = Some(e.clone()),
            }
            true
        });
        any |= res.is_ok();
    }
    any
}

// ---------- поток ----------

enum Cmd {
    Connect(String),
    Import(String),
    /// вернулась сеть
    Network,
}

/// Чем кончилось то, что просили.
pub enum Done {
    Connected(Result<(String, i64), String>),
    Imported(Result<usize, String>),
    /// обновились файлы календарей
    Refreshed,
}

pub struct Sync {
    tx: Sender<Cmd>,
    done: Arc<Mutex<Vec<Done>>>,
}

impl Sync {
    /// Запустить поток. `msg` придёт окну `hwnd`, когда есть что забрать через `take`.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = channel();
        let done: Arc<Mutex<Vec<Done>>> = Default::default();
        let (d, t, h) = (done.clone(), tx.clone(), hwnd.0 as isize);
        let _ = std::thread::Builder::new().name("calendar".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let say = move |r: Done| {
                d.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(0), LPARAM(0));
                }
            };
            if let Err(e) = run(rx, t, say) {
                journal::warn("calendar", &format!("обновление календарей остановилось: {}", e.code()));
            }
        });
        Self { tx, done }
    }

    pub fn connect(&self, url: String) {
        let _ = self.tx.send(Cmd::Connect(url));
    }

    pub fn import(&self, path: String) {
        let _ = self.tx.send(Cmd::Import(path));
    }

    pub fn take(&self) -> Vec<Done> {
        std::mem::take(&mut *self.done.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, say: impl Fn(Done)) -> windows::core::Result<()> {
    let http = Session::new(AGENT, 20_000)?;
    let net = Mutex::new(tx);
    let token = NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(move |_| {
        if let Ok(t) = net.lock() {
            let _ = t.send(Cmd::Network);
        }
        Ok(())
    }))
    .ok();
    // при запуске сеть занята погодой и обложками — календари чуть позже
    let mut next = Instant::now() + Duration::from_secs(5);
    loop {
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Cmd::Connect(url)) => say(Done::Connected(connect(&http, &url))),
            Ok(Cmd::Import(path)) => say(Done::Imported(import(&path))),
            // событий обычно пачка — обновляем один раз, через несколько секунд; свежие `refresh` пропустит сам
            Ok(Cmd::Network) => next = next.min(Instant::now() + Duration::from_secs(4)),
            Err(RecvTimeoutError::Timeout) => {
                if refresh(&http) {
                    say(Done::Refreshed);
                }
                next = Instant::now() + EVERY;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(t) = token {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(t);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ссылки() {
        assert_eq!(normalize(" webcal://p1.icloud.com/a "), "https://p1.icloud.com/a");
        assert_eq!(normalize("HTTPS://x.ru/A.ics"), "https://x.ru/A.ics");
        assert_eq!(normalize("calendar.google.com/x"), "https://calendar.google.com/x");
        assert_eq!(normalize("http://10.0.0.2/a.ics"), "http://10.0.0.2/a.ics");
        assert_eq!(guess_name("https://calendar.google.com/x"), "Google");
        assert_eq!(guess_name("https://example.com/x"), "Календарь");
    }

    #[test]
    fn событие_в_файл_и_обратно() {
        let old = json!({"Id": "a", "Чужое": 5, "Title": "было"});
        let e = Event {
            id: "a".into(),
            title: "Стало".into(),
            start: Dt::new(2026, 11, 5, 9, 0, 0),
            end: Dt::new(2026, 11, 5, 10, 30, 0),
            rule: Some(caldata::Rule {
                freq: Freq::Weekly,
                interval: 2,
                count: None,
                until: Some(Dt::ymd(2027, 1, 1)),
                by_day: vec![1, 4],
                nth: vec![(-1, 4)],
            }),
            ex: vec![Dt::new(2026, 11, 19, 9, 0, 0)],
            source: "local".into(),
            reminder: Some(10),
            ..Default::default()
        };
        let v = to_value(&e, Some(&old));
        assert_eq!(v["Чужое"], 5);
        assert_eq!(v["Rule"]["ByDay"], json!([1, 4]));
        assert_eq!(v["Rule"]["ByDayNth"], json!(["-1TH"]));
        let back = caldata::from_value(v, 0).unwrap();
        assert_eq!((back.title.as_str(), back.start, back.end, back.reminder), ("Стало", e.start, e.end, Some(10)));
        let r = back.rule.unwrap();
        assert_eq!(
            (r.freq, r.interval, r.until, r.by_day),
            (Freq::Weekly, 2, Some(Dt::ymd(2027, 1, 1)), vec![1, 4])
        );
        assert_eq!(back.ex, e.ex);
    }

    #[test]
    fn место_в_файле() {
        let l = [json!({"Id": "a"}), json!({"Title": "без id"})];
        assert_eq!(place(&l, "a"), Some(0));
        assert_eq!(place(&l, "json-1"), Some(1));
        assert_eq!(place(&l, "json-0"), None);
        assert_eq!(place(&l, "нет"), None);
    }

    #[test]
    fn цвет_без_повторов() {
        assert_eq!(pick_color(&PALETTE[..7]), PALETTE[7]);
        let mut all = PALETTE.to_vec();
        all.extend(&PALETTE[1..]);
        assert_eq!(pick_color(&all), PALETTE[0]);
    }

    #[test]
    fn свежие_не_качаем() {
        let now = Dt::new(2026, 11, 5, 12, 0, 0);
        let f = |min: i64, error: Option<&str>| Feed {
            last_sync: Some(to_json_dt(now.add_secs(-60 * min))),
            error: error.map(Into::into),
            ..Default::default()
        };
        assert!(!stale(&f(10, None), now));
        assert!(stale(&f(10, Some("нет связи")), now));
        assert!(stale(&f(31, None), now));
        // часы перевели назад: «будущее» обновление не должно остановить календарь
        assert!(stale(&f(-90, None), now));
        assert!(stale(&Feed::default(), now));
    }
}
