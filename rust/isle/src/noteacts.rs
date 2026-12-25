//! Кнопки и поле ответа прямо на плашке. Свои кнопки и «Ответить» программа кладёт в XML уведомления —
//! разбираем его и нажимаем так же, как нажала бы Windows. Тексты уведомлений и ответов в журнал не пишем.

use std::sync::{Arc, OnceLock};

use crate::claude::Ask;

/// Кнопки уведомления: ищутся в фоне, пусто — ещё ищем.
pub type Slot = Arc<OnceLock<Acts>>;

/// Больше кнопок программы не показываем: дальше — уже меню, а не плашка.
const OWN: usize = 3;

/// Что делает кнопка.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// нажать кнопку программы (её аргумент)
    Press(String),
    /// открыть ссылку, которую программа повесила на кнопку
    Link(String),
    /// просто убрать уведомление
    Dismiss,
    /// открыть поле ответа
    Write,
    /// ответить готовым словом
    Say(String),
    /// открыть чат или окно, откуда пришло
    Open,
    /// разрешить Claude то, о чём он спросил, или нет
    Allow(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    pub what: What,
    /// светлая, главная
    pub main: bool,
    /// вариант ответа: отдельной строкой, с пояснением
    pub row: Option<String>,
}

impl Button {
    pub fn new(label: &str, what: What, main: bool) -> Self {
        Self {
            label: label.trim().into(),
            what,
            main,
            row: None,
        }
    }

    /// Вариант ответа строкой во всю ширину.
    pub fn choice(label: &str, note: &str) -> Self {
        Self {
            row: Some(note.split_whitespace().collect::<Vec<_>>().join(" ")),
            ..Self::new(label, What::Say(label.into()), false)
        }
    }
}

/// Куда уходит набранный ответ.
#[derive(Clone)]
pub enum Reply {
    /// полю программы: его имя и аргумент её кнопки «Отправить»
    Native(String, String),
    /// открыть чат и вставить в него текст: своего поля ответа программа не даёт
    Paste,
    /// ждущему Claude Code
    Claude(Arc<Ask>),
}

#[derive(Clone, Default)]
pub struct Acts {
    pub buttons: Vec<Button>,
    pub reply: Option<Reply>,
    /// остальные поля уведомления и их значения по умолчанию
    pub inputs: Vec<(String, String)>,
}

impl Acts {
    /// «Открыть» — первой в ряду. Своя такая кнопка у программы есть — вторая не нужна.
    pub fn with_open(mut self) -> Self {
        let has = |b: &Button| {
            let l = b.label.to_lowercase();
            b.what == What::Open || ["откр", "open", "показать", "show"].iter().any(|w| l.starts_with(w))
        };
        if !self.buttons.is_empty() && !self.buttons.iter().any(has) {
            self.open_as("Открыть");
        }
        self
    }

    /// Кнопка «открыть» перед ответами, но после вариантов строками.
    pub fn open_as(&mut self, label: &str) {
        let at = self.buttons.iter().take_while(|b| b.row.is_some()).count();
        self.buttons.insert(at, Button::new(label, What::Open, false));
    }

    /// Ответ, набранный или выбранный, вместе с остальными полями.
    pub fn filled(&self, field: &str, text: &str) -> Vec<(String, String)> {
        let mut v: Vec<_> = self.inputs.iter().filter(|i| i.0 != field).cloned().collect();
        v.push((field.into(), text.into()));
        v
    }
}

// ---------- разбор XML ----------

/// Тег XML: имя без приставки, свойства, закрывающий ли.
pub struct Tag {
    pub name: String,
    pub close: bool,
    attrs: Vec<(String, String)>,
}

impl Tag {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == k).map(|a| a.1.as_str()).filter(|v| !v.is_empty())
    }
}

/// Все теги по порядку. Не полный XML, но кавычки, комментарии и CDATA понимает.
pub fn tags(xml: &str) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let skip = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>"), ("!", ">")];
        if let Some((_, end)) = skip.iter().find(|s| rest.starts_with(s.0)) {
            let Some(e) = rest.find(end) else { break };
            rest = &rest[e + end.len()..];
            continue;
        }
        // конец тега — «>» вне кавычек
        let mut quote = None;
        let Some(end) = rest.char_indices().find_map(|(i, c)| match (quote, c) {
            (None, '>') => Some(i),
            (None, '"' | '\'') => {
                quote = Some(c);
                None
            }
            (Some(q), c) if q == c => {
                quote = None;
                None
            }
            _ => None,
        }) else {
            break;
        };
        out.push(tag(&rest[..end]));
        rest = &rest[end + 1..];
    }
    out
}

