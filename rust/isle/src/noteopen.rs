//! Клик по уведомлению открывает то самое место: нужный чат, письмо, страницу.
//! Аргумент запуска Windows чужим программам не отдаёт, но он лежит в её базе уведомлений (`wpndatabase.db`).
//! Базу держит система, поэтому читаем копию; SQLite — системный `winsqlite3.dll`. Содержимое нигде не сохраняем и не пишем в журнал.

use std::ffi::{CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::journal;
use crate::noteacts::{self, Slot, What};
use windows::Win32::Foundation::{CloseHandle, FreeLibrary, HMODULE, HWND, PROPERTYKEY};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Notifications::{INotificationActivationCallback, NOTIFICATION_USER_INPUT_DATA};
use windows::Win32::UI::Shell::{AO_NONE, ApplicationActivationManager, IApplicationActivationManager, IShellItem2, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{GUID, HSTRING, PCSTR, PCWSTR, w};

/// Аргумент запуска: None внутри — искали и не нашли; пусто — ещё ищем.
pub type Launch = Arc<OnceLock<Option<String>>>;

// ---------- база уведомлений ----------

type Db = *mut c_void;
type Stmt = *mut c_void;
/// номер, время прихода, XML, группа
type Row = (i64, i64, String, String);

/// Нужные функции SQLite из системной библиотеки.
pub struct Sqlite {
    lib: HMODULE,
    open: unsafe extern "C" fn(*const c_char, *mut Db, c_int, *const c_char) -> c_int,
    prepare: unsafe extern "C" fn(Db, *const c_char, c_int, *mut Stmt, *mut *const c_char) -> c_int,
    bind_text: unsafe extern "C" fn(Stmt, c_int, *const c_char, c_int, isize) -> c_int,
    step: unsafe extern "C" fn(Stmt) -> c_int,
    int64: unsafe extern "C" fn(Stmt, c_int) -> i64,
    blob: unsafe extern "C" fn(Stmt, c_int) -> *const c_void,
    bytes: unsafe extern "C" fn(Stmt, c_int) -> c_int,
    finalize: unsafe extern "C" fn(Stmt) -> c_int,
    close: unsafe extern "C" fn(Db) -> c_int,
}

impl Sqlite {
    // тип каждой функции виден по полю структуры
    #[allow(clippy::missing_transmute_annotations)]
    pub fn load() -> Option<Sqlite> {
        unsafe {
            let lib = LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            macro_rules! f {
                ($n:literal) => {
                    match GetProcAddress(lib, PCSTR(concat!($n, "\0").as_ptr())) {
                        // подпись каждой функции — из документации SQLite
                        Some(p) => std::mem::transmute(p),
                        None => {
                            let _ = FreeLibrary(lib);
                            return None;
                        }
                    }
                };
            }
            Some(Sqlite {
                lib,
                open: f!("sqlite3_open_v2"),
                prepare: f!("sqlite3_prepare_v2"),
                bind_text: f!("sqlite3_bind_text"),
                step: f!("sqlite3_step"),
                int64: f!("sqlite3_column_int64"),
                blob: f!("sqlite3_column_blob"),
                bytes: f!("sqlite3_column_bytes"),
                finalize: f!("sqlite3_finalize"),
                close: f!("sqlite3_close"),
            })
        }
    }

    /// Последние уведомления приложения.
    fn rows(&self, file: &str, aumid: &str) -> Option<Vec<Row>> {
        const SQL: &str = "SELECT n.Id, n.ArrivalTime, n.Payload, n.\"Group\" FROM Notification n JOIN NotificationHandler h \
                           ON n.HandlerId = h.RecordId WHERE h.PrimaryId = ?1 ORDER BY n.ArrivalTime DESC LIMIT 40";
        self.query(file, SQL, Some(aumid), |r| (r.int(0), r.int(1), r.text(2), r.text(3)))
    }

    /// Строки запроса; `file` — путь или адрес `file:///…`, `arg` — значение для `?1`. Не прочиталось — None.
    pub fn query<T>(&self, file: &str, sql: &str, arg: Option<&str>, row: impl Fn(&Cells) -> T) -> Option<Vec<T>> {
        const READONLY_URI: c_int = 1 | 0x40;
        const ROW: c_int = 100;
        const DONE: c_int = 101;
        let (file, sql) = (CString::new(file).ok()?, CString::new(sql).ok()?);
        let arg = arg.map(CString::new).transpose().ok()?;
        unsafe {
            let (mut db, mut st): (Db, Stmt) = (std::ptr::null_mut(), std::ptr::null_mut());
            let mut out = None;
            if (self.open)(file.as_ptr(), &mut db, READONLY_URI, std::ptr::null()) == 0
                && (self.prepare)(db, sql.as_ptr(), -1, &mut st, std::ptr::null_mut()) == 0
                // −1 (SQLITE_TRANSIENT): библиотека снимет копию строки
                && arg.is_none_or(|a| (self.bind_text)(st, 1, a.as_ptr(), -1, -1) == 0)
            {
                let mut v = Vec::new();
                let end = loop {
                    match (self.step)(st) {
                        ROW => v.push(row(&Cells(self, st))),
                        r => break r,
                    }
                };
                out = (end == DONE).then_some(v);
            }
            (self.finalize)(st);
            (self.close)(db);
            out
        }
    }
}

/// Текущая строка запроса.
pub struct Cells<'a>(&'a Sqlite, Stmt);

impl Cells<'_> {
    pub fn int(&self, i: i32) -> i64 {
        unsafe { (self.0.int64)(self.1, i) }
    }

    pub fn text(&self, i: i32) -> String {
        unsafe {
            let (p, n) = ((self.0.blob)(self.1, i).cast::<u8>(), (self.0.bytes)(self.1, i));
            if p.is_null() || n <= 0 {
                return String::new();
            }
            String::from_utf8_lossy(std::slice::from_raw_parts(p, n as usize)).into_owned()
        }
    }
}

