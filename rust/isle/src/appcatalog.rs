//! Каталог приложений для запускалки (Alt+Пробел): ярлыки «Пуска» и приложения из shell:AppsFolder,
//! псевдонимы известных программ и поиск с оценкой совпадения, в том числе в забытой раскладке.
//! Сбор — в фоновом потоке; окно узнаёт о новом списке сообщением.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{HSTRING, PWSTR};

/// Приложение: `names[0]` — нормализованное имя, дальше — псевдонимы («калькулятор» — «calc»).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub names: Vec<String>,
}

pub const APPS_PREFIX: &str = "shell:AppsFolder\\";

struct Cache {
    apps: Option<Arc<Vec<Entry>>>,
    at: Option<Instant>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache { apps: None, at: None });
static SCANNING: AtomicBool = AtomicBool::new(false);

/// Текущий список (может ещё не быть).
pub fn apps() -> Option<Arc<Vec<Entry>>> {
    CACHE.lock().ok()?.apps.clone()
}

/// Список сейчас же: готовый, пока ему нет 10 минут, или собранный на месте. Для фоновых потоков — сбор занимает доли секунды.
pub fn list() -> Arc<Vec<Entry>> {
    if let Ok(c) = CACHE.lock()
        && let (Some(a), Some(t)) = (&c.apps, c.at)
        && t.elapsed() < Duration::from_secs(600)
    {
        return a.clone();
    }
    // своему потоку — свой COM
    let list = Arc::new(std::thread::spawn(|| unsafe { scan() }).join().unwrap_or_default());
    if let Ok(mut c) = CACHE.lock() {
        (c.apps, c.at) = (Some(list.clone()), Some(Instant::now()));
    }
    list
}

/// Собрать список, если его нет или он старше 10 минут. Сразу возвращает управление;
/// когда список изменится, окну `hwnd` придёт сообщение `msg`.
pub fn ensure(hwnd: HWND, msg: u32) {
    {
        let Ok(c) = CACHE.lock() else { return };
        if c.apps.is_some() && c.at.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
            return;
        }
    }
    if SCANNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let target = hwnd.0 as isize;
    let spawned = std::thread::Builder::new().name("Isle app catalog".into()).spawn(move || {
        let started = Instant::now();
        let list = unsafe { scan() };
        let count = list.len();
        let changed = {
            let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            let changed = c.apps.as_deref() != Some(&list);
            if changed {
                c.apps = Some(Arc::new(list));
            }
            c.at = Some(Instant::now());
            changed
        };
        SCANNING.store(false, Ordering::Release);
        crate::journal::debug("launcher", &format!("каталог: {count} приложений за {} мс", started.elapsed().as_millis()));
        if changed {
            unsafe {
                let _ = PostMessageW(Some(HWND(target as _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    });
    if spawned.is_err() {
        SCANNING.store(false, Ordering::Release);
        crate::journal::warn("launcher", "каталог: не удалось запустить поток");
    }
}

/// Полный скан: ярлыки обоих «Пусков» и AppsFolder.
unsafe fn scan() -> Vec<Entry> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let mut links = Vec::new();
        for id in [&FOLDERID_CommonPrograms, &FOLDERID_Programs] {
            let Ok(p) = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None) else {
                continue;
            };
            let dir = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            if !dir.is_empty() {
                walk(Path::new(&dir), &mut links, 0);
            }
        }
        let store = apps_folder().unwrap_or_else(|e| {
            crate::journal::warn("launcher", &format!("список приложений: {}", e.code()));
            Vec::new()
        });
        let explorer = std::env::var("WINDIR").ok().map(|w| format!("{w}\\explorer.exe"));
        let list = merge(&links, &store, explorer.as_deref());
        if com {
            CoUninitialize();
        }
        list
    }
}

/// Ярлыки .lnk рекурсивно. Имя — как показывает «Пуск» (у системных ярлыков файл «Task Manager.lnk»,
/// а показывается «Диспетчер задач»).
fn walk(dir: &Path, out: &mut Vec<(String, String)>, depth: u32) {
    if depth > 8 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            walk(&p, out, depth + 1);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            let path = p.to_string_lossy().into_owned();
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let name = shell_name(&path).unwrap_or(stem);
            out.push((name, path));
        }
    }
}

