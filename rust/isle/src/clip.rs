//! История буфера обмена — тот же `clipboard.json`, что у C#-версии (`ClipboardService`).
//! Записи и остальные поля файла хранятся как JSON целиком: то, чего Rust-версия не знает, записывается обратно без потерь.
//! Ловятся файлы, текст и картинки (картинка — PNG в `clips`, кодируется в фоне `clipimg`).

use crate::caldata::{self, Dt};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{PWSTR, Result};

const FILE: &str = "clipboard.json";
const MAX_IMAGES: usize = 25;
const MAX_TEXT: usize = 100_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Link,
    Code,
    Color,
    Email,
    Phone,
    Image,
    Files,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Text => "Text",
            Kind::Link => "Link",
            Kind::Code => "Code",
            Kind::Color => "Color",
            Kind::Email => "Email",
            Kind::Phone => "Phone",
            Kind::Image => "Image",
            Kind::Files => "Files",
        }
    }

    fn parse(s: &str) -> Kind {
        match s {
            "Link" => Kind::Link,
            "Code" => Kind::Code,
            "Color" => Kind::Color,
            "Email" => Kind::Email,
            "Phone" => Kind::Phone,
            "Image" => Kind::Image,
            "Files" => Kind::Files,
            _ => Kind::Text,
        }
    }
}

/// Фильтр по типу во вкладке — как `ClipCategory` в C#.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cat {
    Text,
    Link,
    Image,
    Video,
    Files,
    Code,
    Color,
}

const PHOTO_EXT: [&str; 10] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "ico", "heic"];
const VIDEO_EXT: [&str; 9] = ["mp4", "mov", "mkv", "avi", "webm", "wmv", "m4v", "flv", "mpg"];

