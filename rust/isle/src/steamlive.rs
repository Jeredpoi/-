//! «Точная скорость Steam»: сводка загрузки от самого Steam — та, из которой он рисует свою страницу загрузок.
//! Окно Steam — встроенный браузер; запущенный с нужным ключом, он открывает на 127.0.0.1 отладчик, и там можно
//! подписаться на сводку. Как `SteamClientApi` в C#, но Steam перезапускается только по кнопке в настройках.
//! Нет связи — загрузка считается по журналу Steam, как раньше. Названия игр в журнал Isle не пишутся.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use crate::http::{Session, Socket};
use crate::{journal, running};
use serde_json::{Value, json};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, w};

const DEBUG: &str = "-cef-enable-debugging";
const PORT: &str = "-devtools-port";
/// свой порт, чтобы не мешать программам на 8080; старый Steam ключа не понимает и открывает 8080
const PORTS: [u16; 2] = [47852, 8080];
const FLAG_FILE: &str = ".cef-enable-remote-debugging";
const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Overview {
    pub app: u32,
    pub state: String,
    pub paused: bool,
    pub got: u64,
    pub total: u64,
    /// байт в секунду
    pub net: f64,
    /// 0…100
    pub percent: f64,
    /// секунд до конца; 0 — неизвестно
    pub left: f64,
}

impl Overview {
    pub fn active(&self) -> bool {
        self.app != 0 && !self.paused && !matches!(self.state.to_lowercase().as_str(), "" | "none" | "stopping")
    }

    pub fn progress(&self) -> f64 {
        let part = if self.total > 0 { self.got as f64 / self.total as f64 } else { 0.0 };
        (if self.percent > 0.0 { self.percent / 100.0 } else { part }).clamp(0.0, 1.0)
    }

    /// Этап по-русски, как в Steam.
    pub fn phase(&self) -> &'static str {
        let s = self.state.to_lowercase();
        let has = |v: &[&str]| v.iter().any(|x| s.contains(x));
        if has(&["download"]) {
            "Загрузка"
        } else if has(&["install", "commit"]) {
            "Установка"
        } else if has(&["verif", "valid"]) {
            "Проверка файлов"
        } else if has(&["stag"]) {
            "Распаковка"
        } else if has(&["start", "prealloc", "reconfig"]) {
            "Подготовка"
        } else {
            "Steam"
        }
    }
}

static ON: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Overview>> = Mutex::new(None);

/// Последняя сводка; `None` — связи со Steam нет.
pub fn last() -> Option<Overview> {
    ON.load(Relaxed).then(|| LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()).flatten()
}

static LINKED: AtomicBool = AtomicBool::new(false);

/// Связь со Steam сейчас есть.
pub fn linked() -> bool {
    LINKED.load(Relaxed)
}

fn put(o: Option<Overview>) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = o;
}

pub fn apply(s: &crate::settings::Settings) {
    let on = crate::ai::flag(s, "SteamExactSpeed", true);
    let was = ON.swap(on, Relaxed);
    if on && !STARTED.swap(true, Relaxed) {
        let _ = std::thread::Builder::new().name("isle-steam".into()).spawn(listen);
    } else if was && !on {
        // выключили — убираем за собой ключ запуска
        std::thread::spawn(|| {
            if let Some(root) = crate::downloads::steam_root() {
                let _ = std::fs::remove_file(root.join(FLAG_FILE));
            }
            autostart(false);
        });
    }
}

fn listen() {
    let mut said = String::new();
    loop {
        let mut pause = 15;
        if ON.load(Relaxed) && running::process(&["steam.exe"]) {
            let end = match port() {
                None => "Steam запущен без доступа к загрузкам".to_string(),
                Some(p) => {
                    pause = 5;
                    follow(p).err().unwrap_or_default()
                }
            };
            LINKED.store(false, Relaxed);
            put(None);
            // одну и ту же причину не повторяем
            if end != said {
                journal::info("steam", &format!("точная скорость: {end}"));
                said = end;
            }
        }
        std::thread::sleep(Duration::from_secs(pause));
    }
}

/// Порт, где отвечает именно Steam, а не другая программа.
fn port() -> Option<u16> {
    let s = Session::new("Isle", 1500).ok()?;
    PORTS.into_iter().find(|p| {
        let r = s.get(&format!("http://127.0.0.1:{p}/json/version")).unwrap_or_default().to_lowercase();
        r.contains("steam") || r.contains("valve")
    })
}

const PROBE: &str = "(typeof SteamClient!=='undefined'&&!!SteamClient.Downloads&&typeof SteamClient.Downloads.RegisterForDownloadOverview==='function')";
/// каждую новую сводку Steam сам передаёт в «привязку» isleDl; историю скорости (18 КБ) не берём
const SUBSCRIBE: &str = "(()=>{try{if(window.__isleDl&&window.__isleDl.unregister)window.__isleDl.unregister();}catch(e){}\
window.__isleDl=SteamClient.Downloads.RegisterForDownloadOverview(o=>{try{isleDl(JSON.stringify({...o,history:0}))}catch(e){}});return true;})()";

