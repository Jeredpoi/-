//! Разговоры с ИИ: сообщения, вложения, история `chats.json` (общая с C#-версией) и что из этого уходит сервису.
//! Тексты переписки в журнал не пишем.

use std::path::Path;
use std::time::SystemTime;

use crate::ai;
use crate::caldata::{self, Dt};
use crate::settings::Settings;
use crate::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FILE: &str = "chats.json";
const KEEP: usize = 50;
/// столько символов истории уходит сервису: бесплатным тарифам важен размер запроса
const BUDGET: usize = 14_000;
/// от одного текстового файла — не больше этого
const FILE_MAX: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub user: bool,
    pub text: String,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub title: String,
    /// название придумал ИИ — первым сообщением его больше не перезаписываем
    pub ai_title: bool,
    /// закреплён: стоит в списке первым и не вытесняется новыми
    pub pinned: bool,
    pub updated: Dt,
    pub msgs: Vec<Msg>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct JMsg {
    role: Option<String>,
    text: Option<String>,
    attachments: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct JSession {
    id: Option<String>,
    title: Option<String>,
    ai_title: bool,
    pinned: bool,
    updated: Option<String>,
    messages: Option<Vec<JMsg>>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct JData {
    chats: Vec<JSession>,
}

impl Session {
    pub fn new() -> Self {
        Self {
            id: crate::clipimg::new_id(),
            title: "Разговор".into(),
            ai_title: false,
            pinned: false,
            updated: caldata::now(),
            msgs: Vec::new(),
        }
    }

    /// «21.12 14:05».
    pub fn when(&self) -> String {
        let (h, m) = self.updated.hm();
        format!("{:02}.{:02} {h:02}:{m:02}", self.updated.day(), self.updated.month())
    }

    pub fn matches(&self, low: &str) -> bool {
        self.title.to_lowercase().contains(low) || self.msgs.iter().any(|m| m.text.to_lowercase().contains(low))
    }
}

/// История: новые разговоры — первыми.
pub struct History {
    pub chats: Vec<Session>,
    seen: Option<SystemTime>,
}

impl History {
    pub fn load() -> Self {
        let seen = storage::mtime(FILE);
        let data: JData = storage::load(FILE);
        let mut chats: Vec<Session> = data
            .chats
            .into_iter()
            .map(|j| Session {
                id: j.id.unwrap_or_else(crate::clipimg::new_id),
                title: j.title.unwrap_or_default(),
                ai_title: j.ai_title,
                pinned: j.pinned,
                updated: j.updated.as_deref().and_then(caldata::parse_json_dt).unwrap_or_else(caldata::now),
                msgs: j
                    .messages
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| Msg {
                        user: m.role.as_deref() == Some("user"),
                        text: m.text.unwrap_or_default(),
                        files: m.attachments.unwrap_or_default(),
                    })
                    .collect(),
            })
            .collect();
        chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
        Self { chats, seen }
    }

    /// Файл записала другая версия Isle — перечитать. `true` — список новый.
    pub fn sync(&mut self) -> bool {
        let stale = storage::mtime(FILE) != self.seen;
        if stale {
            *self = Self::load();
        }
        stale
    }

    fn write(&mut self) {
        let chats = self
            .chats
            .iter()
            .map(|c| JSession {
                id: Some(c.id.clone()),
                title: Some(c.title.clone()),
                ai_title: c.ai_title,
                pinned: c.pinned,
                updated: Some(caldata::to_json_dt(c.updated)),
                messages: Some(
                    c.msgs
                        .iter()
                        .map(|m| JMsg {
                            role: Some(if m.user { "user" } else { "assistant" }.into()),
                            text: Some(m.text.clone()),
                            attachments: (!m.files.is_empty()).then(|| m.files.clone()),
                        })
                        .collect(),
                ),
            })
            .collect();
        storage::save(FILE, &JData { chats });
        self.seen = storage::mtime(FILE);
    }

    pub fn save(&mut self, s: &Session) {
        self.sync();
        self.chats.retain(|c| c.id != s.id);
        self.chats.push(s.clone());
        self.chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
        trim(&mut self.chats, &s.id);
        self.write();
    }

    pub fn delete(&mut self, id: &str) -> Option<Session> {
        self.sync();
        let i = self.chats.iter().position(|c| c.id == id)?;
        let s = self.chats.remove(i);
        self.write();
        Some(s)
    }

    pub fn clear(&mut self) {
        self.chats.clear();
        self.write();
    }
}

/// Лишние старые разговоры уходят; закреплённые и только что сохранённый (`keep`) остаются.
fn trim(chats: &mut Vec<Session>, keep: &str) {
    let mut n = 0;
    chats.retain(|c| {
        n += !c.pinned as usize;
        c.pinned || n <= KEEP || c.id == keep
    });
}

/// Разговор обычным текстом — для буфера.
pub fn transcript(msgs: &[Msg]) -> String {
    let one = |m: &Msg| format!("{}:\n{}", if m.user { "Я" } else { "ИИ" }, m.text.trim());
    msgs.iter().filter(|m| !m.text.trim().is_empty()).map(one).collect::<Vec<_>>().join("\n\n")
}

/// Название из первой реплики, пока ИИ не придумал своё.
pub fn title_of(msgs: &[Msg]) -> String {
    let first = msgs.iter().find(|m| m.user).map(|m| m.text.replace(['\n', '\r'], " ")).unwrap_or_default();
    let first = first.trim();
    match first.chars().count() {
        0 => "Вложение".into(),
        n if n > 48 => first.chars().take(47).collect::<String>().trim_end().to_string() + "…",
        _ => first.into(),
    }
}

/// Ответ остановили кнопкой.
pub const STOPPED: &str = "Остановлено";

/// Ошибки сервиса и подсказки Isle — не реплики ИИ, в разговор их не отправляем.
pub fn service_error(t: &str) -> bool {
    t.starts_with("Ошибка сети:") || t.starts_with("Ошибка:") || t.starts_with("Нужен API-ключ") || t == "(пустой ответ)" || t == STOPPED
}

/// Реплики должны чередоваться и начинаться с пользователя, иначе Claude отвечает ошибкой 400.
pub fn wire(src: &[Msg]) -> Vec<Msg> {
    let mut out: Vec<Msg> = Vec::new();
    for m in src.iter().filter(|m| m.user || !service_error(&m.text)) {
        match out.last_mut() {
            None if !m.user => {}
            Some(l) if l.user == m.user => {
                l.text += "\n\n";
                l.text += &m.text;
                l.files.extend(m.files.iter().cloned());
            }
            _ => out.push(m.clone()),
        }
    }
    out
}

/// Последние реплики, которые помещаются в бюджет; первая — всегда от пользователя.
pub fn fit(h: &[Msg]) -> &[Msg] {
    let (mut start, mut total) = (h.len(), 0);
    while start > 0 {
        let n = h[start - 1].text.chars().count();
        if start < h.len() && total + n > BUDGET {
            break;
        }
        total += n;
        start -= 1;
    }
    while start + 1 < h.len() && !h[start].user {
        start += 1;
    }
    &h[start..]
}

// ---------- вложения ----------

/// Уменьшенные копии картинок из переписки (общие с C#-версией).
pub fn files_dir() -> std::path::PathBuf {
    storage::dir().join("chat-files")
}

fn ext(p: &str) -> String {
    Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_image(p: &str) -> bool {
    matches!(ext(p).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
}

pub fn is_text(p: &str) -> bool {
    const T: [&str; 35] = [
        "txt", "md", "csv", "json", "xml", "html", "htm", "css", "js", "ts", "py", "cs", "cpp", "c", "h", "java", "kt", "go", "rs", "php", "rb", "sql", "yml",
        "yaml", "ini", "log", "bat", "ps1", "sh", "xaml", "tsx", "jsx", "toml", "srt", "cfg",
    ];
    T.contains(&ext(p).as_str())
}

pub fn name_of(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

/// Начало файла: большой журнал целиком в память не читаем.
fn head_of(p: &str) -> String {
    use std::io::Read;
    let mut raw = Vec::new();
    let Ok(f) = std::fs::File::open(p) else { return String::new() };
    if f.take(FILE_MAX as u64 * 4 + 4).read_to_end(&mut raw).is_err() {
        return String::new();
    }
    let all = String::from_utf8_lossy(&raw);
    let all = all.trim_start_matches('\u{feff}');
    match all.char_indices().nth(FILE_MAX) {
        Some((i, _)) => format!("{}\n… (файл обрезан)", &all[..i]),
        None => all.to_string(),
    }
}

/// Текст вместе с содержимым текстовых файлов и пометками о прочих вложениях.
fn with_files(m: &Msg, images: bool) -> String {
    let mut s = m.text.clone();
    for a in &m.files {
        let name = name_of(a);
        let there = Path::new(a).is_file();
        if is_image(a) {
            if !images || !there {
                s += &format!("\n[картинка: {name}]");
            }
        } else if is_text(a) && there {
            s += &format!("\n\nФайл «{name}»:\n```\n{}\n```", head_of(a));
        } else {
            s += &format!("\n[файл: {name} — его содержимое модели недоступно]");
        }
    }
    s
}

fn mime(p: &str) -> &'static str {
    match ext(p).as_str() {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "image/jpeg",
    }
}

fn content(m: &Msg, images: bool, claude: bool) -> Value {
    let text = with_files(m, images);
    let blank = text.trim().is_empty();
    let pics: Vec<(&str, String)> = m
        .files
        .iter()
        .filter(|p| images && m.user && is_image(p))
        .filter_map(|p| Some((mime(p), ai::base64(&std::fs::read(p).ok()?))))
        .collect();
    if pics.is_empty() {
        // пустое сообщение сервисы отклоняют
        return Value::from(if blank { "…".into() } else { text });
    }
    let words = json!({"type": "text", "text": if blank { "Что на картинке?" } else { text.as_str() }});
    let pics = pics.iter().map(|(mime, data)| {
        if claude {
            json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": data}})
        } else {
            json!({"type": "image_url", "image_url": {"url": format!("data:{mime};base64,{data}")}})
        }
    });
    Value::Array(if claude {
        pics.chain([words]).collect()
    } else {
        std::iter::once(words).chain(pics).collect()
    })
}

/// Реплики в виде, который ждёт сервис. Картинки — только из двух последних сообщений пользователя: меньше токенов.
pub fn body(h: &[Msg], s: &Settings, claude: bool) -> Vec<Value> {
    let sees = ai::vision(s);
    (0..h.len())
        .map(|i| {
            let later = h[i + 1..].iter().filter(|m| m.user).count();
            let role = if h[i].user { "user" } else { "assistant" };
            json!({"role": role, "content": content(&h[i], sees && later < 2, claude)})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(user: bool, t: &str) -> Msg {
        Msg {
            user,
            text: t.into(),
            files: vec![],
        }
    }

    #[test]
    fn закреплённые_не_вытесняются() {
        let mut v: Vec<Session> = (0..KEEP + 3).map(|_| Session::new()).collect();
        v[KEEP + 2].pinned = true;
        trim(&mut v, "");
        assert_eq!(v.len(), KEEP + 1);
        assert!(v[KEEP].pinned);
    }

    #[test]
    fn разговор_текстом() {
        let m = |user, t: &str| Msg {
            user,
            text: t.into(),
            files: vec![],
        };
        assert_eq!(transcript(&[m(true, "Привет "), m(false, ""), m(false, "Да")]), "Я:\nПривет\n\nИИ:\nДа");
    }

    #[test]
    fn реплики_чередуются() {
        let w = wire(&[m(false, "привет"), m(true, "а"), m(false, "Ошибка: лимит"), m(true, "б"), m(false, "в")]);
        assert_eq!(w, [m(true, "а\n\nб"), m(false, "в")]);
    }

    #[test]
    fn история_влезает_в_бюджет() {
        let big = "x".repeat(6000);
        let h = [m(true, &big), m(false, &big), m(true, &big), m(false, "ок"), m(true, "дальше")];
        let f = fit(&h);
        assert_eq!(f.len(), 3);
        assert!(f[0].user);
        // одно огромное сообщение всё равно уходит
        assert_eq!(fit(&[m(true, &"x".repeat(20_000))]).len(), 1);
    }

    #[test]
    fn названия() {
        assert_eq!(title_of(&[m(true, "Привет\nмир")]), "Привет мир");
        assert_eq!(title_of(&[m(true, "")]), "Вложение");
        assert_eq!(title_of(&[m(true, &"я".repeat(90))]).chars().count(), 48);
    }

    #[test]
    fn файл_csharp_читается_и_пишется() {
        let j = r#"{"Chats":[{"Id":"1","Title":"Т","AiTitle":true,"Updated":"2026-11-05T09:00:00","Messages":[
            {"Role":"user","Text":"а","IsUser":true,"Attachments":["C:\\x\\a.png"],"Pending":null,"HasPending":false,"PendingLabel":""},
            {"Role":"assistant","Text":"б","IsUser":false,"Attachments":null}]}]}"#;
        std::fs::create_dir_all(storage::dir()).unwrap();
        std::fs::write(storage::dir().join(FILE), j).unwrap();
        let mut h = History::load();
        assert_eq!(h.chats[0].msgs[0].files, ["C:\\x\\a.png"]);
        let mut s = Session::new();
        s.msgs.push(m(true, "новый"));
        h.save(&s);
        let back = History::load();
        assert_eq!((back.chats.len(), back.chats[0].id == s.id, back.chats[1].ai_title), (2, true, true));
        assert!(h.delete(&s.id).is_some() && h.delete(&s.id).is_none());
    }

    #[test]
    fn вложения_без_картинок() {
        let mut a = m(true, "смотри");
        a.files = vec!["C:\\нет\\кот.png".into(), "C:\\нет\\a.zip".into()];
        assert_eq!(
            with_files(&a, false),
            "смотри\n[картинка: кот.png]\n[файл: a.zip — его содержимое модели недоступно]"
        );
    }
}