impl Drop for Sqlite {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.lib);
        }
    }
}

/// Значение атрибута `launch` корневого `<toast …>`.
/// Так помечен аргумент, который Windows открывает как ссылку (`activationType="protocol"`).
const PROTOCOL: &str = "protocol\n";

/// Аргумент запуска из XML уведомления.
fn launch_of(xml: &str) -> Option<String> {
    let l = attr(xml, "launch")?;
    let link = attr(xml, "activationType").is_some_and(|t| t.eq_ignore_ascii_case("protocol"));
    Some(if link { format!("{PROTOCOL}{l}") } else { l })
}

/// Значение свойства у самого `<toast>`.
fn attr(xml: &str, what: &str) -> Option<String> {
    let start = xml.find("<toast")?;
    let tag = &xml[start..];
    let bytes = tag.as_bytes();
    let mut i = 6;
    while i < bytes.len() && bytes[i] != b'>' {
        // имя атрибута
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let from = i;
        while i < bytes.len() && !matches!(bytes[i], b'=' | b'>') {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            return None;
        }
        let name = tag[from..i].trim();
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let q = *bytes.get(i)?;
        if q != b'"' && q != b'\'' {
            return None;
        }
        let end = i + 1 + tag[i + 1..].find(q as char)?;
        if name == what {
            return Some(unescape(&tag[i + 1..end])).filter(|s| !s.is_empty());
        }
        i = end + 1;
    }
    None
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest.find(';').filter(|&e| e <= 10).and_then(|e| {
            let c = match &rest[1..e] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n => {
                    let n = n.strip_prefix('#')?;
                    let v = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(v)?
                }
            };
            Some((c, e + 1))
        });
        let (c, n) = known.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[n..];
    }
    out + rest
}

/// Чьё это уведомление (AUMID). Запись в базе опаздывает на доли секунды.
pub fn owner(id: u32) -> Option<String> {
    const SQL: &str = "SELECT n.Id, h.PrimaryId FROM Notification n JOIN NotificationHandler h \
                       ON n.HandlerId = h.RecordId ORDER BY n.ArrivalTime DESC LIMIT 40";
    [0, 300].into_iter().find_map(|ms| {
        std::thread::sleep(Duration::from_millis(ms));
        let rows = with_base(id, |s, file| s.query(file, SQL, None, |r| (r.int(0), r.text(1))))?;
        rows.into_iter().find(|r| r.0 == id as i64).map(|r| r.1).filter(|s| !s.is_empty())
    })
}

