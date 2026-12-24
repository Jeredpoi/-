//! Значок программы, приславшей уведомление. Windows часто не даёт его вместе с уведомлением или даёт пустой «просто exe»,
//! поэтому дальше смотрим сами: регистрация уведомлений, «Пуск» по AUMID, сам exe, ярлык с тем же именем,
//! запущенный процесс. Порядок как в `NotificationApps.cs`. Только для фонового потока с COM.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::appcatalog::{self, APPS_PREFIX};
use crate::media::Cover;
use crate::shelf::shell_icon;
use crate::{clipimg, journal, running};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{GUID, HSTRING};

/// прозрачнее этого — уже не рисунок
const INK: u8 = 16;
/// мельче этого значок в плитке мылится — поищем крупнее
const SMALL: u32 = 48;
/// уведомления приложений телефона, пересланные «Связью с телефоном»
const PHONE: &str = "YourPhoneNotifications_";

pub fn drawn(c: &Cover) -> bool {
    c.bgra.iter().skip(3).step_by(4).any(|&a| a > INK)
}

/// `own` — значок, который Windows дала вместе с уведомлением.
pub fn find(app: &str, id: &str, own: Option<Cover>) -> Option<Cover> {
    let own = own.filter(drawn).map(trim);
    let phone = phone(id);
    let words = tokens(app, id);
    // «просто exe» за значок не считаем; у пакетов из Магазина свой значок самый точный
    let mut best = own.clone().filter(|c| id.contains('!') && !phone && !generic(c));
    let mut from = "уведомление";
    let more: [(&str, &dyn Fn() -> Option<Cover>); 5] = [
        ("регистрация", &|| registered(id)),
        ("Пуск по номеру", &|| {
            (!id.is_empty() && !phone).then(|| shell_icon(&format!("{APPS_PREFIX}{id}")).ok())?
        }),
        ("путь к exe", &|| shell_icon(&exe_path(id)?.to_string_lossy()).ok()),
        ("Пуск по имени", &|| from_catalog(app, id, words.first()?)),
        ("процесс", &|| (!phone).then(|| shell_icon(&running::path_of(&words)?).ok())?),
    ];
    for (name, get) in more {
        if best.as_ref().is_some_and(|c| c.w >= SMALL) {
            break;
        }
        let Some(c) = get().filter(drawn).map(trim).filter(|c| !generic(c)) else {
            continue;
        };
        if best.as_ref().is_none_or(|b| c.w > b.w) {
            (best, from) = (Some(c), name);
        }
    }
    // значок от Windows крупнее найденного мелкого — лучше он
    if let Some(o) = own
        && best.as_ref().is_none_or(|b| b.w < SMALL && b.w < o.w && !phone && !generic(&o))
    {
        (best, from) = (Some(o), "уведомление");
    }
    journal::debug("notify", &format!("значок: {}", if best.is_some() { from } else { "не нашёлся" }));
    best
}

/// Чем открыть программу, если «Пуск» её номера не знает (Claude и другие Electron): сам exe или ярлык с тем же именем.
pub fn place(app: &str, id: &str) -> Option<String> {
    let words = tokens(app, id);
    exe_path(id)
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| running::path_of(&words))
        .or_else(|| in_catalog(app, id, words.first()?))
}

/// Уведомление переслал телефон?
pub fn phone(id: &str) -> bool {
    id.contains(PHONE)
}

/// Как зовётся программа на телефоне, если Windows назвала её «Связью с телефоном».
pub fn phone_name(app: &str, id: &str) -> Option<String> {
    let link = |s: &str| s.trim().is_empty() || s.eq_ignore_ascii_case("YourPhone") || crate::phoneacts::from_phone(s, "");
    if !phone(id) || !link(app) {
        return None;
    }
    let key = format!(r"Software\Classes\AppUserModelId\{id}");
    text(HKEY_CURRENT_USER, &key, "DisplayName").filter(|s| !link(s)).or_else(|| {
        let w = tokens("", id).into_iter().next()?;
        let mut c = w.chars();
        Some(c.next()?.to_uppercase().chain(c).collect())
    })
}

/// Рисунок почти чёрный на прозрачном: на тёмной плитке его не видно.
pub fn dark(c: &Cover) -> bool {
    let (mut ink, mut light, mut empty) = (0u64, 0u64, 0u64);
    for p in c.bgra.as_chunks::<4>().0 {
        ink += p[3] as u64;
        light += p[0].max(p[1]).max(p[2]) as u64;
        empty += (p[3] <= INK) as u64;
    }
    ink > 0 && light * 5 < ink && empty * 5 > (c.w * c.h) as u64
}

