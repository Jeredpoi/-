//! «Только в острове»: выключаем сам баннер Windows у приложения (как «Показывать баннеры» в Параметрах), иначе он успевает
//! мелькнуть. Прежние значения лежат в `BannersOff` (общем с C#-версией) и возвращаются, когда режим выключат или Isle закроют.

use crate::journal;
use serde_json::{Map, Value};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PWSTR, w};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

fn path(app: &str) -> HSTRING {
    HSTRING::from(format!("{KEY}\\{app}"))
}

fn read(app: &str) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &path(app),
            w!("ShowBanner"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut n),
        )
    }
    .is_ok()
    .then_some(v)
}

fn write(app: &str, v: u32) -> bool {
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &path(app), w!("ShowBanner"), REG_DWORD.0, Some((&v as *const u32).cast()), 4) }.is_ok()
}

/// Приложения, которые Windows уже знает.
fn known() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(KEY), None, KEY_READ, &mut root).is_err() {
            return out;
        }
        for i in 0.. {
            let mut buf = [0u16; 256];
            let mut n = buf.len() as u32;
            if RegEnumKeyExW(root, i, Some(PWSTR(buf.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..n as usize]));
        }
        let _ = RegCloseKey(root);
    }
    out
}

fn load() -> Map<String, Value> {
    let all: Map<String, Value> = crate::storage::load("settings.json");
    all.get("BannersOff").and_then(Value::as_object).cloned().unwrap_or_default()
}

/// Своё поле — поверх свежего файла: настройки общие с окном настроек и C#-версией.
fn save(off: &Map<String, Value>) {
    let mut all: Map<String, Value> = crate::storage::load("settings.json");
    all.insert("BannersOff".into(), Value::Object(off.clone()));
    crate::storage::save("settings.json", &all);
}

/// Выключить баннеры этим приложениям; сколько выключили.
fn turn_off(apps: &[String]) -> usize {
    let mut off = load();
    let mut now = Vec::new();
    for app in apps {
        if app.is_empty() || off.contains_key(app) || app.to_lowercase().contains("isle") {
            continue;
        }
        let was = read(app);
        // выключил сам пользователь — не трогаем, чтобы потом не «вернуть» лишнего
        if was != Some(0) {
            off.insert(app.clone(), was.map_or(Value::from(-1), Value::from));
            now.push(app);
        }
    }
    if now.is_empty() {
        return 0;
    }
    // сначала прежние значения на диск, потом меняем: после сбоя будет что вернуть
    save(&off);
    now.into_iter().filter(|a| write(a, 0)).count()
}

/// Новое приложение прислало уведомление — следующие уже без баннера.
pub fn suppress(app: &str) {
    turn_off(&[app.to_string()]);
}

pub fn suppress_all() {
    let n = turn_off(&known());
    journal::info("notify", &format!("баннеры Windows выключены, приложений: {n}"));
}

/// Вернуть всё как было.
pub fn restore() {
    let off = load();
    if off.is_empty() {
        return;
    }
    // что вернуть не вышло — остаётся в списке до следующего раза
    let mut left = Map::new();
    for (app, was) in off {
        let ok = match was.as_i64() {
            Some(v) if v >= 0 => write(&app, v as u32),
            _ => read(&app).is_none() || unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &path(&app), w!("ShowBanner")) }.is_ok(),
        };
        if !ok {
            left.insert(app, was);
        }
    }
    journal::info("notify", &format!("баннеры Windows возвращены, осталось: {}", left.len()));
    save(&left);
}
