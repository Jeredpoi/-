//! Обновления из GitHub Releases: проверка вскоре после запуска и раз в полчаса, скачивание установщика,
//! сверка размера и SHA-256, тихая установка поверх. Порядок тот же, что в C#-версии (`UpdateService.cs`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::time::Duration;

use crate::http::Session;
use crate::{journal, storage};
use serde_json::{Map, Value};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// `wparam` 0 — есть новости (`take`), 1 — человек нажал «Установить».
pub const WM_UPDATE: u32 = WM_APP + 0x63;

/// Номер сборки ставит CI; без него — версия из Cargo.toml.
pub const VERSION: &str = match option_env!("ISLE_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

const LATEST: &str = "https://api.github.com/repos/Jeredpoi/-/releases/latest";
const AGENT: &str = "Isle-Updater";
const SETUP: &str = "Isle-Setup.exe";

type Ver = (u32, u32, u32);

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    ver: Ver,
    url: String,
    sha: [u8; 32],
    size: u64,
}

pub enum News {
    /// вышла новая версия: номер и размер словами
    Found(String, String),
    /// скачивается: доля 0…1 и подпись
    Load(f32, String),
    /// установщик запущен — пора выходить
    Ready,
    Failed(String),
}

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static LOADING: AtomicBool = AtomicBool::new(false);
static FOUND: Mutex<Option<Release>> = Mutex::new(None);
static NEWS: Mutex<Vec<News>> = Mutex::new(Vec::new());

/// «v0.4», «0.4.215» → числа.
fn parse(s: &str) -> Option<Ver> {
    let mut n = s.trim().trim_start_matches(['v', 'V']).split('.').map(|p| p.parse::<u32>());
    let v = (n.next()?.ok()?, n.next()?.ok()?, n.next().transpose().ok()?.unwrap_or(0));
    n.next().is_none().then_some(v)
}

/// Для людей: «0.4», а не «0.4.0».
fn pretty(v: Ver) -> String {
    if v.2 > 0 {
        format!("{}.{}.{}", v.0, v.1, v.2)
    } else {
        format!("{}.{}", v.0, v.1)
    }
}

pub fn version() -> String {
    parse(VERSION).map_or_else(|| VERSION.into(), pretty)
}

fn sha(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Выпуск новее нынешней версии. Без установщика или его контрольной суммы — не предлагаем.
fn newer(v: &Value, now: Ver) -> Option<Release> {
    let ver = parse(v["tag_name"].as_str()?)?;
    if ver <= now {
        return None;
    }
    let a = v["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(SETUP))?;
    let url = a["browser_download_url"].as_str()?;
    if !url.starts_with("https://github.com/") {
        return None;
    }
    Some(Release {
        ver,
        url: url.into(),
        sha: sha(a["digest"].as_str()?)?,
        size: a["size"].as_u64()?,
    })
}

/// Запрос через системный прокси, а не вышло — напрямую: зависший VPN не должен мешать обновлению.
fn fetch(url: &str, timeout_ms: i32, got: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
    let head = [("Accept", "application/vnd.github+json")];
    let head = if url == LATEST { &head[..] } else { &[] };
    let mut go = |s: windows::core::Result<Session>| s.and_then(|s| s.bytes(url, head, got));
    let r = go(Session::new(AGENT, timeout_ms)).or_else(|_| go(Session::direct(AGENT, timeout_ms)));
    match r {
        Ok((200, b)) => Ok(b),
        Ok((code, _)) => Err(format!("GitHub ответил с кодом {code}")),
        Err(e) => {
            journal::warn("update", &format!("нет ответа: {:#x}", e.code().0));
            Err("Нет связи с GitHub".into())
        }
    }
}

/// Спросить GitHub. Возвращает новую версию, если она есть.
fn check() -> Result<Option<Release>, String> {
    let body = fetch(LATEST, 8_000, &mut |_| {})?;
    let v: Value = serde_json::from_slice(&body).map_err(|_| "GitHub ответил не по делу".to_string())?;
    let r = newer(&v, parse(VERSION).unwrap_or_default());
    keep(r.clone());
    Ok(r)
}

/// Что показать в настройках: «0.4.1370 · 9,1 МБ».
static OFFER: Mutex<String> = Mutex::new(String::new());

fn keep(r: Option<Release>) {
    let t = r.as_ref().map_or(String::new(), |r| format!("{} · {}", pretty(r.ver), mb(r.size)));
    *OFFER.lock().unwrap_or_else(|e| e.into_inner()) = t;
    *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = r;
}

pub fn offer() -> String {
    OFFER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Найденная версия понарошку — для снимков (`false` — убрать).
#[cfg(test)]
pub fn pretend(on: bool) {
    keep(on.then(|| Release {
        ver: parse("0.4.9999").unwrap_or_default(),
        url: String::new(),
        sha: Default::default(),
        size: 9_400_000,
    }));
}

/// Кнопка «Проверить» в настройках.
pub fn check_said() -> Result<String, String> {
    Ok(match check()? {
        Some(r) => format!("Доступна версия {} · {}", pretty(r.ver), mb(r.size)),
        None => "Стоит последняя версия".into(),
    })
}

fn mb(n: u64) -> String {
    format!("{:.1}\u{a0}МБ", n as f64 / 1_048_576.0).replace('.', ",")
}

/// Подпись, когда всё скачано; она же самая длинная — по ней меряется плашка.
pub const INSTALLING: &str = "Устанавливаю — Isle перезапустится сам";

pub fn found_version() -> String {
    let r = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    r.as_ref().map_or(String::new(), |r| pretty(r.ver))
}

pub fn found() -> bool {
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub fn loading() -> bool {
    LOADING.load(Relaxed)
}

pub fn take() -> Vec<News> {
    std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()))
}

fn say(n: News) {
    NEWS.lock().unwrap_or_else(|e| e.into_inner()).push(n);
    unsafe {
        let _ = PostMessageW(Some(HWND(WINDOW.load(Relaxed) as *mut _)), WM_UPDATE, WPARAM(0), LPARAM(0));
    }
}

pub fn start(hwnd: HWND) {
    WINDOW.store(hwnd.0 as isize, Relaxed);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(8));
        let mut told = None;
        loop {
            let all: Map<String, Value> = storage::load("settings.json");
            let on = all.get("AutoUpdateCheck").and_then(Value::as_bool).unwrap_or(true);
            // об одной версии — один раз за запуск
            if on
                && !loading()
                && let Ok(Some(r)) = check()
                && told != Some(r.ver)
            {
                journal::info("update", &format!("вышла версия {}", pretty(r.ver)));
                told = Some(r.ver);
                say(News::Found(pretty(r.ver), mb(r.size)));
            }
            std::thread::sleep(Duration::from_secs(30 * 60)); // без ключа GitHub даёт 60 запросов в час
        }
    });
}

