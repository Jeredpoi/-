//! Вопросы Claude Code в чёлке: разрешить команду, выбрать ответ, сказать, что делать дальше.
//! Claude Code сам стучится сюда по своим «хукам» (HTTP на этом же компьютере) и ждёт ответа.
//! Ничего не ответили, закрыли плашку — отдаём пустой ответ, и Claude спрашивает как обычно, у себя в окне.
//! Тексты вопросов и ответов в журнал не пишем.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::*};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use crate::journal;
use crate::noteacts::{Acts, Button, Reply, What, answers};
use crate::phonelink::{head, random, same, send};
use serde_json::{Value, json};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_ALL};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsIconic, PostMessageW, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_APP,
};

/// Главному окну: Claude что-то спросил (`take`).
pub const WM_CLAUDE: u32 = WM_APP + 0x4A;
const PORT: u16 = 47_832;
/// по этому куску адреса узнаём свои записи в настройках Claude Code
const MARK: &str = "/isle-claude/";
/// Claude Code ждёт хук столько секунд; сами отпускаем чуть раньше
const WAIT: u64 = 600;
const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_ASKS: usize = 16;

/// О чём спрашивает.
enum Kind {
    /// разрешить команду или правку
    Allow,
    /// вопрос с вариантами: сами вопросы, как прислал Claude
    Choice(Value),
    /// закончил и ждёт, что дальше
    Stop,
}

/// Ждущий вопрос. Отпустили последнюю ссылку (плашка ушла) — Claude спросит у себя.
pub struct Ask {
    kind: Kind,
    tx: Mutex<Option<Sender<String>>>,
    /// процесс Claude Code, который спросил
    pid: u32,
}

impl Ask {
    fn answer(&self, v: Value) -> bool {
        let tx = self.tx.lock().ok().and_then(|mut t| t.take());
        tx.is_some_and(|t| t.send(v.to_string()).is_ok())
    }

    /// Показать окно, где работает Claude: терминал или редактор.
    pub fn show(&self) {
        let pid = self.pid;
        std::thread::spawn(move || {
            let Some(h) = crate::running::window_above(pid) else {
                return journal::debug("claude", "окно Claude Code не нашлось");
            };
            unsafe {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
        });
    }

    pub fn allow(&self, yes: bool) -> bool {
        self.answer(decision(yes, "Пользователь отклонил это из острова"))
    }

    /// Ответ словами. `false` — Claude уже не ждёт.
    pub fn say(&self, text: &str) -> bool {
        self.answer(match &self.kind {
            // написали вместо «да» — значит, делать надо по-другому
            Kind::Allow => decision(false, text),
            Kind::Choice(q) => chosen(q, text),
            Kind::Stop => json!({"decision": "block", "reason": text}),
        })
    }
}

fn decision(yes: bool, why: &str) -> Value {
    let d = if yes {
        json!({"behavior": "allow"})
    } else {
        json!({"behavior": "deny", "message": why})
    };
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": d}})
}

fn chosen(questions: &Value, text: &str) -> Value {
    let q = questions[0]["question"].as_str().unwrap_or("");
    json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "updatedInput": {"questions": questions, "answers": {q: text}},
    }})
}

/// Вопрос для плашки.
pub struct Question {
    pub title: String,
    pub text: String,
    /// папка, в которой работает Claude
    pub place: String,
    pub acts: Acts,
    /// сколько держать плашку, секунд
    pub secs: u64,
}

static ASKS: Mutex<Vec<Question>> = Mutex::new(Vec::new());
static ON: AtomicBool = AtomicBool::new(false);
static MAIN: AtomicIsize = AtomicIsize::new(0);
static BUSY: AtomicUsize = AtomicUsize::new(0);

pub fn take() -> Vec<Question> {
    ASKS.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default()
}

// ---------- вопрос ----------

