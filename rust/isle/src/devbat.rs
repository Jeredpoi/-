//! Мышь, наушники или клавиатура садятся — красная плашка. Как `DeviceBattery` C#-версии: заряд Bluetooth знает
//! Windows, устройства Logitech на приёмнике — программа G HUB через свой локальный адрес (протокол не описан,
//! поэтому всё «по возможности», молча). Имена устройств в журнал не пишутся.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::controls::kind_path;
use crate::sysctl::{self, Device, Kind};
use crate::toast::{Action, Status};
use crate::{App, ai, http, journal, theme};
use serde_json::Value;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Главному окну: кто-то садится (`on_devices`).
pub const WM_DEVBAT: u32 = WM_APP + 0x5B;

const EVERY: Duration = Duration::from_secs(300);
/// выше этого — пороги показываются заново
const RESET: u8 = 30;

static WANT: AtomicBool = AtomicBool::new(true);
static NEWS: Mutex<Vec<(Kind, String, u8)>> = Mutex::new(Vec::new());
/// G HUB молчит — об этом одна строка за запуск
static WARNED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Default, Debug, PartialEq)]
struct Reading {
    key: String,
    name: String,
    kind: Kind,
    /// `None` — устройство есть, а заряд неизвестен
    percent: Option<u8>,
    charging: bool,
    /// само устройство говорит «мало»
    low: bool,
}

pub fn apply(s: &crate::settings::Settings) {
    WANT.store(ai::flag(s, "DeviceBatteryToasts", true), Relaxed);
}