/// Скачать и запустить установщик. `false` — нечего ставить или уже качается.
pub fn install() -> bool {
    let Some(r) = FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return false;
    };
    if LOADING.swap(true, Relaxed) {
        return false;
    }
    std::thread::spawn(move || match load(&r) {
        Ok(()) => say(News::Ready),
        Err(e) => {
            journal::warn("update", &format!("не удалось обновить: {e}"));
            LOADING.store(false, Relaxed);
            say(News::Failed(e));
        }
    });
    true
}

fn verify(r: &Release, body: &[u8]) -> Result<(), String> {
    if body.len() as u64 != r.size {
        return Err("Загрузка оборвалась".into());
    }
    let mut got = [0u8; 32];
    let ok = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, body, &mut got) }.is_ok();
    if ok && got == r.sha {
        Ok(())
    } else {
        Err("Установщик не прошёл проверку".into())
    }
}

fn load(r: &Release) -> Result<(), String> {
    let mut last = 0;
    let body = fetch(&r.url, 60_000, &mut |got| {
        // не чаще чем на каждый процент
        let p = got * 100 / r.size.max(1);
        if p != last && got < r.size {
            last = p;
            let sub = format!("Скачиваю… {p}\u{a0}% · {} из {}", mb(got), mb(r.size));
            say(News::Load(p as f32 / 100.0, sub));
        }
    })?;
    verify(r, &body)?;
    say(News::Load(1.0, INSTALLING.into()));
    let path = std::env::temp_dir().join(format!("Isle-Setup-{}.exe", pretty(r.ver)));
    std::fs::write(&path, &body).map_err(|e| format!("Файл не записался ({})", e.kind()))?;
    journal::info("update", &format!("ставлю версию {}", pretty(r.ver)));
    // без окон; установщик сам закроет Isle и запустит новую версию
    std::process::Command::new(&path)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Установщик не запустился ({})", e.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn версии() {
        assert_eq!(parse("v0.4"), Some((0, 4, 0)));
        assert_eq!(parse("0.3.1190"), Some((0, 3, 1190)));
        assert_eq!(parse("v0.4.0-beta"), None);
        assert_eq!(parse("1.2.3.4"), None);
        assert!(parse(VERSION).is_some(), "сборка с непонятной версией не увидела бы обновлений");
        assert_eq!((pretty((0, 4, 0)), pretty((0, 4, 7))), ("0.4".into(), "0.4.7".into()));
    }

    #[test]
    fn предлагаем_только_новое_и_с_суммой() {
        let hash = format!("sha256:{}", "ab".repeat(32));
        let rel = |tag: &str, digest: &str| {
            json!({"tag_name": tag, "assets": [{"name": SETUP, "size": 3, "digest": digest,
                "browser_download_url": "https://github.com/Jeredpoi/-/releases/download/x/Isle-Setup.exe"}]})
        };
        let r = newer(&rel("v0.4.1", &hash), (0, 4, 0)).unwrap();
        assert_eq!((r.ver, r.sha, r.size), ((0, 4, 1), [0xab; 32], 3));
        assert!(newer(&rel("v0.4", &hash), (0, 4, 0)).is_none());
        assert!(newer(&rel("v0.3.1190", &hash), (0, 4, 0)).is_none());
        assert!(newer(&rel("v0.5", ""), (0, 4, 0)).is_none());
        assert!(newer(&json!({"tag_name": "v0.5", "assets": []}), (0, 4, 0)).is_none());
        // чужое содержимое не запустим
        assert!(verify(&r, b"abc").is_err() && verify(&r, b"ab").is_err());
        let abc = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let good = Release { sha: sha(abc).unwrap(), ..r };
        assert!(verify(&good, b"abc").is_ok());
    }
}
