//! Уведомления других приложений из центра уведомлений Windows (`UserNotificationListener`), как `NotificationService` в C#.
//! Всё общение с Windows — в своём потоке: чтение уведомлений — межпроцессные вызовы WinRT, в потоке интерфейса они давали фризы.
//! Новые уведомления складываются в очередь, окно будится сообщением.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::journal;
use crate::media::{Cover, load_image};
use crate::noteopen::Launch;
use windows::Foundation::Size;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Interface, Result};

/// Уведомление, прочитанное в фоне: всё, что нужно плашке.
pub struct Note {
    pub id: u32,
    pub app: String,
    pub app_id: String,
    pub title: String,
    pub body: String,
    /// повтор того же уведомления (обновился текст) — заменяет плашку, а не встаёт в очередь
    pub updated: bool,
    pub logo: Option<Arc<Cover>>,
    /// аргумент запуска — ищется в фоне
    pub launch: Launch,
}

pub enum Cmd {
    /// убрать уведомление из центра уведомлений Windows («только в острове»)
    Remove(u32, Launch),
}

pub struct Notify {
    tx: Sender<Cmd>,
    queue: Arc<Mutex<VecDeque<Note>>>,
}

/// «Только в острове»: опрашиваем чаще, чтобы плашка Windows успевала мелькнуть как можно меньше.
pub static ONLY_IN_ISLAND: AtomicBool = AtomicBool::new(false);