/// Ссылка на сессию Claude: своего аргумента у его уведомлений нет, но группа — «session-<номер сессии>».
fn claude_link(aumid: &str, group: &str) -> Option<String> {
    let id = crate::cloud::any_session(group).filter(|_| aumid.to_lowercase().contains("claude"))?;
    Some(format!("{PROTOCOL}claude://claude.ai/epitaxy/{id}"))
}

/// XML и группа уведомления `id`, пришедшего в `created` (FILETIME): по номеру, иначе ближайшее по времени, не дальше 5 с.
fn read_xml(id: u32, aumid: &str, created: i64) -> Option<(String, String)> {
    pick(with_base(id, |s, file| s.rows(file, aumid))?, id, created)
}

/// Прочитать копию базы уведомлений Windows: сама она занята.
fn with_base<T>(id: u32, read: impl FnOnce(&Sqlite, &str) -> Option<T>) -> Option<T> {
    let src = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\Windows\Notifications\wpndatabase.db");
    let tmp = std::env::temp_dir().join(format!("isle-wpn-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&tmp).ok()?;
    let dst = tmp.join("w.db");
    let copied = std::fs::copy(&src, &dst).is_ok();
    for ext in ["-wal", "-shm"] {
        let with = |p: &PathBuf| PathBuf::from(format!("{}{ext}", p.display()));
        let _ = std::fs::copy(with(&src), with(&dst));
    }
    let rows = if copied {
        Sqlite::load().and_then(|s| read(&s, &dst.to_string_lossy()))
    } else {
        None
    };
    let _ = std::fs::remove_dir_all(&tmp);
    rows
}

fn pick(rows: Vec<Row>, id: u32, created: i64) -> Option<(String, String)> {
    const NEAR: u64 = 5 * 10_000_000;
    let mut best: Option<(u64, String)> = None;
    for (n, at, xml, group) in rows {
        if n == id as i64 {
            return Some((xml, group));
        }
        let d = at.abs_diff(created);
        if d <= NEAR && best.as_ref().is_none_or(|b| d < b.0) {
            best = Some((d, xml));
        }
    }
    // соседнее по времени уведомление могло прийти из другой сессии: его группе не верим
    best.map(|b| (b.1, String::new()))
}

/// Уведомление, о котором спрашиваем базу.
pub struct Seek {
    pub id: u32,
    pub aumid: String,
    pub app: String,
    pub created: i64,
    pub text: String,
}

/// Искать аргумент и кнопки в фоне. Запись в базе опаздывает на доли секунды, а при потоке сообщений — и дольше.
/// `ready` — когда нашлись кнопки: плашка уже может быть на экране.
pub fn find(s: Seek, to: Launch, acts: Slot, ready: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let Seek { id, aumid, app, created, text } = s;
        let press = activator(&aumid).is_some();
        let waits: &[u64] = if press { &[0, 250, 500, 1000, 1500] } else { &[0, 400] };
        let found = waits.iter().enumerate().find_map(|(i, ms)| {
            std::thread::sleep(Duration::from_millis(*ms));
            read_xml(id, &aumid, created).map(|(x, g)| (i + 1, x, g))
        });
        let mut a = found.as_ref().map(|f| noteacts::parse(&f.1, &text)).unwrap_or_default();
        if !press {
            // нажать кнопку программы нечем — остаются ссылки
            a.reply = None;
            a.buttons.retain(|b| matches!(b.what, What::Link(_) | What::Dismiss));
        }
        // у телефонных уведомлений приложение — на телефоне, вставлять некуда
        if a.reply.is_none() && noteacts::is_ai(&aumid, &app) && !crate::phoneacts::from_phone("", &aumid) {
            let own = std::mem::take(&mut a.buttons);
            a = noteacts::paste_only(&text);
            a.buttons.extend(own);
        }
        journal::debug(
            "notify",
            &match &found {
                Some((n, ..)) => format!("запись в базе найдена, попытка {n}, кнопок {}, ответ {}", a.buttons.len(), a.reply.is_some()),
                None => "записи в базе нет".into(),
            },
        );
        let some = !a.buttons.is_empty();
        let _ = acts.set(a);
        let _ = to.set(found.and_then(|f| claude_link(&aumid, &f.2).or_else(|| launch_of(&f.1))));
        if some {
            ready();
        }
    });
}

