//! ИИ может управлять компьютером: в ответе он пишет строки вида `[[open: блокнот]]`, Isle их выполняет.
//! Безопасные — сразу, опасные (консоль, запуск файлов, блокировка, сон) — только по кнопке «Выполнить».

use std::time::{Duration, Instant};

use crate::cliptab::shell;
use crate::{App, aicmds, appcatalog, caldata, clip, media, shots, sysctl, timer};

pub const PROMPT: &str = "\n\nТы можешь управлять компьютером пользователя (Windows). Когда пользователь просит что-то СДЕЛАТЬ, вставь в ответ \
отдельные строки-команды в двойных квадратных скобках, а рядом коротко скажи, что делаешь. Команды:\n\
[[open: что открыть]] — сайт, файл, папку или программу ПРОСТЫМ названием, Isle сам найдёт её в меню «Пуск» \
(например [[open: калькулятор]], [[open: obs]], [[open: telegram]], [[open: блокнот]], [[open: https://youtube.com]]). \
Не придумывай пути и не открывай магазин приложений;\n\
[[search: запрос]] — поиск в интернете;\n\
[[timer: 10m]] — таймер (s — секунды, m — минуты, h — часы; можно вместе: [[timer: 4h40m]]);\n\
[[remind: позвонить маме завтра в 9]] — напоминание обычной фразой, ВСЕГДА со временем («через 4 часа 40 минут …», «в 19:00 …»); \
если просят таймер и напоминание без своего времени — напоминание ставь на то же время, что и таймер;\n\
[[event: название | ГГГГ-ММ-ДД ЧЧ:ММ | repeat=daily | remind=10m | for=30m | place=место]] — событие в календаре; \
после даты всё необязательно; без времени — на весь день; repeat: daily, weekdays, weekly, monthly, yearly или дни mo,we,fr; \
remind — за сколько напомнить (Isle сам покажет напоминание и в момент начала, отдельный [[remind]] для события НЕ нужен). \
Несколько времён в день — отдельная команда на каждое время;\n\
[[agenda: today | tomorrow | week | ГГГГ-ММ-ДД]] — показать дела из календаря; [[reminders]] — показать напоминания. \
Список Isle покажет сам, не выдумывай его;\n\
[[unevent: название | ЧЧ:ММ]], [[unremind: текст | ЧЧ:ММ]] — удалить событие или напоминание (вместо времени можно all — все с таким названием); \
перенести — удалить старое и создать новое;\n\
[[note: текст]] — новая заметка;\n\
[[weather: now | tomorrow | week]] — погода, Isle покажет её сам;\n\
[[timer: stop | pause | resume]] — управление таймером;\n\
[[volume: 0-100 | +10 | -10 | mute | unmute]] — громкость; одной программы — [[volume: spotify 30]];\n\
[[device: наушники]] — куда выводить звук; [[mic: on | off]] — микрофон; [[bluetooth: on | off]]; [[theme: dark | light]] — тема Windows;\n\
[[media: play | pause | next | prev]] — музыка;\n\
[[copy: текст]] — положить текст в буфер обмена;\n\
[[screenshot: full | area | text]] — снимок экрана, области или текст с экрана; [[record: start | stop]] — запись видео с экрана;\n\
[[lock]], [[sleep]] — блокировка и сон (выполнятся после подтверждения пользователем);\n\
[[cmd: команда cmd.exe]] — команда в консоли (только после подтверждения пользователем; не предлагай удаляющих или опасных команд).\n\
Если пользователь просит открыть OBS, используй [[open: OBS]] даже если точное имя исполняемого файла неизвестно. \
«Открой браузер» — это [[open: браузер]] (откроется браузер по умолчанию). Сайт открывай сразу адресом — \
одной командой [[open: vk.com]], БЕЗ отдельной команды открыть браузер: одна просьба — одна команда. \
Не утверждай, что действие выполнено, пока Isle не вернул успешный результат. \
Не пиши команды, если пользователь просто спрашивает. \
Таймер ставь, только когда прямо просят поставить таймер или засечь время. «Подумай 5 секунд», «дай мне минуту», «ответь за 10 секунд» — \
это не таймер: просто ответь на вопрос. \
НЕ переспрашивай то, что можно решить самому: нет названия — возьми слово из просьбы («Отчёт»), нет даты — ближайший подходящий день, \
нет длительности — не указывай. Просят «каждый день в 10:00 и 13:00, напоминать за 10 минут» — сразу две команды: \
[[event: Отчёт | сегодняшняя дата 10:00 | repeat=daily | remind=10m]] и такая же на 13:00. Уточняй, только если без ответа сделать нельзя.";