/// Подписаться и слушать, пока связь не кончится; ошибка — почему кончилась.
fn follow(port: u16) -> Result<(), String> {
    let code = |e: windows::core::Error| format!("связь оборвалась ({})", e.code());
    let list = Session::new("Isle", 1500)
        .and_then(|s| s.get(&format!("http://127.0.0.1:{port}/json")))
        .map_err(code)?;
    for path in pages(&list) {
        // молчание — тоже повод подключиться заново
        let Ok(ws) = Socket::open("127.0.0.1", port, &path, "", 300_000) else {
            continue;
        };
        if call(&ws, 1, "Runtime.evaluate", json!({"expression": PROBE, "returnByValue": true}))?["result"]["value"] != true {
            continue;
        }
        call(&ws, 2, "Runtime.enable", json!({}))?;
        call(&ws, 3, "Runtime.addBinding", json!({"name": "isleDl"}))?;
        call(&ws, 4, "Runtime.evaluate", json!({"expression": SUBSCRIBE, "returnByValue": true}))?;
        LINKED.store(true, Relaxed);
        journal::info("steam", "точная скорость: работает");
        while let Some(m) = ws.receive().map_err(code)? {
            if !ON.load(Relaxed) {
                return Err("выключена".into());
            }
            event(&serde_json::from_str(&m).unwrap_or_default());
        }
        return Err("Steam закрыл связь".into());
    }
    Err("у Steam нет страницы загрузок".into())
}

/// Адреса страниц Steam; общая — первой.
fn pages(list: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(list).unwrap_or_default();
    let mut out: Vec<(bool, String)> = Vec::new();
    for p in v.as_array().into_iter().flatten() {
        let title = p["title"].as_str().unwrap_or_default().to_lowercase();
        let ws = p["webSocketDebuggerUrl"].as_str().unwrap_or_default();
        if let Some((_, path)) = ws.strip_prefix("ws://").and_then(|r| r.split_once('/')) {
            out.push((!(title.contains("sharedjscontext") || title.contains("shared context")), format!("/{path}")));
        }
    }
    out.sort_by_key(|p| p.0);
    out.into_iter().map(|p| p.1).collect()
}

/// Запрос к странице; сводки, пришедшие раньше ответа, не теряются.
fn call(ws: &Socket, id: u32, method: &str, params: Value) -> Result<Value, String> {
    let bad = |e: windows::core::Error| format!("{method}: {}", e.code());
    ws.send(&json!({"id": id, "method": method, "params": params}).to_string()).map_err(bad)?;
    for _ in 0..500 {
        let Some(m) = ws.receive().map_err(bad)? else { break };
        let v: Value = serde_json::from_str(&m).unwrap_or_default();
        if v["id"] != id {
            event(&v);
        } else if v["error"].is_object() || v["result"]["exceptionDetails"].is_object() {
            return Err(format!("{method}: Steam ответил отказом"));
        } else {
            return Ok(v["result"].clone());
        }
    }
    Err(format!("{method}: нет ответа"))
}

fn event(v: &Value) {
    if v["method"] == "Runtime.bindingCalled"
        && v["params"]["name"] == "isleDl"
        && let Some(o) = v["params"]["payload"].as_str().and_then(parse)
    {
        put(Some(o));
    }
}

/// `None` — не сводка или загрузка на другом компьютере.
fn parse(text: &str) -> Option<Overview> {
    let o: Value = serde_json::from_str(text).ok()?;
    o.as_object()?;
    if !matches!(o["remote_client_id"].to_string().trim_matches('"'), "null" | "0" | "") {
        return None;
    }
    let num = |v: &Value| v.as_f64().unwrap_or(0.0).max(0.0);
    // progress[2] — скачивание; старый Steam присылал отдельные поля
    let dl = &o["progress"][2];
    let (mut got, mut total) = (num(&dl["bytes_in_progress"]), num(&dl["bytes_total"]));
    if total == 0.0 {
        (got, total) = (num(&o["update_bytes_downloaded"]), num(&o["update_bytes_to_download"]));
    }
    let left = o.get("overall_estimated_time_remaining_sec").unwrap_or(&o["update_seconds_remaining"]);
    Some(Overview {
        app: num(&o["update_appid"]) as u32,
        state: o["update_state"].as_str().unwrap_or_default().into(),
        paused: o["paused"] == true,
        got: got as u64,
        total: total as u64,
        net: num(&o["update_network_bytes_per_second"]),
        percent: num(&o["overall_percent_complete"]),
        left: num(left),
    })
}

// ---------- включение ----------

