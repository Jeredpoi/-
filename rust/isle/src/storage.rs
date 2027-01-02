//! Папка данных и запись файлов — как `Storage` в C#-версии: тот же `%AppData%\Isle`, атомарная запись через `.tmp`.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use std::{fs, io};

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

/// Файлы, которые есть, но не открылись: пока не прочитаны, писать поверх нельзя — затёрли бы данные человека.
static BLOCKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn blocked() -> MutexGuard<'static, BTreeSet<String>> {
    BLOCKED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Файл есть, но прочитать его не удалось.
pub fn is_blocked(name: &str) -> bool {
    blocked().contains(name)
}

/// Прочитать файл целиком. Занят другой программой (вторая версия Isle, антивирус, облако) — подождать и повторить.
pub fn read(path: &Path) -> io::Result<String> {
    for pause in [20, 40, 80, 160, 300] {
        match fs::read(path) {
            Ok(b) => return Ok(String::from_utf8_lossy(&b).into_owned()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(pause)),
        }
    }
    fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// О каких повреждённых файлах уже написано в журнал.
static TOLD: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Прочитать JSON. Нет файла — значения по умолчанию. Битый файл — его копия `.bad` и всё, что удалось спасти.
pub fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    let path = dir().join(name);
    let text = match read(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            blocked().remove(name);
            return T::default();
        }
        Err(e) => {
            crate::journal::error("storage", &format!("{name} не открылся ({:?}) — запись в него остановлена", e.kind()));
            blocked().insert(name.into());
            return T::default();
        }
    };
    blocked().remove(name);
    let (value, whole) = parse(&text);
    if whole && let Some(v) = value {
        return v;
    }
    keep_bad(name, &path, &text);
    // совсем ничего не разобрать — прошлая удачная запись лежит рядом
    let saved = value.or_else(|| parse(&read(&dir().join(format!("{name}.bak"))).ok()?).0);
    // файл перечитывают по кругу — об одном и том же в журнал один раз
    let seen = (name.to_string(), text);
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.contains(&seen) {
        return saved.unwrap_or_default();
    }
    told.push(seen);
    crate::journal::error(
        "storage",
        &format!(
            "{name} повреждён, {}",
            if saved.is_some() {
                "взято всё, что читается"
            } else {
                "начат заново"
            }
        ),
    );
    saved.unwrap_or_default()
}

/// Разобрать JSON, терпимо к мелочам. Второе — прочиталось ли всё без потерь.
/// Текст ошибок serde никуда не отдаём: в нём бывают куски заметок и событий.
pub fn parse<T: DeserializeOwned>(text: &str) -> (Option<T>, bool) {
    // C# пишет UTF-8 с BOM или без — BOM serde не понимает
    let text = text.trim_start_matches('\u{feff}');
    if let Ok(v) = serde_json::from_str(text) {
        return (Some(v), true);
    }
    let Ok(mut v) = serde_json::from_str::<Value>(text) else {
        return (None, false);
    };
    // в C# у строк и списков бывает null — это то же, что «нет значения»
    drop_nulls(&mut v);
    if let Ok(t) = T::deserialize(&v) {
        return (Some(t), true);
    }
    // одна испорченная запись не должна уносить с собой остальные
    match &mut v {
        Value::Array(list) => list.retain(|x| T::deserialize(Value::Array(vec![x.clone()])).is_ok()),
        Value::Object(m) => {
            let keys: Vec<String> = m.keys().cloned().collect();
            for k in keys {
                let one = |x: Value| T::deserialize(Value::Object([(k.clone(), x)].into_iter().collect())).is_ok();
                match m.get_mut(&k) {
                    Some(Value::Array(list)) => list.retain(|x| one(Value::Array(vec![x.clone()]))),
                    Some(x) if !one(x.clone()) => _ = m.remove(&k),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    (T::deserialize(&v).ok(), false)
}

fn drop_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, x| !x.is_null());
            m.values_mut().for_each(drop_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// Отложить повреждённый файл. Прежние копии не затираем: в них может быть больше.
fn keep_bad(name: &str, path: &Path, text: &str) {
    for n in 0..20 {
        let to = dir().join(if n == 0 { format!("{name}.bad") } else { format!("{name}.{n}.bad") });
        match fs::read(&to) {
            Ok(old) if String::from_utf8_lossy(&old) == text => return,
            Ok(_) => {}
            Err(_) => {
                let _ = fs::copy(path, &to);
                return;
            }
        }
    }
}

/// Когда файл меняли последний раз — по нему видно, что его записала другая версия Isle.
pub fn mtime(name: &str) -> Option<std::time::SystemTime> {
    fs::metadata(dir().join(name)).and_then(|m| m.modified()).ok()
}

/// Записать JSON атомарно: временный файл и замена.
pub fn save<T: Serialize>(name: &str, value: &T) {
    if blocked().contains(name) {
        // прочитать так и не удалось: в памяти пусто, а в файле — данные человека
        crate::journal::error("storage", &format!("{name} не записан: файл не был прочитан"));
        return;
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, Serialize, Default, Debug, PartialEq)]
    #[serde(rename_all = "PascalCase", default)]
    struct Row {
        text: String,
        n: i64,
    }

    #[derive(Deserialize, Serialize, Default, Debug, PartialEq)]
    #[serde(rename_all = "PascalCase", default)]
    struct File {
        items: Vec<Row>,
        name: String,
    }

    #[test]
    fn пустые_поля_из_c_sharp_не_роняют_файл() {
        let (f, whole) = parse::<File>("\u{feff}{\"Items\":[{\"Text\":null,\"N\":1},{\"Text\":\"б\",\"N\":2}],\"Name\":null}");
        let f = f.unwrap();
        assert!(whole);
        assert_eq!((f.items.len(), f.items[1].text.as_str()), (2, "б"));
    }

    #[test]
    fn одна_битая_запись_не_уносит_остальные() {
        let (f, whole) = parse::<File>(r#"{"Items":[{"Text":"а"},{"Text":5},{"Text":"в"}],"Name":7}"#);
        let f = f.unwrap();
        assert!(!whole);
        assert_eq!(f.items.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["а", "в"]);
        let (list, _) = parse::<Vec<Row>>(r#"[{"N":1},{"N":"x"},{"N":3}]"#);
        assert_eq!(list.unwrap().len(), 2);
        assert!(parse::<File>("\0\0\0").0.is_none());
    }

    #[test]
    fn повреждённый_файл_берётся_из_прошлой_записи() {
        let row = |t: &str| File {
            name: t.into(),
            ..Default::default()
        };
        save("test-bak.json", &row("первая"));
        save("test-bak.json", &row("вторая"));
        // после отключения питания файл бывает из одних нулей
        fs::write(dir().join("test-bak.json"), [0u8; 64]).unwrap();
        assert_eq!(load::<File>("test-bak.json").name, "первая");
        assert!(dir().join("test-bak.json.bad").exists());
    }

    #[test]
    fn непрочитанный_файл_не_затирается() {
        // папка вместо файла — не читается, как и занятый файл
        let path = dir().join("test-busy.json");
        fs::create_dir_all(&path).unwrap();
        assert_eq!(load::<File>("test-busy.json"), File::default());
        assert!(blocked().contains("test-busy.json"));
        save("test-busy.json", &File::default());
        assert!(path.is_dir());
        fs::remove_dir(&path).unwrap();
        load::<File>("test-busy.json");
        assert!(!blocked().contains("test-busy.json"));
    }
}
