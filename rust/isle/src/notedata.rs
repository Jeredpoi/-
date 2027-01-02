//! Заметки на диске — тот же `notes.json`, что у C#-версии. Обе версии могут работать рядом,
//! поэтому перед записью чужие изменения подхватываются, а не затираются.

use std::time::SystemTime;

use crate::{caldata, clipimg, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const FILE: &str = "notes.json";

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub text: String,
    /// форматированный текст; `text` — его простая копия для названий и поиска
    pub xaml: String,
    pub updated: String,
    /// поля, которых эта версия не знает, сохраняются как есть
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Note {
    pub fn new() -> Self {
        Self {
            id: clipimg::new_id(),
            title: "Заметка".into(),
            updated: caldata::to_json_dt(caldata::now()),
            ..Default::default()
        }
    }

    pub fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// Название вкладки — первая непустая строка.
    pub fn name(&self) -> String {
        let line = self.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Заметка");
        if line.chars().count() <= 16 {
            line.into()
        } else {
            line.chars().take(16).chain(['…']).collect()
        }
    }

    pub fn has(&self, q: &str) -> bool {
        self.text.to_lowercase().contains(&q.to_lowercase())
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Data {
    notes: Vec<Note>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

pub struct Store {
    pub notes: Vec<Note>,
    rest: Map<String, Value>,
    /// удалённые здесь — чтобы не вернулись из файла
    gone: Vec<String>,
    seen: Option<SystemTime>,
}

impl Store {
    pub fn load() -> Self {
        let seen = storage::mtime(FILE);
        let d: Data = storage::load(FILE);
        let mut s = Self {
            notes: d.notes,
            rest: d.rest,
            gone: Vec::new(),
            seen,
        };
        s.never_empty();
        s
    }

    fn never_empty(&mut self) {
        if self.notes.is_empty() {
            self.notes.push(Note::new());
        }
    }

    pub fn remove(&mut self, i: usize) -> Note {
        let n = self.notes.remove(i);
        self.gone.push(n.id.clone());
        self.never_empty();
        n
    }

    pub fn put_back(&mut self, i: usize, n: Note) -> usize {
        // пустую заметку, оставшуюся вместо удалённой, убираем
        if self.notes.len() == 1 && self.notes[0].blank() {
            self.notes.clear();
        }
        self.gone.retain(|g| *g != n.id);
        let i = i.min(self.notes.len());
        self.notes.insert(i, n);
        i
    }

    /// Файл поменяла другая версия Isle — забрать её правки. `busy` — заметка, которую сейчас правят здесь.
    pub fn sync(&mut self, busy: Option<&str>) -> bool {
        let now = storage::mtime(FILE);
        if now.is_none() || now == self.seen {
            return false;
        }
        let d: Data = storage::load(FILE);
        // файл занят — попробуем в следующий раз
        if storage::is_blocked(FILE) {
            return false;
        }
        self.seen = now;
        merge(&mut self.notes, d.notes, &self.gone, busy)
    }

    pub fn save(&mut self, busy: Option<&str>) {
        self.sync(busy);
        let d = Data {
            notes: self.notes.clone(),
            rest: self.rest.clone(),
        };
        storage::save(FILE, &d);
        self.seen = storage::mtime(FILE);
    }
}

/// Влить заметки с диска: новые — добавить, более свежие — заменить. Свои не пропадают.
fn merge(ours: &mut Vec<Note>, disk: Vec<Note>, gone: &[String], busy: Option<&str>) -> bool {
    let mut changed = false;
    for n in disk {
        if gone.contains(&n.id) {
            continue;
        }
        match ours.iter_mut().find(|o| o.id == n.id) {
            Some(o) => {
                let time = |s: &str| caldata::parse_json_dt(s);
                if busy != Some(n.id.as_str()) && time(&n.updated) >= time(&o.updated) && *o != n {
                    *o = n;
                    changed = true;
                }
            }
            None => {
                ours.push(n);
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, text: &str, day: u32) -> Note {
        Note {
            id: id.into(),
            text: text.into(),
            updated: format!("2026-11-{day:02}T10:00:00"),
            ..Default::default()
        }
    }

    #[test]
    fn слияние() {
        let mut ours = vec![note("a", "моя", 5), note("b", "старая", 1), note("c", "правлю", 1)];
        let disk = vec![
            note("a", "чужая старая", 2),
            note("b", "свежая", 3),
            note("c", "чужая", 9),
            note("d", "новая", 1),
            note("x", "", 9),
        ];
        assert!(merge(&mut ours, disk, &["x".into()], Some("c")));
        let texts: Vec<_> = ours.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(texts, ["моя", "свежая", "правлю", "новая"]);
    }

    #[test]
    fn файл_c_sharp() {
        let src = r#"{"Notes":[{"Id":"1","Title":"Заметка","Text":"\r\n  Купить хлеба и молока\r\nещё","Xaml":"","Updated":"2026-11-05T10:00:00.1234567+03:00","Pinned":true}],"Version":2}"#;
        let d: Data = serde_json::from_str(src).unwrap();
        assert_eq!(d.notes[0].name(), "Купить хлеба и м…");
        assert!(d.notes[0].has("ХЛЕБА") && !d.notes[0].blank());
        let back = serde_json::to_value(&d).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(src).unwrap());
    }
}