/// Кнопка в настройках: перезапустить Steam с ключом. Игру не прерываем и процессы силой не завершаем.
pub fn connect() -> Result<String, String> {
    let steam = || running::process(&["steam.exe"]);
    let root = crate::downloads::steam_root().ok_or("Steam не найден")?;
    let exe = root.join("steam.exe");
    if !exe.is_file() {
        return Err("Steam не найден".into());
    }
    if port().is_some() {
        autostart(true);
        return Ok("Уже работает".into());
    }
    if playing() {
        return Err("сначала закрой игру".into());
    }
    let start = |args: &[&str]| Command::new(&exe).args(args).creation_flags(0x0800_0000).spawn();
    let fail = |e: std::io::Error| format!("Steam не запустился ({:?})", e.kind());
    if steam() {
        start(&["-shutdown"]).map_err(fail)?;
        for _ in 0..60 {
            if !steam() {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        if steam() {
            return Err("Steam не закрылся — закрой его сам и нажми ещё раз".into());
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
    let own = PORTS[0].to_string();
    start(&["-silent", DEBUG, PORT, &own]).map_err(fail)?;
    autostart(true);
    for _ in 0..60 {
        std::thread::sleep(Duration::from_secs(2));
        if port().is_some() {
            journal::info("steam", "точная скорость: включена кнопкой");
            return Ok("Готово — цифры теперь из самого Steam".into());
        }
    }
    Err("Steam запустился, но данные не отдаёт".into())
}

/// Идёт ли игра. Номер Steam иногда не стирает после выхода — сверяемся с самой игрой.
fn playing() -> bool {
    let num = |key: &str, name: PCWSTR| {
        let (mut v, mut n) = (0u32, 4u32);
        let to = Some(&mut v as *mut u32 as *mut _);
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name, RRF_RT_REG_DWORD, None, to, Some(&mut n)) };
        if r == ERROR_SUCCESS { v } else { 0 }
    };
    let id = num(r"Software\Valve\Steam", w!("RunningAppID"));
    id != 0 && num(&format!(r"Software\Valve\Steam\Apps\{id}"), w!("Running")) != 0
}

/// Наши ключи убрать и, если нужно, дописать заново.
fn args(cmd: &str, add: bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut words = cmd.split(' ').peekable();
    while let Some(word) = words.next() {
        if word.eq_ignore_ascii_case(PORT) {
            words.next_if(|n| n.parse::<u16>().is_ok());
        } else if !word.eq_ignore_ascii_case(DEBUG) {
            out.push(word);
        }
    }
    let clean = out.join(" ").trim().to_string();
    if add { format!("{clean} {DEBUG} {PORT} {}", PORTS[0]) } else { clean }
}

/// Автозапуск Steam вместе с Windows — с ключом. Нет автозапуска — не создаём.
fn autostart(add: bool) {
    let mut buf = [0u16; 2048];
    let mut n = size_of_val(&buf) as u32;
    let to = Some(buf.as_mut_ptr().cast());
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Steam"), RRF_RT_REG_SZ, None, to, Some(&mut n)) };
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    if r != ERROR_SUCCESS || len == 0 {
        return;
    }
    let was = String::from_utf16_lossy(&buf[..len]);
    let new = args(&was, add);
    if new != was.trim() {
        let v: Vec<u16> = new.encode_utf16().chain([0]).collect();
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Steam"), REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2) };
        if r != ERROR_SUCCESS {
            journal::info("steam", &format!("автозапуск не изменился: {}", r.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn сводка_steam() {
        let t = r#"{"update_appid":570,"update_state":"Downloading","paused":false,"remote_client_id":"0","overall_percent_complete":42,
            "overall_estimated_time_remaining_sec":76,"update_network_bytes_per_second":8300000,
            "progress":[{},{},{"bytes_in_progress":400,"bytes_total":1000}]}"#;
        let o = parse(t).unwrap();
        assert!(o.active());
        assert_eq!(
            (o.app, o.got, o.total, o.progress(), o.left, o.phase()),
            (570, 400, 1000, 0.42, 76.0, "Загрузка")
        );
        assert!(parse(&t.replace(r#""0""#, r#""77""#)).is_none());
        assert!(!parse(&t.replace("Downloading", "None")).unwrap().active());
        assert!(parse("[]").is_none());
    }

    #[test]
    fn ключи_запуска() {
        let was = r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#;
        let on = args(was, true);
        assert_eq!(on, format!("{was} -cef-enable-debugging -devtools-port 47852"));
        assert_eq!(args(&on, true), on);
        assert_eq!(args(&on, false), was);
    }

    #[test]
    fn общая_страница_первой() {
        let l = r#"[{"title":"Магазин","webSocketDebuggerUrl":"ws://127.0.0.1:8080/devtools/page/A"},{"title":"x"},
            {"title":"SharedJSContext","webSocketDebuggerUrl":"ws://127.0.0.1:8080/devtools/page/B"}]"#;
        assert_eq!(pages(l), ["/devtools/page/B", "/devtools/page/A"]);
    }
}
