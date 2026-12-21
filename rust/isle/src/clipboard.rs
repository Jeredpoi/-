//! История буфера обмена — как `ClipboardService` в C#-версии: тот же `clipboard.json` и папка `clips` в `%AppData%\Isle`.
//! Всё общение с буфером — в своём потоке со скрытым окном (`AddClipboardFormatListener`): чтение картинок,
//! PNG и миниатюры не тормозят интерфейс. Поток меняет общую историю и будит главное окно сообщением.
//! Пока запущена C#-версия, файлы — её: Rust не пишет `clipboard.json` и не удаляет картинки, чтобы две программы
//! не затирали историю друг друга.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::media::Cover;
use crate::settings::Settings;
use crate::{journal, storage};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, w};

// ---------- запись истории (формат C#-версии) ----------

/// Что лежит в записи: от этого зависят значок, фильтр и быстрые действия.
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
    const ALL: [Kind; 8] = [
        Kind::Text,
        Kind::Link,
        Kind::Code,
        Kind::Color,
        Kind::Email,
        Kind::Phone,
        Kind::Image,
        Kind::Files,
    ];

    pub fn name(self) -> &'static str {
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

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == s)
    }
}

/// Группа для фильтра «по типу» (файлы делятся на фото, видео и прочие).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Text,
    Link,
    Code,
    Color,
    Image,
    Video,
    Files,
}

const VIDEO_EXT: [&str; 12] = ["mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v", "flv", "mpg", "mpeg", "3gp", "ts"];
const PHOTO_EXT: [&str; 10] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "ico", "heic"];

fn ext_in(path: &str, list: &[&str]) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// null в JSON — значение по умолчанию (C# мог записать null в строку).
fn nullable<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Запись истории. Поля и порядок — как у `ClipItem` в C#; незнакомые поля сохраняются как есть.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "PascalCase")]
pub struct Clip {
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(default, deserialize_with = "nullable")]
    pub source: String,
    #[serde(default, deserialize_with = "nullable")]
    pub time: String,
    #[serde(default, deserialize_with = "nullable")]
    pub pinned: bool,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub image_file: Option<String>,
    #[serde(default)]
    pub image_hash: Option<String>,
    #[serde(default)]
    pub files: Option<Vec<String>>,
    #[serde(default, rename = "Kind")]
    pub kind_name: Option<String>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
    /// Номер записи в этом запуске — по нему интерфейс и поток находят запись, даже если список сдвинулся.
    #[serde(skip)]
    pub id: u64,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn new_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

impl Clip {
    pub fn is_image(&self) -> bool {
        self.image_file.as_deref().is_some_and(|f| !f.is_empty())
    }

    pub fn files(&self) -> &[String] {
        self.files.as_deref().unwrap_or(&[])
    }

    pub fn kind(&self) -> Kind {
        if let Some(k) = self.kind_name.as_deref().and_then(Kind::parse) {
            return k;
        }
        if self.is_image() {
            Kind::Image
        } else if !self.files().is_empty() {
            Kind::Files
        } else {
            Kind::Text
        }
    }

    pub fn is_files(&self) -> bool {
        self.kind() == Kind::Files && !self.files().is_empty()
    }

    pub fn image_path(&self) -> Option<PathBuf> {
        self.image_file.as_deref().filter(|f| !f.is_empty()).map(|f| images_dir().join(f))
    }

    fn all_files(&self, ext: &[&str]) -> bool {
        self.is_files() && self.files().iter().all(|f| ext_in(f, ext))
    }

    pub fn category(&self) -> Category {
        match self.kind() {
            Kind::Link => Category::Link,
            Kind::Code => Category::Code,
            Kind::Color => Category::Color,
            Kind::Image => Category::Image,
            Kind::Files if self.all_files(&PHOTO_EXT) => Category::Image,
            Kind::Files if self.all_files(&VIDEO_EXT) => Category::Video,
            Kind::Files => Category::Files,
            _ => Category::Text,
        }
    }

    /// Строка в списке: начало текста в одну строку или имена файлов.
    pub fn preview(&self) -> String {
        if self.is_files() {
            let f = self.files();
            let names: Vec<&str> = f
                .iter()
                .take(3)
                .map(|p| Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or(p))
                .collect();
            let names = names.join(", ");
            return if f.len() > 3 { format!("{names} и ещё {}", f.len() - 3) } else { names };
        }
        let mut s: String = self.text.chars().take(140).collect();
        if s.len() < self.text.len() {
            s.push('…');
        }
        s.replace(['\r', '\n'], " ")
    }