pub fn start(hwnd: HWND) {
    let hwnd = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("isle-devbat".into()).spawn(move || {
        let (tx, rx) = channel();
        // подключили — заряд Windows узнаёт не сразу, проверим чуть позже
        let _watch = sysctl::bt_watch(move || {
            let _ = tx.send(());
        });
        let mut shown = HashMap::new();
        let mut next = Instant::now() + Duration::from_secs(45);
        loop {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(()) => {
                    next = next.min(Instant::now() + Duration::from_secs(20));
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                // наблюдатель не запустился — остаётся опрос
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(next.saturating_duration_since(Instant::now())),
            }
            next = Instant::now() + EVERY;
            if WANT.load(Relaxed) && check(&mut shown) {
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_DEVBAT, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

/// Опросить всех; `true` — есть что показать.
fn check(shown: &mut HashMap<String, u8>) -> bool {
    let mut all: Vec<Reading> = if sysctl::bluetooth() == Some(true) { sysctl::bt_paired() } else { Vec::new() }
        .into_iter()
        .filter(|d| d.connected && d.battery.is_some())
        .map(|d| Reading {
            key: format!("bt:{}", if d.container.is_empty() { &d.name } else { &d.container }),
            name: d.name,
            kind: d.kind,
            percent: d.battery,
            ..Default::default()
        })
        .collect();
    // мышь Logitech по Bluetooth видят и Windows, и G HUB — хватит одного показания
    for r in ghub() {
        if !all.iter().any(|a| same(&a.name, &r.name)) {
            all.push(r);
        }
    }
    let list: Vec<String> = all.iter().filter_map(|r| Some(format!("{:?} {}%", r.kind, r.percent?))).collect();
    journal::debug(
        "devbattery",
        &format!("с зарядом: {}", if list.is_empty() { "никого".into() } else { list.join(", ") }),
    );
    let mut news = Vec::new();
    for r in all {
        let Some(p) = r.percent.filter(|p| *p <= 100) else { continue };
        let (state, show) = threshold(shown.get(&r.key).copied().unwrap_or(0), p, r.charging, r.low);
        if state == 0 {
            shown.remove(&r.key);
        } else {
            shown.insert(r.key, state);
        }
        if show {
            journal::info("devbattery", &format!("мало заряда: {:?}, {p}%", r.kind));
            news.push((r.kind, r.name, p));
        }
    }
    let any = !news.is_empty();
    NEWS.lock().unwrap_or_else(|e| e.into_inner()).extend(news);
    any
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Пороги 20, 10 и 5 % — каждый один раз, пока не зарядят. Вернёт (какой порог показан, показать ли сейчас).
fn threshold(was: u8, percent: u8, charging: bool, low: bool) -> (u8, bool) {
    if charging || percent > RESET {
        return (0, false);
    }
    let level = [5, 10, 20].into_iter().find(|t| percent <= *t).or(low.then_some(20));
    match level {
        Some(l) if was == 0 || l < was => (l, true),
        _ => (was, false),
    }
}

fn status(kind: Kind, name: &str, p: u8) -> Status {
    let title = match kind {
        Kind::Mouse => "Мышь садится",
        Kind::Audio => "Наушники садятся",
        Kind::Keyboard => "Клавиатура садится",
        Kind::Gamepad => "Геймпад садится",
        _ => "",
    };
    let left = format!("Осталось {p}\u{a0}%");
    let who = if name.trim().is_empty() { "Устройство" } else { name.trim() };
    // у известного типа имя — в подписи (вдруг мышей две), у остальных — в заголовке
    let (title, sub) = match title {
        "" => (format!("{who} — мало заряда"), left),
        t if name.trim().is_empty() => (t.into(), left),
        t => (t.into(), format!("{left} · {who}")),
    };
    Status {
        title,
        sub,
        icon: kind_path(kind),
        accent: theme::status::ERROR,
        action: Action::None,
        ms: 5000,
        important: p <= 5,
    }
}

impl App {
    pub fn on_devices(&mut self) {
        let news = std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()));
        for (kind, name, p) in news {
            // «Не беспокоить» пропускает только совсем севших
            if p <= 5 || !self.settings.do_not_disturb {
                self.show_status(status(kind, &name, p));
            }
        }
    }
}

/// Устройства Logitech — в список Bluetooth: чего там нет, добавить, у остальных дополнить заряд.
pub fn with_ghub(mut list: Vec<Device>) -> Vec<Device> {
    for r in ghub() {
        // без названия — хотя бы что это
        let name = match (r.name.trim(), r.kind) {
            ("", Kind::Mouse) => "Мышь Logitech",
            ("", Kind::Keyboard) => "Клавиатура Logitech",
            ("", Kind::Audio) => "Наушники Logitech",
            ("", _) if r.percent.is_none() => continue,
            ("", _) => "Устройство Logitech",
            (n, _) => n,
        }
        .to_string();
        match list.iter_mut().find(|d| same(&d.name, &name)) {
            Some(d) => d.battery = d.battery.or(r.percent),
            None => list.push(Device {
                name,
                kind: r.kind,
                connected: true,
                battery: r.percent,
                container: String::new(),
            }),
        }
    }
    list.sort_by_key(|d| (!d.connected, d.name.to_lowercase()));
    list
}

// ---------- G HUB ----------

fn ghub() -> Vec<Reading> {
    if !crate::running::process(&["lghub_agent.exe", "lghub.exe"]) {
        return Vec::new();
    }
    let talk = || -> windows::core::Result<Talk> {
        let ws = http::Socket::open("localhost", 9010, "/", "Sec-WebSocket-Protocol: json\r\nOrigin: file://\r\n", 3000)?;
        let mut t = Talk::default();
        let ask = |path: &str| ws.send(&serde_json::json!({"msgId": "", "verb": "GET", "path": path}).to_string());
        ask("/devices/list")?;
        let end = Instant::now() + Duration::from_secs(6);
        while !t.done() && Instant::now() < end {
            // молчание или обрыв — берём то, что успели узнать
            let Ok(Some(s)) = ws.receive() else { break };
            for id in t.hear(&s) {
                ask(&format!("/battery/{id}/state"))?;
            }
        }
        Ok(t)
    };
    match talk() {
        Ok(t) if t.listed => return t.readings(),
        Ok(_) => journal::debug("devbattery", "G HUB: нет списка устройств"),
        Err(e) => journal::debug("devbattery", &format!("G HUB: не подключился ({})", e.code())),
    }
    if !WARNED.swap(true, Relaxed) {
        journal::info("devbattery", "G HUB: нет ответа или формат не распознан");
    }
    Vec::new()
}

/// Разговор с G HUB: что уже ответил и чего ждём.
#[derive(Default)]
struct Talk {
    listed: bool,
    devices: HashMap<String, (String, Kind)>,
    waiting: HashSet<String>,
    charge: HashMap<String, (u8, bool, bool)>,
}

impl Talk {
    fn done(&self) -> bool {
        self.listed && self.waiting.is_empty()
    }

    /// Разобрать сообщение; вернёт, про чей заряд спросить.
    fn hear(&mut self, text: &str) -> Vec<String> {
        let mut ask = Vec::new();
        let Ok(v) = serde_json::from_str::<Value>(text) else { return ask };
        let path = v["path"].as_str().unwrap_or_default();
        let of = path.strip_prefix("/battery/").and_then(|p| p.strip_suffix("/state"));
        // отказ: батареи нет или устройство не на связи
        if v["result"]["code"].as_str().is_some_and(|c| !c.eq_ignore_ascii_case("SUCCESS")) {
            if let Some(id) = of {
                self.waiting.remove(id);
            }
            return ask;
        }
        let p = &v["payload"];
        if path == "/devices/list" {
            self.listed = true;
            for d in p["deviceInfos"].as_array().into_iter().flatten() {
                let Some(id) = d["id"].as_str().filter(|i| !i.is_empty() && !i.contains('/')) else {
                    continue;
                };
                let state = d["state"].as_str().unwrap_or_default().to_uppercase();
                if ["ABSENT", "NOT_CONNECTED", "DISCONNECTED", "INACTIVE"].iter().any(|s| state.contains(s)) {
                    continue;
                }
                let name = ["extendedDisplayName", "displayName", "name"].iter().find_map(|k| d[*k].as_str());
                let kind = kind_of(d["deviceType"].as_str().unwrap_or_default());
                self.devices.insert(id.into(), (name.unwrap_or_default().into(), kind));
                if d["capabilities"]["hasBatteryStatus"] != Value::Bool(false) && self.waiting.insert(id.into()) {
                    ask.push(id.into());
                }
            }
        } else if path.starts_with("/battery/") && p.is_object() {
            let Some(id) = p["deviceId"].as_str().or(p["id"].as_str()).or(of).map(String::from) else {
                return ask;
            };
            let num = |k: &str| p[k].as_f64().or_else(|| p[k].as_str()?.parse().ok());
            let yes = |keys: &[&str]| keys.iter().any(|k| p[*k] == Value::Bool(true));
            if p["isConnected"] == Value::Bool(false) {
                self.charge.remove(&id);
                self.waiting.remove(&id);
            } else if let Some(n) = ["percentage", "batteryLevel", "level"].iter().find_map(|k| num(k)) {
                self.waiting.remove(&id);
                let n = n.round().clamp(0.0, 100.0) as u8;
                self.charge
                    .insert(id, (n, yes(&["charging", "isCharging"]), yes(&["critical", "isLow", "low"])));
            }
        }
        ask
    }

    fn readings(self) -> Vec<Reading> {
        self.devices
            .into_iter()
            .map(|(id, (name, kind))| {
                // 0 % у выключенной мыши — не «садится», а просто нет связи
                let c = self.charge.get(&id).filter(|c| c.0 > 0);
                Reading {
                    key: format!("ghub:{id}"),
                    name,
                    kind,
                    percent: c.map(|c| c.0),
                    charging: c.is_some_and(|c| c.1),
                    low: c.is_some_and(|c| c.2),
                }
            })
            .collect()
    }
}

fn kind_of(t: &str) -> Kind {
    let t = t.to_uppercase();
    let has = |w: &[&str]| w.iter().any(|w| t.contains(w));
    if has(&["MOUSE"]) {
        Kind::Mouse
    } else if has(&["KEYBOARD"]) {
        Kind::Keyboard
    } else if has(&["HEADSET", "HEADPHONE", "SPEAKER"]) {
        Kind::Audio
    } else if has(&["GAMEPAD", "CONTROLLER", "WHEEL", "JOYSTICK"]) {
        Kind::Gamepad
    } else {
        Kind::Other
    }
}

#[cfg(test)]
pub fn sample() -> Status {
    status(Kind::Mouse, "MX Master 3S", 15)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn пороги() {
        assert_eq!(threshold(0, 50, false, false), (0, false));
        assert_eq!(threshold(0, 19, false, false), (20, true));
        assert_eq!(threshold(20, 18, false, false), (20, false));
        assert_eq!(threshold(20, 9, false, false), (10, true));
        assert_eq!(threshold(10, 4, false, false), (5, true));
        // между 20 и 30 не сбрасываем, чтобы не мигало на границе
        assert_eq!(threshold(20, 25, false, false), (20, false));
        assert_eq!(threshold(20, 31, false, false), (0, false));
        assert_eq!(threshold(5, 6, true, false), (0, false));
        assert_eq!(threshold(0, 28, false, true), (20, true));
    }

    #[test]
    fn ответы_g_hub() {
        let mut t = Talk::default();
        assert!(t.hear("не json").is_empty() && !t.done());
        let ask = t.hear(
            r#"{"path":"/devices/list","payload":{"deviceInfos":[
              {"id":"dev1","extendedDisplayName":"G502","deviceType":"MOUSE","state":"ACTIVE"},
              {"id":"dev2","displayName":"G PRO","deviceType":"HEADSET"},
              {"id":"dev3","name":"Lamp","deviceType":"LIGHT","capabilities":{"hasBatteryStatus":false}},
              {"id":"dev4","name":"Old","deviceType":"MOUSE","state":"NOT_CONNECTED"}]}}"#,
        );
        assert_eq!(ask, ["dev1", "dev2"]);
        t.hear(r#"{"path":"/battery/dev1/state","payload":{"percentage":17.6,"charging":false}}"#);
        assert!(!t.done());
        t.hear(r#"{"path":"/battery/dev2/state","result":{"code":"NO_SUCH_PATH"}}"#);
        assert!(t.done());
        let mut r = t.readings();
        r.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!((r.len(), r[0].percent, r[0].kind), (3, Some(18), Kind::Mouse));
        assert_eq!((r[1].percent, r[1].kind), (None, Kind::Audio));
    }
}