const KNOWN: [&str; 24] = [
    "event",
    "agenda",
    "reminders",
    "unevent",
    "unremind",
    "note",
    "weather",
    "device",
    "mic",
    "bluetooth",
    "theme",
    "record",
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Action {
    pub name: String,
    pub arg: String,
    /// что именно случится, словами — для кнопки «Выполнить»
    pub say: Option<String>,
    /// что сделать следом: при переносе новое событие появляется только вместе с удалением старого
    pub then: Vec<Action>,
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
        matches!(self.name.as_str(), "cmd" | "lock" | "sleep" | "unevent" | "unremind") || (self.name == "open" && risky(&self.arg))
    }

    pub fn label(&self) -> String {
        let a = &self.arg;
        if let Some(s) = &self.say {
            return s.clone();
        }
        match self.name.as_str() {
            "open" => format!("Открыть {a}"),
            "edit" => format!("Правка текста: {a}"),
            "search" => format!("Найти в интернете: {a}"),
            "timer" => format!("Таймер на {a}"),
            "remind" => format!("Напоминание: {a}"),
            "unevent" => format!("Удалить из календаря: {a}"),
            "unremind" => format!("Удалить напоминание: {a}"),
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
        // скобка в конце самой команды («x[i]») — её часть: закрывают последние две
        let end = tail.find("]]").map(|e| e + tail[e..].bytes().take_while(|&b| b == b']').count() - 2);
        let end = end.filter(|&e| !tail[2..e].contains("[["));
        let cmd = end.and_then(|e| {
            let body = &tail[2..e];
            let (name, arg) = body.split_once(':').unwrap_or((body, ""));
            let name = name.trim().to_lowercase();
            KNOWN.contains(&name.as_str()).then(|| Action {
                name,
                arg: arg.trim().into(),
                ..Default::default()
            })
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
    (aicmds::plain(out.trim()), list)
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

#[derive(Debug, PartialEq)]
struct Volume {
    app: String,
    n: i32,
    /// на сколько, а не до скольких
    by: bool,
}

impl Volume {
    fn parse(arg: &str) -> Option<Self> {
        let arg = arg.trim().trim_end_matches(['%', ' ']);
        let at = arg
            .rfind(|c: char| !c.is_ascii_digit())
            .map_or(0, |i| i + arg[i..].chars().next().map_or(0, char::len_utf8));
        let n: i32 = arg[at..].parse().ok()?;
        let head = &arg[..at];
        let (head, sign) = match head.strip_suffix(['-', '−']) {
            Some(h) => (h, -1),
            None => (head.strip_suffix('+').unwrap_or(head), 1),
        };
        Some(Self {
            app: head.trim().to_lowercase(),
            n: n.min(100) * sign,
            by: head.len() < arg[..at].len(),
        })
    }
}

/// При переносе (удалить и создать) новое ждёт вместе со старым: иначе до «Выполнить» в календаре было бы оба,
/// а после отмены — лишнее. Возвращает: что ждёт подтверждения, что можно сразу.
fn split(acts: Vec<Action>, mut what: impl FnMut(&Action) -> Option<String>) -> (Vec<Action>, Vec<Action>) {
    let (mut ask, mut now): (Vec<Action>, Vec<Action>) = (Vec::new(), Vec::new());
    for mut a in acts.iter().filter(|a| a.needs_confirm()).cloned() {
        if a.name.starts_with("un") {
            a.say = what(&a);
            if a.say.is_none() {
                // удалять нечего или неясно что: ответит сразу, без кнопки
                now.push(a);
                continue;
            }
        }
        ask.push(a);
    }
    for (new, old) in [("event", "unevent"), ("remind", "unremind")] {
        let at: Vec<usize> = (0..ask.len()).filter(|&i| ask[i].name == old).collect();
        for (n, a) in acts.iter().filter(|a| a.name == new).enumerate() {
            match at.get(n).or(at.last()) {
                Some(&i) => {
                    let s = format!("{}\nи добавить: {}", ask[i].label(), a.arg.replace(" | ", ", "));
                    ask[i].say = Some(s);
                    ask[i].then.push(a.clone());
                }
                None => now.push(a.clone()),
            }
        }
    }
    now.extend(
        acts.into_iter()
            .filter(|a| !a.needs_confirm() && !matches!(a.name.as_str(), "event" | "remind")),
    );
    (ask, now)
}

impl App {
    /// Команды из ответа: что ждёт кнопки «Выполнить» и что делается сразу.
    pub fn ai_split(&mut self, acts: Vec<Action>) -> (Vec<Action>, Vec<Action>) {
        let h24 = crate::h24(&self.settings);
        let list = &mut self.island.panel.notes.reminders;
        list.sync();
        split(acts, |a| match a.name.as_str() {
            "unevent" => aicmds::what_event(&a.arg, h24),
            _ => aicmds::what_reminders(&list.items, &a.arg, caldata::today(), h24),
        })
    }

    fn ai_undo(&mut self, title: &str, action: crate::toast::Action) {
        self.show_status(crate::toast::Status {
            title: title.into(),
            sub: "Нажми, чтобы вернуть".into(),
            icon: crate::INFO,
            accent: crate::theme::accent(),
            action,
            ms: 8000,
            important: true,
        });
    }

    /// Выполнить действие и всё, что за ним, и вернуть короткий отчёт для чата.
    pub fn ai_run(&mut self, a: &Action) -> String {
        let mut said = self.ai_one(a);
        if said.starts_with('✓') {
            for next in &a.then {
                said.push('\n');
                said.push_str(&self.ai_one(next));
            }
        }
        said
    }

    fn ai_one(&mut self, a: &Action) -> String {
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
            "timer" if matches!(arg, "stop" | "pause" | "resume") => {
                let t = &mut self.island.panel.notes.timer;
                if !t.active() {
                    return "✗ Таймер не запущен".into();
                }
                match arg {
                    "stop" => t.reset(),
                    "pause" if t.running() => t.pause(),
                    "resume" if t.paused() => t.start(),
                    _ => {}
                }
                match arg {
                    "stop" => "✓ Таймер сброшен",
                    "pause" => "✓ Таймер на паузе",
                    _ => "✓ Таймер идёт",
                }
                .into()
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
            "event" => {
                let said = aicmds::add_event(arg, crate::h24(&self.settings));
                self.island.panel.calendar.reload();
                said
            }
            "unevent" => {
                let (said, gone) = aicmds::drop_event(arg, crate::h24(&self.settings));
                self.island.panel.calendar.reload();
                // при переносе возвращать нечего: событие стоит на новом месте
                if !gone.is_empty() && a.then.is_empty() {
                    self.ai_undo("Удалено из календаря", crate::toast::Action::Events(gone));
                }
                said
            }
            "agenda" => aicmds::agenda(&caldata::Store::load(), arg, caldata::now(), crate::h24(&self.settings)),
            "reminders" => {
                let list = &mut self.island.panel.notes.reminders;
                list.sync();
                aicmds::reminders(&list.items, caldata::today(), crate::h24(&self.settings))
            }
            "unremind" => {
                let h24 = crate::h24(&self.settings);
                let list = &mut self.island.panel.notes.reminders;
                list.sync();
                match aicmds::drop_reminders(&list.items, arg, caldata::today(), h24) {
                    Ok(hits) => {
                        let gone = hits.iter().map(|&i| list.items[i].clone()).collect();
                        // с конца: номера оставшихся не сдвигаются
                        hits.iter().rev().for_each(|&i| list.remove(i));
                        if a.then.is_empty() {
                            self.ai_undo("Напоминание удалено", crate::toast::Action::Reminders(gone));
                        }
                        "✓ Напоминание удалено".into()
                    }
                    Err(why) => why,
                }
            }
            "note" if arg.is_empty() => "✗ Заметка пустая".into(),
            "note" => {
                self.island.panel.notes.jot(arg);
                "✓ Записал в заметки".into()
            }
            "weather" => aicmds::weather(self.weather.as_ref().and_then(|w| w.snap().primary()).as_deref(), arg),
            "volume" => self.ai_volume(arg),
            "device" => {
                let audio = &mut self.island.panel.home.audio;
                let want = appcatalog::norm(arg);
                let hit = audio.devices().into_iter().find(|d| !want.is_empty() && appcatalog::norm(&d.1).contains(&want));
                match hit {
                    Some((id, name)) if audio.set_device(&id) => format!("✓ Звук теперь идёт в «{name}»"),
                    Some(_) => "✗ Windows не дала сменить устройство".into(),
                    None => {
                        let all: String = audio.devices().iter().map(|d| format!("\n• {}", d.1)).collect();
                        format!("✗ Не нашёл такое устройство. Есть:{all}")
                    }
                }
            }
            "mic" => {
                let off = arg == "off";
                self.island.panel.home.audio.set_mic_muted(off);
                if off {
                    "✓ Микрофон выключен"
                } else {
                    "✓ Микрофон включён"
                }
                .into()
            }
            "theme" => {
                sysctl::set_dark(arg != "light");
                if arg == "light" {
                    "✓ Светлая тема"
                } else {
                    "✓ Тёмная тема"
                }
                .into()
            }
            "bluetooth" => {
                let on = arg != "off";
                // радио отвечает не сразу — острову ждать незачем
                std::thread::spawn(move || {
                    if sysctl::bluetooth().is_some_and(|now| now != on) {
                        sysctl::toggle_bluetooth();
                    }
                });
                if on {
                    "✓ Включаю Bluetooth"
                } else {
                    "✓ Выключаю Bluetooth"
                }
                .into()
            }
            "record" if arg == "stop" => match &self.rec {
                Some(r) => {
                    r.stop();
                    "✓ Останавливаю запись".into()
                }
                None => "✗ Запись не идёт".into(),
            },
            "record" if self.rec.is_some() => "✓ Запись уже идёт".into(),
            "record" => {
                self.record();
                "✓ Выдели область — начну запись".into()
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
            "screenshot" if matches!(arg, "area" | "text") => {
                let text = arg == "text";
                self.tool(if text { 2 } else { 0 });
                if text {
                    "✓ Выдели текст на экране"
                } else {
                    "✓ Выдели область"
                }
                .into()
            }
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

    /// Громкость: «40», «+10», «mute» или одной программы — «spotify 30».
    fn ai_volume(&mut self, arg: &str) -> String {
        let audio = &mut self.island.panel.home.audio;
        if matches!(arg, "mute" | "unmute") {
            let off = arg == "mute";
            if audio.muted != off {
                audio.toggle_mute();
            }
            return if off {
                "✓ Звук выключен"
            } else {
                "✓ Звук включён"
            }
            .into();
        }
        let Some(v) = Volume::parse(arg) else {
            return "✗ Не понял громкость".into();
        };
        let to = |now: f32| if v.by { now + v.n as f32 / 100.0 } else { v.n as f32 / 100.0 }.clamp(0.0, 1.0);
        if v.app.is_empty() {
            let level = to(audio.level);
            audio.set_level(level);
            return format!("✓ Громкость {:.0}\u{a0}%", level * 100.0);
        }
        let want = appcatalog::norm(&v.app);
        let Some(mut a) = audio.apps().into_iter().find(|a| appcatalog::norm(&a.name).contains(&want)) else {
            return format!("✗ «{}» сейчас не играет", v.app);
        };
        let level = to(a.volume);
        a.set_volume(level);
        format!("✓ {}: громкость {:.0}\u{a0}%", a.name, level * 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(arg: &str) -> Action {
        Action {
            name: "open".into(),
            arg: arg.into(),
            ..Default::default()
        }
    }

    #[test]
    fn команды_достаются_из_ответа() {
        let (t, a) = extract("Открываю.\n\n[[open: блокнот]]\n\n[[ Timer : 10m ]]\nГотово [[1]] и [[нет: такой]]");
        assert_eq!(t, "Открываю.\n\nГотово [[1]] и [[нет: такой]]");
        assert_eq!(a.len(), 2);
        assert_eq!((a[1].name.as_str(), a[1].arg.as_str()), ("timer", "10m"));
        assert_eq!(extract("[[lock]]").1[0].name, "lock");
        assert_eq!(extract("[[copy: a[0] + 1]]").1[0].arg, "a[0] + 1");
        let (t, a) = extract("[[copy: x[i]]] готово");
        assert_eq!((t.as_str(), a[0].arg.as_str()), ("готово", "x[i]"));
        assert_eq!(extract("[[open: без конца").1.len(), 0);
    }

    #[test]
    fn громкость_словами() {
        let v = |a: &str| Volume::parse(a).map(|v| (v.app, v.n, v.by));
        assert_eq!(v("40"), Some((String::new(), 40, false)));
        assert_eq!(v("250 %"), Some((String::new(), 100, false)));
        assert_eq!(v("-10"), Some((String::new(), -10, true)));
        assert_eq!(v("Spotify 30"), Some(("spotify".into(), 30, false)));
        assert_eq!(v("музыка +15"), Some(("музыка".into(), 15, true)));
        assert_eq!(v("громче"), None);
    }

    /// Всё, чему ИИ научен в подсказке, Isle умеет выполнять — и наоборот.
    #[test]
    fn подсказка_совпадает_с_командами() {
        for part in PROMPT.split("[[").skip(1) {
            let name = part.split([':', ']']).next().unwrap();
            assert!(KNOWN.contains(&name), "{name}");
        }
        for k in KNOWN.iter().filter(|k| **k != "edit") {
            assert!(PROMPT.contains(&format!("[[{k}")), "{k}");
        }
    }

    #[test]
    fn удаление_ждёт_подтверждения() {
        let a = extract("[[unevent: Отчёт | 10:00]][[unremind: маме]][[event: А | 10:00]][[note: x]]").1;
        assert_eq!(a.iter().map(Action::needs_confirm).collect::<Vec<_>>(), [true, true, false, false]);
    }

    #[test]
    fn перенос_одной_кнопкой() {
        let acts = extract("[[event: Отчёт | завтра 10:00]][[unevent: Отчёт]][[note: x]]").1;
        let (ask, now) = split(acts.clone(), |_| Some("Удалить: Отчёт".into()));
        assert_eq!((ask.len(), ask[0].then.len(), now.len()), (1, 1, 1));
        assert_eq!(ask[0].label(), "Удалить: Отчёт\nи добавить: Отчёт, завтра 10:00");
        assert_eq!(now[0].name, "note");
        // старого нет — подтверждать нечего, новое ставится сразу
        let (ask, now) = split(acts, |_| None);
        assert_eq!((ask.len(), now.len()), (0, 3));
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
            ..Default::default()
        };
        assert!(cmd.needs_confirm());
    }
}
