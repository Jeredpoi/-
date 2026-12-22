//! ИИ может управлять компьютером: в ответе он пишет строки вида `[[open: блокнот]]`, Isle их выполняет.
//! Безопасные — сразу, опасные (консоль, запуск файлов, блокировка, сон) — только по кнопке «Выполнить».

use std::time::{Duration, Instant};

use crate::cliptab::shell;
use crate::{App, appcatalog, clip, media, shots, sysctl, timer};

pub const PROMPT: &str = "\n\nТы можешь управлять компьютером пользователя (Windows). Когда пользователь просит что-то СДЕЛАТЬ, вставь в ответ \
отдельные строки-команды в двойных квадратных скобках, а рядом коротко скажи, что делаешь. Команды:\n\
[[open: что открыть]] — сайт, файл, папку или программу ПРОСТЫМ названием, Isle сам найдёт её в меню «Пуск» \
(например [[open: калькулятор]], [[open: obs]], [[open: telegram]], [[open: блокнот]], [[open: https://youtube.com]]). \
Не придумывай пути и не открывай магазин приложений;\n\
[[search: запрос]] — поиск в интернете;\n\
[[timer: 10m]] — таймер (s — секунды, m — минуты, h — часы; можно вместе: [[timer: 4h40m]]);\n\
[[remind: позвонить маме завтра в 9]] — напоминание обычной фразой, ВСЕГДА со временем («через 4 часа 40 минут …», «в 19:00 …»); \
если просят таймер и напоминание без своего времени — напоминание ставь на то же время, что и таймер;\n\
[[volume: 0-100]] — громкость;\n\
[[media: play | pause | next | prev]] — музыка;\n\
[[copy: текст]] — положить текст в буфер обмена;\n\
[[screenshot]] — снимок экрана;\n\
[[lock]], [[sleep]] — блокировка и сон (выполнятся после подтверждения пользователем);\n\
[[cmd: команда cmd.exe]] — команда в консоли (только после подтверждения пользователем; не предлагай удаляющих или опасных команд).\n\
Если пользователь просит открыть OBS, используй [[open: OBS]] даже если точное имя исполняемого файла неизвестно. \
«Открой браузер» — это [[open: браузер]] (откроется браузер по умолчанию). Сайт открывай сразу адресом — \
одной командой [[open: vk.com]], БЕЗ отдельной команды открыть браузер: одна просьба — одна команда. \
Не утверждай, что действие выполнено, пока Isle не вернул успешный результат. \
Не пиши команды, если пользователь просто спрашивает.";

const KNOWN: [&str; 12] = [
    "edit",
    "open",
    "search",
    "timer",
    "remind",
    "volume",
    "media",
    "copy",
    "screenshot",
    "lock",
    "sleep",
    "cmd",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub name: String,
    pub arg: String,
}

fn bare(s: &str) -> &str {
    s.trim().trim_matches(['"', '«', '»', '.']).trim()
}

/// Сразу открываем только сайты и программы простым названием. Остальное — после «Выполнить»: ответ мог прийти
/// из чужого текста, который ИИ попросили обработать.
fn risky(arg: &str) -> bool {
    let p = bare(arg);
    let low = p.to_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        return p.contains(['"', ' ']);
    }
    if alias(&low).is_some() {
        return false;
    }
    let b = p.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    // чужие протоколы (file:, ms-…:) и сетевые папки: Windows отправила бы туда пароль входа
    if (p.contains(':') && !drive) || p.starts_with("\\\\") || p.starts_with("//") || p[drive as usize * 2..].contains(':') {
        return true;
    }
    let ext = low.rsplit(['\\', '/']).next().and_then(|f| f.rsplit_once('.')).map_or("", |e| e.1);
    const SAFE: [&str; 17] = [
        "txt", "pdf", "png", "jpg", "jpeg", "gif", "webp", "bmp", "mp4", "mkv", "mov", "mp3", "wav", "flac", "md", "csv", "log",
    ];
    const RUN: [&str; 25] = [
        "exe",
        "bat",
        "cmd",
        "ps1",
        "vbs",
        "js",
        "jse",
        "wsf",
        "msi",
        "scr",
        "com",
        "lnk",
        "reg",
        "hta",
        "cpl",
        "msc",
        "pif",
        "jar",
        "url",
        "application",
        "appref-ms",
        "settingcontent-ms",
        "library-ms",
        "vbe",
        "chm",
    ];
    if p.contains(['\\', '/']) {
        // «vk.com/feed» — сайт; папки и обычные документы открываются сразу
        let site = !drive && !p.contains('\\') && p.split('/').next().is_some_and(|h| h.contains('.'));
        return !site && !ext.is_empty() && !SAFE.contains(&ext);
    }
    RUN.contains(&ext)
}

impl Action {
    pub fn needs_confirm(&self) -> bool {
        matches!(self.name.as_str(), "cmd" | "lock" | "sleep") || (self.name == "open" && risky(&self.arg))
    }

