//! Папка данных и запись файлов — как `Storage` в C#-версии: тот же `%AppData%\Isle`, атомарная запись через `.tmp`.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::path::PathBuf;

/// `ISLE_DATA_DIR` — своя папка для тестов и проверочных сборок: настоящие данные они трогать не должны.
pub fn dir() -> PathBuf {
    // тесты никогда не трогают настоящие данные: раньше тест буфера перезаписал clipboard.json пользователя
    #[cfg(test)]
    {
        std::env::temp_dir().join(format!("isle-test-{}", std::process::id()))
    }
    #[cfg(not(test))]
    real_dir()
}

#[cfg(not(test))]
fn real_dir() -> PathBuf {
    if let Ok(own) = std::env::var("ISLE_DATA_DIR")
        && !own.is_empty()
    {
        return PathBuf::from(own);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Isle")
}

/// Прочитать JSON. Нет файла — значения по умолчанию; битый файл — копия `.bad` и значения по умолчанию.
pub fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    let path = dir().join(name);
    let Ok(text) = fs::read_to_string(&path) else { return T::default() };
    // C# пишет UTF-8 с BOM или без — BOM serde не понимает
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::copy(&path, dir().join(format!("{name}.bad")));
            crate::journal::error("storage", &format!("{name} не прочитался (копия: {name}.bad): {e}"));
            T::default()
        }
    }
}

/// Когда файл меняли последний раз — по нему видно, что его записала другая версия Isle.
pub fn mtime(name: &str) -> Option<std::time::SystemTime> {
    fs::metadata(dir().join(name)).and_then(|m| m.modified()).ok()
}

/// Записать JSON атомарно: временный файл и замена.
#[allow(dead_code)] // запись настроек включится, когда Rust-версия заменит C# (сейчас они общие)
pub fn save<T: Serialize>(name: &str, value: &T) {
    let res = (|| -> std::io::Result<()> {
        fs::create_dir_all(dir())?;
        let path = dir().join(name);
        let tmp = dir().join(format!("{name}.tmp"));
        // прошлая версия файла — рядом, на случай ошибки в записи
        if path.exists() {
            let _ = fs::copy(&path, dir().join(format!("{name}.bak")));
        }
        fs::write(&tmp, serde_json::to_string_pretty(value)?)?;
        fs::rename(&tmp, &path)
    })();
    if let Err(e) = res {
        crate::journal::error("storage", &format!("{name} не записался: {e}"));
    }
}