impl Notify {
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = channel();
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (q, h) = (queue.clone(), hwnd.0 as isize);
        let _ = std::thread::Builder::new().name("notify".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = run(rx, q, h, msg) {
                journal::warn("notify", &format!("уведомления недоступны: {e}"));
            }
        });
        Self { tx, queue }
    }

    /// Забрать пришедшие уведомления (по порядку прихода).
    pub fn take(&self) -> Vec<Note> {
        self.queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

/// Тексты уведомления: общий шаблон, а если его нет — первый попавшийся (старые и нестандартные тосты).
fn texts(n: &UserNotification) -> Vec<String> {
    let read = || -> Result<Vec<String>> {
        let visual = n.Notification()?.Visual()?;
        let binding = match visual.GetBinding(&KnownNotificationBindings::ToastGeneric()?) {
            Ok(b) => b,
            Err(_) => visual.Bindings()?.GetAt(0)?,
        };
        let mut out = Vec::new();
        for t in binding.GetTextElements()? {
            let s = t.Text()?.to_string_lossy();
            if !s.trim().is_empty() {
                out.push(s);
            }
        }
        Ok(out)
    };
    read().unwrap_or_default()
}

/// Сторона значка приложения, пикселей: плитка 36 DIP, на 4K при 200 % — 72, с запасом.
const LOGO_PX: u32 = 96;

fn logo(n: &UserNotification) -> Option<Cover> {
    let r = n
        .AppInfo()
        .ok()?
        .DisplayInfo()
        .ok()?
        .GetLogo(Size {
            Width: LOGO_PX as f32,
            Height: LOGO_PX as f32,
        })
        .ok()?;
    load_image(&r.cast().ok()?, LOGO_PX)
        .ok()
        .filter(|c| c.bgra.iter().skip(3).step_by(4).any(|&a| a > INK))
}

/// Windows не дала значок вместе с уведомлением — берём тот, что у программы в меню «Пуск».
fn shell_logo(app_id: &str) -> Option<Cover> {
    if app_id.is_empty() {
        return None;
    }
    let path = format!("{}{app_id}", crate::appcatalog::APPS_PREFIX);
    crate::shelf::shell_icon(&path).ok()
}

/// прозрачнее этого — уже не рисунок
const INK: u8 = 16;

/// Срезать пустые поля вокруг рисунка: у значков из Магазина они бывают больше половины, и в плитке он выходит крошечным.
fn trim(c: Cover) -> Cover {
    let (w, h) = (c.w as usize, c.h as usize);
    let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
    for (i, _) in c.bgra.as_chunks::<4>().0.iter().enumerate().filter(|(_, p)| p[3] > INK) {
        let (x, y) = (i % w, i / w);
        (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
    }
    if l >= r || w != h {
        return c;
    }
    // квадрат вокруг середины рисунка, с полем в двенадцатую часть
    let side = ((r - l).max(b - t) * 7 / 6).min(w);
    if side * 10 > w * 9 {
        return c;
    }
    let place = |a: usize, z: usize| ((a + z).saturating_sub(side) / 2).min(w - side);
    let (x, y) = (place(l, r), place(t, b));
    let rows = (y..y + side).flat_map(|y| c.bgra[(y * w + x) * 4..(y * w + x + side) * 4].iter().copied());
    Cover {
        w: side as u32,
        h: side as u32,
        bgra: rows.collect(),
    }
}

fn run(rx: Receiver<Cmd>, queue: Arc<Mutex<VecDeque<Note>>>, hwnd: isize, msg: u32) -> Result<()> {
    let listener = UserNotificationListener::Current()?;
    let access = listener.RequestAccessAsync()?.join()?;
    if access != UserNotificationListenerAccessStatus::Allowed {
        journal::warn("notify", "Windows не дал доступ к уведомлениям");
        return Ok(());
    }
    // что уже лежит в центре уведомлений до запуска — не показываем
    let mut seen: HashMap<u32, String> = HashMap::new();
    for n in listener.GetNotificationsAsync(NotificationKinds::Toast)?.join()? {
        seen.insert(n.Id()?, texts(&n).join("\n"));
    }
    journal::info("notify", &format!("работает, уже в центре уведомлений: {}", seen.len()));
    // значки приложений грузим один раз на приложение
    // убрать у Windows можно только после поиска аргумента: вместе с уведомлением пропадёт и запись в базе
    let mut leaving: Vec<(u32, Launch)> = Vec::new();
    let mut logos: HashMap<String, Arc<Cover>> = HashMap::new();
    loop {
        let wait = Duration::from_millis(if ONLY_IN_ISLAND.load(Ordering::Relaxed) { 400 } else { 1500 });
        match rx.recv_timeout(wait) {
            Ok(Cmd::Remove(id, launch)) => {
                leaving.push((id, launch));
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        leaving.retain(|(id, launch)| {
            if launch.get().is_none() {
                return true;
            }
            if let Err(e) = listener.RemoveNotification(*id) {
                journal::debug("notify", &format!("не убрать у Windows: {e}"));
            }
            false
        });
        let list = match listener
            .GetNotificationsAsync(NotificationKinds::Toast)
            .and_then(|op| crate::media::wait(&op, Duration::from_secs(3)))
        {
            Ok(l) => l,
            Err(e) => {
                journal::debug("notify", &format!("опрос: {e}"));
                continue;
            }
        };
        let mut fresh = Vec::new();
        let mut active = Vec::new();
        for n in list {
            let Ok(id) = n.Id() else { continue };
            active.push(id);
            let t = texts(&n);
            let fp = t.join("\n");
            let updated = match seen.get(&id) {
                Some(prev) if *prev == fp => continue,
                Some(_) => true,
                None => false,
            };
            seen.insert(id, fp);
            let info = n.AppInfo().ok();
            let app_id = info
                .as_ref()
                .and_then(|a| a.AppUserModelId().ok())
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            let mut app = info
                .as_ref()
                .and_then(|a| a.DisplayInfo().ok())
                .and_then(|d| d.DisplayName().ok())
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            if app.trim().is_empty() {
                app = name_from_aumid(&app_id);
            }
            let created = n.CreationTime().map(|t| t.universal_time).unwrap_or(0);
            // не нашёлся — в следующий раз попробуем снова
            let logo = logos.get(&app_id).cloned().or_else(|| {
                let l = logo(&n).or_else(|| shell_logo(&app_id)).map(|c| Arc::new(trim(c)))?;
                logos.insert(app_id.clone(), l.clone());
                Some(l)
            });
            let title = t.first().cloned().unwrap_or_else(|| app.clone());
            // «Ножницы» сообщают о снимке, который остров уже показал сам
            if crate::shots::just_taken() && is_snip(&app) {
                continue;
            }
            let launch = Launch::default();
            if app_id.is_empty() {
                let _ = launch.set(None);
            } else {
                crate::noteopen::find(id, app_id.clone(), created, launch.clone());
            }
            let body = t.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
            fresh.push((
                created,
                Note {
                    id,
                    app,
                    app_id,
                    title,
                    body,
                    updated,
                    logo,
                    launch,
                },
            ));
        }
        seen.retain(|id, _| active.contains(id));
        if fresh.is_empty() {
            continue;
        }
        fresh.sort_by_key(|(c, _)| *c);
        journal::debug("notify", &format!("новых уведомлений: {}", fresh.len()));
        if let Ok(mut q) = queue.lock() {
            q.extend(fresh.into_iter().map(|(_, n)| n));
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// Имя приложения из AUMID, когда Windows не дал имени: «Microsoft.WindowsTerminal_8wekyb3d8bbwe!App» → «WindowsTerminal».
pub fn name_from_aumid(aumid: &str) -> String {
    let s = aumid.split('!').next().unwrap_or(aumid);
    let s = s.split('_').next().unwrap_or(s);
    // путь к exe — имя файла без расширения
    let s = s.rsplit(['\\', '/']).next().unwrap_or(s);
    let s = s.strip_suffix(".exe").or_else(|| s.strip_suffix(".EXE")).unwrap_or(s);
    // «Компания.Продукт» — берём продукт
    let s = s.rsplit('.').next().unwrap_or(s);
    s.to_string()
}

/// Код подтверждения (4–8 цифр) — только если рядом слова про код, чтобы не хватать суммы и номера заказов.
pub fn find_code(text: &str) -> Option<String> {
    // короткие — только целым словом: «pin» прячется в «shipping», а «код» — в «кодекс»
    const WHOLE: [&str; 9] = ["код", "кода", "кодом", "коду", "code", "otp", "pin", "пин", "2fa"];
    const STARTS: [&str; 6] = ["парол", "password", "passcode", "подтвержд", "verif", "одноразов"];
    let low = text.to_lowercase();
    let mut words = low.split(|c: char| !c.is_alphanumeric());
    if !words.any(|w| WHOLE.contains(&w) || STARTS.iter().any(|s| w.starts_with(s))) {
        return None;
    }
    let ch: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < ch.len() {
        if ch[i].is_ascii_digit() {
            let start = i;
            while i < ch.len() && ch[i].is_ascii_digit() {
                i += 1;
            }
            let len = i - start;
            let before = start > 0 && (ch[start - 1].is_ascii_digit() || ch[start - 1] == '-');
            let after = i < ch.len() && ch[i] == '-';
            if (4..=8).contains(&len) && !before && !after {
                return Some(ch[start..i].iter().collect());
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Первая ссылка http(s) в тексте, без хвостовой пунктуации.
pub fn find_url(text: &str) -> Option<String> {
    let low = text.to_ascii_lowercase();
    let start = [low.find("https://"), low.find("http://")].into_iter().flatten().min()?;
    let rest = &text[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(rest.len());
    Some(rest[..end].trim_end_matches(['.', ',', ')', ';', '!', '?']).to_string())
}

/// Сообщение без текста или только «🖼 Photo», «[Стикер]» — аккуратная подпись. None — обычный текст.
pub fn placeholder(body: &str) -> Option<&'static str> {
    const KINDS: [(&str, &[&str]); 8] = [
        ("Стикер", &["sticker", "стикер", "animated sticker", "video sticker"]),
        ("Фото", &["photo", "фото", "фотография", "image", "picture", "изображение", "картинка"]),
        ("Видео", &["video", "видео", "video message", "видеосообщение"]),
        (
            "Голосовое сообщение",
            &["voice message", "голосовое сообщение", "voice", "голосовое", "audio", "аудио", "аудиосообщение"],
        ),
        ("GIF", &["gif", "гиф"]),
        ("Файл", &["file", "файл", "document", "документ"]),
        ("Геопозиция", &["location", "геопозиция", "местоположение"]),
        ("Контакт", &["contact", "контакт"]),
    ];
    let b = body.trim();
    if b.is_empty() {
        return Some("Новое сообщение");
    }
    // длинный текст — это текст, даже если в нём есть слово «фото»
    if b.chars().count() > 32 {
        return None;
    }
    let w: String = b.chars().filter(|c| c.is_alphabetic() || *c == ' ').flat_map(char::to_lowercase).collect();
    let w = w.trim();
    // только само слово: «Скинь фото» — это уже текст
    KINDS.iter().find(|(_, keys)| keys.contains(&w)).map(|(name, _)| *name)
}

/// «Загрузка завершена» — по клику откроются «Загрузки».
pub fn is_download(text: &str) -> bool {
    let t = text.to_lowercase();
    ["загрузка завершена", "download complete", "загрузка файла", "downloaded"]
        .iter()
        .any(|k| t.contains(k))
}

fn is_snip(app: &str) -> bool {
    let a = app.to_lowercase();
    ["ножниц", "snip", "набросок"].iter().any(|k| a.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn поля_значка() {
        // рисунок 4×4 посреди 24×24
        let mut bgra = vec![0u8; 24 * 24 * 4];
        for (y, x) in (10..14).flat_map(|y| (10..14).map(move |x| (y, x))) {
            bgra[(y * 24 + x) * 4 + 3] = 255;
        }
        let c = trim(Cover { w: 24, h: 24, bgra });
        assert_eq!((c.w, c.h, c.bgra.len()), (4, 4, 64));
        assert!(c.bgra.iter().skip(3).step_by(4).all(|&a| a == 255));
        // полей почти нет — не трогаем
        let full = trim(Cover {
            w: 10,
            h: 10,
            bgra: vec![255; 400],
        });
        assert_eq!(full.w, 10);
    }

    #[test]
    fn имя_из_aumid() {
        assert_eq!(name_from_aumid("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), "WindowsTerminal");
        assert_eq!(name_from_aumid("C:\\Apps\\Telegram.exe"), "Telegram");
        assert_eq!(name_from_aumid("Chrome"), "Chrome");
    }

    #[test]
    fn код_подтверждения() {
        assert_eq!(find_code("Ваш код: 482913").as_deref(), Some("482913"));
        assert_eq!(find_code("Заказ 482913 доставлен"), None);
        assert_eq!(find_code("code 12-3456"), None);
        assert_eq!(find_code("Shipping 482913 today"), None);
        assert_eq!(find_code("Ваш пин-код 4829").as_deref(), Some("4829"));
        assert_eq!(find_code("Verification code 1234."), Some("1234".into()));
        assert_eq!(find_code("Проверка Isle Ваш код подтверждения: 482913.").as_deref(), Some("482913"));
    }

    #[test]
    fn подписи_вместо_пустоты() {
        assert_eq!(placeholder(""), Some("Новое сообщение"));
        assert_eq!(placeholder("🖼 Photo"), Some("Фото"));
        assert_eq!(placeholder("[Стикер]"), Some("Стикер"));
        assert_eq!(placeholder("😀"), None);
        assert_eq!(placeholder("Где файл?"), None);
        assert_eq!(placeholder("Скинь фото"), None);
        assert_eq!(placeholder("Фотоаппарат купил"), None);
        assert_eq!(placeholder("посмотри, какое длинное сообщение про фото"), None);
        assert!(is_download("Загрузка завершена: файл.zip") && is_snip("Ножницы"));
    }

    #[test]
    fn ссылка() {
        assert_eq!(find_url("смотри https://example.com/a?b=1.").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(find_url("нет ссылки"), None);
    }
}