unsafe fn item_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let p: PWSTR = item.GetDisplayName(kind).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

/// Отображаемое имя файла по оболочке (локализованное).
fn shell_name(file: &str) -> Option<String> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(file), None).ok()?;
        let n = item_name(&item, SIGDN_NORMALDISPLAY)?;
        let n = n.trim();
        if n.is_empty() {
            return None;
        }
        let n = if n.to_ascii_lowercase().ends_with(".lnk") { &n[..n.len() - 4] } else { n };
        Some(n.to_string())
    }
}

/// Все приложения из shell:AppsFolder: (имя, AppUserModelID или путь).
unsafe fn apps_folder() -> windows::core::Result<Vec<(String, String)>> {
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut res = Vec::new();
        loop {
            let mut one = [None];
            let mut got = 0u32;
            if items.Next(&mut one, Some(&mut got)).is_err() || got != 1 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            if let (Some(name), Some(id)) = (item_name(&item, SIGDN_NORMALDISPLAY), item_name(&item, SIGDN_PARENTRELATIVEPARSING)) {
                res.push((name, id));
            }
        }
        Ok(res)
    }
}

/// Запустить приложение из каталога.
pub fn launch(path: &str) {
    if path.starts_with(APPS_PREFIX) {
        crate::shell_open("explorer.exe", Some(&format!("\"{path}\"")));
    } else {
        crate::shell_open(path, None);
    }
}

// ---------- сборка списка (чистая логика) ----------