/// Разобрать событие Claude Code. None — нас не касается, пусть идёт своим чередом.
pub fn question(v: &Value, tx: Sender<String>, pid: u32) -> Option<Question> {
    let s = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    let cwd = s(&v["cwd"]);
    let place = cwd.rsplit(['\\', '/']).find(|p| !p.is_empty()).unwrap_or("").to_string();
    let (tool, input) = (s(&v["tool_name"]), &v["tool_input"]);
    let ask = |kind| {
        Some(Reply::Claude(Arc::new(Ask {
            kind,
            tx: Mutex::new(Some(tx)),
            pid,
        })))
    };
    let (title, text, buttons, reply, secs) = match v["hook_event_name"].as_str()? {
        // вопрос с вариантами приходит отдельно, до разрешения
        "PermissionRequest" if tool != "AskUserQuestion" => {
            let title = match tool.as_str() {
                "Bash" | "PowerShell" => "Можно выполнить команду?".to_string(),
                "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "Можно изменить файл?".into(),
                "Read" => "Можно прочитать файл?".into(),
                "WebFetch" | "WebSearch" => "Можно сходить в интернет?".into(),
                "ExitPlanMode" => "План готов, начинать?".into(),
                t => format!("Можно: {t}?"),
            };
            let text = ["command", "file_path", "notebook_path", "url", "query", "plan", "description"]
                .iter()
                .map(|k| s(&input[*k]))
                .find(|t| !t.is_empty())
                .unwrap_or_default();
            let b = vec![
                Button::new("Да", What::Allow(true), true),
                Button::new("Нет", What::Allow(false), false),
                Button::new("Ответить", What::Write, false),
            ];
            (title, clip(&text, false), b, ask(Kind::Allow), 60)
        }
        "PreToolUse" if tool == "AskUserQuestion" => {
            let all = &input["questions"];
            // несколько вопросов сразу или несколько ответов на один удобнее отметить в самом окне
            if all.as_array()?.len() != 1 || all[0]["multiSelect"].as_bool() == Some(true) {
                return None;
            }
            let options = all[0]["options"].as_array()?;
            let mut b: Vec<Button> = options
                .iter()
                .filter_map(|o| Some(Button::choice(o["label"].as_str()?, o["description"].as_str().unwrap_or(""))))
                .collect();
            b.push(Button::new("Свой ответ", What::Write, true));
            let text = s(&all[0]["question"]);
            ("Claude спрашивает".into(), text, b, ask(Kind::Choice(all.clone())), 90)
        }
        "Stop" => {
            let last = s(&v["last_assistant_message"]);
            let b = answers(&last);
            // не спросил ничего — просто закончил: долго не задерживаем
            let asks = last.trim_end().ends_with('?') || b.len() > 1;
            let title = if asks { "Claude спрашивает" } else { "Claude закончил" };
            (title.into(), clip(&last, true), b, ask(Kind::Stop), if asks { 60 } else { 15 })
        }
        _ => return None,
    };
    let mut buttons = buttons;
    buttons.push(Button::new("В терминале", What::Open, false));
    Some(Question {
        title,
        text,
        place,
        acts: Acts {
            buttons,
            reply,
            inputs: Vec::new(),
        },
        secs,
    })
}

/// Без разметки и не длиннее плашки; `tail` — оставить конец: вопрос обычно там.
fn clip(s: &str, tail: bool) -> String {
    const MAX: usize = 300;
    let s: String = s.chars().filter(|c| !matches!(c, '*' | '`' | '#')).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = s.chars().count();
    if n <= MAX {
        s
    } else if tail {
        let end: String = s.chars().skip(n - MAX).collect();
        // с целого слова
        format!("…{}", end.split_once(' ').map_or(end.as_str(), |e| e.1))
    } else {
        s.chars().take(MAX).chain(['…']).collect()
    }
}

/// Человек и так смотрит туда, где работает Claude, — не вмешиваемся.
fn looking() -> bool {
    const PLACES: [&str; 20] = [
        "windowsterminal",
        "conhost",
        "openconsole",
        "cmd",
        "powershell",
        "pwsh",
        "mintty",
        "wezterm-gui",
        "alacritty",
        "claude",
        "code",
        "code - insiders",
        "cursor",
        "windsurf",
        "idea64",
        "pycharm64",
        "webstorm64",
        "rustrover64",
        "rider64",
        "zed",
    ];
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    crate::audio::exe_of(pid).is_some_and(|p| {
        let name = p.rsplit('\\').next().unwrap_or("").to_lowercase();
        PLACES.contains(&name.trim_end_matches(".exe"))
    })
}

