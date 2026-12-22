//! Журнал работы, как в C#-версии: строки копятся в очереди и пишутся на диск фоновым потоком пачками.
//! Пользовательский текст (заголовки уведомлений, названия треков, имена) сюда не пишется — только техника.
//! Пока Rust-версия живёт рядом с C#, файл свой: `isle-rust.log` (прошлый запуск — `isle-rust.prev.log`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::SetThreadStackGuarantee;
use windows::core::PCWSTR;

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

/// Падение внутри программы: записать место и причину, пока процесс ещё жив.
pub fn catch_panics() {
    unsafe {
        // запас стека, чтобы записать и его переполнение
        let mut spare = 64 * 1024;
        let _ = SetThreadStackGuarantee(&mut spare);
        SetUnhandledExceptionFilter(Some(on_fault));
    }
    std::panic::set_hook(Box::new(|p| {
        let at = p.location().map_or("неизвестно где".into(), |l| format!("{}:{}", l.file(), l.line()));
        let said = p.payload();
        let said = said
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| said.downcast_ref::<String>().map(String::as_str));
        error("crash", &format!("{at}  {}", harmless(said.unwrap_or(""))));
        flush();
    }));
}

/// Сбой не в Rust (драйвер, звук, чужая библиотека, кончился стек): код, модуль и место в нём.
unsafe extern "system" fn on_fault(p: *const EXCEPTION_POINTERS) -> i32 {
    unsafe {
        if let Some(r) = p.as_ref().and_then(|p| p.ExceptionRecord.as_ref()) {
            let at = r.ExceptionAddress as usize;
            let mut m = HMODULE::default();
            let how = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            let _ = GetModuleHandleExW(how, PCWSTR(at as *const u16), &mut m);
            let mut buf = [0u16; 260];
            let n = GetModuleFileNameW(Some(m), &mut buf) as usize;
            let name = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
            // только имя файла: в пути бывает имя пользователя
            let name = name.rsplit('\\').next().unwrap_or("");
            let code = r.ExceptionCode.0;
            error("crash", &format!("сбой {code:#010x} в {name}+{:#x}", at.wrapping_sub(m.0 as usize)));
            flush();
        }
    }
    0 // дальше — обычная обработка Windows
}

/// Причина падения без чужого текста: в кавычках Rust приводит саму строку, на которой споткнулся.
fn harmless(said: &str) -> &str {
    let end = said.find(['`', '"', '\'', '«']).unwrap_or(said.len());
    said[..end].lines().next().unwrap_or("").trim_end()
}

/// Дождаться записи очереди (при выходе).
pub fn flush() {
    std::thread::sleep(Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::harmless;

    #[test]
    fn чужой_текст_не_попадает_в_журнал() {
        let long = "index out of bounds: the len is 3 but the index is 7";
        assert_eq!(harmless(long), long);
        assert_eq!(
            harmless("byte index 1 is not a char boundary; it is inside 'п' (bytes 0..2) of `привет`"),
            "byte index 1 is not a char boundary; it is inside"
        );
        assert_eq!(harmless("called `Result::unwrap()` on an `Err` value: \"секрет\""), "called");
    }
}