    /// Путь картинки для миниатюры: своя картинка или первый файл-фото (без проверки диска).
    pub fn thumb_source(&self) -> Option<String> {
        if let Some(p) = self.image_path() {
            return Some(p.to_string_lossy().into_owned());
        }
        if self.kind() == Kind::Files && self.category() == Category::Image {
            return self.files().first().cloned();
        }
        None
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "PascalCase", default)]
pub struct Data {
    pub items: Vec<Clip>,
    /// Папки пользователя (порядок как он их создал).
    pub folders: Vec<String>,
    /// Папка, куда сейчас сохраняются все новые копии.
    pub active_folder: Option<String>,
    /// Папка → приложения: снимки, сделанные в них, сами попадают в папку.
    pub folder_apps: Map<String, Value>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Data {
    /// Папка, привязанная к приложению (для картинок).
    fn folder_for_app(&self, app: &str) -> Option<String> {
        if app.is_empty() {
            return None;
        }
        self.folder_apps.iter().find_map(|(k, v)| {
            let hit = v
                .as_array()
                .is_some_and(|l| l.iter().any(|a| a.as_str().is_some_and(|a| a.eq_ignore_ascii_case(app))));
            hit.then(|| k.clone())
        })
    }
}

pub fn images_dir() -> PathBuf {
    storage::dir().join("clips")
}

const MAX_IMAGES: usize = 25;
const FILE: &str = "clipboard.json";

// ---------- время ----------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// День от 1970-01-01 → (год, месяц, число).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m as u32, d as u32)
}

/// Сейчас: (секунды Unix, смещение местного времени в секундах).
pub fn now() -> (f64, i64) {
    let (l, u) = unsafe { (GetLocalTime(), GetSystemTime()) };
    let secs = |t: &SYSTEMTIME| {
        days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60 + t.wSecond as i64
    };
    // два вызова могут попасть в разные секунды — смещение округляем до четверти часа
    let off = ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900;
    (secs(&u) as f64 + u.wMilliseconds as f64 / 1000.0, off)
}

/// Отметка времени, как пишет C# (`DateTime.Now`): `2026-12-20T22:23:14.9136875+03:00`.
fn stamp() -> String {
    let (t, off) = now();
    let local = t + off as f64;
    let day = local.div_euclid(86400.0);
    let (y, m, d) = civil_from_days(day as i64);
    let sec = local - day * 86400.0;
    let whole = sec.floor() as i64;
    let frac = ((sec - whole as f64) * 1e7) as i64;
    let sign = if off < 0 { '-' } else { '+' };
    let oa = off.abs();
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{frac:07}{sign}{:02}:{:02}",
        whole / 3600,
        whole / 60 % 60,
        whole % 60,
        oa / 3600,
        oa / 60 % 60
    )
}

/// Разобрать отметку C# в секунды Unix. Без смещения — считаем местным временем.
pub fn parse_time(s: &str, cur_off: i64) -> Option<f64> {
    let b = s.as_bytes();
    let num = |a: usize, n: usize| -> Option<i64> { s.get(a..a + n)?.parse().ok() };
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut i = 19;
    let mut frac = 0.0;
    if b.get(i) == Some(&b'.') {
        let st = i + 1;
        i = st;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = format!("0.{}", &s[st..i]).parse().unwrap_or(0.0);
    }
    let off = match b.get(i) {
        Some(b'Z') => 0,
        Some(&c) if c == b'+' || c == b'-' => {
            let v = num(i + 1, 2)? * 3600 + num(i + 4, 2)? * 60;
            if c == b'-' { -v } else { v }
        }
        _ => cur_off,
    };
    let local = days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + se;
    Some((local - off) as f64 + frac)
}

// ---------- тип текста ----------

const CODE_APPS: [&str; 11] = [
    "Code",
    "devenv",
    "rider64",
    "idea64",
    "pycharm64",
    "webstorm64",
    "clion64",
    "sublime_text",
    "notepad++",
    "Cursor",
    "zed",
];