/// Слова, по которым узнаём программу: её имя без пробелов и куски AUMID с конца
/// («com.squirrel.AnthropicClaude.claude» → claude, anthropicclaude).
fn tokens(app: &str, id: &str) -> Vec<String> {
    const STOP: [&str; 17] = [
        "com",
        "squirrel",
        "exe",
        "app",
        "apps",
        "desktop",
        "microsoft",
        "windows",
        "www",
        "org",
        "net",
        "client",
        "update",
        "electron",
        "inc",
        "android",
        "google",
    ];
    let id = id.split_once(PHONE).map_or(id, |p| p.1);
    let mut out: Vec<String> = Vec::new();
    let split = id.rsplit(['.', '_', '!', '-', ' ', '\\', '/']).map(str::to_lowercase);
    for w in split.chain([app.replace(' ', "").to_lowercase()]) {
        // на телефоне пакет зовётся не так, как программа на ПК
        let w = match w.as_str() {
            "telegra" | "telegraph" | "challegram" => "telegram".into(),
            "vkontakte" | "vkclient" => "vk".into(),
            "orca" => "messenger".into(),
            _ => w,
        };
        let short = w.chars().count() < 3 && w != "vk";
        if !short && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Значок из регистрации уведомлений: `AppUserModelId\<AUMID>\IconUri` — своя у пользователя или общая на компьютер.
fn registered(id: &str) -> Option<Cover> {
    if id.is_empty() {
        return None;
    }
    let key = format!(r"Software\Classes\AppUserModelId\{id}");
    let uri = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|r| text(r, &key, "IconUri"))?;
    let path = local(&uri)?;
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "exe" | "ico" | "lnk" => shell_icon(&path.to_string_lossy()).ok(),
        _ => clipimg::thumb(&path, 96),
    }
}

fn text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut n = size_of_val(&buf) as u32;
    let to = Some(buf.as_mut_ptr().cast());
    let r = unsafe { RegGetValueW(root, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, to, Some(&mut n)) };
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    (r == ERROR_SUCCESS && len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
}

/// «file:///C:/a%20b.png», «%ProgramFiles%\x.ico», «"C:\x.exe"» → путь к файлу на диске.
fn local(uri: &str) -> Option<PathBuf> {
    let s = uri.trim().trim_matches('"');
    let s = match s.get(..8).filter(|p| p.eq_ignore_ascii_case("file:///")) {
        Some(_) => unescape(&s[8..]).replace('/', "\\"),
        None => expand(s),
    };
    let p = PathBuf::from(s);
    (p.is_absolute() && p.is_file()).then_some(p)
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
            Some(v) => (out.push(v), i += 3).1,
            None => (out.push(b[i]), i += 1).1,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn expand(s: &str) -> String {
    let mut it = s.splitn(3, '%');
    match (it.next(), it.next(), it.next()) {
        (Some(a), Some(name), Some(rest)) => match std::env::var(name) {
            Ok(v) => format!("{a}{v}{rest}"),
            Err(_) => s.into(),
        },
        _ => s.into(),
    }
}

/// У программ без своего AUMID он — путь к exe, бывает с номером известной папки: «{6D809377-…}\Foo\foo.exe».
fn exe_path(id: &str) -> Option<PathBuf> {
    let (head, rest) = id.split_once('\\')?;
    let p = match head.strip_prefix('{').and_then(|h| h.strip_suffix('}')) {
        Some(g) => unsafe {
            let p = SHGetKnownFolderPath(&GUID::try_from(g).ok()?, KF_FLAG_DEFAULT, None).ok()?;
            let dir = p.to_string();
            CoTaskMemFree(Some(p.0 as _));
            Path::new(&dir.ok()?).join(rest)
        },
        None => PathBuf::from(id),
    };
    (p.is_absolute() && p.is_file()).then_some(p)
}

/// Ярлык или приложение «Пуска» с тем же именем.
fn from_catalog(app: &str, id: &str, word: &str) -> Option<Cover> {
    shell_icon(&in_catalog(app, id, word)?).ok()
}

fn in_catalog(app: &str, id: &str, word: &str) -> Option<String> {
    let list = appcatalog::list();
    let app = appcatalog::norm(app);
    let is = |n: &str| list.iter().find(|e| e.names.iter().any(|x| x == n));
    let by_id = || list.iter().find(|e| !id.is_empty() && e.path.strip_prefix(APPS_PREFIX) == Some(id));
    let e = by_id().or_else(|| is(&app).filter(|_| !app.is_empty())).or_else(|| is(word))?;
    Some(e.path.clone())
}

/// Стандартный значок «просто exe»: им Windows отвечает, когда значка программы не знает.
fn generic(c: &Cover) -> bool {
    static PLAIN: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let plain = PLAIN.get_or_init(|| {
        // значок пустого exe
        let p = std::env::temp_dir().join("isle-icon-probe.exe");
        if !p.is_file() {
            std::fs::write(&p, []).ok()?;
        }
        let c = shell_icon(&p.to_string_lossy()).ok();
        let _ = std::fs::remove_file(&p);
        c.map(|c| small(&trim(c)))
    });
    plain.as_ref().is_some_and(|p| alike(p, &small(c)))
}

/// Картинка 16×16 — для сравнения.
fn small(c: &Cover) -> Vec<u8> {
    const N: usize = 16;
    let (w, h) = (c.w as usize, c.h as usize);
    let mut out = Vec::with_capacity(N * N * 4);
    for i in 0..N * N {
        let span = |k: usize, side: usize| (k * side / N, ((k + 1) * side / N).max(k * side / N + 1).min(side));
        let ((x0, x1), (y0, y1)) = (span(i % N, w), span(i / N, h));
        let n = ((x1 - x0) * (y1 - y0)).max(1);
        for ch in 0..4 {
            let sum: usize = (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (y * w + x) * 4 + ch))
                .map(|p| c.bgra[p] as usize)
                .sum();
            out.push((sum / n) as u8);
        }
    }
    out
}