// ---------- открыть ----------

fn is_telegram(aumid: &str) -> bool {
    let a = aumid.to_lowercase();
    a.contains("telegram") && !a.contains("phone")
}

/// Ссылка на канал или супергруппу из аргумента Telegram Desktop («…&peer=…&msg=…»): в старших битах peer у них 2.
/// Ссылок на людей и обычные группы Telegram на компьютере не понимает — их открывает только активатор.
fn telegram_link(launch: &str) -> Option<String> {
    let get = |k: &str| launch.split('&').find_map(|p| p.strip_prefix(k)).and_then(|v| v.parse::<u64>().ok());
    let peer = get("peer=")?;
    let id = peer & 0xFFFF_FFFF_FFFF;
    if peer >> 48 != 2 || id == 0 {
        return None;
    }
    Some(match get("msg=") {
        Some(m) if m > 0 => format!("tg://privatepost?channel={id}&post={m}"),
        _ => format!("tg://privatepost?channel={id}"),
    })
}

/// Telegram вышел вперёд — значит, нажатие понял. Ждём до полутора секунд.
fn telegram_front() -> bool {
    (0..15).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        crate::audio::exe_of(pid).is_some_and(|p| p.to_lowercase().ends_with("\\telegram.exe"))
    })
}

/// Жив ли процесс, показавший уведомление: чужой `pid=…` Telegram не поймёт.
fn same_process(launch: &str) -> bool {
    let Some(pid) = launch.split('&').find_map(|p| p.strip_prefix("pid=")).and_then(|v| v.parse().ok()) else {
        return true;
    };
    unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map(|h| {
                let _ = CloseHandle(h);
            })
            .is_ok()
    }
}

/// CLSID, которым Windows «нажимает» уведомление приложения: из реестра или из ярлыка «Пуска».
fn listed_activator(aumid: &str) -> Option<GUID> {
    if aumid.is_empty() {
        return None;
    }
    unsafe {
        let mut buf = [0u16; 64];
        let mut n = size_of_val(&buf) as u32;
        let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{aumid}"));
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            w!("CustomActivator"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut n),
        );
        if r.is_ok()
            && let Ok(g) = CLSIDFromString(PCWSTR(buf.as_ptr()))
        {
            return Some(g);
        }
        // System.AppUserModel.ToastActivatorCLSID
        let pkey = PROPERTYKEY {
            fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
            pid: 26,
        };
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(format!(r"shell:AppsFolder\{aumid}")), None).ok()?;
        item.GetCLSID(&pkey).ok().filter(|g| *g != GUID::zeroed()).or_else(|| packaged(aumid))
    }
}

/// То же у программы из пакета (Claude, ChatGPT и другие из Microsoft Store): номер записан в её манифесте.
fn packaged(aumid: &str) -> Option<GUID> {
    use windows::Win32::Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily};
    use windows::core::PWSTR;
    let (family, app) = aumid.split_once('!')?;
    let dir = unsafe {
        let (mut n, mut len) = (0u32, 0u32);
        let family = HSTRING::from(family);
        let _ = GetPackagesByPackageFamily(&family, &mut n, None, &mut len, None);
        if n == 0 || len == 0 {
            return None;
        }
        let mut names = vec![PWSTR::null(); n as usize];
        let mut buf = vec![0u16; len as usize];
        GetPackagesByPackageFamily(&family, &mut n, Some(names.as_mut_ptr()), &mut len, Some(PWSTR(buf.as_mut_ptr())))
            .ok()
            .ok()?;
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        GetPackagePathByFullName(names.first()?.to_owned(), &mut len, Some(PWSTR(path.as_mut_ptr())))
            .ok()
            .ok()?;
        PathBuf::from(HSTRING::from_wide(&path[..(len as usize).saturating_sub(1).min(path.len())]).to_string_lossy())
    };
    let id = manifest_activator(&std::fs::read_to_string(dir.join("AppxManifest.xml")).ok()?, app)?;
    unsafe { CLSIDFromString(&HSTRING::from(format!("{{{}}}", id.trim_matches(['{', '}'])))) }.ok()
}

