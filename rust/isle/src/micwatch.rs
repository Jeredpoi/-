//! Кто слушает микрофон: Windows сама ведёт список в реестре (по нему же рисует свой значок в трее).
//! Ждём перемен в своём потоке, ничего не опрашивая. Имена программ в журнал не пишем.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::journal;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{HSTRING, PWSTR};

/// Главному окну: список сменился (`now`).
pub const WM_MIC: u32 = WM_APP + 0x65;
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
/// Программа то берёт микрофон, то отпускает — чаще раза в минуту о ней не напоминаем.
const AGAIN: Duration = Duration::from_secs(60);

static ON: AtomicBool = AtomicBool::new(false);
static NOW: Mutex<(Vec<String>, bool)> = Mutex::new((Vec::new(), false));

/// Кто слушает сейчас и появился ли новый слушатель.
pub fn now() -> (Vec<String>, bool) {
    let mut n = NOW.lock().unwrap_or_else(|e| e.into_inner());
    (n.0.clone(), std::mem::take(&mut n.1))
}

/// Включить или выключить; можно звать на каждую смену настроек.
pub fn apply(hwnd: HWND, on: bool) {
    static START: std::sync::Once = std::sync::Once::new();
    ON.store(on, Relaxed);
    if on {
        let hwnd = hwnd.0 as isize;
        START.call_once(|| {
            let _ = std::thread::Builder::new().name("mic".into()).spawn(move || watch(hwnd));
        });
    }
}

fn watch(hwnd: isize) {
    let mut root = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(KEY), None, KEY_READ, &mut root) }.is_err() {
        return journal::info("mic", "Windows не ведёт список слушающих микрофон");
    }
    let mut told: HashMap<String, Instant> = HashMap::new();
    let mut was = listeners();
    loop {
        // ждём, пока Windows что-нибудь не запишет
        let r = unsafe { RegNotifyChangeKeyValue(root, true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, None, false) };
        if r.is_err() {
            return journal::warn("mic", &format!("слежение прервано: {}", r.0));
        }
        std::thread::sleep(Duration::from_millis(500)); // записи идут пачкой
        let list = listeners();
        if list == was {
            continue;
        }
        let t = Instant::now();
        told.retain(|_, at| t.duration_since(*at) < AGAIN);
        let fresh = list.iter().any(|n| !was.contains(n) && !told.contains_key(n));
        told.extend(list.iter().map(|n| (n.clone(), t)));
        journal::debug("mic", &format!("слушают: {}", list.len()));
        was.clone_from(&list);
        if ON.load(Relaxed) {
            *NOW.lock().unwrap_or_else(|e| e.into_inner()) = (list, fresh);
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_MIC, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn keys(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, KEY_READ, &mut k).is_err() {
            return out;
        }
        for i in 0.. {
            let mut buf = [0u16; 256];
            let mut n = buf.len() as u32;
            if RegEnumKeyExW(k, i, Some(PWSTR(buf.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..n as usize]));
        }
        let _ = RegCloseKey(k);
    }
    out
}

fn time(path: &str, name: &str) -> Option<u64> {
    let (mut v, mut n) = (0u64, 8u32);
    let to = Some((&mut v as *mut u64).cast());
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            &HSTRING::from(name),
            RRF_RT_REG_QWORD,
            None,
            to,
            Some(&mut n),
        )
    };
    r.is_ok().then_some(v)
}

/// Слушают прямо сейчас: начали после включения компьютера и ещё не закончили.
fn listeners() -> Vec<String> {
    let boot = unsafe {
        let t = GetSystemTimeAsFileTime();
        ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64).saturating_sub(GetTickCount64() * 10_000)
    };
    let busy = |path: &str| time(path, "LastUsedTimeStop") == Some(0) && time(path, "LastUsedTimeStart").is_some_and(|t| t > boot);
    let me = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for k in keys(KEY) {
        if k != "NonPackaged" {
            if busy(&format!("{KEY}\\{k}")) {
                out.push(package(&k));
            }
            continue;
        }
        for exe in keys(&format!("{KEY}\\NonPackaged")) {
            let path = exe.replace('#', "\\");
            let file = path.rsplit('\\').next().unwrap_or("").to_string();
            // программа упала — запись о ней так и осталась незакрытой
            if path.to_lowercase() != me && busy(&format!("{KEY}\\NonPackaged\\{exe}")) && crate::running::process(&[&file]) {
                out.push(title(crate::running::description(&path), &file));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// «Claude_pzs8sxrjxfjjc» → «Claude», «Microsoft.WindowsSoundRecorder_8wek…» → «WindowsSoundRecorder».
fn package(family: &str) -> String {
    let name = family.split('_').next().unwrap_or(family);
    name.rsplit('.').next().unwrap_or(name).to_string()
}

/// Название из файла программы, а если его нет или это целая фраза — имя файла.
fn title(described: Option<String>, file: &str) -> String {
    described.filter(|d| d.chars().count() <= 22).unwrap_or_else(|| {
        let stem = file.rsplit_once('.').map_or(file, |f| f.0);
        let mut c = stem.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
    })
}

/// «Claude, Discord и ещё 2».
pub fn names(list: &[String]) -> String {
    match list {
        [a, b, c, rest @ ..] if !rest.is_empty() => format!("{a}, {b}, {c} и ещё {}", rest.len()),
        _ => list.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn имена_слушающих() {
        assert_eq!(package("Claude_pzs8sxrjxfjjc"), "Claude");
        assert_eq!(package("Microsoft.WindowsSoundRecorder_8wekyb3d8bbwe"), "WindowsSoundRecorder");
        assert_eq!(title(None, "obs64.exe"), "Obs64");
        assert_eq!(title(Some("Discord".into()), "discord.exe"), "Discord");
        assert_eq!(title(Some("Очень длинное описание программы".into()), "app.exe"), "App");
        let l: Vec<String> = ["a", "b", "c", "d", "e"].map(String::from).into();
        assert_eq!(names(&l), "a, b, c и ещё 2");
        assert_eq!(names(&l[..2]), "a, b");
    }
}