/// Слово или фраза целиком: по краям не буква и не цифра.
fn has_phrase(hay: &str, p: &str) -> bool {
    let mut from = 0;
    while let Some(i) = hay[from..].find(p) {
        let i = from + i;
        let before = hay[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = hay[i + p.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        from = i + p.len();
    }
    false
}

/// Удаление программ, справка, сайты — не программы (по названию).
fn looks_not_app(name: &str) -> bool {
    let n = name.to_lowercase();
    const WORDS: [&str; 11] = [
        "uninstall",
        "help",
        "manual",
        "manuals",
        "documentation",
        "readme",
        "read me",
        "release notes",
        "faq",
        "faqs",
        "website",
    ];
    const PARTS: [&str; 7] = ["удалить", "удаление", "деинсталл", "справка", "документация", "руководство", "веб-сайт"];
    n.starts_with("uninstaller") || WORDS.iter().any(|w| has_phrase(&n, w)) || PARTS.iter().any(|p| n.contains(p))
}

/// Файл удаления вида `unins000.exe`, `uninstall.exe`.
fn is_remover(id: &str) -> bool {
    let l = id.to_lowercase();
    let Some(file) = l.rsplit('\\').next().filter(|_| l.contains('\\')) else {
        return false;
    };
    let Some(mid) = file.strip_prefix("unins").and_then(|f| f.strip_suffix(".exe")) else {
        return false;
    };
    mid.is_empty() || mid == "t" || mid == "tall" || mid.bytes().all(|b| b.is_ascii_digit())
}

/// id — путь ярлыка или AppUserModelID.
pub fn is_app(name: &str, id: &str) -> bool {
    if name.trim().is_empty() || id.trim().is_empty() || id.contains('"') {
        return false;
    }
    let l = id.to_lowercase();
    if ["http:", "https:", "mailto:"].iter().any(|p| l.starts_with(p)) {
        return false;
    }
    const DOC: [&str; 8] = [".url", ".htm", ".html", ".txt", ".chm", ".pdf", ".rtf", ".md"];
    if DOC.iter().any(|e| l.ends_with(e)) || is_remover(id) {
        return false;
    }
    // «!» без пути — приложение из Store: «Get Help» там настоящая программа
    (id.contains('!') && !id.contains('\\')) || !looks_not_app(name)
}

/// Ярлыки и AppsFolder без повторов по имени; ярлык важнее (в нём рабочая папка и параметры запуска).
pub fn merge(links: &[(String, String)], store: &[(String, String)], explorer: Option<&str>) -> Vec<Entry> {
    let mut good: HashMap<String, (String, String, Option<String>)> = HashMap::new();
    let mut bad = HashSet::new();
    for (name, id) in store {
        let key = norm(name);
        if !is_app(name, id) {
            bad.insert(key);
        } else {
            good.entry(key).or_insert_with(|| {
                let path = if id.contains("://") { id.clone() } else { format!("{APPS_PREFIX}{id}") };
                (name.trim().to_string(), path, Some(id.clone()))
            });
        }
    }
    // запись ведёт на страницу или справку — значит, и ярлык с этим именем не программа
    bad.retain(|k| !good.contains_key(k));
    let mut taken = HashSet::new();
    for (name, path) in links {
        let key = norm(name);
        if bad.contains(&key) || !is_app(name, path) || !taken.insert(key.clone()) {
            continue;
        }
        let id = good.get(&key).and_then(|g| g.2.clone());
        good.insert(key, (name.trim().to_string(), path.clone(), id));
    }
    let mut list: Vec<Entry> = good
        .into_values()
        .map(|(name, path, id)| {
            // «Настройки» Windows не путать с настройками самого Isle
            let settings = id.as_deref().is_some_and(|i| i.to_lowercase().contains("immersivecontrolpanel"));
            let shown = if settings { "Параметры Windows".to_string() } else { name };
            let names = names_for(&shown, &path, id.as_deref());
            Entry { name: shown, path, names }
        })
        .collect();
    // Проводника в «Пуске» может не быть, а искать его будут
    if let Some(ex) = explorer
        && !list.iter().any(|e| e.names.iter().any(|n| n == "проводник"))
    {
        list.push(Entry {
            name: "Проводник".into(),
            path: ex.into(),
            names: names_for("Проводник", ex, None),
        });
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.path.cmp(&b.path)));
    list
}

// ---------- поиск ----------

/// Части id или концы пути → под какими именами искать известные программы.
type Known = (&'static [&'static str], &'static [&'static str]);
const KNOWN: &[Known] = &[
    (&["windowscalculator", "\\calc.exe"], &["калькулятор", "calculator", "calc"]),
    (&["windowsnotepad", "\\notepad.exe"], &["блокнот", "notepad"]),
    (&["\\explorer.exe", "microsoft.windows.explorer"], &["проводник", "explorer", "file explorer"]),
    (
        &["immersivecontrolpanel"],
        &["параметры windows", "настройки windows", "settings", "windows settings"],
    ),
    (&["\\taskmgr.exe"], &["диспетчер задач", "task manager", "taskmgr"]),
    (
        &["microsoft.screensketch", "\\snippingtool.exe"],
        &["ножницы", "snipping tool", "snip & sketch"],
    ),
    (&["microsoft.windowscamera"], &["камера", "camera"]),
    (&["microsoft.windowsalarms"], &["часы", "clock", "будильник", "alarms & clock"]),
    (&["microsoft.windows.photos"], &["фото", "фотографии", "photos"]),
    (&["microsoft.windowsterminal"], &["терминал", "terminal", "windows terminal"]),
    (&["\\cmd.exe"], &["командная строка", "cmd", "command prompt"]),
    (&["microsoft.paint", "\\mspaint.exe"], &["paint", "паинт", "пейнт", "mspaint"]),
    (&["microsoft.windowsstore"], &["microsoft store", "магазин", "store"]),
    (&["microsoft.windows.controlpanel"], &["панель управления", "control panel"]),
    (&["\\regedit.exe"], &["редактор реестра", "regedit", "registry editor"]),
];