fn ext_of(p: &str) -> String {
    std::path::Path::new(p)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Запись истории: JSON-объект в формате C# (`ClipItem`) и удобные чтения.
#[derive(Clone, Debug)]
pub struct Item(pub Map<String, Value>);

impl Item {
    fn str(&self, k: &str) -> Option<&str> {
        self.0.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
    }
    pub fn text(&self) -> &str {
        self.str("Text").unwrap_or("")
    }
    pub fn source(&self) -> &str {
        self.str("Source").unwrap_or("")
    }
    pub fn image_file(&self) -> Option<&str> {
        self.str("ImageFile")
    }
    fn hash(&self) -> Option<&str> {
        self.str("ImageHash")
    }
    pub fn files(&self) -> Vec<String> {
        match self.0.get("Files") {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    }
    pub fn kind(&self) -> Kind {
        if self.image_file().is_some() {
            return Kind::Image;
        }
        match self.str("Kind").map(Kind::parse) {
            Some(Kind::Files) if self.files().is_empty() => Kind::Text,
            Some(k) => k,
            None => Kind::Text,
        }
    }
    pub fn cat(&self) -> Cat {
        match self.kind() {
            Kind::Link => Cat::Link,
            Kind::Code => Cat::Code,
            Kind::Color => Cat::Color,
            Kind::Image => Cat::Image,
            Kind::Files => {
                let f = self.files();
                if f.iter().all(|p| PHOTO_EXT.contains(&ext_of(p).as_str())) {
                    Cat::Image
                } else if f.iter().all(|p| VIDEO_EXT.contains(&ext_of(p).as_str())) {
                    Cat::Video
                } else {
                    Cat::Files
                }
            }
            _ => Cat::Text,
        }
    }
    pub fn pinned(&self) -> bool {
        self.0.get("Pinned").and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn set_pinned(&mut self, on: bool) {
        self.0.insert("Pinned".into(), Value::Bool(on));
    }
    pub fn folder(&self) -> Option<&str> {
        self.str("Folder")
    }
    fn set_folder(&mut self, f: Option<&str>) {
        self.0.insert("Folder".into(), f.map(|s| Value::String(s.into())).unwrap_or(Value::Null));
    }
    pub fn time(&self) -> Option<Dt> {
        self.str("Time").and_then(caldata::parse_json_dt)
    }
    /// Та же запись: время, закрепление и папка могли поменяться.
    fn same(&self, o: &Item) -> bool {
        let own = |k: &&String| !matches!(k.as_str(), "Time" | "Pinned" | "Folder");
        self.0.keys().chain(o.0.keys()).filter(own).all(|k| self.0.get(k) == o.0.get(k))
    }
    /// Чем запись отличается от других — для движения списка; время не считается: повторно скопированная — та же.
    pub fn key(&self) -> u64 {
        let t = self.text().as_bytes();
        crate::motion::key((t.len(), &t[..t.len().min(200)], self.image_file(), self.0.get("Files").map(Value::to_string)))
    }
    fn touch(&mut self) {
        self.0.insert("Time".into(), Value::String(stamp(caldata::now())));
    }
    /// Закреплённые и разложенные по папкам лимит не вытесняет — как `Kept` в C#.
    fn kept(&self) -> bool {
        self.pinned() || self.folder().is_some()
    }
    pub fn image_path(&self) -> Option<PathBuf> {
        self.image_file().map(|f| images_dir().join(f))
    }
    /// Готовая миниатюра C#-версии (`clips\thumbs\<имя>.jpg`), если есть.
    pub fn thumb_path(&self) -> Option<PathBuf> {
        let p = self.image_path()?;
        let t = images_dir().join("thumbs").join(p.file_stem()?).with_extension("jpg");
        t.exists().then_some(t)
    }
}

/// Время в том виде, как его пишет C# для местного `DateTime` без зоны.
fn stamp(t: Dt) -> String {
    let (y, mo, d) = t.ymd_parts();
    let (h, mi) = t.hm();
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{:02}", t.secs_of_day() % 60)
}

pub fn images_dir() -> PathBuf {
    crate::storage::dir().join("clips")
}

/// Отмена удаления папки: где стояла, чьи записи в ней лежали, была ли активной, её приложения.
pub struct FolderUndo {
    pub name: String,
    pos: usize,
    members: Vec<Item>,
    active: bool,
    apps: Option<Value>,
}

/// Картинка из буфера, ждущая записи в PNG.
pub struct PendingImage {
    pub bgra: Vec<u8>,
    pub w: u32,
    pub h: u32,
    pub source: String,
}

pub struct History {
    pub items: Vec<Item>,
    /// остальные поля файла (папки, активная папка, приложения папок) — как были
    rest: Map<String, Value>,
}

impl History {
    pub fn load() -> History {
        let mut rest: Map<String, Value> = crate::storage::load(FILE);
        let items = match rest.remove("Items") {
            Some(Value::Array(a)) => a
                .into_iter()
                .filter_map(|v| match v {
                    Value::Object(m) => Some(Item(m)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        History { items, rest }
    }

    pub fn save(&self) {
        let mut all = self.rest.clone();
        all.insert("Items".into(), Value::Array(self.items.iter().map(|i| Value::Object(i.0.clone())).collect()));
        crate::storage::save(FILE, &all);
    }

    // ---------- папки ----------

    pub fn folders(&self) -> Vec<String> {
        match self.rest.get("Folders") {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    }

    fn set_folders(&mut self, f: &[String]) {
        self.rest.insert("Folders".into(), json!(f));
    }

    pub fn active_folder(&self) -> Option<String> {
        self.rest
            .get("ActiveFolder")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    }

    pub fn set_active(&mut self, f: Option<&str>) {
        self.rest
            .insert("ActiveFolder".into(), f.map(|s| Value::String(s.into())).unwrap_or(Value::Null));
        self.save();
    }

    /// Приложения, снимки из которых сами попадают в папку.
    pub fn apps_of(&self, folder: &str) -> Vec<String> {
        match self.rest.get("FolderApps").and_then(|m| m.get(folder)) {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    }

    /// В какую папку сами идут снимки этого приложения.
    pub fn folder_for(&self, app: &str) -> Option<String> {
        self.folders().into_iter().find(|f| self.apps_of(f).iter().any(|a| a.eq_ignore_ascii_case(app)))
    }

    /// Включить или выключить «снимки из приложения → в папку». У приложения — только одна папка.
    pub fn set_folder_app(&mut self, folder: &str, app: &str, on: bool) {
        if on && !self.folders().iter().any(|f| f == folder) {
            return;
        }
        let m = self.folder_apps_mut();
        for v in m.values_mut() {
            if let Value::Array(a) = v {
                a.retain(|x| x.as_str().is_none_or(|x| !x.eq_ignore_ascii_case(app)));
            }
        }
        if on {
            match m.get_mut(folder) {
                Some(Value::Array(a)) => a.push(json!(app)),
                _ => {
                    m.insert(folder.into(), json!([app]));
                }
            }
        }
        m.retain(|_, v| v.as_array().is_some_and(|a| !a.is_empty()));
        self.save();
    }

    fn folder_apps_mut(&mut self) -> &mut Map<String, Value> {
        let e = self.rest.entry("FolderApps").or_insert_with(|| Value::Object(Map::new()));
        if !e.is_object() {
            *e = Value::Object(Map::new());
        }
        e.as_object_mut().expect("только что стал объектом")
    }

    /// Новая папка. false — пустое имя или такая уже есть.
    pub fn add_folder(&mut self, name: &str) -> bool {
        let name = name.trim();
        let mut f = self.folders();
        if name.is_empty() || f.iter().any(|x| x.eq_ignore_ascii_case(name)) {
            return false;
        }
        f.push(name.into());
        self.set_folders(&f);
        self.save();
        true
    }

    pub fn rename_folder(&mut self, old: &str, new: &str) -> bool {
        let new = new.trim();
        let mut f = self.folders();
        if new.is_empty() || new == old || f.iter().any(|x| x != old && x.eq_ignore_ascii_case(new)) {
            return false;
        }
        let Some(i) = f.iter().position(|x| x == old) else { return false };
        f[i] = new.into();
        self.set_folders(&f);
        for it in self.items.iter_mut().filter(|x| x.folder() == Some(old)) {
            it.set_folder(Some(new));
        }
        if self.active_folder().as_deref() == Some(old) {
            self.rest.insert("ActiveFolder".into(), Value::String(new.into()));
        }
        let apps = self.folder_apps_mut();
        if let Some(v) = apps.remove(old) {
            apps.insert(new.into(), v);
        }
        self.save();
        true
    }

    /// Удалить папку: записи остаются в истории (без папки). Лимит применяется, когда истечёт время на отмену.
    pub fn delete_folder(&mut self, name: &str) -> Option<FolderUndo> {
        let mut f = self.folders();
        let pos = f.iter().position(|x| x == name)?;
        f.remove(pos);
        self.set_folders(&f);
        // запоминаем сами записи: номера съедут, если за время отмены что-то скопируют
        let mut members = Vec::new();
        for it in self.items.iter_mut().filter(|x| x.folder() == Some(name)) {
            members.push(it.clone());
            it.set_folder(None);
        }
        let active = self.active_folder().as_deref() == Some(name);
        if active {
            self.rest.insert("ActiveFolder".into(), Value::Null);
        }
        let apps = self.folder_apps_mut().remove(name);
        self.save();
        Some(FolderUndo {
            name: name.into(),
            pos,
            members,
            active,
            apps,
        })
    }

    pub fn undo_delete_folder(&mut self, u: FolderUndo) {
        let mut f = self.folders();
        if !f.contains(&u.name) {
            f.insert(u.pos.min(f.len()), u.name.clone());
            self.set_folders(&f);
        }
        for it in self.items.iter_mut().filter(|x| x.folder().is_none()) {
            if u.members.iter().any(|m| m.same(it)) {
                it.set_folder(Some(&u.name));
            }
        }
        if u.active {
            self.rest.insert("ActiveFolder".into(), Value::String(u.name.clone()));
        }
        if let Some(a) = u.apps {
            self.folder_apps_mut().insert(u.name, a);
        }
        self.save();
    }

    pub fn move_to_folder(&mut self, i: usize, f: Option<&str>) {
        if let Some(it) = self.items.get_mut(i) {
            it.set_folder(f);
            self.save();
        }
    }

    // ---------- записи ----------

    /// Новая запись наверх; такая же уже есть — поднимается (как `Insert` в C#).
    fn insert(&mut self, existing: Option<usize>, fresh: Option<Item>, limit: usize) {
        let folder = self.active_folder();
        let mut it = match (existing, fresh) {
            (Some(i), _) => {
                let mut old = self.items.remove(i);
                old.touch();
                old
            }
            (None, Some(f)) => f,
            (None, None) => return,
        };
        if it.folder().is_none() {
            // снимок из приложения, привязанного к папке, — в эту папку (точнее, чем общая «запись в папку»)
            let by_app = (it.kind() == Kind::Image && existing.is_none())
                .then(|| {
                    self.folders()
                        .into_iter()
                        .find(|f| self.apps_of(f).iter().any(|a| a.eq_ignore_ascii_case(it.source())))
                })
                .flatten();
            if let Some(f) = by_app.or(folder) {
                it.set_folder(Some(&f));
            }
        }
        // содержимое в журнал не пишем (там бывают пароли) — только что это было
        crate::journal::info(
            "clipboard",
            &format!(
                "{}: {:?}",
                if existing.is_some() {
                    "повтор — поднят наверх"
                } else {
                    "новое"
                },
                it.kind()
            ),
        );
        self.items.insert(0, it);
        self.trim(limit);
        self.save();
    }

    /// Лимит истории и картинок; лишнее — с конца, файлы картинок удаляются.
    pub fn trim(&mut self, limit: usize) {
        let limit = limit.max(5);
        loop {
            let loose = self.items.iter().filter(|x| !x.kept()).count();
            let images = self.items.iter().filter(|x| !x.kept() && x.kind() == Kind::Image).count();
            if loose <= limit && images <= MAX_IMAGES {
                break;
            }
            let only_images = images > MAX_IMAGES;
            let Some(i) = self.items.iter().rposition(|x| !x.kept() && (!only_images || x.kind() == Kind::Image)) else {
                break;
            };
            let gone = self.items.remove(i);
            delete_image_files(&gone);
        }
    }

    pub fn toggle_pin(&mut self, i: usize) {
        if let Some(it) = self.items.get_mut(i) {
            let on = !it.pinned();
            it.set_pinned(on);
            self.save();
        }
    }

    /// «Мягкое» удаление: записи уходят из списка, файлы картинок остаются до `purge` — чтобы «Отменить» могло вернуть.
    pub fn soft_remove(&mut self, mut idx: Vec<usize>) -> Vec<(usize, Item)> {
        idx.sort_unstable();
        idx.dedup();
        let mut out = Vec::new();
        for &i in idx.iter().rev() {
            if i < self.items.len() {
                out.push((i, self.items.remove(i)));
            }
        }
        out.reverse();
        self.save();
        out
    }

    pub fn restore(&mut self, removed: Vec<(usize, Item)>) {
        for (i, it) in removed {
            let at = i.min(self.items.len());
            self.items.insert(at, it);
        }
        self.save();
    }

    /// Время на отмену вышло — файлы картинок удаляются окончательно.
    pub fn purge(&self, removed: &[(usize, Item)]) {
        for (_, it) in removed {
            let still = it.image_file().is_some_and(|f| self.items.iter().any(|x| x.image_file() == Some(f)));
            if !still {
                delete_image_files(it);
            }
        }
    }

    /// Картинку записали в PNG: в историю (или поднять такую же).
    pub fn add_image(&mut self, s: crate::clipimg::Saved, limit: usize) {
        if let Some(i) = self.items.iter().position(|x| x.hash() == Some(s.hash.as_str())) {
            let _ = std::fs::remove_file(images_dir().join(&s.file));
            self.insert(Some(i), None, limit);
            return;
        }
        let text = format!("Изображение {}×{}", s.w, s.h);
        let item = json!({"Text": text, "Source": s.source, "Time": stamp(caldata::now()), "Pinned": false, "Folder": null,
            "ImageFile": s.file, "ImageHash": s.hash, "Kind": "Image"});
        if let Value::Object(m) = item {
            self.insert(None, Some(Item(m)), limit);
        }
    }

    /// Пришло мимо буфера обмена (с телефона): текст или файлы — в историю.
    pub fn add_outside(&mut self, source: &str, text: Option<&str>, files: &[String], settings: &crate::settings::Settings) {
        if !history_on(settings) {
            return;
        }
        let limit = settings.rest.get("ClipboardLimit").and_then(Value::as_u64).unwrap_or(50) as usize;
        let time = stamp(caldata::now());
        let item = match text {
            Some(t) => json!({"Text": t, "Source": source, "Time": time, "Pinned": false, "Folder": null, "Kind": classify(t, "").name()}),
            None => json!({"Text": files.join("\n"), "Source": source, "Time": time, "Pinned": false, "Folder": null, "Files": files, "Kind": "Files"}),
        };
        if let Value::Object(m) = item {
            self.insert(None, Some(Item(m)), limit);
        }
    }

    /// Буфер изменился (WM_CLIPBOARDUPDATE): забрать файлы, текст или картинку (как `HandleChangeAsync` в C#).
    /// Картинку отдаёт наружу — её кодирует фоновый поток.
    pub fn capture(&mut self, hwnd: HWND, settings: &crate::settings::Settings) -> Option<PendingImage> {
        if !history_on(settings) || unsafe { GetTickCount64() } < IGNORE_UNTIL.load(Ordering::Relaxed) {
            return None;
        }
        let limit = settings.rest.get("ClipboardLimit").and_then(Value::as_u64).unwrap_or(50) as usize;
        if secret() {
            crate::journal::debug("clipboard", "пропущено: помечено как секретное");
            return None;
        }
        let source = owner_app();
        let images_on = settings.rest.get("ClipboardImages").and_then(Value::as_bool).unwrap_or(true);
        let got = read(hwnd, images_on)?;
        let item = match got {
            Got::Files(f) => {
                let same = self.items.iter().position(|x| x.kind() == Kind::Files && eq_files(&x.files(), &f));
                let text = f.join("\n");
                json!({"Text": text, "Source": source, "Time": stamp(caldata::now()), "Pinned": false, "Folder": null, "Files": f, "Kind": "Files"})
                    .as_object()
                    .cloned()
                    .map(|m| (same, m))
            }
            Got::Text(mut t) => {
                if t.trim().is_empty() {
                    return None;
                }
                if t.len() > MAX_TEXT {
                    let mut cut = MAX_TEXT;
                    while !t.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    t.truncate(cut);
                }
                let same = self.items.iter().position(|x| !matches!(x.kind(), Kind::Image | Kind::Files) && x.text() == t);
                let kind = classify(&t, &source);
                json!({"Text": t, "Source": source, "Time": stamp(caldata::now()), "Pinned": false, "Folder": null, "Kind": kind.name()})
                    .as_object()
                    .cloned()
                    .map(|m| (same, m))
            }
            Got::Image(bgra, w, h) => {
                // свою же картинку (вставка из истории) заново не сохраняем
                if unsafe { GetTickCount64() } < IGNORE_IMAGE_UNTIL.load(Ordering::Relaxed) {
                    return None;
                }
                // та же картинка вторым событием в другом формате — не дублируем
                let text = format!("Изображение {w}×{h}");
                let recent = self
                    .items
                    .first()
                    .is_some_and(|x| x.kind() == Kind::Image && x.text() == text && x.time().is_some_and(|t| secs(caldata::now()) - secs(t) < 2));
                return (!recent).then_some(PendingImage { bgra, w, h, source });
            }
        };
        if let Some((same, m)) = item {
            self.insert(same, Some(Item(m)), limit);
        }
        None
    }
}

fn secs(t: Dt) -> i64 {
    t.days() * 86_400 + t.secs_of_day()
}

pub fn history_on(settings: &crate::settings::Settings) -> bool {
    settings.rest.get("ClipboardHistory").and_then(Value::as_bool).unwrap_or(true)
}

/// Включить/выключить «Запоминать историю»: меняем одно поле поверх свежего settings.json (он общий с C#-версией).
pub fn set_history_on(settings: &mut crate::settings::Settings, on: bool) {
    settings.rest.insert("ClipboardHistory".into(), Value::Bool(on));
    let mut map: Map<String, Value> = crate::storage::load("settings.json");
    map.insert("ClipboardHistory".into(), Value::Bool(on));
    crate::storage::save("settings.json", &map);
}

fn eq_files(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

fn delete_image_files(it: &Item) {
    if let Some(p) = it.image_path() {
        let _ = std::fs::remove_file(&p);
        if let Some(stem) = p.file_stem() {
            let _ = std::fs::remove_file(images_dir().join("thumbs").join(stem).with_extension("jpg"));
        }
    }
}

// ---------- что лежит в буфере ----------

pub enum Got {
    Text(String),
    Files(Vec<String>),
    /// BGRA сверху вниз
    Image(Vec<u8>, u32, u32),
}

fn fmt(name: &str) -> u32 {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    unsafe { RegisterClipboardFormatW(windows::core::PCWSTR(wide.as_ptr())) }
}

/// Менеджеры паролей помечают секретные копии — такие не сохраняем (как в C#).
fn secret() -> bool {
    unsafe {
        if IsClipboardFormatAvailable(fmt("ExcludeClipboardContentFromMonitorProcessing")).is_ok()
            || IsClipboardFormatAvailable(fmt("Clipboard Viewer Ignore")).is_ok()
        {
            return true;
        }
    }
    let can = fmt("CanIncludeInClipboardHistory");
    if unsafe { IsClipboardFormatAvailable(can) }.is_err() {
        return false;
    }
    // значение читаем уже при открытом буфере
    with_clipboard(None, || unsafe {
        let Ok(h) = GetClipboardData(can) else { return false };
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u32;
        let zero = !p.is_null() && GlobalSize(g) >= 4 && *p == 0;
        let _ = GlobalUnlock(g);
        zero
    })
    .unwrap_or(true)
}

/// Открыть буфер (другая программа может держать его мгновение — несколько попыток).
fn with_clipboard<T>(hwnd: Option<HWND>, f: impl FnOnce() -> T) -> Option<T> {
    for i in 0..8 {
        if unsafe { OpenClipboard(hwnd) }.is_ok() {
            let r = f();
            let _ = unsafe { CloseClipboard() };
            return Some(r);
        }
        std::thread::sleep(std::time::Duration::from_millis(20 + i * 20));
    }
    crate::journal::debug("clipboard", "буфер занят другой программой");
    None
}

/// Текст из памяти буфера (до нулевого символа).
unsafe fn global_text(g: HGLOBAL) -> Option<String> {
    unsafe {
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let max = GlobalSize(g) / 2;
        let len = (0..max).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        let _ = GlobalUnlock(g);
        Some(s)
    }
}

/// Текст из буфера обмена (для вставки в поля ввода).
pub fn paste_text(hwnd: HWND) -> Option<String> {
    with_clipboard(Some(hwnd), || unsafe {
        let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
        global_text(HGLOBAL(h.0))
    })
    .flatten()
}

fn read(hwnd: HWND, images: bool) -> Option<Got> {
    with_clipboard(Some(hwnd), || unsafe {
        if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok()
            && let Ok(h) = GetClipboardData(CF_HDROP.0 as u32)
        {
            let drop = HDROP(h.0);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let mut files = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut buf));
                let s = String::from_utf16_lossy(&buf[..len]);
                if !s.is_empty() {
                    files.push(s);
                }
            }
            if !files.is_empty() {
                return Some(Got::Files(files));
            }
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok()
            && let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32)
        {
            let s = global_text(HGLOBAL(h.0))?;
            return Some(Got::Text(s));
        }
        if images { image() } else { None }
    })
    .flatten()
}

/// Картинка из открытого буфера.
fn image() -> Option<Got> {
    unsafe {
        for f in [CF_DIBV5.0 as u32, CF_DIB.0 as u32] {
            if IsClipboardFormatAvailable(f).is_ok()
                && let Ok(h) = GetClipboardData(f)
            {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u8;
                if p.is_null() {
                    continue;
                }
                let img = parse_dib(std::slice::from_raw_parts(p, GlobalSize(g)));
                let _ = GlobalUnlock(g);
                if let Some((px, w, h)) = img {
                    return Some(Got::Image(px, w, h));
                }
            }
        }
        None
    }
}

/// Что прикрепить к сообщению по Ctrl+V: файлы или картинку. Текст важнее картинки (Excel кладёт и то и другое),
/// но не ссылка: её Firefox добавляет к «Копировать изображение».
pub fn for_chat(hwnd: HWND) -> Option<Got> {
    match read(hwnd, true)? {
        Got::Text(t) if !(t.trim().starts_with("http") && t.trim().contains("://") && !t.trim().contains(char::is_whitespace)) => None,
        Got::Text(_) => with_clipboard(Some(hwnd), image).flatten(),
        g => Some(g),
    }
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// DIB (BITMAPINFOHEADER / V5) → BGRA сверху вниз. 24 и 32 бита; альфа вся нулевая — значит непрозрачная.
fn parse_dib(b: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let size = u32_at(b, 0)? as usize;
    let w = u32_at(b, 4)? as i32;
    let hh = u32_at(b, 8)? as i32;
    let bits = u16::from_le_bytes(b.get(14..16)?.try_into().ok()?);
    let comp = u32_at(b, 16)?;
    if w <= 0 || hh == 0 || !(bits == 32 || bits == 24) || !(comp == 0 || comp == 3) {
        return None;
    }
    let (w, h) = (w as usize, hh.unsigned_abs() as usize);
    if w > 16384 || h > 16384 {
        return None;
    }
    let masks = if comp == 3 && size == 40 { 12 } else { 0 };
    let off = size + masks;
    let stride = (w * bits as usize / 8).div_ceil(4) * 4;
    let data = b.get(off..off + stride * h)?;
    let mut px = vec![0u8; w * h * 4];
    let mut any_alpha = false;
    for y in 0..h {
        let src_y = if hh > 0 { h - 1 - y } else { y };
        let row = &data[src_y * stride..];
        for x in 0..w {
            let d = &mut px[(y * w + x) * 4..][..4];
            if bits == 32 {
                d.copy_from_slice(&row[x * 4..x * 4 + 4]);
                any_alpha |= d[3] != 0;
            } else {
                d[..3].copy_from_slice(&row[x * 3..x * 3 + 3]);
                d[3] = 255;
            }
        }
    }
    if bits == 32 && !any_alpha {
        px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
    }
    Some((px, w as u32, h as u32))
}

/// Имя программы-владельца буфера («Telegram», «chrome»); нет владельца — активное окно, как в C#.
fn owner_app() -> String {
    unsafe {
        let owner = GetClipboardOwner().ok().filter(|h| !h.is_invalid()).unwrap_or_else(|| GetForegroundWindow());
        app_of(owner).unwrap_or_else(crate::shots::taken_in)
    }
}

/// Имя программы, которой принадлежит окно. Своё окно — `None`, не узнали — пусто.
pub fn app_of(h: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if pid == std::process::id() { None } else { Some(app_name(pid)) }
}

pub fn app_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(h);
        if !ok {
            return String::new();
        }
        let path = PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]));
        path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

// ---------- запись в буфер ----------

pub fn global_of(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())?;
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(mem);
        Ok(mem)
    }
}

/// Текст в буфер обмена.
pub fn copy_text(hwnd: HWND, text: &str) -> bool {
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    with_clipboard(Some(hwnd), || unsafe {
        let _ = EmptyClipboard();
        // после успеха памятью владеет система
        global_of(&bytes)
            .and_then(|m| SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(m.0))))
            .is_ok()
    })
    .unwrap_or(false)
}

/// Файлы в буфер — как «Копировать» в Проводнике (CF_HDROP + «копировать, а не перемещать»).
pub fn copy_files(hwnd: HWND, files: &[String]) -> bool {
    let Some(bytes) = hdrop(files) else { return false };
    let effect = fmt("Preferred DropEffect");
    with_clipboard(Some(hwnd), || unsafe {
        let _ = EmptyClipboard();
        let ok = global_of(&bytes).and_then(|m| SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(m.0)))).is_ok();
        if ok {
            let _ = global_of(&1u32.to_le_bytes()).and_then(|m| SetClipboardData(effect, Some(HANDLE(m.0))));
        }
        ok
    })
    .unwrap_or(false)
}

