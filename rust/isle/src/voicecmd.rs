//! Голосовая команда ИИ (Ctrl+Alt+A): «открой телеграм», «таймер на пять минут», «сделай этот текст официальнее».
//! Зажал — слушаем, отпустил — выполняем; короткое нажатие — запись до второго. Как `VoiceCommandKey` C#-версии.

use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::aiacts;
use crate::chatdata::Msg;
use crate::voice::Say;
use crate::{App, ai, clip, hotkeys, journal, panel, theme, toast};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub const TALK: &str = "M4 5h16v11H9l-4 4v-4H4zM8 9h8M8 12h5";

/// Последние команды и ответы ИИ помнит 5 минут: «а теперь на десять», «повтори».
const MEMORY: Duration = Duration::from_secs(300);
const MAX_TEXT: usize = 8000;

const TAIL: &str = "\n\n(Это голосовая команда: если просят что-то сделать — выполни командой, ответ дай одной короткой фразой. \
    Если просят переписать, исправить, перевести, сократить или оформить текст, который пользователь набрал или выделил, — \
    ты его не видишь, Isle сам возьмёт его из поля ввода: НЕ проси прислать текст, ответь только строкой [[edit: что сделать с текстом]].)";

// что сделать…
const VERBS: [&str; 24] = [
    "сделай",
    "перепиши",
    "переделай",
    "исправь",
    "поправь",
    "оформи",
    "переведи",
    "сократи",
    "расширь",
    "улучши",
    "перефразируй",
    "отредактируй",
    "смягчи",
    "допиши",
    "убери",
    "замени",
    "дополни",
    "вежливее",
    "официальн",
    "короче",
    "грамотн",
    "преобраз",
    "переформулир",
    "оформ",
];
// …и с чем: с текстом или сообщением в поле
const WHAT: [&str; 14] = [
    "текст",
    "сообщени",
    "написанн",
    "набранн",
    "напечатанн",
    "абзац",
    "предложени",
    "письм",
    "фраз",
    "комментари",
    "выделенн",
    "написал",
    "напечатал",
    "набрал",
];

/// «Сделай этот текст официальнее» — правка того, что набрано в поле.
fn is_edit(t: &str) -> bool {
    let t = t.to_lowercase();
    let verb = t.split(|c: char| !c.is_alphanumeric()).any(|w| VERBS.iter().any(|v| w.starts_with(v)));
    // «пост» — только целым словом: иначе «поставь на паузу» сочли бы правкой и переписали чужое поле
    let post = ["пост", "поста", "посту", "постом", "посте", "посты"];
    let what = |w: &str| post.contains(&w) || WHAT.iter().any(|x| w.starts_with(x));
    verb && (t.contains("в поле") || t.split(|c: char| !c.is_alphanumeric()).any(what))
}

pub fn short(t: &str, n: usize) -> String {
    let mut s: String = t.chars().take(n).collect();
    if s.len() < t.len() {
        s.push('…');
    }
    s
}

fn quoted(t: &str) -> String {
    format!("«{}»", short(t, 80))
}

/// Сочетание команды (`HotkeyVoiceCommand`): пустая строка — выключено.
pub fn key(s: &crate::settings::Settings) -> String {
    let k = s.rest.get("HotkeyVoiceCommand").and_then(|v| v.as_str());
    k.unwrap_or("Ctrl+Alt+A").into()
}