pub fn names_for(name: &str, path: &str, id: Option<&str>) -> Vec<String> {
    let n = norm(name);
    let lp = path.to_lowercase();
    let file = if lp.ends_with(".lnk") {
        Path::new(path).file_stem().map(|s| norm(&s.to_string_lossy()))
    } else {
        None
    };
    let lid = id.map(str::to_lowercase);
    for (ids, names) in KNOWN {
        let hit = names.contains(&n.as_str())
            || file.as_deref().is_some_and(|f| names.contains(&f))
            || ids.iter().any(|k| lid.as_deref().is_some_and(|i| i.contains(k)) || lp.ends_with(k));
        if hit {
            let mut v = vec![n.clone()];
            v.extend(names.iter().filter(|x| **x != n).map(|x| x.to_string()));
            return v;
        }
    }
    let mut v = vec![n];
    // удаление программы под её же именем не предлагаем
    if !["uninstall", "удалить", "деинстал"].iter().any(|w| v[0].contains(w)) {
        for (word, said) in SPOKEN {
            if whole(&v[0], word) >= 80 {
                v.extend(said.iter().map(|s| s.to_string()));
            }
        }
    }
    v
}

/// Как названия программ пишут по-русски: «телеграм», а в чужой раскладке — «ntktuhfv».
const SPOKEN: &[(&str, &[&str])] = &[
    ("telegram", &["телеграм", "телега"]),
    ("discord", &["дискорд"]),
    ("steam", &["стим"]),
    ("chrome", &["хром", "гугл хром"]),
    ("yandex", &["яндекс", "яндекс браузер"]),
    ("firefox", &["фаерфокс", "файрфокс"]),
    ("edge", &["эдж"]),
    ("opera", &["опера"]),
    ("obs studio", &["обс"]),
    ("spotify", &["спотифай"]),
    ("whatsapp", &["ватсап", "вотсап", "вацап"]),
    ("viber", &["вайбер"]),
    ("skype", &["скайп"]),
    ("zoom", &["зум"]),
    ("word", &["ворд"]),
    ("excel", &["эксель"]),
    ("powerpoint", &["поверпоинт", "презентация"]),
    ("outlook", &["аутлук", "почта"]),
    ("photoshop", &["фотошоп"]),
    ("figma", &["фигма"]),
    ("github", &["гитхаб"]),
    ("visual studio code", &["вс код", "вскод"]),
    ("epic games", &["эпик геймс"]),
    ("roblox", &["роблокс"]),
    ("minecraft", &["майнкрафт"]),
    ("blender", &["блендер"]),
];

/// Набрано не в той раскладке: сама строка похожа на кашу без гласных («ghbdtn»), а в другой — на слово.
pub fn slipped(q: &str) -> Option<String> {
    let share = |s: &str| {
        let letters = s.chars().filter(|c| c.is_alphabetic()).count().max(1);
        let vowels = s.to_lowercase().chars().filter(|c| "aeiouаеёиоуыэюя".contains(*c)).count();
        vowels as f32 / letters as f32
    };
    // «rtx 4090» — название, а не каша
    if q.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let o = switch_layout(q);
    (q.chars().filter(|c| !c.is_whitespace()).count() >= 4 && share(q) < 0.2 && share(&o) >= 0.3).then_some(o)
}

pub fn norm(s: &str) -> String {
    s.trim().to_lowercase().replace('ё', "е")
}

const EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./~QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>?@#$^&";
const RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю.ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ,\"№;:?";

/// «ghbdtn» → «привет» и обратно; направление — по большинству букв.
pub fn switch_layout(s: &str) -> String {
    let lat = s.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let cyr = s.chars().filter(|c| ('\u{400}'..='\u{4FF}').contains(c)).count();
    let (from, to) = if lat >= cyr { (EN, RU) } else { (RU, EN) };
    let to: Vec<char> = to.chars().collect();
    s.chars()
        .map(|c| from.chars().position(|f| f == c).and_then(|i| to.get(i).copied()).unwrap_or(c))
        .collect()
}

/// Запрос в другой раскладке («rfkmr» → «кальк»); None — переключать нечего.
pub fn other_layout(q: &str) -> Option<String> {
    let q = q.trim().to_lowercase();
    if q.chars().count() < 2 || !q.chars().any(char::is_alphabetic) {
        return None;
    }
    let r = norm(&switch_layout(&q));
    (r != norm(&q)).then_some(r)
}