/// Выдуманные вопросы для снимков.
#[cfg(test)]
pub fn samples() -> [(&'static str, Value); 4] {
    let cwd = "C:\\dev\\Isle";
    let stop = |t: &str| json!({"hook_event_name": "Stop", "cwd": cwd, "last_assistant_message": t});
    let pick = json!([{"question": "Какой вид сделать у плеера на «Главной»?", "options": [
        {"label": "Свечение", "description": "цвета обложки мягко переливаются за текстом"},
        {"label": "Обложка на весь фон", "description": "размытая и затемнённая"}, {"label": "Как сейчас"}]}]);
    [
        (
            "claude-stop",
            stop("Готово: кнопки в уведомлениях работают, проверки зелёные. Выпускать новую версию?"),
        ),
        ("claude-done", stop("Починил мерцание и добавил проверку.")),
        (
            "claude-allow",
            json!({"hook_event_name": "PermissionRequest", "cwd": cwd, "tool_name": "Bash", "tool_input": {"command": "cargo test --release && git push"}}),
        ),
        (
            "claude-choice",
            json!({"hook_event_name": "PreToolUse", "cwd": cwd, "tool_name": "AskUserQuestion", "tool_input": {"questions": pick}}),
        ),
    ]
}

// ---------- сервер ----------

/// Включить или выключить; можно звать на каждую смену настроек.
pub fn apply(hwnd: HWND, on: bool) {
    static START: Once = Once::new();
    MAIN.store(hwnd.0 as isize, Release);
    let was = ON.swap(on, AcqRel);
    if on && !was {
        START.call_once(|| {
            std::thread::spawn(run);
        });
    }
    if on != was {
        std::thread::spawn(move || setup(on));
    }
}

/// Ключ в адресе: чужая программа или страница в браузере вопрос не подделает.
fn token() -> String {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let f = crate::storage::dir().join("claude-key.txt");
        let old = std::fs::read_to_string(&f).unwrap_or_default().trim().to_string();
        if old.len() >= 20 && old.chars().all(|c| c.is_ascii_alphanumeric()) {
            return old;
        }
        let new = random(24);
        let _ = std::fs::write(&f, &new);
        new
    })
    .clone()
}

fn run() {
    let l = loop {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)) {
            Ok(l) => break l,
            Err(e) => journal::warn("claude", &format!("порт занят: {:?}", e.kind())),
        }
        std::thread::sleep(Duration::from_secs(60));
    };
    journal::info("claude", "жду вопросов Claude Code");
    for c in l.incoming() {
        let Ok(c) = c else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if BUSY.fetch_add(1, AcqRel) >= MAX_ASKS {
            BUSY.fetch_sub(1, AcqRel);
            continue;
        }
        std::thread::spawn(move || {
            let _ = serve(c);
            BUSY.fetch_sub(1, AcqRel);
        });
    }
}

fn serve(mut c: TcpStream) -> io::Result<()> {
    c.set_read_timeout(Some(Duration::from_secs(10)))?;
    c.set_write_timeout(Some(Duration::from_secs(10)))?;
    let Some(h) = head(&mut c, Vec::new())? else { return Ok(()) };
    let key = h.target.strip_prefix(MARK).unwrap_or("");
    let size = h.length.unwrap_or(0) as usize;
    if h.method != "POST" || !same(key, &token()) || size > MAX_BODY {
        return send(&mut c, 404, "text/plain", b"");
    }
    let mut body = h.rest;
    body.truncate(size);
    let left = (size - body.len()) as u64;
    Read::by_ref(&mut c).take(left).read_to_end(&mut body)?;
    let reply = serde_json::from_slice(&body).ok().and_then(|v| wait(&v, &c)).unwrap_or_default();
    send(&mut c, 200, "application/json", reply.as_bytes())?;
    c.flush()
}