/// Номер активатора уведомлений приложения `app` из манифеста пакета.
fn manifest_activator(xml: &str, app: &str) -> Option<String> {
    let mut ours = false;
    for t in noteacts::tags(xml) {
        match t.name.as_str() {
            "Application" => ours = !t.close && t.get("Id") == Some(app),
            "ToastNotificationActivation" if ours && !t.close => return t.get("ToastActivatorCLSID").map(String::from),
            _ => {}
        }
    }
    None
}

/// То же, а у Telegram номер известен заранее: его ярлыка в «Пуске» может и не быть.
fn activator(aumid: &str) -> Option<GUID> {
    let telegram = GUID::from_u128(0xf11932d3_6110_4bbc_9b02_b2ec07a1bd19);
    listed_activator(aumid).or_else(|| is_telegram(aumid).then_some(telegram))
}

fn press_toast(aumid: &str, launch: &str, inputs: &[(String, String)]) -> bool {
    if is_telegram(aumid) && !same_process(launch) {
        return false;
    }
    let Some(clsid) = activator(aumid) else { return false };
    // строки живут, пока идёт вызов
    let text: Vec<(HSTRING, HSTRING)> = inputs.iter().map(|(k, v)| (k.into(), v.into())).collect();
    let data: Vec<NOTIFICATION_USER_INPUT_DATA> = text
        .iter()
        .map(|(k, v)| NOTIFICATION_USER_INPUT_DATA {
            Key: PCWSTR(k.as_ptr()),
            Value: PCWSTR(v.as_ptr()),
        })
        .collect();
    let r = unsafe {
        CoCreateInstance::<_, INotificationActivationCallback>(&clsid, None, CLSCTX_LOCAL_SERVER)
            .and_then(|cb| cb.Activate(&HSTRING::from(aumid), &HSTRING::from(launch), &data))
    };
    if let Err(e) = &r {
        journal::debug("notify", &format!("активатор отказал: {:08X}", e.code().0));
    }
    r.is_ok()
}

/// Запуск приложения из пакета с аргументом — так его запускает и сама Windows.
fn activate_package(aumid: &str, launch: &str) -> bool {
    unsafe {
        CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
            .and_then(|m| m.ActivateApplication(&HSTRING::from(aumid), &HSTRING::from(launch), AO_NONE))
            .is_ok()
    }
}

/// Адрес из уведомления, которое Windows сама открывает как ссылку: «ms-settings:…», «steam://…». Файлы не трогаем.
fn protocol(launch: &str) -> Option<&str> {
    let uri = launch.strip_prefix(PROTOCOL)?;
    let scheme = uri.split_once(':')?.0;
    let ok = scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    (ok && !scheme.eq_ignore_ascii_case("file")).then_some(uri)
}

/// Само приложение: «Пуск» его знает — оттуда, нет — его exe или ярлык.
fn start(aumid: &str, app: &str) {
    use crate::appcatalog::APPS_PREFIX;
    let explorer = |p: &str| crate::cliptab::shell("explorer.exe", Some(p));
    let path = format!("{APPS_PREFIX}{aumid}");
    // незнакомый номер Проводник открыл бы как «Документы»
    let known = !aumid.is_empty() && unsafe { SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(path.as_str()), None) }.is_ok();
    if known {
        explorer(&path);
    } else if let Some(p) = crate::appicon::place(app, aumid) {
        if p.starts_with(APPS_PREFIX) {
            explorer(&p)
        } else {
            crate::cliptab::shell(&p, None)
        };
    } else {
        journal::info("notify", "чем открыть уведомление, не нашлось");
    }
}