fn down(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

impl App {
    pub fn command_key(&mut self) {
        if self.voice.recording() {
            // диктовку в поле чата команда не перехватывает
            if self.island.panel.chat.owns_voice() {
                return self.voice_toggle();
            }
            self.voice.finish_command();
            return self.voice_say("Распознаю…", "", crate::voiceacts::MIC, theme::accent(), 90_000, false);
        }
        self.voice_begin("Говори команду и отпусти клавиши: «открой телеграм»");
        let Some(end) = self.voice.command_end() else { return };
        let vk = hotkeys::parse(&key(&self.settings), false).map_or('A' as u32, |k| k.1);
        std::thread::spawn(move || {
            let began = Instant::now();
            while down(vk) {
                sleep(Duration::from_millis(30));
            }
            // короткое нажатие — запись идёт до второго
            if began.elapsed() >= Duration::from_millis(400) {
                end();
            }
        });
    }

    /// Команда распознана: спросить ИИ или сразу переписать текст в поле.
    pub fn command_said(&mut self, t: String) {
        if is_edit(&t) {
            return self.command_edit(t);
        }
        self.voice_say(&quoted(&t), "Думаю…", TALK, theme::accent(), 125_000, false);
        self.said_before.retain(|c| c.0.elapsed() < MEMORY);
        let mut list: Vec<Msg> = self.said_before.iter().map(|c| c.1.clone()).collect();
        list.push(msg(true, format!("{t}{TAIL}")));
        self.voice.job(&self.settings, move |s, say| {
            let r = ai::ask(s, &list, &|a, b| say(Say::Limit(a, b)));
            say(Say::Answer(t, r));
        });
    }

    fn command_edit(&mut self, request: String) {
        self.voice_say(&quoted(&request), "Беру текст из поля…", TALK, theme::accent(), 60_000, false);
        let hwnd = self.hwnd.0 as isize;
        self.voice.job(&self.settings, move |s, say| {
            let r = rewrite(s, &request, HWND(hwnd as *mut _), say);
            say(Say::Edited(r));
        });
    }

    pub fn command_answer(&mut self, t: String, r: std::result::Result<String, String>) {
        let (failed, (clean, acts)) = match r {
            Ok(a) => {
                self.said_before.push((Instant::now(), msg(true, t.clone())));
                self.said_before.push((Instant::now(), msg(false, a.clone())));
                let extra = self.said_before.len().saturating_sub(12);
                self.said_before.drain(..extra);
                (false, aiacts::extract(&a))
            }
            Err(e) => (true, (e, vec![])),
        };
        // ИИ понял, что это правка набранного текста
        if let Some(e) = acts.iter().find(|a| a.name == "edit") {
            return self.command_edit(if e.arg.is_empty() { t } else { e.arg.clone() });
        }
        let (ask, now) = self.ai_split(acts);
        let done: Vec<String> = now.iter().map(|a| self.ai_run(a)).collect();
        let failed = failed || done.iter().any(|d| d.starts_with('✗'));
        let title = if !done.is_empty() && (1..=80).contains(&clean.chars().count()) {
            crate::chatmd::plain(&clean)
        } else {
            quoted(&t)
        };
        let full = if done.is_empty() { clean.clone() } else { done.join("\n") };
        // в плашку не влезает (список дел, прогноз на неделю) — целиком кладём в чат, клик его откроет
        let long = !failed && (full.chars().count() > 160 || full.lines().count() > 2);
        let flat = crate::chatmd::plain(&full)
            .split('\n')
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let sub = short(&flat, 160);
        let ms = (2000 + sub.chars().count() as u64 * 40).clamp(3000, 9000);
        let (icon, tint) = if failed {
            (crate::INFO, theme::status::ERROR)
        } else {
            (toast::DONE, theme::status::SUCCESS)
        };
        if !ask.is_empty() {
            // опасное (консоль, сон, блокировка) — только по кнопке в чате
            self.wake();
            let gap = if clean.is_empty() || done.is_empty() { "" } else { "\n\n" };
            self.island.panel.chat.add_exchange(&t, &format!("{clean}{gap}{}", done.join("\n")), ask);
            // плашка «Думаю…» своё отслужила; панель — с фокусом, иначе она закроется, едва курсор окажется в стороне
            self.island.toasts.drop_voice();
            return self.show_tab(panel::CHAT);
        }
        if long {
            let gap = if clean.is_empty() || done.is_empty() { "" } else { "\n\n" };
            let all = if done.is_empty() { full } else { format!("{clean}{gap}{full}") };
            self.island.panel.chat.add_exchange(&t, &all, vec![]);
        }
        let action = if long { toast::Action::Tab(panel::CHAT) } else { toast::Action::None };
        let title = if long {
            "Ответ готов — нажми, чтобы прочитать".to_string()
        } else {
            title
        };
        self.voice_show(
            toast::Status {
                title,
                sub,
                icon,
                accent: tint,
                action,
                ms: if long { 9000 } else { ms },
                important: true,
            },
            false,
        );
    }

    pub fn command_edited(&mut self, r: std::result::Result<bool, (&'static str, String)>) {
        match r {
            Ok(true) => self.voice_say(
                "Текст заменён",
                "Не понравилось — Ctrl+Z вернёт как было",
                toast::DONE,
                theme::status::SUCCESS,
                4000,
                false,
            ),
            Ok(false) => self.voice_say(
                "Готово, текст в буфере",
                "Окно сменилось — вставь сам: Ctrl+V",
                toast::DONE,
                theme::status::SUCCESS,
                6000,
                false,
            ),
            Err((a, b)) => self.voice_say(a, &b, crate::INFO, theme::status::ERROR, 6000, false),
        }
    }
}

fn msg(user: bool, text: String) -> Msg {
    Msg { user, text, files: vec![] }
}

/// Взять выделенное (или всё поле), отдать ИИ и вставить на место. `Ok(false)` — окно сменили, текст остался в буфере.
fn rewrite(s: &crate::settings::Settings, request: &str, hwnd: HWND, say: &dyn Fn(Say)) -> std::result::Result<bool, (&'static str, String)> {
    // Ctrl и Alt ещё могут быть зажаты после команды — Ctrl+C превратился бы в Ctrl+Alt+C
    for _ in 0..40 {
        if ![VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().any(|k| down(k.0 as u32)) {
            break;
        }
        sleep(Duration::from_millis(50));
    }
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() || front == hwnd {
        return Err(("Не нашёл текст", "Поставь курсор в поле с текстом и повтори команду".into()));
    }
    let old = clip::paste_text(hwnd);
    // текста нет — там могла быть картинка или файлы
    let other = if old.is_none() { clip::for_chat(hwnd) } else { None };
    let restore = || {
        clip::ignore(1000);
        if let Some(o) = &old {
            clip::copy_text(hwnd, o);
        }
        match &other {
            Some(clip::Got::Files(f)) => _ = clip::copy_files(hwnd, f),
            Some(clip::Got::Image(px, w, h)) => _ = clip::copy_image(hwnd, px, *w, *h, None),
            _ => {}
        }
    };
    let text = clip::grab(hwnd).or_else(|| {
        // ничего не выделено — берём всё поле
        clip::press_ctrl(VK_A);
        sleep(Duration::from_millis(80));
        clip::grab(hwnd)
    });
    let Some(text) = text else {
        restore();
        return Err(("Не нашёл текст", "Поставь курсор в поле с текстом (или выдели кусок) и повтори команду".into()));
    };
    let n = text.chars().count();
    if n > MAX_TEXT {
        restore();
        return Err(("Слишком длинный текст", "До 8000 символов — выдели часть".into()));
    }
    say(Say::Rewriting(quoted(request), n));
    let new = match ai::rewrite(s, request, &text, &|a, b| say(Say::Limit(a, b))) {
        Ok(t) => t,
        Err(e) => {
            restore();
            return Err(("Не удалось переписать", e));
        }
    };
    journal::debug("ai", &format!("правка текста: {n} → {} симв.", new.chars().count()));
    // пока ИИ думал, окно могли сменить — в чужое не вставляем
    let same = unsafe { GetForegroundWindow() } == front;
    if same {
        clip::ignore(4000);
    }
    if !clip::copy_text(hwnd, &new) {
        return Err(("Буфер обмена занят", "Другая программа его не отпускает — попробуй ещё раз".into()));
    }
    if same {
        // текст в поле всё ещё выделен — вставка заменит его
        sleep(Duration::from_millis(60));
        clip::press_ctrl(VK_V);
        sleep(Duration::from_millis(350));
        restore();
    }
    Ok(same)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn правка_текста_или_команда() {
        assert!(is_edit("Сделай этот текст официальнее"));
        assert!(is_edit("исправь ошибки в сообщении"));
        assert!(is_edit("Сократи пост"));
        assert!(!is_edit("убери звук и поставь на паузу"));
        assert!(!is_edit("замени таймер, поставь на 10 минут"));
        assert!(!is_edit("Открой телеграм"));
        assert!(!is_edit("Сделай громкость тридцать"));
        assert_eq!(short("привет", 3), "при…");
        assert_eq!(short("привет", 6), "привет");
    }
}