/// Файл — как файл (в папку, чат, письмо), а фото — ещё и пикселями (в редактор). Пиксели — с прямой альфой.
pub fn copy_file(hwnd: HWND, path: &str, pixels: Option<&crate::media::Cover>) -> bool {
    let Some(files) = hdrop(&[path.to_string()]) else { return false };
    let effect = fmt("Preferred DropEffect");
    let dib = pixels.map(|c| dib_of(&c.bgra, c.w, c.h));
    IGNORE_IMAGE_UNTIL.store(unsafe { GetTickCount64() } + 1500, Ordering::Relaxed);
    with_clipboard(Some(hwnd), || unsafe {
        let _ = EmptyClipboard();
        let put = |f: u32, b: &[u8]| global_of(b).and_then(|m| SetClipboardData(f, Some(HANDLE(m.0)))).is_ok();
        let ok = put(CF_HDROP.0 as u32, &files);
        if ok {
            put(effect, &1u32.to_le_bytes());
            if let Some(d) = &dib {
                put(CF_DIB.0 as u32, d);
            }
        }
        ok
    })
    .unwrap_or(false)
}

/// Содержимое CF_HDROP для файлов, которые ещё существуют; None — таких нет.
pub fn hdrop(files: &[String]) -> Option<Vec<u8>> {
    let alive: Vec<&String> = files.iter().filter(|f| std::path::Path::new(f.as_str()).exists()).collect();
    if alive.is_empty() {
        return None;
    }
    let head = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        fWide: true.into(),
        ..Default::default()
    };
    let mut bytes = unsafe { std::slice::from_raw_parts((&head as *const DROPFILES).cast::<u8>(), size_of::<DROPFILES>()) }.to_vec();
    for f in &alive {
        bytes.extend(f.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    bytes.extend([0, 0]);
    Some(bytes)
}

static IGNORE_IMAGE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// CF_DIB: 32 бита, строки снизу вверх — так его ждут все (перевёрнутую высоту часть программ, и Telegram тоже,
/// не понимает), прозрачное — на белом: альфу в этом формате почти никто не читает.
fn dib_of(bgra: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut dib = Vec::with_capacity(40 + bgra.len());
    for v in [40u32, w, h] {
        dib.extend(v.to_le_bytes());
    }
    dib.extend(1u16.to_le_bytes());
    dib.extend(32u16.to_le_bytes());
    dib.extend(0u32.to_le_bytes()); // BI_RGB
    dib.extend((w * h * 4).to_le_bytes());
    dib.extend([0u8; 16]); // разрешение, палитра
    for row in bgra.chunks_exact((w * 4) as usize).rev() {
        for p in row.as_chunks::<4>().0 {
            let a = p[3] as u32;
            let on_white = |v: u8| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
            dib.extend([on_white(p[0]), on_white(p[1]), on_white(p[2]), 255]);
        }
    }
    dib
}

/// Картинку в буфер: пиксели (CF_DIB, 32 бита) и сам PNG (формат «PNG» — с прозрачностью для браузеров и мессенджеров).
/// `bgra` — непрозрачные или с прямой альфой, сверху вниз.
pub fn copy_image(hwnd: HWND, bgra: &[u8], w: u32, h: u32, png: Option<&[u8]>) -> bool {
    let dib = dib_of(bgra, w, h);
    IGNORE_IMAGE_UNTIL.store(unsafe { GetTickCount64() } + 1500, Ordering::Relaxed);
    let png_fmt = fmt("PNG");
    with_clipboard(Some(hwnd), || unsafe {
        let _ = EmptyClipboard();
        let ok = global_of(&dib).and_then(|m| SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(m.0)))).is_ok();
        if ok && let Some(p) = png {
            let _ = global_of(p).and_then(|m| SetClipboardData(png_fmt, Some(HANDLE(m.0))));
        }
        ok
    })
    .unwrap_or(false)
}