fn tag(s: &str) -> Tag {
    let close = s.starts_with('/');
    let s = s.trim_matches('/').trim();
    let cut = s.find(char::is_whitespace).unwrap_or(s.len());
    let name = s[..cut].rsplit(':').next().unwrap_or("").to_string();
    let mut attrs = Vec::new();
    let mut rest = &s[cut..];
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim().to_string();
        let v = rest[eq + 1..].trim_start();
        let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let Some(end) = v[1..].find(q) else { break };
        attrs.push((key, crate::noteopen::unescape(&v[1..1 + end])));
        rest = &v[end + 2..];
    }
    Tag { name, close, attrs }
}

/// Кнопки и поле ответа из XML. `text` — текст уведомления: на вопрос предложим «Да» и «Нет».
pub fn parse(xml: &str, text: &str) -> Acts {
    let mut acts = Acts::default();
    let (mut field, mut send): (Option<String>, Option<String>) = (None, None);
    let mut own: Vec<(Button, Option<String>)> = Vec::new();
    // поле выбора: значение по умолчанию — заданное, а нет его — первое
    let mut pick: Option<usize> = None;
    let mut inside = false;
    for t in tags(xml) {
        match t.name.as_str() {
            "actions" => inside = !t.close,
            "input" if t.close => pick = None,
            "input" if inside => {
                let Some(id) = t.get("id") else { continue };
                let list = t.get("type").is_some_and(|k| k.eq_ignore_ascii_case("selection"));
                acts.inputs.push((id.into(), t.get("defaultInput").unwrap_or("").into()));
                pick = list.then_some(acts.inputs.len() - 1);
                if !list && field.is_none() {
                    field = Some(id.into());
                }
            }
            "selection" if inside && !t.close => {
                if let (Some(i), Some(id)) = (pick, t.get("id"))
                    && acts.inputs[i].1.is_empty()
                {
                    acts.inputs[i].1 = id.into();
                }
            }
            "action" if inside && !t.close => {
                // пункты меню правой кнопки
                if t.get("placement").is_some_and(|p| p.eq_ignore_ascii_case("contextMenu")) {
                    continue;
                }
                let args = t.get("arguments").unwrap_or("").to_string();
                let what = match t.get("activationType").unwrap_or("foreground").to_ascii_lowercase().as_str() {
                    "protocol" => What::Link(args),
                    "system" if args.eq_ignore_ascii_case("dismiss") => What::Dismiss,
                    // «Отложить» умеет только сама Windows
                    "system" => continue,
                    _ => What::Press(args),
                };
                let Some(label) = t.get("content").or(t.get("hint-toolTip")) else { continue };
                own.push((Button::new(label, what, false), t.get("hint-inputId").map(String::from)));
            }
            _ => {}
        }
    }
    if let Some(f) = &field {
        // кнопка у самого поля, а если программа её не пометила — первая обычная
        let at = own
            .iter()
            .position(|(b, i)| i.as_ref() == Some(f) && matches!(b.what, What::Press(_)))
            .or_else(|| own.iter().position(|(b, _)| matches!(b.what, What::Press(_))));
        if let Some(i) = at
            && let What::Press(a) = own.remove(i).0.what
        {
            send = Some(a);
        }
    }
    if let (Some(f), Some(a)) = (field, send) {
        acts.reply = Some(Reply::Native(f, a));
        acts.buttons = answers(text);
    }
    acts.buttons.extend(own.into_iter().map(|b| b.0).take(OWN));
    acts
}

/// «Да», «Нет» (если спросили) и «Ответить».
pub fn answers(text: &str) -> Vec<Button> {
    let ru = text.chars().any(|c| ('а'..='я').contains(&c.to_ascii_lowercase()) || ('А'..='Я').contains(&c));
    let mut v = Vec::new();
    if yes_no(text) {
        for (i, w) in (if ru { ["Да", "Нет"] } else { ["Yes", "No"] }).into_iter().enumerate() {
            v.push(Button::new(w, What::Say(w.into()), i == 0));
        }
    }
    let first = v.is_empty();
    v.push(Button::new("Ответить", What::Write, first));
    v
}