/// Кликнули раньше, чем нашёлся аргумент, — чуть подождём.
fn wait_launch(launch: &Launch) {
    for _ in 0..15 {
        if launch.get().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Ответить в чат Claude или ChatGPT, не показывая его окно. Не ждёт. `text` уже в буфере обмена.
pub fn answer(
    aumid: String,
    app: String,
    launch: Launch,
    mut note: crate::quiet::Note,
    text: String,
    back: isize,
    done: impl FnOnce(crate::quiet::Sent) + Send + 'static,
) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        wait_launch(&launch);
        // облачная сессия принимает ответ напрямую — окно не нужно
        let id = launch.get().and_then(|l| l.as_deref()).and_then(crate::cloud::session);
        journal::info(
            "notify",
            if id.is_some() {
                "ответ: облачная сессия"
            } else {
                "ответ: не облачная сессия"
            },
        );
        note.id = launch.get().and_then(|l| l.as_deref()).and_then(crate::cloud::any_session);
        match id.map_or(crate::cloud::Put::No, |id| crate::cloud::put(&id, &text)) {
            crate::cloud::Put::Yes => return done(crate::quiet::Sent::Yes),
            crate::cloud::Put::Unknown => return done(crate::quiet::Sent::Unsure),
            crate::cloud::Put::No => {}
        }
        // Claude и ChatGPT могут быть открыты оба — нужна программа, приславшая уведомление
        let claude = format!("{aumid} {app}").to_lowercase().contains("claude");
        let fits = move |exe: &str| crate::noteacts::is_ai(exe, "") && exe.contains("claude") == claude;
        let press = || {
            let how = press(&aumid, &app, launch.get().and_then(|l| l.as_deref()));
            journal::info("notify", &format!("ответ в чат: {how}"));
        };
        done(crate::quiet::send(&fits, press, &note, &text, HWND(back as *mut _)));
    });
}

/// Открыть уведомление приложения. Не ждёт: внешние программы бывают медленными.
/// `done` — когда программа нажатие уже получила: убранное раньше времени уведомление Telegram забывает и чат не открывает.
pub fn open(aumid: String, app: String, launch: Launch, done: impl FnOnce() + Send + 'static) {
    unsafe {
        // последний щелчок был по острову — он вправе пустить приложение вперёд
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        wait_launch(&launch);
        let how = if crate::phoneacts::from_phone("", &aumid) {
            // открыть переписку на телефоне отсюда нельзя — показываем саму «Связь с телефоном»
            start(crate::phoneacts::PHONE_LINK, "");
            "Связь с телефоном"
        } else {
            press(&aumid, &app, launch.get().and_then(|l| l.as_deref()))
        };
        journal::info("notify", &format!("клик по уведомлению: {how}"));
        std::thread::sleep(Duration::from_millis(1500));
        done();
    });
}

/// Нажать кнопку уведомления (или отправить ответ): так же, как её нажала бы Windows. Не ждёт.
/// `done(false)` — программа нажатие не приняла.
pub fn press_button(aumid: String, args: String, inputs: Vec<(String, String)>, done: impl FnOnce(bool) + Send + 'static) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let ok = press_toast(&aumid, &args, &inputs);
        journal::info("notify", &format!("кнопка уведомления: {}", if ok { "нажата" } else { "программа не приняла" }));
        if ok {
            // убранное сразу уведомление программа может ещё искать
            std::thread::sleep(Duration::from_millis(1500));
        }
        done(ok);
    });
}

/// Ссылка с кнопки уведомления.
pub fn open_link(url: &str) -> bool {
    protocol(&format!("{PROTOCOL}{url}")).is_some_and(|u| crate::cliptab::shell(u, None))
}