    pub fn label(&self) -> String {
        let a = &self.arg;
        match self.name.as_str() {
            "open" => format!("Открыть {a}"),
            "edit" => format!("Правка текста: {a}"),
            "search" => format!("Найти в интернете: {a}"),
            "timer" => format!("Таймер на {a}"),
            "remind" => format!("Напоминание: {a}"),
            "volume" => format!("Громкость {a}\u{a0}%"),
            "media" if a.starts_with("next") => "Следующий трек".into(),
            "media" if a.starts_with("prev") => "Предыдущий трек".into(),
            "media" => "Музыка: пауза / играть".into(),
            "copy" => "Скопировать в буфер".into(),
            "screenshot" => "Снимок экрана".into(),
            "lock" => "Заблокировать компьютер".into(),
            "sleep" => "Перевести в сон".into(),
            _ => format!("Выполнить в консоли: {a}"),
        }
    }
}

/// Достаёт команды из ответа и возвращает текст без них.
pub fn extract(answer: &str) -> (String, Vec<Action>) {
    let (mut out, mut list, mut rest) = (String::new(), Vec::new(), answer);
    while let Some(a) = rest.find("[[") {
        let (before, tail) = rest.split_at(a);
        out.push_str(before);
        let end = tail.find(']').filter(|&e| tail[e..].starts_with("]]"));
        let cmd = end.and_then(|e| {
            let body = &tail[2..e];
            let (name, arg) = body.split_once(':').unwrap_or((body, ""));
            let name = name.trim().to_lowercase();
            KNOWN.contains(&name.as_str()).then(|| Action { name, arg: arg.trim().into() })
        });
        match (cmd, end) {
            (Some(c), Some(e)) => {
                list.push(c);
                rest = &tail[e + 2..];
            }
            _ => {
                out.push_str("[[");
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    (out.trim().into(), list)
}

/// Известные простые названия.
fn alias(low: &str) -> Option<&'static str> {
    Some(match low {
        "калькулятор" | "calculator" | "calc" => "calc",
        "блокнот" | "notepad" => "notepad",
        "paint" | "пэинт" | "паинт" => "mspaint",
        "проводник" | "explorer" => "explorer",
        "диспетчер задач" | "task manager" => "taskmgr",
        "командная строка" | "консоль" => "cmd",
        "терминал" => "wt",
        "параметры" | "настройки windows" | "settings" => "ms-settings:",
        "панель управления" => "control",
        "ножницы" | "snipping tool" => "ms-screenclip:",
        "камера" => "microsoft.windows.camera:",
        "часы" | "будильник" => "ms-clock:",
        "почта" => "outlookmail:",
        "магазин" | "microsoft store" => "ms-windows-store:",
        "word" | "ворд" => "winword",
        "excel" | "эксель" => "excel",
        "powerpoint" => "powerpnt",
        "браузер" | "веб-браузер" | "интернет" | "web browser" | "мой браузер" => "https://www.google.com",
        "вконтакте" | "вк" | "vk" | "vk.com" => "https://vk.com",
        "ютуб" | "youtube" => "https://youtube.com",
        _ => return None,
    })
}

/// Русские названия программ — для поиска в «Пуске».
fn spoken(low: &str) -> &str {
    match low {
        "обс" | "obs" => "obs studio",
        "телеграм" => "telegram",
        "дискорд" => "discord",
        "спотифай" => "spotify",
        "стим" => "steam",
        "хром" | "гугл хром" => "chrome",
        "эдж" => "edge",
        "комет" | "перплексити" | "perplexity" => "comet",
        "яндекс" | "яндекс браузер" => "yandex",
        "фаерфокс" => "firefox",
        o => o,
    }
}

/// Открыть сайт, файл или программу по-человечески.
pub fn open(what: &str) -> bool {
    let p = bare(what);
    if p.is_empty() {
        return false;
    }
    let low = p.to_lowercase();
    if let Some(a) = alias(&low) {
        return shell(a, None);
    }
    if std::path::Path::new(p).exists() || p.contains(':') {
        return shell(p, None);
    }
    let words = appcatalog::norm(spoken(&low));
    let best = appcatalog::apps().and_then(|list| {
        let other = appcatalog::other_layout(&words);
        let rate = |e: &appcatalog::Entry| appcatalog::score(&e.names, &words, other.as_deref());
        let top = list.iter().max_by_key(|e| (rate(e), std::cmp::Reverse(e.name.len())))?;
        // «просто подстрока» — уже гадание, чужую программу не запускаем
        (rate(top) >= 70).then(|| top.path.clone())
    });
    if let Some(path) = best {
        appcatalog::launch(&path);
        return true;
    }
    // «vk.com», «ya.ru/maps» — сайт
    let host = p.split('/').next().unwrap_or("");
    !p.contains([' ', '\\']) && host.contains('.') && !risky(p) && shell(&format!("https://{p}"), None)
}

fn escape(s: &str) -> String {
    crate::texttools::url_encode(s)
}

impl App {
    /// Выполнить действие и вернуть короткий отчёт для чата.
    pub fn ai_run(&mut self, a: &Action) -> String {
        crate::journal::debug("ai", &format!("действие: {}", a.name));
        let arg = a.arg.as_str();
        match a.name.as_str() {
            "open" if open(arg) => format!("✓ Открыл {arg}"),
            "open" => format!("✗ Не нашёл «{arg}» — проверь, что программа установлена"),
            // правка текста в поле — только голосом, см. `voicecmd`
            "edit" => "✗ Поставь курсор в поле с текстом и скажи это голосом".into(),
            "search" => {
                shell(&format!("https://www.google.com/search?q={}", escape(arg)), None);
                format!("✓ Ищу: {arg}")
            }
            "timer" => {
                let Some(d) = timer::parse(&arg.replace(' ', "")) else {
                    return "✗ Не понял время таймера".into();
                };
                self.island.panel.notes.timer.start_new(d);
                self.ai_timer = Some((Instant::now(), d));
                format!("✓ Таймер на {}", timer::format(d.as_secs()))
            }
            "remind" => {
                let h24 = crate::h24(&self.settings);
                let list = &mut self.island.panel.notes.reminders;
                let mut said = list.add_said(arg, h24);
                // «поставь таймер и напомни собираться»: своего времени нет — берём время только что поставленного таймера
                if said.is_none()
                    && let Some((at, d)) = self.ai_timer
                    && at.elapsed() < Duration::from_secs(10)
                {
                    let min = (d.as_secs_f64() / 60.0).round().max(1.0);
                    said = list.add_said(&format!("через {min} минут {arg}"), h24);
                }
                match said {
                    Some(t) => format!("✓ Напомню {t}"),
                    None => "✗ Не понял, когда напомнить".into(),
                }
            }
            "volume" => {
                let n: String = arg.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
                let Ok(v) = n.parse::<u32>() else {
                    return "✗ Не понял громкость".into();
                };
                self.island.panel.home.audio.set_level(v.min(100) as f32 / 100.0);
                format!("✓ Громкость {}\u{a0}%", v.min(100))
            }
            "media" => {
                let playing = self.island.panel.home.info.playing;
                match arg {
                    s if s.starts_with("next") => self.media_cmd(media::Cmd::Next),
                    s if s.starts_with("prev") => self.media_cmd(media::Cmd::Prev),
                    // «пауза» не включает музыку, если та уже стоит, и наоборот
                    s if (s.starts_with("pause") || s.starts_with("stop")) && !playing => {}
                    s if s.starts_with("play") && playing => {}
                    _ => self.media_cmd(media::Cmd::Toggle),
                }
                format!("✓ {}", a.label())
            }
            "copy" if clip::copy_text(self.hwnd, arg) => "✓ Скопировал в буфер".into(),
            "copy" => "✗ Буфер обмена занят другой программой".into(),
            "screenshot" => {
                self.collapse();
                shots::start_tool(shots::Tool::Full, crate::homeacts::COLLAPSE_MS);
                "✓ Снимок экрана в буфере".into()
            }
            "lock" => {
                sysctl::power(0);
                "✓ Заблокировал".into()
            }
            "sleep" => {
                sysctl::power(1);
                "✓ Сон".into()
            }
            "cmd" => {
                shell("cmd.exe", Some(&format!("/k {arg}")));
                format!("✓ Запустил в консоли: {arg}")
            }
            n => format!("✗ Неизвестная команда {n}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(arg: &str) -> Action {
        Action {
            name: "open".into(),
            arg: arg.into(),
        }
    }

    #[test]
    fn команды_достаются_из_ответа() {
        let (t, a) = extract("Открываю.\n\n[[open: блокнот]]\n\n[[ Timer : 10m ]]\nГотово [[1]] и [[нет: такой]]");
        assert_eq!(t, "Открываю.\n\nГотово [[1]] и [[нет: такой]]");
        assert_eq!(a.len(), 2);
        assert_eq!((a[1].name.as_str(), a[1].arg.as_str()), ("timer", "10m"));
        assert_eq!(extract("[[lock]]").1[0].name, "lock");
        assert_eq!(extract("[[open: без конца").1.len(), 0);
    }

    #[test]
    fn опасное_ждёт_подтверждения() {
        for ok in ["блокнот", "https://ya.ru", "vk.com", "ya.ru/maps", "obs", "C:\\Документы", "C:\\a\\отчёт.pdf"] {
            assert!(!act(ok).needs_confirm(), "{ok}");
        }
        for no in [
            "setup.exe",
            "C:\\a\\b.bat",
            "file://x/y",
            "\\\\server\\share",
            "//server/share",
            "ms-msdt:/id x",
            "https://a.b/ --x",
            "C:\\a\\b.txt:s",
            "C:\\a\\x.unknown",
        ] {
            assert!(act(no).needs_confirm(), "{no}");
        }
        let cmd = Action {
            name: "cmd".into(),
            arg: "dir".into(),
        };
        assert!(cmd.needs_confirm());
    }
}