/// q и other — уже нормализованные запросы (как набран и в другой раскладке). 0 — не подходит.
/// Псевдоним чуть слабее имени, чужая раскладка — чуть слабее набранного; для них годится только начало слова.
pub fn score(names: &[String], q: &str, other: Option<&str>) -> i32 {
    let mut best = one(&names[0], q);
    for n in &names[1..] {
        best = best.max(strong(n, q) - 5);
    }
    if let Some(o) = other {
        for (i, n) in names.iter().enumerate() {
            best = best.max(strong(n, o) - if i == 0 { 10 } else { 15 });
        }
        // опечатка или первые буквы слов в чужой раскладке; коротким запросам не верим
        if best == 0 && o.chars().count() >= 4 {
            best = (one(&names[0], o) - 5).max(0);
        }
    }
    best
}

fn strong(hay: &str, q: &str) -> i32 {
    let s = whole(hay, q);
    if s >= 80 { s } else { 0 }
}

/// Целиком, начало строки, начало слова, просто подстрока.
fn whole(hay: &str, q: &str) -> i32 {
    if q.is_empty() {
        return 0;
    }
    let Some(first) = hay.find(q) else { return 0 };
    if first == 0 {
        return if hay.len() == q.len() { 120 } else { 100 };
    }
    let mut i = first;
    loop {
        if hay[..i].chars().next_back().is_some_and(|c| !c.is_alphanumeric()) {
            return 80;
        }
        let next = i + hay[i..].chars().next().map_or(1, char::len_utf8);
        match hay[next..].find(q) {
            Some(j) => i = next + j,
            None => return 60,
        }
    }
}

fn one(hay: &str, q: &str) -> i32 {
    if q.is_empty() {
        return 1;
    }
    let s = whole(hay, q);
    let qlen = q.chars().count();
    if s > 0 || qlen < 2 {
        return s;
    }
    let ws = words(hay);
    let parts = words(q);
    if parts.is_empty() || !q.chars().any(char::is_alphabetic) {
        return 0; // «2+2*3» — не «PyCharm 2025.3.3»
    }
    if parts.len() > 1 {
        return if parts.iter().all(|p| ws.iter().any(|w| w.starts_with(p.as_str()))) {
            70
        } else {
            0
        }; // «code studio»
    }
    if ws.len() > 1 && qlen <= ws.len() && q.chars().zip(&ws).all(|(c, w)| w.starts_with(c)) {
        return 50; // «vsc» — первые буквы слов
    }
    if qlen >= 4 && ws.iter().any(|w| near(w, q)) { 25 } else { 0 }
}