/// Дождаться, пока окно `target` станет активным, а Ctrl, Shift, Alt и Win отпустят, и нажать Ctrl+V.
/// `false` — окно так и не вышло вперёд: запись лежит в буфере, вставлять её некуда.
pub fn paste_into(target: isize) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId};
    let step = std::time::Duration::from_millis(15);
    let target = HWND(target as *mut _);
    let pid = |h: HWND| unsafe {
        let mut p = 0u32;
        GetWindowThreadProcessId(h, Some(&mut p));
        p
    };
    let ready = |_| unsafe {
        let fg = GetForegroundWindow();
        let ok = !fg.is_invalid() && (fg == target || GetAncestor(fg, GA_ROOTOWNER) == target || pid(fg) == pid(target));
        if !ok {
            std::thread::sleep(step);
        }
        ok
    };
    if !(0..80).any(ready) {
        crate::journal::debug("clipboard", "окно не вышло вперёд — не вставлено");
        return false;
    }
    // окно уже впереди, но поле ввода получает фокус чуть позже (Telegram, Electron)
    std::thread::sleep(std::time::Duration::from_millis(90));
    let held = || {
        [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
    };
    for _ in 0..60 {
        if !held() {
            break;
        }
        std::thread::sleep(step);
    }
    press_ctrl(VK_V);
    true
}