fn is_color(s: &str) -> bool {
    if let Some(h) = s.strip_prefix('#') {
        return matches!(h.len(), 3 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit());
    }
    let low = s.to_ascii_lowercase();
    let Some(inner) = low.strip_prefix("rgba(").or_else(|| low.strip_prefix("rgb(")).and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
    if !(3..=4).contains(&parts.len()) {
        return false;
    }
    let int = |p: &str| (1..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit());
    parts[..3].iter().all(|p| int(p)) && parts.get(3).is_none_or(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

fn is_email(s: &str) -> bool {
    let mut it = s.split('@');
    let (Some(local), Some(domain), None) = (it.next(), it.next(), it.next()) else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(dot) = domain.rfind('.') else { return false };
    let tld = &domain[dot + 1..];
    dot > 0
        && tld.chars().count() >= 2
        && tld
            .chars()
            .all(|c| c.is_ascii_alphabetic() || ('а'..='я').contains(&c) || ('А'..='Я').contains(&c))
}

fn is_date(s: &str) -> bool {
    // \d{1,4}[-./]\d{1,2}[-./]\d{1,4}
    let parts: Vec<&str> = s.split(['-', '.', '/']).collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && parts[0].len() <= 4
        && parts[1].len() <= 2
        && parts[2].len() <= 4
}

fn is_phone(s: &str) -> bool {
    let body = s.strip_prefix('+').unwrap_or(s);
    let n = body.chars().count();
    if !(7..=20).contains(&n) || !body.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || "-()".contains(c)) {
        return false;
    }
    if is_date(s) {
        return false;
    }
    let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
    let enough = if s.starts_with('+') { digits >= 7 } else { (10..=15).contains(&digits) };
    let b = s.as_bytes();
    enough && (s.chars().any(|c| !c.is_ascii_digit()) || (b.len() == 11 && (b[0] == b'7' || b[0] == b'8')))
}

/// Тип текста — те же правила, что `ClipboardService.Classify` в C#.
pub fn classify(text: &str, source: &str) -> Kind {
    let s = text.trim();
    if s.is_empty() {
        return Kind::Text;
    }
    let one_line = !s.contains(['\n', '\r']);
    let len = s.chars().count();
    if one_line && len <= 2048 && !s.contains(' ') {
        let low = s.to_ascii_lowercase();
        let url = ["http://", "https://"].iter().any(|p| low.starts_with(p) && low.len() > p.len());
        let www = low.starts_with("www.") && s[4..].contains('.');
        if url || www {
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

/// Цвет из текста (#RGB, #RRGGBB, #AARRGGBB, rgb(), rgba()) → (r, g, b, a).
pub fn parse_color(s: &str) -> Option<(u8, u8, u8, u8)> {
    if let Some(h) = s.strip_prefix('#') {
        let h: String = if h.len() == 3 {
            h.chars().flat_map(|c| [c, c]).collect()
        } else {
            h.to_string()
        };
        let v = u32::from_str_radix(&h, 16).ok()?;
        return match h.len() {
            6 => Some(((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)),
            8 => Some(((v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8)),
            _ => None,
        };
    }
    // как Regex [\d.]+ в C#: числа подряд
    let nums: Vec<&str> = s.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|p| !p.is_empty()).collect();
    if nums.len() < 3 {
        return None;
    }
    let ch = |p: &str| p.parse::<i64>().ok().map(|v| v.clamp(0, 255) as u8);
    let a = match nums.get(3) {
        Some(p) => (p.parse::<f64>().ok()? * 255.0).clamp(0.0, 255.0) as u8,
        None => 255,
    };
    Some((ch(nums[0])?, ch(nums[1])?, ch(nums[2])?, a))
}

// ---------- сервис ----------

/// Настройки истории из `settings.json` (поля C#-версии).
#[derive(Clone, Copy)]
pub struct Opts {
    pub history: bool,
    pub images: bool,
    pub limit: usize,
}

impl Opts {
    pub fn from(s: &Settings) -> Self {
        let flag = |k: &str| s.rest.get(k).and_then(Value::as_bool).unwrap_or(true);
        let limit = s.rest.get("ClipboardLimit").and_then(Value::as_i64).unwrap_or(50);
        Self {
            history: flag("ClipboardHistory"),
            images: flag("ClipboardImages"),
            limit: limit.max(5) as usize,
        }
    }
}

pub enum Cmd {
    /// Сделать миниатюру картинки по пути.
    Thumb(String),
    /// Положить запись в буфер; `paste` — окно, куда сразу вставить (0 — только скопировать).
    Use {
        id: u64,
        paste: isize,
    },
    Save,
    /// Окончательно удалить файлы картинок записей, которые так и не вернули «Отменить».
    Purge(Vec<Clip>),
}

/// Общее состояние: история и готовые миниатюры (None — не получилось, не пробуем снова).
#[derive(Default)]
pub struct Store {
    pub data: Data,
    pub thumbs: HashMap<String, Option<Arc<Cover>>>,
}

pub struct Clipboard {
    shared: Arc<Mutex<Store>>,
    tx: Sender<Cmd>,
    svc: Arc<AtomicIsize>,
    pub opts: Opts,
}

/// Поток будит себя этим сообщением, когда в канале новая команда.
const WM_WAKE: u32 = WM_APP + 1;

thread_local! {
    static CHANGED: Cell<bool> = const { Cell::new(false) };
}

impl Clipboard {
    /// Прочитать историю и запустить поток. `msg` придёт окну `hwnd`, когда история или миниатюры изменились.
    pub fn start(hwnd: HWND, msg: u32, opts: Opts) -> Self {
        let mut data: Data = storage::load(FILE);
        data.folders.retain(|f| !f.trim().is_empty());
        let mut seen = std::collections::HashSet::new();
        data.folders.retain(|f| seen.insert(f.clone()));
        let mut items = Vec::with_capacity(data.items.len());
        for mut c in std::mem::take(&mut data.items) {
            if c.image_path().is_some_and(|p| !p.exists()) {
                continue;
            }
            if c.kind_name.is_none() {
                let k = if c.is_image() {
                    Kind::Image
                } else if !c.files().is_empty() {
                    Kind::Files
                } else {
                    classify(&c.text, &c.source)
                };
                c.kind_name = Some(k.name().into());
            }
            if let Some(f) = &c.folder
                && !data.folders.contains(f)
            {
                data.folders.push(f.clone());
            }
            c.id = new_id();
            items.push(c);
        }
        data.items = items;
        if data.active_folder.as_ref().is_some_and(|f| !data.folders.contains(f)) {
            data.active_folder = None;
        }
        journal::debug("clipboard", &format!("история: {} записей, папок {}", data.items.len(), data.folders.len()));

        let shared = Arc::new(Mutex::new(Store { data, thumbs: HashMap::new() }));
        let (tx, rx) = channel();
        let svc = Arc::new(AtomicIsize::new(0));
        let (s, h, sv) = (shared.clone(), hwnd.0 as isize, svc.clone());
        let _ = std::thread::Builder::new().name("clipboard".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = Worker::run(rx, s, h, msg, sv, opts) {
                journal::warn("clipboard", &format!("слежение за буфером не запустилось: {e}"));
            }
        });
        Self { shared, tx, svc, opts }
    }

    pub fn lock(&self) -> MutexGuard<'_, Store> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
        let h = self.svc.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(h as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// C#-версия запущена — она хозяйка `clipboard.json` и картинок.
fn csharp_running() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Isle.SingleInstance.7f1c")) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

extern "system" fn svc_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => CHANGED.with(|c| c.set(true)),
        WM_WAKE => {}
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Буфер открыт, пока жив этот страж.
struct Open;

impl Open {
    fn new(owner: HWND) -> Option<Self> {
        // буфер может быть на мгновение занят другой программой — пробуем ещё несколько раз
        for i in 0..6 {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(40 + i * 30));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;

fn has(fmt: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(fmt) }.is_ok()
}

fn reg(name: &str) -> u32 {
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

/// Данные формата целиком (буфер уже открыт).
fn read_bytes(fmt: u32) -> Option<Vec<u8>> {
    unsafe {
        let h = GetClipboardData(fmt).ok()?;
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
        let _ = GlobalUnlock(g);
        Some(v)
    }
}

/// Имя процесса окна без «.exe», как `Process.ProcessName` в C#.
fn process_name(h: HWND) -> String {
    unsafe {
        if h.is_invalid() {
            return String::new();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        Path::new(&path).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string()
    }
}

/// Снимок «Ножницами» / Win+Shift+S / PrintScreen: владелец буфера — инструмент снимков или никто.
fn is_screenshot_owner(p: &str) -> bool {
    p.is_empty() || p.eq_ignore_ascii_case("ScreenClippingHost") || p.to_ascii_lowercase().starts_with("snippingtool") || p.eq_ignore_ascii_case("ScreenSketch")
}

/// DIB из буфера → (ширина, высота, BGRA сверху вниз). Поддержаны 24 и 32 бита — так кладут почти все.
fn dib_to_bgra(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let rd32 = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    let hsize = rd32(0)? as usize;
    let w = rd32(4)? as i32;
    let h = rd32(8)? as i32;
    let bits = u16::from_le_bytes(b.get(14..16)?.try_into().ok()?);
    let comp = rd32(16)?;
    let used = rd32(32)? as usize;
    if w <= 0 || h == 0 || w > 16384 || h.abs() > 16384 || !(bits == 24 || bits == 32) || !(comp == 0 || comp == 3) {
        return None;
    }
    // маски цветов после короткого заголовка; палитра для 24/32 бит не нужна, но может быть записана
    let masks = if comp == 3 && hsize == 40 { 12 } else { 0 };
    let off = hsize + masks + used * 4;
    let (w, ah) = (w as usize, h.unsigned_abs() as usize);
    let stride = (w * bits as usize).div_ceil(32) * 4;
    if b.len() < off + stride * ah {
        return None;
    }
    let mut px = vec![0u8; w * ah * 4];
    let mut any_alpha = false;
    for y in 0..ah {
        let sy = if h > 0 { ah - 1 - y } else { y };
        let row = &b[off + sy * stride..];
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
        // прозрачности нет (альфа не заполнена) — картинка непрозрачная
        px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
    }
    Some((w as u32, ah as u32, px))
}

/// SHA-1 в шестнадцатеричном виде заглавными (как `Convert.ToHexString` в C#).
fn sha1_hex(data: &[u8]) -> String {
    let mut out = [0u8; 20];
    unsafe {
        let _ = BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, data, &mut out);
    }
    out.iter().map(|b| format!("{b:02X}")).collect()
}

fn guid_n() -> String {
    let g = unsafe { CoCreateGuid() }.unwrap_or(GUID::zeroed());
    let tail: String = g.data4.iter().map(|b| format!("{b:02x}")).collect();
    format!("{:08x}{:04x}{:04x}{tail}", g.data1, g.data2, g.data3)
}

fn wide(p: &Path) -> HSTRING {
    HSTRING::from(p.as_os_str())
}

fn wic() -> windows::core::Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn write_png(f: &IWICImagingFactory, path: &Path, w: u32, h: u32, bgra: &[u8]) -> windows::core::Result<()> {
    unsafe {
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(&wide(path), GENERIC_WRITE.0)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        frame.Initialize(None::<&IPropertyBag2>)?;
        frame.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WritePixels(h, w * 4, bgra)?;
        frame.Commit()?;
        enc.Commit()
    }
}

/// Прочитать картинку, уменьшив так, чтобы короткая сторона была не меньше `min_w`×`min_h` (0 — без уменьшения).
fn decode(f: &IWICImagingFactory, path: &str, min_w: u32, min_h: u32, fmt: &GUID) -> windows::core::Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let mut src: IWICBitmapSource = frame.into();
        if min_w > 0 && w > 0 && h > 0 {
            let s = (min_w as f64 / w as f64).max(min_h as f64 / h as f64);
            if s < 1.0 {
                let (nw, nh) = (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
                let sc = f.CreateBitmapScaler()?;
                sc.Initialize(&src, nw, nh, WICBitmapInterpolationModeFant)?;
                src = sc.into();
                (w, h) = (nw, nh);
            }
        }
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&src, fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        Ok((w, h, px))
    }
}

/// Нажать и отпустить клавиши по порядку (отпускание — в обратном).
fn keys(vks: &[VIRTUAL_KEY]) {
    let mk = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    };
    let mut v: Vec<INPUT> = vks.iter().map(|&k| mk(k, false)).collect();
    v.extend(vks.iter().rev().map(|&k| mk(k, true)));
    unsafe {
        SendInput(&v, size_of::<INPUT>() as i32);
    }
}

/// Вывести окно вперёд: обычный SetForegroundWindow Windows часто блокирует — тогда вставка улетала бы в никуда.
fn force_foreground(target: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg == target {
            return;
        }
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(target);
        if !SetForegroundWindow(target).as_bool() {
            // «нажатие» Alt снимает с процесса запрет на смену переднего окна
            keys(&[VK_MENU]);
            let _ = SetForegroundWindow(target);
        }
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
    }
}

struct Worker {
    shared: Arc<Mutex<Store>>,
    main: isize,
    msg: u32,
    opts: Opts,
    me: HWND,
    wic: Option<IWICImagingFactory>,
    /// своя картинка только что ушла в буфер: событие о ней поднимет запись, а не прочитает 4K обратно
    own_image: Option<(Instant, u64)>,
    shared_logged: bool,
}

impl Worker {
    fn run(rx: Receiver<Cmd>, shared: Arc<Mutex<Store>>, main: isize, msg: u32, svc: Arc<AtomicIsize>, opts: Opts) -> windows::core::Result<()> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let class = w!("IsleRustClipboard");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(svc_proc),
                hInstance: hinst.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let me = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )?;
            svc.store(me.0 as isize, Ordering::Release);
            if opts.history {
                AddClipboardFormatListener(me)?;
            }
            let mut w = Worker {
                shared,
                main,
                msg,
                opts,
                me,
                wic: wic().ok(),
                own_image: None,
                shared_logged: false,
            };
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                DispatchMessageW(&m);
                if CHANGED.with(|c| c.replace(false)) {
                    w.on_change();
                }
                while let Ok(c) = rx.try_recv() {
                    w.handle(c);
                }
            }
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.main as _)), self.msg, WPARAM(0), LPARAM(0));
        }
    }

    /// Можно ли трогать файлы истории (C#-версия не запущена).
    fn may_write(&mut self) -> bool {
        if csharp_running() {
            if !self.shared_logged {
                self.shared_logged = true;
                journal::info("clipboard", "запущена C#-версия — clipboard.json и картинки не трогаем");
            }
            return false;
        }
        true
    }

    fn save(&mut self) {
        if !self.may_write() {
            return;
        }
        let data = self.lock().data.clone();
        storage::save(FILE, &data);
    }

    fn delete_files(&mut self, clips: &[Clip]) {
        if clips.is_empty() || !self.may_write() {
            return;
        }
        for c in clips {
            let Some(p) = c.image_path() else { continue };
            let _ = std::fs::remove_file(&p);
            if let Some(stem) = p.file_stem() {
                let _ = std::fs::remove_file(images_dir().join("thumbs").join(stem).with_extension("jpg"));
            }
        }
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Save => self.save(),
            Cmd::Thumb(path) => {
                let t = self.thumb(&path);
                if t.is_none() {
                    journal::debug("clipboard", "миниатюра не получилась");
                }
                self.lock().thumbs.insert(path, t.map(Arc::new));
                self.notify();
            }
            Cmd::Use { id, paste } => self.use_clip(id, paste),
            Cmd::Purge(clips) => {
                let gone: Vec<Clip> = {
                    let st = self.lock();
                    clips.into_iter().filter(|c| !st.data.items.iter().any(|x| x.id == c.id)).collect()
                };
                self.delete_files(&gone);
            }
        }
    }

    /// Миниатюра: готовая маленькая копия C#-версии (`clips\thumbs\*.jpg`), если она свежая, иначе сама картинка.
    fn thumb(&self, path: &str) -> Option<Cover> {
        let f = self.wic.as_ref()?;
        let p = Path::new(path);
        let mut src = path.to_string();
        if p.starts_with(images_dir())
            && let Some(stem) = p.file_stem()
        {
            let cache = images_dir().join("thumbs").join(stem).with_extension("jpg");
            let fresh = match (
                std::fs::metadata(&cache).and_then(|m| m.modified()),
                std::fs::metadata(p).and_then(|m| m.modified()),
            ) {
                (Ok(c), Ok(o)) => c >= o,
                _ => false,
            };
            if fresh {
                src = cache.to_string_lossy().into_owned();
            }
        }
        // запас по размеру: миниатюра 56×36 DIP на экране с масштабом до 250 %
        let (w, h, bgra) = decode(f, &src, 140, 90, &GUID_WICPixelFormat32bppPBGRA)
            .or_else(|_| decode(f, path, 140, 90, &GUID_WICPixelFormat32bppPBGRA))
            .ok()?;
        Some(Cover { w, h, bgra })
    }

    fn on_change(&mut self) {
        let owner = unsafe { GetClipboardOwner() }.map(process_name).unwrap_or_default();
        std::thread::sleep(Duration::from_millis(40));
        let Some(open) = Open::new(self.me) else {
            journal::debug("clipboard", "буфер занят другой программой");
            return;
        };
        // менеджеры паролей помечают секретные копии — такие не сохраняем
        if has(reg("ExcludeClipboardContentFromMonitorProcessing")) || has(reg("Clipboard Viewer Ignore")) {
            return;
        }
        let can = reg("CanIncludeInClipboardHistory");
        if has(can) && read_bytes(can).is_some_and(|b| b.len() >= 4 && b[..4] == [0, 0, 0, 0]) {
            return;
        }
        let source = if !owner.is_empty() && !is_screenshot_owner(&owner) {
            owner
        } else {
            process_name(unsafe { GetForegroundWindow() })
        };
        if has(CF_HDROP) {
            let files = read_files();
            drop(open);
            if files.is_empty() {
                return;
            }
            let fresh = Clip {
                kind_name: Some(Kind::Files.name().into()),
                text: files.join("\n"),
                files: Some(files.clone()),
                source,
                ..Default::default()
            };
            self.add(fresh, |x| {
                x.is_files() && x.files().len() == files.len() && x.files().iter().zip(&files).all(|(a, b)| a.eq_ignore_ascii_case(b))
            });
        } else if has(CF_UNICODETEXT) {
            let text = read_text();
            drop(open);
            let Some(mut text) = text.filter(|t| !t.trim().is_empty()) else { return };
            if let Some((i, _)) = text.char_indices().nth(100_000) {
                text.truncate(i);
            }
            let kind = classify(&text, &source);
            let t2 = text.clone();
            let fresh = Clip {
                text,
                source,
                kind_name: Some(kind.name().into()),
                ..Default::default()
            };
            self.add(fresh, move |x| !x.is_image() && !x.is_files() && x.text == t2);
        } else if has(CF_DIB) && self.opts.images {
            if let Some((t, id)) = self.own_image.take()
                && t.elapsed() < Duration::from_millis(1500)
            {
                drop(open);
                self.add_existing(id);
                return;
            }
            let dib = read_bytes(CF_DIB);
            drop(open);
            if let Some((w, h, px)) = dib.as_deref().and_then(dib_to_bgra) {
                self.add_image(source, w, h, px);
            }
        }
    }

    fn add_image(&mut self, source: String, w: u32, h: u32, px: Vec<u8>) {
        let hash = sha1_hex(&px);
        let text = format!("Изображение {w}×{h}");
        {
            let st = self.lock();
            let items = &st.data.items;
            if let Some(x) = items.iter().find(|x| x.image_hash.as_deref() == Some(&hash)) {
                let id = x.id;
                drop(st);
                self.add_existing(id);
                return;
            }
            // та же картинка, пришедшая вторым событием в другом формате, — не дублируем
            if let Some(last) = items.first()
                && last.is_image()
                && last.text == text
                && parse_time(&last.time, now().1).is_some_and(|t| now().0 - t < 2.0)
            {
                return;
            }
        }
        let Some(f) = self.wic.clone() else { return };
        let file = format!("{}.png", guid_n());
        let _ = std::fs::create_dir_all(images_dir());
        if let Err(e) = write_png(&f, &images_dir().join(&file), w, h, &px) {
            journal::debug("clipboard", &format!("картинка не сохранилась: {e}"));
            return;
        }
        let fresh = Clip {
            text,
            image_file: Some(file),
            image_hash: Some(hash),
            source,
            kind_name: Some(Kind::Image.name().into()),
            ..Default::default()
        };
        self.add(fresh, |_| false);
    }

    fn add_existing(&mut self, id: u64) {
        self.add(Clip::default(), move |x| x.id == id);
    }

    /// Новая запись наверх или поднять уже существующую (`same`); потом лимит истории и запись на диск.
    fn add(&mut self, mut fresh: Clip, same: impl Fn(&Clip) -> bool) {
        let limit = self.opts.limit;
        let evicted = {
            let mut st = self.lock();
            let d = &mut st.data;
            if let Some(i) = d.items.iter().position(&same) {
                let mut it = d.items.remove(i);
                it.time = stamp();
                if it.folder.is_none() {
                    it.folder = d.active_folder.clone();
                }
                journal::debug("clipboard", &format!("повтор — поднят наверх: {}", it.kind().name()));
                d.items.insert(0, it);
            } else {
                if fresh.kind_name.is_none() {
                    return; // поднимать было нечего
                }
                fresh.time = stamp();
                fresh.id = new_id();
                let by_app = if fresh.is_image() { d.folder_for_app(&fresh.source) } else { None };
                fresh.folder = by_app.or_else(|| d.active_folder.clone());
                journal::debug("clipboard", &format!("новое: {}, {} симв.", fresh.kind().name(), fresh.text.chars().count()));
                d.items.insert(0, fresh);
            }
            // лимит: закреплённые и разложенные по папкам не вытесняются
            let kept = |x: &Clip| x.pinned || x.folder.is_some();
            let mut loose = d.items.iter().filter(|x| !kept(x)).count();
            let mut images = d.items.iter().filter(|x| x.is_image() && !kept(x)).count();
            let mut evicted = Vec::new();
            while loose > limit || images > MAX_IMAGES {
                let only_images = images > MAX_IMAGES;
                let Some(i) = d.items.iter().rposition(|x| !kept(x) && (!only_images || x.is_image())) else {
                    break;
                };
                let v = d.items.remove(i);
                loose -= 1;
                if v.is_image() {
                    images -= 1;
                    evicted.push(v);
                }
            }
            evicted
        };
        self.save();
        self.delete_files(&evicted);
        self.notify();
    }

    fn use_clip(&mut self, id: u64, paste: isize) {
        let Some(c) = self.lock().data.items.iter().find(|x| x.id == id).cloned() else {
            return;
        };
        let ok = if c.is_files() {
            let alive: Vec<&String> = c.files().iter().filter(|f| Path::new(f).exists()).collect();
            if alive.is_empty() {
                journal::debug("clipboard", "файлов записи больше нет");
                false
            } else {
                let mut b = Vec::new();
                // DROPFILES: смещение списка 20, точка (0,0), fNC = 0, fWide = 1
                for v in [20u32, 0, 0, 0, 1] {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                for f in &alive {
                    for u in f.encode_utf16().chain([0]) {
                        b.extend_from_slice(&u.to_le_bytes());
                    }
                }
                b.extend_from_slice(&[0, 0]);
                // «копировать», а не «переместить»
                self.set(&[(CF_HDROP, b), (reg("Preferred DropEffect"), 1u32.to_le_bytes().to_vec())])
            }
        } else if let Some(p) = c.image_path() {
            match self.image_formats(&p) {
                Some(f) => {
                    let ok = self.set(&f);
                    if ok {
                        self.own_image = Some((Instant::now(), id));
                    }
                    ok
                }
                None => {
                    journal::debug("clipboard", "картинки записи больше нет или она не читается");
                    false
                }
            }
        } else {
            let b: Vec<u8> = c.text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            self.set(&[(CF_UNICODETEXT, b)])
        };
        if !ok || paste == 0 {
            return;
        }
        force_foreground(HWND(paste as _));
        std::thread::sleep(Duration::from_millis(120));
        keys(&[VK_CONTROL, VK_V]);
    }

    /// Картинка для буфера: DIB (для всех программ) и PNG (с прозрачностью).
    fn image_formats(&self, p: &Path) -> Option<Vec<(u32, Vec<u8>)>> {
        let f = self.wic.as_ref()?;
        let png = std::fs::read(p).ok()?;
        let (w, h, px) = decode(f, &p.to_string_lossy(), 0, 0, &GUID_WICPixelFormat32bppBGRA).ok()?;
        let mut dib = Vec::with_capacity(40 + px.len());
        // BITMAPINFOHEADER: 32 бита, без сжатия, строки снизу вверх
        for v in [40u32, w, h] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        for v in [0u32, (w * h * 4), 2835, 2835, 0, 0] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        let stride = (w * 4) as usize;
        for row in px.chunks_exact(stride).rev() {
            dib.extend_from_slice(row);
        }
        Some(vec![(CF_DIB, dib), (reg("PNG"), png)])
    }

    /// Записать форматы в буфер. Память после SetClipboardData принадлежит системе.
    fn set(&self, formats: &[(u32, Vec<u8>)]) -> bool {
        let Some(_open) = Open::new(self.me) else {
            journal::debug("clipboard", "запись не удалась: буфер занят");
            return false;
        };
        unsafe {
            if EmptyClipboard().is_err() {
                return false;
            }
            let mut ok = true;
            for (fmt, data) in formats {
                let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)) else {
                    ok = false;
                    continue;
                };
                let p = GlobalLock(g) as *mut u8;
                if p.is_null() {
                    let _ = GlobalFree(Some(g));
                    ok = false;
                    continue;
                }
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(g);
                if SetClipboardData(*fmt, Some(HANDLE(g.0))).is_err() {
                    let _ = GlobalFree(Some(g));
                    ok = false;
                }
            }
            ok
        }
    }
}