/// Пропущена буква-другая внутри одного слова («клькулятор»); разбросанные по имени буквы не считаются.
fn near(word: &str, q: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    let q: Vec<char> = q.chars().collect();
    if w.first() != q.first() {
        return false;
    }
    let (mut p, mut i) = (0, 0);
    while i < w.len() && p < q.len() {
        if w[i] == q[p] {
            p += 1;
        }
        i += 1;
    }
    p == q.len() && i <= q.len() + 2
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Добавка к оценке за частоту и недавность запусков: до 15 баллов, чтобы не перебить разницу между классами совпадений.
/// Время — тики .NET (UTC), как в settings.json C#-версии.
pub fn boost(count: i32, last_ticks: i64, now_ticks: i64) -> i32 {
    if count <= 0 {
        return 0;
    }
    let mut b = (((count + 1) as f64).log2() * 2.5).min(8.0);
    let hours = (now_ticks - last_ticks) as f64 / 36_000_000_000.0;
    b += if hours < 24.0 {
        7.0
    } else if hours < 24.0 * 7.0 {
        4.0
    } else if hours < 24.0 * 30.0 {
        2.0
    } else {
        0.0
    };
    b.min(15.0) as i32
}

/// Порядок для пустого запроса: частота и недавность вместе.
pub fn frecency(count: i32, last_ticks: i64, now_ticks: i64) -> i32 {
    if count <= 0 {
        0
    } else {
        boost(count, last_ticks, now_ticks) * 100 + count.min(99)
    }
}

/// Сейчас в тиках .NET (100 нс от 0001-01-01, UTC).
pub fn now_ticks() -> i64 {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() / 100);
    621_355_968_000_000_000 + unix as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: &str, q: &str) -> i32 {
        let names = names_for(n, "C:\\x.lnk", None);
        let q = norm(q);
        let o = other_layout(&q);
        score(&names, &q, o.as_deref())
    }

    #[test]
    fn раскладка() {
        assert_eq!(switch_layout("ghbdtn"), "привет");
        assert_eq!(switch_layout("руддщ"), "hello");
        assert_eq!(slipped("ghbdtn vbh").as_deref(), Some("привет мир"));
        assert_eq!(slipped("пщщпду").as_deref(), Some("google"));
        for ok in ["привет", "google", "html", "погода завтра", "github", "встреча", "rtx 4090", "gtx 1080", "rtx"] {
            assert_eq!(slipped(ok), None, "{ok}");
        }
        assert_eq!(other_layout("rfkmr").as_deref(), Some("кальк"));
        assert_eq!(other_layout("a"), None);
    }

    #[test]
    fn оценки() {
        assert_eq!(s("Telegram", "telegram"), 120);
        assert_eq!(s("Telegram", "tele"), 100);
        assert_eq!(s("Visual Studio Code", "studio"), 80);
        assert_eq!(s("Visual Studio Code", "vsc"), 50);
        assert_eq!(s("Visual Studio Code", "code vis"), 70);
        assert_eq!(s("Калькулятор", "клькулятор"), 25);
        assert!(s("Калькулятор", "rfkmr") >= 80); // забытая раскладка
        assert!(s("Telegram", "ntktuhfv") >= 80 && s("Telegram Desktop", "телега") >= 80);
        assert!(s("Google Chrome", "[hjv") >= 80 && s("Discord", "вшысщкв") >= 80);
        assert!(s("Калькулятор", "rkmrekznjh") > 0); // и раскладка, и опечатка
        assert_eq!(s("Uninstall Telegram", "телеграм"), 0);
        assert!(s("Калькулятор", "calc") > 0); // псевдоним
        assert_eq!(s("PyCharm 2025.3.3", "2+2*3"), 0);
        assert_eq!(s("Ёлка", "елка"), 120);
    }

    #[test]
    fn не_программы() {
        assert!(!is_app("Uninstall Foo", "C:\\a\\Uninstall Foo.lnk"));
        assert!(!is_app("Foo", "C:\\Foo\\unins000.exe"));
        assert!(!is_app("Сайт", "https://example.com"));
        assert!(!is_app("Foo Help", "C:\\a\\Foo Help.lnk"));
        assert!(is_app("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App"));
        assert!(is_app("Helper Tool", "C:\\a\\Helper Tool.lnk"));
    }

    #[test]
    fn слияние() {
        let links = vec![("Calculator".to_string(), "C:\\s\\Calculator.lnk".to_string())];
        let store = vec![
            ("Calculator".to_string(), "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_string()),
            (
                "Settings".to_string(),
                "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".to_string(),
            ),
        ];
        let l = merge(&links, &store, Some("C:\\Windows\\explorer.exe"));
        assert_eq!(l.len(), 3);
        let calc = l.iter().find(|e| e.name == "Calculator").unwrap();
        assert_eq!(calc.path, "C:\\s\\Calculator.lnk");
        assert!(calc.names.contains(&"калькулятор".to_string()));
        assert!(l.iter().any(|e| e.name == "Параметры Windows"));
        assert!(l.iter().any(|e| e.name == "Проводник"));
    }

    #[test]
    fn частота() {
        let now = now_ticks();
        assert_eq!(boost(0, now, now), 0);
        assert!(boost(1, now, now) > boost(1, now - 36_000_000_000 * 24 * 40, now));
        assert!(boost(100, now, now) <= 15);
    }
}