/// Вставить туда, где сейчас курсор, — когда отпустят клавиши сочетания.
pub fn paste_here() {
    let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize;
    if fg != 0 {
        std::thread::spawn(move || paste_into(fg));
    }
}

static IGNORE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Не записывать в историю то, что Isle сам делает с буфером ближайшие `ms`.
pub fn ignore(ms: u64) {
    IGNORE_UNTIL.store(unsafe { GetTickCount64() } + ms, Ordering::Relaxed);
}

/// Нажать Ctrl+C в активном окне и дождаться текста. `None` — ничего не скопировалось.
pub fn grab(hwnd: HWND) -> Option<String> {
    ignore(4000);
    let before = unsafe { GetClipboardSequenceNumber() };
    press_ctrl(windows::Win32::UI::Input::KeyboardAndMouse::VK_C);
    // программы отдают буфер не мгновенно
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(40));
        if unsafe { GetClipboardSequenceNumber() } != before
            && let Some(t) = paste_text(hwnd).filter(|t| !t.trim().is_empty())
        {
            return Some(t);
        }
    }
    None
}

/// Нажать Ctrl и клавишу в активном окне.
pub fn press_ctrl(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
    press(vk, true);
}

/// Поставить курсор в конец поля.
pub fn press_end() {
    press_ctrl(windows::Win32::UI::Input::KeyboardAndMouse::VK_END);
}