/// Сделать то же, что сделала бы Windows по клику; возвращает, каким путём вышло.
fn press(aumid: &str, app: &str, launch: Option<&str>) -> &'static str {
    let shell = |u: &str| crate::cliptab::shell(u, None);
    let telegram = is_telegram(aumid);
    match launch {
        Some(l) if l.starts_with(PROTOCOL) => {
            if protocol(l).is_some_and(shell) {
                return "ссылка приложения";
            }
        }
        Some(l) if telegram => {
            if press_toast(aumid, l, &[]) && telegram_front() {
                return "активатор Telegram";
            }
            if telegram_link(l).is_some_and(|u| shell(&u)) {
                return "ссылка на канал";
            }
        }
        Some(l) => {
            if press_toast(aumid, l, &[]) {
                return "активатор приложения";
            }
            if crate::notify::find_url(l).is_some_and(|u| shell(&u)) {
                return "ссылка из уведомления";
            }
            if aumid.contains('!') && activate_package(aumid, l) {
                return "пакет с аргументом";
            }
        }
        None => {}
    }
    start(aumid, app);
    "приложение"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn аргумент_из_xml() {
        let x = r#"<?xml version="1.0"?><toast scenario="default" launch="a=1&amp;peer=5&#38;b='&lt;" duration="long"><visual/></toast>"#;
        assert_eq!(launch_of(x).as_deref(), Some("a=1&peer=5&b='<"));
        assert_eq!(launch_of("<toast><visual launch=\"x\"/></toast>"), None);
        assert_eq!(launch_of("<toast launch=\"\"/>"), None);
        assert_eq!(launch_of("мусор"), None);
        let link = |u: &str| launch_of(&format!("<toast activationType=\"protocol\" launch=\"{u}\"/>")).unwrap();
        assert_eq!(protocol(&link("ms-settings:network")), Some("ms-settings:network"));
        assert_eq!(protocol(&link("file:///C:/x.exe")), None);
        assert_eq!(protocol(&link(r"C:\x.exe")), None, "путь — не ссылка");
        assert_eq!(protocol("ms-settings:network"), None);
        assert_eq!(unescape("a & b &что; &amp;"), "a & b &что; &");
    }

    #[test]
    fn выбор_записи() {
        let row = |id, at: i64, l: &str| (id, at, format!("<toast launch=\"{l}\"/>"), "session-1".to_string());
        let rows = || vec![row(1, 100, "первый"), row(2, 40_000_000, "второй")];
        let pick = |r, id, at| pick(r, id, at).and_then(|x| launch_of(&x.0));
        assert_eq!(pick(rows(), 1, 0).as_deref(), Some("первый"));
        assert_eq!(pick(rows(), 9, 39_000_000).as_deref(), Some("второй"));
        assert_eq!(pick(rows(), 9, 900_000_000), None);
        assert_eq!(super::pick(rows(), 1, 0).unwrap().1, "session-1");
        assert_eq!(super::pick(rows(), 9, 39_000_000).unwrap().1, "", "чужая сессия");
    }

    #[test]
    fn ссылка_на_сессию() {
        let l = claude_link("Claude_x!Claude", "session-session_01AbCdEfGhIjKlMn").unwrap();
        assert_eq!(protocol(&l), Some("claude://claude.ai/epitaxy/session_01AbCdEfGhIjKlMn"));
        assert_eq!(crate::cloud::session(&l).as_deref(), Some("session_01AbCdEfGhIjKlMn"));
        assert_eq!(claude_link("Other", "session-session_01AbCdEfGhIjKlMn"), None);
        assert_eq!(claude_link("Claude_x!Claude", ""), None);
    }

    #[test]
    fn активатор_из_манифеста() {
        let x = r#"<Package><Applications><Application Id="Other"><Extensions><desktop:ToastNotificationActivation ToastActivatorCLSID="1"/></Extensions></Application>
            <Application Id="App" Executable="a.exe"><Extensions><desktop:Extension Category="windows.toastNotificationActivation">
            <desktop:ToastNotificationActivation ToastActivatorCLSID="abc-2" /></desktop:Extension></Extensions></Application></Applications></Package>"#;
        assert_eq!(manifest_activator(x, "App").as_deref(), Some("abc-2"));
        assert_eq!(manifest_activator(x, "Нет"), None);
    }

    #[test]
    fn ссылка_на_чат() {
        assert_eq!(telegram_link("session=1&peer=12345&msg=7"), None, "человека по ссылке Telegram не откроет");
        let channel = (2u64 << 48) + 77;
        assert_eq!(
            telegram_link(&format!("peer={channel}&msg=7")).as_deref(),
            Some("tg://privatepost?channel=77&post=7")
        );
        assert_eq!(telegram_link(&format!("peer={}", (1u64 << 48) + 77)), None);
        assert_eq!(telegram_link("msg=7"), None);
    }

    #[test]
    #[ignore = "нужна Windows; запускается вместе со снимками"]
    fn snapshots_sqlite() {
        assert!(Sqlite::load().is_some(), "winsqlite3.dll не загрузилась");
    }
}