/// Последним спросили то, на что отвечают «да» или «нет»: «Выпускать?», а не «Где ты?» и не «Чай или кофе?».
pub fn yes_no(text: &str) -> bool {
    let text = text.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '?');
    if !text.ends_with('?') {
        return false;
    }
    let q = text.trim_end_matches(['?', '!']);
    let q = q.rsplit(['.', '!', '?', '\n', ';']).next().unwrap_or("").to_lowercase();
    const OTHER: [&str; 40] = [
        "или",
        "что",
        "чего",
        "чем",
        "чём",
        "чему",
        "как",
        "какой",
        "какая",
        "какое",
        "какие",
        "какую",
        "каком",
        "когда",
        "где",
        "куда",
        "откуда",
        "кто",
        "кого",
        "кому",
        "почему",
        "зачем",
        "сколько",
        "чей",
        "or",
        "what",
        "when",
        "where",
        "who",
        "whom",
        "why",
        "how",
        "which",
        "whose",
        "whats",
        "wheres",
        "какого",
        "каких",
        "насколько",
        "че",
    ];
    let mut words = q.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).peekable();
    words.peek().is_some() && !words.any(|w| OTHER.contains(&w))
}

/// Приложение Claude или ChatGPT: своего поля ответа в уведомлениях у них нет.
pub fn is_ai(aumid: &str, app: &str) -> bool {
    [aumid, app].iter().any(|s| {
        let s = s.to_lowercase();
        ["claude", "chatgpt", "openai"].iter().any(|n| s.contains(n))
    })
}

/// Кнопки для чата с ИИ без своих: текст вставим в открытый чат.
pub fn paste_only(text: &str) -> Acts {
    Acts {
        buttons: answers(text),
        reply: Some(Reply::Paste),
        inputs: Vec::new(),
    }
}

/// Впереди окно Claude или ChatGPT — тогда вставляем; возвращает его.
pub fn ai_front() -> Option<isize> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let h = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    let exe = crate::audio::exe_of(pid)?;
    let name = exe.rsplit('\\').next()?.to_lowercase();
    is_ai(&name, "").then_some(h.0 as isize)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = r#"<toast launch="pid=5&amp;peer=7"><visual><binding template="ToastGeneric"><text>Аня &lt;3</text>
        <action content="не кнопка" arguments="x"/></binding></visual><!-- <action content="нет"/> --><actions>
        <input id="fastReply" type="text" placeHolderContent="Сообщение > 1"/>
        <action content="Отправить" arguments="peer=7&amp;action=reply" activationType="background" hint-inputId="fastReply"/>
        <action content="Прочитано" arguments="peer=7&amp;action=mark"/>
        <action content="Меню" arguments="m" placement="contextMenu"/>
        </actions></toast>"#;

    fn labels(a: &Acts) -> Vec<&str> {
        a.buttons.iter().map(|b| b.label.as_str()).collect()
    }

    #[test]
    fn кнопки_уведомления_из_xml() {
        let a = parse(CHAT, "Привет");
        assert_eq!(labels(&a), ["Ответить", "Прочитано"]);
        assert!(matches!(&a.reply, Some(Reply::Native(f, s)) if f == "fastReply" && s == "peer=7&action=reply"));
        assert_eq!(a.buttons[1].what, What::Press("peer=7&action=mark".into()));
        assert_eq!(a.filled("fastReply", "ок"), [("fastReply".to_string(), "ок".to_string())]);
        assert_eq!(labels(&parse(CHAT, "Придёшь?")), ["Да", "Нет", "Ответить", "Прочитано"]);
        let b = parse(
            r#"<toast><actions><input id='t' type='selection' defaultInput=''><selection id='5' content='5 минут'/><selection id='9' content='9'/></input>
            <action activationType='system' arguments='snooze' content=''/><action activationType='system' arguments='dismiss' content='Закрыть'/>
            <action activationType='protocol' arguments='https://ya.ru/?a=1&amp;b=2' content='Открыть'/></actions></toast>"#,
            "",
        );
        assert_eq!(labels(&b), ["Закрыть", "Открыть"]);
        assert_eq!(b.inputs, [("t".to_string(), "5".to_string())]);
        assert_eq!(b.buttons[1].what, What::Link("https://ya.ru/?a=1&b=2".into()));
        assert!(b.reply.is_none());
        assert!(parse("<toast><actions><action content=\"оборвано", "").buttons.is_empty());
    }

    #[test]
    fn вопрос_да_или_нет() {
        for q in ["Выпускать новую версию?", "Готово. Влить и выпустить? 🙂", "Ship it?", "Ты дома??"] {
            assert!(yes_no(q), "{q}");
        }
        for q in ["Где ты?", "Чай или кофе?", "Готово", "?", "", "Который час, сколько ждать?", "What's next?"] {
            assert!(!yes_no(q), "{q}");
        }
    }
}