fn alike(a: &[u8], b: &[u8]) -> bool {
    let diff: usize = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) as usize).sum();
    diff < a.len() * 10
}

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
    fn слова_программы() {
        assert_eq!(tokens("Claude", "com.squirrel.AnthropicClaude.claude"), ["claude", "anthropicclaude"]);
        assert_eq!(tokens("Outlook", "Microsoft.Office.OUTLOOK.EXE.15")[0], "outlook");
        assert_eq!(
            tokens("", "Microsoft.YourPhone_8wekyb3d8bbwe!YourPhoneNotifications_ph.telegra.Telegraph"),
            ["telegram"]
        );
    }

    #[test]
    fn тёмный_значок() {
        let of = |v: u8| Cover {
            w: 2,
            h: 2,
            bgra: [[v, v, v, 255], [0; 4], [v, v, v, 255], [0; 4]].concat(),
        };
        assert!(dark(&of(10)) && !dark(&of(220)));
        // чёрный квадрат целиком — такая у программы плитка, не трогаем
        let full = Cover {
            w: 1,
            h: 1,
            bgra: vec![0, 0, 0, 255],
        };
        assert!(!dark(&full));
    }

    #[test]
    fn имя_с_телефона() {
        let id = "Microsoft.YourPhone_8wekyb3d8bbwe!YourPhoneNotifications_com.isle.whatsapp";
        assert_eq!(phone_name("Phone Link", id).as_deref(), Some("Whatsapp"));
        assert_eq!(phone_name("YourPhone", id).as_deref(), Some("Whatsapp"));
        assert_eq!(phone_name("WhatsApp", id), None);
        assert_eq!(phone_name("Phone Link", "Microsoft.YourPhone_8wekyb3d8bbwe!App"), None);
    }

    #[test]
    fn путь_значка() {
        assert_eq!(unescape("C:/a%20b/%D0%B0.png%"), "C:/a b/а.png%");
        assert_eq!(expand(r"C:\100%\x.ico"), r"C:\100%\x.ico");
        assert!(local("ms-appx:///x.png").is_none() && exe_path("Discord").is_none());
    }

    #[test]
    fn значок_без_рисунка() {
        // exe без ресурсов Windows рисует стандартным значком — за значок программы он не сойдёт
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let p = std::env::temp_dir().join(format!("isle-plain-{}.exe", std::process::id()));
        std::fs::write(&p, []).unwrap();
        let plain = shell_icon(&p.to_string_lossy()).map(trim);
        let _ = std::fs::remove_file(&p);
        assert!(generic(&plain.unwrap()));
        let own = shell_icon(r"C:\Windows\explorer.exe").map(trim).unwrap();
        assert!(!generic(&own));
        // Windows значка не дала — находим сами по пути
        assert!(find("", r"C:\Windows\explorer.exe", None).is_some());
    }
}
