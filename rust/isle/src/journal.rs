//! Журнал работы, как в C#-версии: строки копятся в очереди и пишутся на диск фоновым потоком пачками.
//! Пользовательский текст (заголовки уведомлений, названия треков, имена) сюда не пишется — только техника.
//! Пока Rust-версия живёт рядом с C#, файл свой: `isle-rust.log` (прошлый запуск — `isle-rust.prev.log`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static TX: OnceLock<Mutex<Sender<String>>> = OnceLock::new();
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Начать журнал: прошлый файл уходит в .prev, запись — в фоне раз в 400 мс.
pub fn start() {
    let dir = crate::storage::dir();
    let path = dir.join("isle-rust.log");
    let _ = fs::create_dir_all(&dir);
    let _ = fs::rename(&path, dir.join("isle-rust.prev.log"));
    let (tx, rx) = mpsc::channel::<String>();
    let _ = TX.set(Mutex::new(tx));
    std::thread::spawn(move || {
        loop {
            // ждём первую строку, потом забираем всё, что успело накопиться
            let Ok(first) = rx.recv() else { return };
            std::thread::sleep(Duration::from_millis(400));
            let mut batch = first + "\r\n";
            while let Ok(line) = rx.try_recv() {
                batch.push_str(&line);
                batch.push_str("\r\n");
            }
            if fs::metadata(&path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
                let _ = fs::rename(&path, dir.join("isle-rust.old.log"));
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = f.write_all(batch.as_bytes());
            }
        }
    });
}

fn write(level: &str, area: &str, text: &str) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {level} [{area}]  {}",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        text.replace('\r', "").replace('\n', "\n        ")
    );
    if let Some(tx) = TX.get()
        && let Ok(tx) = tx.lock()
    {
        let _ = tx.send(line);
    }
}

pub fn info(area: &str, text: &str) {
    write("INFO ", area, text);
}
pub fn warn(area: &str, text: &str) {
    write("WARN ", area, text);
}
pub fn error(area: &str, text: &str) {
    write("ERROR", area, text);
}
/// Отладочная строка: пишется, только когда в настройках включён подробный журнал.
pub fn debug(area: &str, text: &str) {
    if crate::settings::verbose() {
        write("DEBUG", area, text);
    }
}

/// Дождаться записи очереди (при выходе).
pub fn flush() {
    std::thread::sleep(Duration::from_millis(500));
}
