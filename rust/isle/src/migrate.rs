//! Переезд с C#-версии. Данные общие (`%AppData%\Isle`), переносить их не нужно, но до первого касания
//! вся папка целиком копируется рядом: что бы ни случилось потом, старое лежит нетронутым.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use crate::{journal, storage};
use serde_json::Value;

/// Нетронутая копия данных прежней версии.
pub const COPY: &str = "before-rust";
/// Отметка «приветствие показано». Отдельным файлом: незнакомое поле в настройках C#-версия стёрла бы.
const SEEN: &str = "rust-welcome";

/// Сохранить данные прежней версии. Один раз; не всё скопировалось — недостающее доберём при следующем запуске.
pub fn backup() {
    let from = storage::dir();
    let to = from.join(COPY);
    if to.exists() || !from.join("settings.json").exists() {
        return;
    }
    let tmp = from.join(format!("{COPY}.tmp"));
    let (mut done, mut failed) = (0, 0);
    copy(&from, &tmp, &mut done, &mut failed);
    if failed == 0 && fs::rename(&tmp, &to).is_ok() {
        journal::info("migrate", &format!("данные прежней версии скопированы: файлов {done}"));
    } else {
        journal::warn("migrate", &format!("копия данных неполная: есть {done}, не вышло {failed}"));
    }
}

/// Не копируем: журналы, недописанное, саму копию и ключ телефона (он создаётся заново).
fn skip(name: &str) -> bool {
    name.starts_with(COPY) || name == "phone-tls" || name.starts_with(SEEN) || name.ends_with(".log") || name.ends_with(".tmp")
}

fn copy(from: &Path, to: &Path, done: &mut u32, failed: &mut u32) {
    let (Ok(list), Ok(())) = (fs::read_dir(from), fs::create_dir_all(to)) else {
        *failed += 1;
        return;
    };
    for e in list.flatten() {
        let name = e.file_name();
        if skip(&name.to_string_lossy()) {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            copy(&src, &dst, done, failed);
            continue;
        }
        if dst.exists() {
            *done += 1; // осталось от прошлой попытки
            continue;
        }
        // картинки не меняются никогда: жёсткая ссылка не занимает места и переживёт удаление оригинала
        let image = src.extension().is_some_and(|x| x.eq_ignore_ascii_case("png") || x.eq_ignore_ascii_case("jpg"));
        let ok = image && fs::hard_link(&src, &dst).is_ok() || whole(&src, &dst);
        *(if ok { &mut *done } else { &mut *failed }) += 1;
    }
}

/// Копия через временный файл: оборванная не должна сойти за готовую.
fn whole(src: &Path, dst: &Path) -> bool {
    let part = dst.with_extension("part");
    (0..4).any(|n| {
        std::thread::sleep(std::time::Duration::from_millis(n * 60));
        fs::copy(src, &part).and_then(|_| fs::rename(&part, dst)).is_ok()
    })
}

/// Журналы прежней версии: её больше нет, а рядом с журналом Isle они только путают. Данные не трогаем.
const OLD_LOGS: [&str; 8] = [
    "errors.log",
    "startup.log",
    "isle.log",
    "isle.prev.log",
    "isle.old.log",
    "steam-download.log",
    "steam-download.old.log",
    "mixer-error.txt",
];

/// Убрать журналы прежней версии. Пока она запущена — не трогаем.
pub fn tidy() {
    if old_running() {
        return;
    }
    let dir = storage::dir();
    let n = OLD_LOGS.iter().filter(|f| fs::remove_file(dir.join(f)).is_ok()).count();
    if n > 0 {
        journal::info("migrate", &format!("журналы прежней версии убраны: {n}"));
    }
}

/// Прежняя (C#) версия запущена прямо сейчас.
pub fn old_running() -> bool {
    running(windows::core::w!("Isle.SingleInstance.7f1c"))
}

/// Живо приложение, которое держит этот мьютекс.
pub fn running(name: windows::core::PCWSTR) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, name) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Показать ли приветствие.
pub fn greet() -> bool {
    !storage::dir().join(SEEN).exists()
}

pub fn greeted() {
    let day = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if fs::create_dir_all(storage::dir())
        .and_then(|_| fs::write(storage::dir().join(SEEN), day.to_string()))
        .is_err()
    {
        journal::warn("migrate", "отметка о приветствии не записалась");
    }
}

/// Сколько чего приехало из прежней версии — для приветствия.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Found {
    /// раньше стояла C#-версия
    pub old: bool,
    pub clips: usize,
    pub events: usize,
    pub notes: usize,
    pub reminders: usize,
    pub chats: usize,
    pub shelf: usize,
}

/// Считаем по самим файлам: число на экране — это то, что действительно лежит на диске.
pub fn found() -> Found {
    let read = |name: &str| -> Value {
        let text = storage::read(&storage::dir().join(name)).unwrap_or_default();
        storage::parse(&text).0.unwrap_or_default()
    };
    let len = |name: &str, key: &str| read(name)[key].as_array().map_or(0, Vec::len);
    let notes = read("notes.json");
    let written = |n: &&Value| n["Text"].as_str().is_some_and(|t| !t.trim().is_empty());
    Found {
        old: storage::dir().join(COPY).exists(),
        clips: len("clipboard.json", "Items"),
        events: read("calendar/events.json").as_array().map_or(0, Vec::len),
        notes: notes["Notes"].as_array().into_iter().flatten().filter(written).count(),
        reminders: len("reminders.json", "Items"),
        chats: len("chats.json", "Chats"),
        shelf: len("shelf.json", "Paths"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn копия_полная_и_переживает_удаление() {
        let root = std::env::temp_dir().join(format!("isle-move-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let put = |name: &str, text: &str| {
            let p = root.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        put("settings.json", "{}");
        put("clips/a.png", "png");
        put("calendar/events.json", "[]");
        put("phone-tls/key.pem", "секрет");
        put("isle.log", "журнал");
        let (mut done, mut failed) = (0, 0);
        copy(&root, &root.join("before-rust.tmp"), &mut done, &mut failed);
        assert_eq!((done, failed), (3, 0));
        let to = root.join("before-rust.tmp");
        // удалили запись буфера — в копии картинка осталась
        fs::remove_file(root.join("clips/a.png")).unwrap();
        assert_eq!(fs::read_to_string(to.join("clips/a.png")).unwrap(), "png");
        assert!(!to.join("phone-tls").exists() && !to.join("isle.log").exists());
        // вторая попытка ничего не портит и не вкладывает копию в копию
        copy(&root, &to, &mut done, &mut failed);
        assert!(!to.join("before-rust.tmp").exists() && failed == 0);
        fs::remove_dir_all(&root).unwrap();
    }
}