/// Чей это порт на нашем же компьютере: процесс.
fn owner(port: u16) -> Option<u32> {
    let mut size = 0u32;
    let ask =
        |to: Option<*mut core::ffi::c_void>, size: &mut u32| unsafe { GetExtendedTcpTable(to, size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) };
    ask(None, &mut size);
    size += 4096; // пока спрашивали, соединений могло прибавиться
    let mut buf = vec![0u32; size as usize / 4 + 1];
    if ask(Some(buf.as_mut_ptr().cast()), &mut size) != 0 {
        return None;
    }
    // сначала число строк, потом строки по шесть чисел: состояние, свой адрес и порт, чужие, процесс
    let port = port.to_be() as u32;
    let rows = buf[1..].as_chunks::<6>().0.iter().take(buf[0] as usize);
    rows.map(|r| (r[2] & 0xFFFF, r[5])).find(|r| r.0 == port).map(|r| r.1)
}

/// Показать вопрос и дождаться ответа.
fn wait(v: &Value, c: &TcpStream) -> Option<String> {
    if !ON.load(Acquire) || looking() {
        return None;
    }
    let (tx, rx) = channel();
    let pid = c.peer_addr().ok().and_then(|a| owner(a.port())).unwrap_or(0);
    let q = question(v, tx, pid)?;
    ASKS.lock().ok()?.push(q);
    unsafe {
        let _ = PostMessageW(Some(HWND(MAIN.load(Acquire) as *mut _)), WM_CLAUDE, WPARAM(0), LPARAM(0));
    }
    c.set_nonblocking(true).ok()?;
    let mut out = None;
    for _ in 0..(WAIT - 10) * 4 {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(a) => {
                out = Some(a);
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) => {}
        }
        // Claude прервали — ждать уже некому
        let mut b = [0u8; 1];
        if matches!(c.peek(&mut b), Ok(0)) {
            return None;
        }
    }
    c.set_nonblocking(false).ok()?;
    journal::debug(
        "claude",
        if out.is_some() {
            "ответ отдан"
        } else {
            "без ответа — спросит у себя"
        },
    );
    out
}

// ---------- настройки Claude Code ----------

fn config() -> Option<PathBuf> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".claude")))?;
    dir.is_dir().then(|| dir.join("settings.json"))
}

fn setup(on: bool) {
    let Some(f) = config() else {
        return journal::info("claude", "Claude Code на этом компьютере не найден");
    };
    let r = write(&f, on);
    match r {
        Ok(true) => journal::info("claude", if on { "хуки добавлены" } else { "хуки убраны" }),
        Ok(false) => {}
        Err(e) => journal::warn("claude", &format!("настройки Claude Code не тронуты: {:?}", e.kind())),
    }
}