fn read_text() -> Option<String> {
    let b = read_bytes(CF_UNICODETEXT)?;
    let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    let end = u.iter().position(|&c| c == 0).unwrap_or(u.len());
    Some(String::from_utf16_lossy(&u[..end]))
}

fn read_files() -> Vec<String> {
    unsafe {
        let Ok(h) = GetClipboardData(CF_HDROP) else { return Vec::new() };
        let drop = HDROP(h.0);
        let n = DragQueryFileW(drop, u32::MAX, None);
        (0..n)
            .filter_map(|i| {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                let s = String::from_utf16_lossy(&buf[..got]);
                (!s.is_empty()).then_some(s)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn тип_текста() {
        assert_eq!(classify("https://example.com/a", ""), Kind::Link);
        assert_eq!(classify("www.example.com", ""), Kind::Link);
        assert_eq!(classify("#ff0080", ""), Kind::Color);
        assert_eq!(classify("rgba(1, 2, 3, 0.5)", ""), Kind::Color);
        assert_eq!(classify("a.b@mail.ru", ""), Kind::Email);
        assert_eq!(classify("+7 900 123-45-67", ""), Kind::Phone);
        assert_eq!(classify("89001234567", ""), Kind::Phone);
        assert_eq!(classify("2024-01-15", ""), Kind::Text);
        assert_eq!(classify("12345678901234", ""), Kind::Text);
        assert_eq!(classify("int a = 1;\nint b = 2;\nreturn a;", ""), Kind::Code);
        assert_eq!(classify("x = 1", "Code"), Kind::Code);
        assert_eq!(classify("просто текст", ""), Kind::Text);
    }

    #[test]
    fn цвет() {
        assert_eq!(parse_color("#f08"), Some((255, 0, 136, 255)));
        assert_eq!(parse_color("#80FF0000"), Some((255, 0, 0, 128)));
        assert_eq!(parse_color("rgb(300, 2, 3)"), Some((255, 2, 3, 255)));
    }

    #[test]
    fn время_туда_и_обратно() {
        let t = parse_time("2026-12-20T22:23:14.9136875+03:00", 0).unwrap();
        let (y, m, d) = civil_from_days(((t + 3.0 * 3600.0) / 86400.0).floor() as i64);
        assert_eq!((y, m, d), (2026, 12, 20));
        assert!((t - parse_time("2026-12-20T19:23:14.9136875Z", 0).unwrap()).abs() < 1e-6);
        let s = stamp();
        assert!(parse_time(&s, 0).is_some_and(|x| (x - now().0).abs() < 5.0), "{s}");
    }

    #[test]
    fn запись_в_формате_csharp() {
        let json = r#"{"Text":"a","Source":"x","Time":"2026-12-20T22:23:14.9136875+03:00","Pinned":true,"Folder":null,"ImageFile":null,"ImageHash":null,"Files":null,"Kind":"Text","Extra":1}"#;
        let c: Clip = serde_json::from_str(json).unwrap();
        assert!(c.pinned && c.kind() == Kind::Text);
        let back = serde_json::to_value(&c).unwrap();
        assert_eq!(back["Extra"], 1);
        assert_eq!(back["Kind"], "Text");
        assert!(back.get("id").is_none());
    }

    #[test]
    fn dib_24_бита() {
        // 1×2, снизу вверх: нижняя строка красная, верхняя синяя
        let mut b = Vec::new();
        for v in [40u32, 1, 2] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&[0u8; 24]);
        b.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        let (w, h, px) = dib_to_bgra(&b).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(px, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }
}