/// Нажать одну клавишу в активном окне.
pub fn press_key(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
    press(vk, false);
}

fn press(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY, ctrl: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                // и аппаратный код: без него Qt-программы путают нажатия в русской раскладке
                wScan: unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    };
    let seq = [key(VK_CONTROL, false), key(vk, false), key(vk, true), key(VK_CONTROL, true)];
    let seq = if ctrl { &seq[..] } else { &seq[1..3] };
    unsafe { SendInput(seq, size_of::<INPUT>() as i32) };
}

/// Слушать изменения буфера: окну будут приходить WM_CLIPBOARDUPDATE.
pub fn listen(hwnd: HWND) {
    if let Err(e) = unsafe { AddClipboardFormatListener(hwnd) } {
        crate::journal::error("clipboard", &format!("слушатель буфера не встал: {e}"));
    }
}

// ---------- тип записи (как `Classify` в C#) ----------

const CODE_APPS: [&str; 12] = [
    "Code",
    "devenv",
    "rider64",
    "idea64",
    "pycharm64",
    "webstorm64",
    "clion64",
    "sublime_text",
    "notepad++",
    "WindowsTerminal",
    "Cursor",
    "Zed",
];

pub fn classify(text: &str, source: &str) -> Kind {
    let s = text.trim();
    if s.is_empty() {
        return Kind::Text;
    }
    let one_line = !s.contains(['\n', '\r']);
    let len = s.chars().count();
    if one_line && len <= 2048 && !s.contains(' ') {
        let lower = s.to_ascii_lowercase();
        let http = ["http://", "https://"].iter().any(|p| lower.starts_with(p) && lower.len() > p.len());
        if http || (lower.starts_with("www.") && s[4..].contains('.')) {
            return Kind::Link;
        }
    }
    if one_line && len <= 40 && is_color(s) {
        return Kind::Color;
    }
    if one_line && len <= 254 && is_email(s) {
        return Kind::Email;
    }
    if one_line && is_phone(s) {
        return Kind::Phone;
    }
    let lines: Vec<&str> = s.split('\n').collect();
    if CODE_APPS.iter().any(|a| a.eq_ignore_ascii_case(source)) && (lines.len() > 1 || s.contains(['(', '{', ';', '='])) {
        return Kind::Code;
    }
    if lines.len() >= 2 {
        let score = lines
            .iter()
            .filter(|l| {
                let t = l.trim_end();
                let ts = t.trim_start();
                t.ends_with(';')
                    || t.ends_with('{')
                    || ts.starts_with('}')
                    || t.contains("=>")
                    || t.contains("</")
                    || ts.starts_with("def ")
                    || ts.starts_with("import ")
                    || ts.starts_with("#include")
                    || t.contains("function ")
            })
            .count();
        if score >= 2.max(lines.len() / 3) {
            return Kind::Code;
        }
    }
    Kind::Text
}