/// Вписать или убрать свои хуки. Чужое не трогаем, непонятный файл — тоже. `true` — файл поменялся.
fn write(f: &Path, on: bool) -> io::Result<bool> {
    let old = match std::fs::read_to_string(f) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let was: Value = match old.trim_start_matches('\u{feff}').trim() {
        "" => json!({}),
        s => serde_json::from_str(s).map_err(|_| bad())?,
    };
    let url = on.then(|| format!("http://127.0.0.1:{PORT}{MARK}{}", token()));
    let now = hooked(was.clone(), url.as_deref()).ok_or_else(bad)?;
    if now == was {
        return Ok(false);
    }
    // прежний файл — рядом, один раз: первый, ещё без наших записей
    let keep = f.with_file_name("settings.json.isle-backup");
    if !old.is_empty() && !keep.exists() {
        std::fs::write(&keep, &old)?;
    }
    let tmp = f.with_file_name("settings.json.isle-tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&now)?)?;
    std::fs::rename(&tmp, f)?;
    Ok(true)
}

/// Настройки с нашими хуками на адрес `url` (None — без них). None — устройство файла незнакомое.
fn hooked(mut v: Value, url: Option<&str>) -> Option<Value> {
    let root = v.as_object_mut()?;
    if root.get("hooks").is_some_and(|h| !h.is_object()) {
        return None;
    }
    let mut hooks = root.remove("hooks").unwrap_or_else(|| json!({}));
    let map = hooks.as_object_mut()?;
    let had = !map.is_empty();
    let ours = |h: &Value| h["url"].as_str().is_some_and(|u| u.contains(MARK));
    let mut touched = false;
    // пустые списки убираем только те, что опустели без нас
    map.retain(|_, v| {
        let Some(list) = v.as_array_mut() else { return true };
        let mut mine = false;
        for group in list.iter_mut() {
            if let Some(h) = group["hooks"].as_array_mut() {
                let n = h.len();
                h.retain(|h| !ours(h));
                if h.len() != n {
                    mine = true;
                    if h.is_empty() {
                        *group = Value::Null;
                    }
                }
            }
        }
        list.retain(|g| !g.is_null());
        touched |= mine;
        !(mine && list.is_empty())
    });
    if let Some(url) = url {
        for (event, only) in [("PermissionRequest", None), ("PreToolUse", Some("AskUserQuestion")), ("Stop", None)] {
            let mut g = json!({"hooks": [{"type": "http", "url": url, "timeout": WAIT}]});
            if let Some(m) = only {
                g["matcher"] = m.into();
            }
            map.entry(event).or_insert_with(|| json!([])).as_array_mut()?.push(g);
        }
    }
    if !map.is_empty() || had && !touched {
        root.insert("hooks".into(), hooks);
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn вопрос_claude_и_ответ_на_него() {
        let (tx, rx) = channel();
        let v = json!({"hook_event_name": "PermissionRequest", "cwd": "C:\\dev\\Isle", "tool_name": "Bash", "tool_input": {"command": "cargo test"}});
        let q = question(&v, tx, 0).unwrap();
        assert_eq!(
            (q.title.as_str(), q.text.as_str(), q.place.as_str()),
            ("Можно выполнить команду?", "cargo test", "Isle")
        );
        let Some(Reply::Claude(a)) = &q.acts.reply else { panic!() };
        assert!(a.allow(true));
        assert!(!a.allow(false), "ответить можно один раз");
        let said: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_eq!(said["hookSpecificOutput"]["decision"]["behavior"], "allow");

        let (tx, rx) = channel();
        let one = json!([{"question": "Какой цвет?", "options": [{"label": "Синий"}, {"label": "Белый"}]}]);
        let v = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_input": {"questions": one}});
        let q = question(&v, tx, 0).unwrap();
        assert_eq!(q.acts.buttons.len(), 4);
        let Some(Reply::Claude(a)) = &q.acts.reply else { panic!() };
        assert!(a.say("Синий"));
        let said: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_eq!(said["hookSpecificOutput"]["updatedInput"]["answers"]["Какой цвет?"], "Синий");
        assert_eq!(said["hookSpecificOutput"]["updatedInput"]["questions"], one);

        let (tx, rx) = channel();
        let v = json!({"hook_event_name": "Stop", "last_assistant_message": "**Готово.** Выпускать новую версию?"});
        let q = question(&v, tx, 0).unwrap();
        assert_eq!((q.text.as_str(), q.acts.buttons[0].label.as_str()), ("Готово. Выпускать новую версию?", "Да"));
        drop(q);
        assert!(rx.recv().is_err(), "плашка ушла — Claude больше не ждёт");
    }

    #[test]
    fn хуки_не_трогают_чужое() {
        let mine = json!({"model": "x", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say"}]}], "SessionStart": []}});
        let url = format!("http://127.0.0.1:1{MARK}a");
        let on = hooked(mine.clone(), Some(&url)).unwrap();
        assert_eq!(on["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(on["hooks"]["PreToolUse"][0]["matcher"], "AskUserQuestion");
        assert_eq!(hooked(on.clone(), Some(&url)).unwrap(), on, "второй раз не добавляется");
        assert_eq!(hooked(on, None).unwrap()["hooks"]["Stop"], mine["hooks"]["Stop"]);
        assert_eq!(hooked(mine.clone(), None).unwrap(), mine);
        assert_eq!(hooked(hooked(json!({}), Some(&url)).unwrap(), None).unwrap(), json!({}));
        assert!(hooked(json!({"hooks": []}), Some(&url)).is_none());
        assert!(hooked(json!([]), Some(&url)).is_none());
    }
}