/// «#abc», «#a1b2c3», «#a1b2c3ff», «rgb(1,2,3)», «rgba(1,2,3,.5)».
fn is_color(s: &str) -> bool {
    if let Some(h) = s.strip_prefix('#') {
        return matches!(h.len(), 3 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit());
    }
    let l = s.to_ascii_lowercase();
    let body = l.strip_prefix("rgba(").or_else(|| l.strip_prefix("rgb(")).and_then(|b| b.strip_suffix(')'));
    body.is_some_and(|b| {
        let parts: Vec<&str> = b.split(',').map(str::trim).collect();
        (3..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.parse::<f64>().is_ok())
    })
}

fn is_email(s: &str) -> bool {
    let Some((user, host)) = s.split_once('@') else { return false };
    !user.is_empty() && !host.contains('@') && host.contains('.') && !host.starts_with('.') && !host.ends_with('.') && !s.contains(char::is_whitespace)
}

/// Телефон: с «+» и от 7 цифр или 10–15 цифр с разделителями; даты и голые длинные числа — нет.
fn is_phone(s: &str) -> bool {
    if !s.chars().all(|c| c.is_ascii_digit() || "+-() .".contains(c)) || s.matches('+').count() > 1 {
        return false;
    }
    if s.contains('+') && !s.starts_with('+') {
        return false;
    }
    // «2024-01-15»
    let b = s.as_bytes();
    if b.len() == 10 && b[4] == b'-' && b[7] == b'-' {
        return false;
    }
    let digits = s.chars().filter(char::is_ascii_digit).count();
    let enough = if s.starts_with('+') { digits >= 7 } else { (10..=15).contains(&digits) };
    let plain = s.chars().all(|c| c.is_ascii_digit());
    enough && (!plain || (s.len() == 11 && (s.starts_with('7') || s.starts_with('8'))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(t: &str) -> Item {
        match json!({"Text": t, "Kind": "Text"}) {
            Value::Object(m) => Item(m),
            _ => unreachable!(),
        }
    }

    #[test]
    fn отмена_удаления_папки_возвращает_свои_записи() {
        let mut h = History {
            items: vec![mk("а"), mk("моя"), mk("б")],
            rest: Map::new(),
        };
        h.set_folders(&["Работа".to_string()]);
        h.items[1].set_folder(Some("Работа"));
        let u = h.delete_folder("Работа").unwrap();
        // за время отмены скопировали новое, а свою запись подняли наверх
        h.insert(None, Some(mk("новая")), 100);
        h.insert(Some(2), None, 100);
        h.undo_delete_folder(u);
        let inside: Vec<_> = h.items.iter().filter(|x| x.folder() == Some("Работа")).map(Item::text).collect();
        assert_eq!(inside, ["моя"]);
    }

    #[test]
    fn типы_записей() {
        assert_eq!(classify("https://example.com/a?b=1", ""), Kind::Link);
        assert_eq!(classify("www.example.com", ""), Kind::Link);
        assert_eq!(classify("#1e90ff", ""), Kind::Color);
        assert_eq!(classify("rgb(10, 20, 30)", ""), Kind::Color);
        assert_eq!(classify("me@mail.ru", ""), Kind::Email);
        assert_eq!(classify("+7 999 123-45-67", ""), Kind::Phone);
        assert_eq!(classify("89991234567", ""), Kind::Phone);
        assert_eq!(classify("2024-01-15", ""), Kind::Text);
        assert_eq!(classify("1234567890123", ""), Kind::Text);
        assert_eq!(classify("let a = 1;\nlet b = 2;\n", ""), Kind::Code);
        assert_eq!(classify("x = 1", "Code"), Kind::Code);
        assert_eq!(classify("просто текст", ""), Kind::Text);
    }

    #[test]
    fn лимит_и_чужие_поля() {
        let mut h = History {
            items: Vec::new(),
            rest: Map::new(),
        };
        for i in 0..8 {
            h.items.insert(0, mk(&i.to_string()));
        }
        h.items[7].set_pinned(true);
        h.trim(5);
        assert_eq!(h.items.len(), 6, "5 свободных + закреплённая");
        assert!(h.items.iter().any(|x| x.text() == "0" && x.pinned()));
        h.items[0].0.insert("ImageHash".into(), json!("abc"));
        assert_eq!(h.items[0].0["ImageHash"], "abc");
    }

    #[test]
    fn удаление_с_отменой() {
        let mut h = History {
            items: (0..5).map(|i| mk(&i.to_string())).collect(),
            rest: Map::new(),
        };
        let r = h.soft_remove(vec![3, 1]);
        assert_eq!(h.items.iter().map(Item::text).collect::<String>(), "024");
        h.restore(r);
        assert_eq!(h.items.iter().map(Item::text).collect::<String>(), "01234");
    }

    #[test]
    fn картинка_из_dib() {
        // 2×1, 32 бита, снизу вверх, альфа нулевая
        let mut b = Vec::new();
        for v in [40u32, 2, 1] {
            b.extend(v.to_le_bytes());
        }
        b.extend(1u16.to_le_bytes());
        b.extend(32u16.to_le_bytes());
        b.extend([0u8; 24]);
        b.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        let (px, w, h) = parse_dib(&b).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(px, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn картинка_снизу_вверх_и_без_прозрачности() {
        // верхняя строка — красный, нижняя — прозрачный
        let d = dib_of(&[0, 0, 255, 255, 10, 20, 30, 0], 1, 2);
        assert_eq!(d.len(), 48);
        assert_eq!(&d[40..], &[255, 255, 255, 255, 0, 0, 255, 255]);
        assert_eq!(parse_dib(&d).map(|p| (p.1, p.2)), Some((1, 2)));
    }

    #[test]
    fn фото_как_категория() {
        let it = match json!({"Text": "a", "Kind": "Files", "Files": ["C:\\a.PNG", "C:\\b.jpg"]}) {
            Value::Object(m) => Item(m),
            _ => unreachable!(),
        };
        assert_eq!(it.cat(), Cat::Image);
    }
}
