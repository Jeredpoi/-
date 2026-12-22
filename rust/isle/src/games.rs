//! Список игр этого ПК: библиотеки магазинов, список Windows (Game Bar) и добавленное вручную. Как `GameLibrary` в C#.
//! Ищет в фоне и только в файлах и реестре магазинов; найденное живёт до следующего запуска, а выключатели и
//! добавленное вручную — в настройках (`DisabledGames`, `ManualGames`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::{journal, watch};
use serde_json::{Map, Value, json};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Что нашёл поиск. `folder` — с «\» на конце.
#[derive(Clone, Default, Debug, PartialEq)]
struct Found {
    key: String,
    name: String,
    source: &'static str,
    folder: String,
    exe: String,
    /// не игра (Proton, SDK…)
    hidden: bool,
}

/// Строка списка.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Game {
    pub key: String,
    pub name: String,
    pub source: &'static str,
    pub manual: bool,
    pub enabled: bool,
    /// дальше — строчными, для сверки с процессом
    folder: String,
    exe: String,
    process: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Unknown,
    Disabled,
    Manual,
    Found,
}

static FOUND: Mutex<Vec<Found>> = Mutex::new(Vec::new());
static LIST: RwLock<Option<Arc<Vec<Game>>>> = RwLock::new(None);
static SCANNING: AtomicBool = AtomicBool::new(false);
static SCANNED: AtomicBool = AtomicBool::new(false);
/// меняется вместе со списком
static VERSION: AtomicU32 = AtomicU32::new(0);

pub fn version() -> u32 {
    VERSION.load(Relaxed)
}

/// Ещё ищем (или ни разу не искали).
pub fn searching() -> bool {
    SCANNING.load(Relaxed) || !SCANNED.load(Relaxed)
}

pub fn list() -> Arc<Vec<Game>> {
    LIST.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Собрать список заново под настройки.
pub fn apply(m: &Map<String, Value>) {
    let new = build(&FOUND.lock().unwrap_or_else(|e| e.into_inner()), m);
    if *list() == new && VERSION.load(Relaxed) > 0 {
        return;
    }
    *LIST.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(new));
    VERSION.fetch_add(1, Relaxed);
}

/// Искать в фоне; уже ищем — второй раз не начинаем.
pub fn scan(delay: Duration) {
    if SCANNING.swap(true, Relaxed) {
        return;
    }
    VERSION.fetch_add(1, Relaxed);
    let run = move || {
        std::thread::sleep(delay);
        let t = Instant::now();
        let mut all = merge(sources());
        for g in &mut all {
            if !g.folder.is_empty() && !Path::new(&g.exe).is_file() {
                g.exe = main_exe(&g.folder, &g.name).unwrap_or_default();
            }
        }
        // из магазинов ставят и программы (Blender, OBS)
        all.retain(|g| g.exe.is_empty() || !watch::not_game(&process_name(&g.exe)));
        journal::info("games", &format!("найдено игр: {} за {} мс", all.len(), t.elapsed().as_millis()));
        *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = all;
        SCANNED.store(true, Relaxed);
        SCANNING.store(false, Relaxed);
        apply(&crate::settings::load().rest);
        VERSION.fetch_add(1, Relaxed);
    };
    if std::thread::Builder::new().name("isle-games".into()).spawn(run).is_err() {
        SCANNING.store(false, Relaxed);
    }
}

/// Слово пользователя о процессе: выключенная важнее добавленной вручную, а та — найденной.
/// `path` и `process` — строчными; пути может не быть (античит, права) — тогда сверяется имя.
pub fn verdict(path: &str, process: &str) -> Verdict {
    judge(&list(), path, process)
}

fn judge(games: &[Game], path: &str, process: &str) -> Verdict {
    let mut best = Verdict::Unknown;
    for g in games.iter().filter(|g| g.matches(path, process)) {
        if !g.enabled {
            return Verdict::Disabled;
        }
        if g.manual {
            best = Verdict::Manual;
        } else if best == Verdict::Unknown {
            best = Verdict::Found;
        }
    }
    best
}

impl Game {
    fn matches(&self, path: &str, process: &str) -> bool {
        if !self.process.is_empty() && self.process == process {
            return true;
        }
        if path.is_empty() {
            return !self.exe.is_empty() && !process.is_empty() && process_name(&self.exe) == process;
        }
        !self.folder.is_empty() && path.starts_with(&self.folder) || path == self.exe
    }
}

fn build(found: &[Found], m: &Map<String, Value>) -> Vec<Game> {
    let array = |k: &str| m.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let off: HashSet<String> = array("DisabledGames").iter().filter_map(|v| Some(v.as_str()?.to_lowercase())).collect();
    let mut keys = HashSet::new();
    let mut own = HashSet::new();
    let mut out = Vec::new();
    for g in &array("ManualGames") {
        let text = |k: &str| g[k].as_str().unwrap_or_default().trim().to_string();
        let Some(key) = manual_key(g) else { continue };
        if !keys.insert(key.clone()) {
            continue;
        }
        let (exe, process) = (text("Path"), process_name(&text("ProcessName")));
        own.insert(exe.to_lowercase());
        let name = [text("Name"), process.clone(), process_name(&exe)].into_iter().find(|n| !n.is_empty());
        out.push(Game {
            enabled: !off.contains(&key),
            key,
            name: name.unwrap_or_default(),
            source: "Добавлено вручную",
            manual: true,
            folder: String::new(),
            exe: exe.to_lowercase(),
            process: process.to_lowercase(),
        });
    }
    for f in found {
        // Windows запомнила ту же игру, что добавлена вручную
        if f.folder.is_empty() && own.contains(&f.exe.to_lowercase()) || !keys.insert(f.key.to_lowercase()) {
            continue;
        }
        out.push(Game {
            enabled: !off.contains(&f.key.to_lowercase()),
            key: f.key.clone(),
            name: f.name.clone(),
            source: f.source,
            manual: false,
            folder: f.folder.to_lowercase(),
            exe: f.exe.to_lowercase(),
            process: String::new(),
        });
    }
    out.sort_by_key(|g| (!g.manual, g.name.to_lowercase()));
    out
}

// ---------- правки настроек ----------

fn manual_key(g: &Value) -> Option<String> {
    let p = process_name(g["ProcessName"].as_str().unwrap_or_default());
    if !p.is_empty() {
        return Some(format!("proc:{}", p.to_lowercase()));
    }
    let path = g["Path"].as_str().unwrap_or_default().trim();
    (!path.is_empty()).then(|| format!("exe:{}", path.to_lowercase()))
}

fn keep(m: &mut Map<String, Value>, list: &str, f: impl Fn(&Value) -> bool) {
    if let Some(Value::Array(a)) = m.get_mut(list) {
        a.retain(f);
    }
}

fn push(m: &mut Map<String, Value>, list: &str, v: Value) {
    match m.get_mut(list) {
        Some(Value::Array(a)) => a.push(v),
        _ => {
            m.insert(list.into(), json!([v]));
        }
    }
}

fn is(v: &Value, key: &str) -> bool {
    v.as_str().is_some_and(|k| k.to_lowercase() == key.to_lowercase())
}

pub fn set_enabled(m: &mut Map<String, Value>, key: &str, on: bool) {
    keep(m, "DisabledGames", |v| !is(v, key));
    if !on {
        push(m, "DisabledGames", json!(key));
    }
}

pub fn remove(m: &mut Map<String, Value>, key: &str) {
    keep(m, "ManualGames", |g| manual_key(g).as_deref() != Some(key));
    keep(m, "DisabledGames", |v| !is(v, key));
}

/// Добавить вручную: файл или имя процесса. `false` — уже есть в списке (и теперь включена).
pub fn add(m: &mut Map<String, Value>, name: &str, path: &str, process: &str) -> bool {
    let g = json!({"Name": name, "Path": path, "ProcessName": process});
    let Some(key) = manual_key(&g) else { return false };
    let proc = process_name(if process.is_empty() { path } else { process }).to_lowercase();
    let low = path.to_lowercase();
    let mut exists = false;
    for s in list().iter().filter(|s| s.key == key || s.matches(&low, &proc)) {
        // добавляют, чтобы нагрузка показывалась, — прежнее «выключено» снимаем
        keep(m, "DisabledGames", |v| !is(v, &s.key));
        // без пути совпало только имя файла (game.exe бывает у многих) — это ещё не та же игра
        exists |= s.key == key || !path.is_empty() && (s.manual || !watch::not_game(&proc));
    }
    keep(m, "DisabledGames", |v| !is(v, &key));
    if !exists {
        push(m, "ManualGames", g);
    }
    !exists
}

// ---------- имена и пути ----------

/// «C:\…\Game.exe» → «Game».
pub fn process_name(path: &str) -> String {
    let n = path.trim().trim_matches('"').trim();
    let n = n.rsplit(['\\', '/']).next().unwrap_or("");
    let cut = n.len().checked_sub(4).filter(|&i| n.get(i..).is_some_and(|e| e.eq_ignore_ascii_case(".exe")));
    n[..cut.unwrap_or(n.len())].trim().to_string()
}

/// Название программы из свойств файла; у движков там бывает своё — тогда имя файла.
pub fn nice_name(exe: &str) -> String {
    const ENGINES: [&str; 11] = [
        "bootstrap",
        "jdk",
        "jre",
        "zulu",
        "unreal",
        "unity",
        "electron",
        "windows",
        "java",
        "setup",
        "launcher",
    ];
    let own = crate::running::product(exe).filter(|n| {
        let words = n.to_lowercase();
        n.chars().count() <= 80 && words != "game" && !words.split(|c: char| !c.is_alphanumeric()).any(|w| ENGINES.contains(&w))
    });
    own.unwrap_or_else(|| {
        let n = process_name(exe);
        let low = n.to_ascii_lowercase();
        let cut = ["win64", "win32", "wingdk"].iter().find_map(|p| low.rfind(&format!("-{p}-shipping")));
        n[..cut.unwrap_or(n.len())].to_string()
    })
}

/// Папка игры с «\» на конце. Битый или слишком общий путь (диск, Program Files) не годится: «игрой» стало бы всё подряд.
fn folder(path: &str) -> Option<String> {
    let p = path.trim().trim_matches('"').replace('/', "\\");
    let p = p.trim_end_matches('\\');
    let b = p.as_bytes();
    if b.len() < 4 || !b[0].is_ascii_alphabetic() || &b[1..3] != b":\\" || p.split('\\').any(|s| s == ".." || s == ".") {
        return None;
    }
    let full = format!("{p}\\");
    let low = full.to_lowercase();
    let common = |v: &str| std::env::var(v).is_ok_and(|d| format!("{}\\", d.trim_end_matches('\\')).to_lowercase().starts_with(&low));
    let vars = [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "SystemRoot",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
    ];
    (!vars.iter().any(|v| common(v))).then_some(full)
}

fn existing(path: &str) -> Option<String> {
    folder(path).filter(|f| Path::new(f).is_dir())
}

fn last_dir(folder: &str) -> &str {
    folder.trim_end_matches('\\').rsplit('\\').next().unwrap_or("")
}

fn name_or(name: Option<String>, folder: &str) -> String {
    name.map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| last_dir(folder).into())
}

/// Повторы — одна запись: та же папка, тот же файл, файл внутри уже найденной папки. Прав тот, кто нашёл раньше.
fn merge(all: Vec<Found>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let low = |s: &str| s.to_lowercase();
    let (with, without): (Vec<_>, Vec<_>) = all.into_iter().partition(|g| !g.folder.is_empty());
    for g in with.into_iter().chain(without) {
        let same = out.iter_mut().find(|r| {
            if !g.folder.is_empty() {
                low(&r.folder) == low(&g.folder)
            } else {
                !r.folder.is_empty() && low(&g.exe).starts_with(&low(&r.folder)) || low(&r.exe) == low(&g.exe)
            }
        });
        match same {
            None => out.push(g),
            // Windows видела, какой файл запускали, — он и есть главный
            Some(r) if r.exe.is_empty() => r.exe = g.exe,
            _ => {}
        }
    }
    out.retain(|g| !g.hidden);
    out
}

/// Не сама игра: удаление, установка, отчёты о сбоях, античит. «Crash» целиком не отсекаем — так зовут и игры.
fn service(exe: &str) -> bool {
    let n = process_name(exe).to_lowercase();
    let starts = [
        "unins",
        "dxsetup",
        "dxweb",
        "setup",
        "install",
        "eac",
        "beservice",
        "belauncher",
        "cleanup",
        "dotnet",
        "ndp",
        "7z",
        "python",
    ];
    let has = [
        "uninst",
        "crashhandler",
        "crashreport",
        "crashpad",
        "crashdump",
        "crashsender",
        "crashupload",
        "crashmonitor",
        "crashservice",
        "crashclient",
        "redist",
        "installer",
        "easyanticheat",
        "battleye",
        "subprocess",
        "bugreport",
        "prereq",
        "touchup",
        "ffmpeg",
    ];
    n == "crash"
        || starts.iter().any(|s| n.starts_with(s))
        || has.iter().any(|s| n.contains(s))
        || n.ends_with("setup")
        || n.trim_end_matches(|c: char| c.is_ascii_digit()).ends_with("helper")
}

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Насколько файл похож на саму игру.
fn score(file: &str, depth: i64, game: &str, dir: &str) -> i64 {
    let n = plain(&process_name(file));
    let mut s = -depth * 5;
    if n == game || n == dir {
        s += 60;
    } else if n.len() > 2 && (game.contains(&n) || dir.contains(&n)) || game.len() > 2 && n.contains(game) {
        s += 35;
    }
    if n.ends_with("shipping") {
        s += 30;
    }
    if n.contains("launcher") {
        s -= 30;
    }
    if n.contains("server") || n.contains("editor") {
        s -= 20;
    }
    s
}

/// Главный .exe игры. Вглубь — не больше трёх папок и 300 папок всего.
fn main_exe(folder: &str, name: &str) -> Option<String> {
    let (game, dir) = (plain(name), plain(last_dir(folder)));
    let mut best: Option<((i64, u64), PathBuf)> = None;
    let mut queue = std::collections::VecDeque::from([(PathBuf::from(folder), 0)]);
    for _ in 0..300 {
        let Some((d, depth)) = queue.pop_front() else { break };
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                let l = n.to_lowercase();
                let skip = ["redist", "easyanticheat", "battleye"].iter().any(|s| l.contains(s))
                    || ["directx", "__installer", "prereq", "dotnet"].iter().any(|s| l.starts_with(s))
                    || l == "support";
                if depth < 3 && !skip {
                    queue.push_back((e.path(), depth + 1));
                }
            } else if n.to_lowercase().ends_with(".exe") && !service(&n) {
                // при равенстве — больший файл
                let s = (score(&n, depth, &game, &dir), e.metadata().map_or(0, |m| m.len()));
                if best.as_ref().is_none_or(|b| s > b.0) {
                    best = Some((s, e.path()));
                }
            }
        }
    }
    best.map(|b| b.1.to_string_lossy().into_owned())
}

// ---------- магазины ----------

fn sources() -> Vec<Found> {
    let mut v = steam();
    for f in [epic, gog, ubisoft, riot, xbox, uninstall, game_bar] {
        v.extend(f());
    }
    v
}

fn files(dir: &Path, end: &str) -> Vec<PathBuf> {
    let ok = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(end));
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(ok).collect()
}

fn read(p: &Path) -> String {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string())
        .unwrap_or_default()
}

fn program_data() -> PathBuf {
    std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_default()
}

/// Из Steam ставят и программы, и служебное.
fn steam_tool(id: &str, name: &str) -> bool {
    let n = name.to_lowercase();
    let starts = [
        "steamworks",
        "steam linux runtime",
        "wallpaper engine",
        "soundpad",
        "lossless scaling",
        "steamvr",
        "obs studio",
        "krita",
        "godot engine",
        "borderless gaming",
        "driver booster",
    ];
    let proton = n.strip_prefix("proton").is_some_and(|r| {
        let r = r.trim_start();
        r.is_empty()
            || r.starts_with(|c: char| c.is_ascii_digit())
            || ["experimental", "hotfix", "easyanticheat", "battleye", "next"].iter().any(|w| r.starts_with(w))
    });
    id == "228980"
        || proton
        || starts.iter().any(|s| n.starts_with(s))
        || matches!(n.as_str(), "blender" | "aseprite")
        || n.contains("dedicated server")
        || n.split(|c: char| !c.is_alphanumeric()).any(|w| w == "sdk")
}

fn steam_game(acf: &str, apps: &Path) -> Option<Found> {
    let one = |k: &str| crate::downloads::vdf(acf, k).next().unwrap_or("").trim().to_string();
    let (id, name, dir) = (one("appid"), one("name"), one("installdir"));
    // пустая или «..» папка дала бы всю библиотеку
    if id.is_empty() || dir.trim_matches(['.', ' ']).is_empty() || dir.contains(['\\', '/', ':', '*', '?', '<', '>', '|']) {
        return None;
    }
    let folder = folder(&format!("{}\\common\\{dir}", apps.to_string_lossy().trim_end_matches('\\')))?;
    let name = if name.is_empty() { dir } else { name };
    Some(Found {
        key: format!("steam:{id}"),
        hidden: steam_tool(&id, &name),
        name,
        source: "Steam",
        folder,
        exe: String::new(),
    })
}

fn steam() -> Vec<Found> {
    let Some(root) = crate::downloads::steam_root() else { return Vec::new() };
    let mut out = Vec::new();
    for lib in crate::downloads::libraries(&root) {
        let apps = lib.join("steamapps");
        for f in files(&apps, ".acf") {
            out.extend(steam_game(&read(&f), &apps).filter(|g| Path::new(&g.folder).is_dir()));
        }
    }
    out
}

/// Запись Epic (*.item). `None` — битая, дополнение, движок, программа или недокачанная.
fn epic_game(text: &str) -> Option<Found> {
    let v: Value = serde_json::from_str(text).ok()?;
    let get = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let (app, main, exe) = (get("AppName"), get("MainGameAppName"), get("LaunchExecutable"));
    let folder = folder(&get("InstallLocation"))?;
    if exe.is_empty() || !main.is_empty() && !app.is_empty() && !main.eq_ignore_ascii_case(&app) || v["bIsIncompleteInstall"] == true {
        return None;
    }
    let cats: Vec<String> = v["AppCategories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some(c.as_str()?.to_lowercase()))
        .collect();
    if !cats.is_empty() && (!cats.iter().any(|c| c == "games") || cats.iter().any(|c| c.starts_with("addons"))) {
        return None;
    }
    Some(Found {
        key: format!("epic:{}", if app.is_empty() { folder.to_lowercase() } else { app }),
        name: name_or(Some(get("DisplayName")), &folder),
        source: "Epic Games",
        exe: format!("{folder}{}", exe.replace('/', "\\").trim_start_matches('\\')),
        folder,
        hidden: false,
    })
}

fn epic() -> Vec<Found> {
    let dir = program_data().join(r"Epic\EpicGamesLauncher\Data\Manifests");
    let game = |f: PathBuf| epic_game(&read(&f)).filter(|g| Path::new(&g.folder).is_dir());
    files(&dir, ".item").into_iter().filter_map(game).collect()
}

fn gog() -> Vec<Found> {
    let mut out = Vec::new();
    each_key(HKEY_LOCAL_MACHINE, r"SOFTWARE\GOG.com\Games", KEY_WOW64_32KEY, |id, k| {
        if value(k, "dependsOn").is_some_and(|d| !d.trim().is_empty()) {
            return; // дополнение
        }
        let Some(folder) = value(k, "path").and_then(|p| existing(&p)) else { return };
        out.push(Found {
            key: format!("gog:{id}"),
            name: name_or(value(k, "gameName"), &folder),
            source: "GOG",
            folder,
            exe: value(k, "exe").unwrap_or_default(),
            hidden: false,
        });
    });
    out
}

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

fn ubisoft() -> Vec<Found> {
    let mut names = std::collections::HashMap::new();
    each_key(HKEY_LOCAL_MACHINE, UNINSTALL, KEY_WOW64_32KEY, |id, k| {
        if let (Some(id), Some(n)) = (id.strip_prefix("Uplay Install "), value(k, "DisplayName")) {
            names.insert(id.to_string(), n);
        }
    });
    let mut out = Vec::new();
    each_key(HKEY_LOCAL_MACHINE, r"SOFTWARE\Ubisoft\Launcher\Installs", KEY_WOW64_32KEY, |id, k| {
        let Some(folder) = value(k, "InstallDir").and_then(|p| existing(&p)) else {
            return;
        };
        out.push(Found {
            key: format!("ubisoft:{id}"),
            name: name_or(names.remove(id), &folder),
            source: "Ubisoft",
            folder,
            ..Default::default()
        });
    });
    out
}

/// Battle.net, EA и Rockstar видно только в списке установленных программ.
fn uninstall() -> Vec<Found> {
    let mut out = Vec::new();
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        each_key(HKEY_LOCAL_MACHINE, UNINSTALL, view, |id, k| {
            let by = value(k, "Publisher").unwrap_or_default().to_lowercase();
            let source = if by.contains("blizzard") || by.contains("activision") {
                "Battle.net"
            } else if by.contains("electronic arts") {
                "EA"
            } else if by.contains("rockstar") {
                "Rockstar"
            } else {
                return;
            };
            let name = value(k, "DisplayName").unwrap_or_default().trim().to_string();
            let low = name.to_lowercase();
            // сами магазины и их части — не игры
            let store = ["launcher", "social club", " sdk", "anticheat", "anti-cheat"].iter().any(|s| low.contains(s))
                || ["battle.net", "ea app", "ea desktop"].iter().any(|s| low.starts_with(s))
                || low == "origin";
            if name.is_empty() || store {
                return;
            }
            if let Some(folder) = value(k, "InstallLocation").and_then(|p| existing(&p)) {
                out.push(Found {
                    key: format!("reg:{id}"),
                    name,
                    source,
                    folder,
                    ..Default::default()
                });
            }
        });
    }
    out
}

/// Значение строки верхнего уровня из YAML настроек Riot (полный разбор не нужен).
fn yaml(text: &str, key: &str) -> Option<String> {
    let v = text.lines().find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix(':'))?.trim();
    let v = if let Some(q) = v.strip_prefix('"') {
        q.split('"').next()?.replace("\\\\", "\\")
    } else if let Some(q) = v.strip_prefix('\'') {
        q.split('\'').next()?.into()
    } else {
        v.split('#').next()?.trim().into()
    };
    (!v.trim().is_empty()).then_some(v)
}

fn riot_game(text: &str, product: &str) -> Option<Found> {
    let folder = folder(&yaml(text, "product_install_full_path")?)?;
    let product = product.to_lowercase();
    if product.starts_with("riot_client") || folder.to_lowercase().ends_with(r"\riot client\") {
        return None;
    }
    let short = yaml(text, "shortcut_name").map(|n| n.strip_suffix(".lnk").unwrap_or(&n).to_string());
    // «C:\Riot Games\VALORANT\live» — название в папке выше
    let up = folder
        .to_lowercase()
        .ends_with(r"\live\")
        .then(|| last_dir(&folder[..folder.len() - 5]).to_string());
    Some(Found {
        key: format!("riot:{product}"),
        name: name_or(short.or(up), &folder),
        source: "Riot",
        folder,
        ..Default::default()
    })
}

fn riot() -> Vec<Found> {
    let mut out = Vec::new();
    for d in std::fs::read_dir(program_data().join(r"Riot Games\Metadata")).into_iter().flatten().flatten() {
        let product = d.file_name().to_string_lossy().into_owned();
        for f in files(&d.path(), ".product_settings.yaml") {
            out.extend(riot_game(&read(&f), &product).filter(|g| Path::new(&g.folder).is_dir()));
        }
    }
    out
}

fn xbox() -> Vec<Found> {
    const FIXED: u32 = 3; // DRIVE_FIXED
    let mut out = Vec::new();
    for l in b'A'..=b'Z' {
        let disk = format!("{}:\\", l as char);
        if unsafe { GetDriveTypeW(&HSTRING::from(&*disk)) } != FIXED {
            continue;
        }
        for d in std::fs::read_dir(format!("{disk}XboxGames")).into_iter().flatten().flatten() {
            let name = d.file_name().to_string_lossy().into_owned();
            // у игр внутри всегда есть Content; GameSave — папка сохранений
            if !name.eq_ignore_ascii_case("GameSave") && d.path().join("Content").is_dir() {
                out.push(Found {
                    key: format!("xbox:{}", name.to_lowercase()),
                    folder: format!("{disk}XboxGames\\{name}\\"),
                    name,
                    source: "Xbox",
                    ..Default::default()
                });
            }
        }
    }
    out
}

/// Игры, которые узнала сама Windows.
fn game_bar() -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    each_key(HKEY_CURRENT_USER, r"System\GameConfigStore\Children", REG_SAM_FLAGS(0), |_, k| {
        let Some(exe) = value(k, "MatchedExeFullPath").filter(|e| Path::new(e).is_file()) else {
            return;
        };
        let key = format!("win:{}", exe.to_lowercase());
        if service(&exe) || watch::not_game(&process_name(&exe)) || out.iter().any(|g| g.key == key) {
            return;
        }
        out.push(Found {
            key,
            name: nice_name(&exe),
            source: "Windows",
            exe,
            ..Default::default()
        });
    });
    out
}

/// Обойти подразделы реестра; нет раздела — тихо ничего.
fn each_key(root: HKEY, path: &str, view: REG_SAM_FLAGS, mut f: impl FnMut(&str, HKEY)) {
    unsafe {
        let mut top = HKEY::default();
        if RegOpenKeyExW(root, &HSTRING::from(path), None, KEY_READ | view, &mut top) != ERROR_SUCCESS {
            return;
        }
        for i in 0.. {
            let mut buf = [0u16; 256];
            let mut n = buf.len() as u32;
            if RegEnumKeyExW(top, i, Some(PWSTR(buf.as_mut_ptr())), &mut n, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let id = String::from_utf16_lossy(&buf[..n as usize]);
            let mut k = HKEY::default();
            if RegOpenKeyExW(top, &HSTRING::from(&*id), None, KEY_READ | view, &mut k) == ERROR_SUCCESS {
                f(&id, k);
                let _ = RegCloseKey(k);
            }
        }
        let _ = RegCloseKey(top);
    }
}

fn value(k: HKEY, name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut n = size_of_val(&buf) as u32;
    let to = Some(buf.as_mut_ptr().cast());
    let r = unsafe { RegGetValueW(k, PCWSTR::null(), &HSTRING::from(name), RRF_RT_REG_SZ, None, to, Some(&mut n)) };
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    (r == ERROR_SUCCESS && len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
}

/// Вымышленный список для снимков.
#[cfg(test)]
pub fn fake() {
    let g = |key: &str, name: &str, source, folder: &str| Found {
        key: key.into(),
        name: name.into(),
        source,
        folder: folder.into(),
        ..Default::default()
    };
    *FOUND.lock().unwrap() = vec![
        g("steam:570", "Dota 2", "Steam", r"D:\steamapps\common\dota 2 beta\"),
        g("steam:1245620", "ELDEN RING", "Steam", r"D:\steamapps\common\ELDEN RING\"),
        g("epic:Sugar", "Rocket League", "Epic Games", r"D:\Epic\rocketleague\"),
        g("riot:valorant.live", "VALORANT", "Riot", r"C:\Riot Games\VALORANT\live\"),
        g("xbox:minecraft", "Minecraft for Windows", "Xbox", r"C:\XboxGames\Minecraft\"),
    ];
    SCANNED.store(true, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn имена_и_папки() {
        assert_eq!(process_name(r#" "C:\Игры\Game.EXE" "#), "Game");
        assert_eq!(process_name("игра"), "игра");
        assert_eq!(folder("D:/Games/Foo/"), Some(r"D:\Games\Foo\".into()));
        assert_eq!((folder("D:\\"), folder(r"C:\a\..\b"), folder("Foo")), (None, None, None));
        assert!(service("UnityCrashHandler64.exe") && service("vc_redist.x64.exe") && service("CefHelper2.exe"));
        assert!(!service("CrashBandicoot.exe") && !service("eldenring.exe"));
        assert!(score("Foo-Win64-Shipping.exe", 2, "foo", "foo") > score("FooLauncher.exe", 0, "foo", "foo"));
    }

    #[test]
    fn записи_магазинов() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"570\"\n\t\"name\"\t\t\"Dota 2\"\n\t\"installdir\"\t\t\"dota 2 beta\"\n}";
        let g = steam_game(acf, Path::new(r"D:\Steam\steamapps")).unwrap();
        assert_eq!(
            (g.key.as_str(), g.folder.as_str(), g.hidden),
            ("steam:570", r"D:\Steam\steamapps\common\dota 2 beta\", false)
        );
        assert!(steam_game(&acf.replace("dota 2 beta", ".."), Path::new(r"D:\S")).is_none());
        assert!(steam_tool("1", "Proton 9.0") && steam_tool("1", "Source SDK Base") && !steam_tool("1", "Protonovus"));

        let item = r#"{"AppName":"Sugar","MainGameAppName":"Sugar","DisplayName":"Rocket League","InstallLocation":"D:\\Epic\\rl",
            "LaunchExecutable":"Bin/RL.exe","AppCategories":["public","games"]}"#;
        assert_eq!(epic_game(item).unwrap().exe, r"D:\Epic\rl\Bin\RL.exe");
        assert!(epic_game(&item.replace("\"games\"", "\"engines\"")).is_none());

        let y = "locale: ru\nproduct_install_full_path: \"C:/Riot Games/VALORANT/live\"\nshortcut_name: \"VALORANT.lnk\"\n";
        assert_eq!(riot_game(y, "valorant.live").unwrap().name, "VALORANT");
        assert_eq!(riot_game(&y.replace("shortcut_name", "x"), "valorant.live").unwrap().name, "VALORANT");
    }

    #[test]
    fn слово_пользователя() {
        let f = |key: &str, folder: &str, exe: &str| Found {
            key: key.into(),
            name: key.into(),
            folder: folder.into(),
            exe: exe.into(),
            ..Default::default()
        };
        let found = merge(vec![
            f("win:x", "", r"D:\G\Foo\foo.exe"),
            f("steam:1", r"D:\G\Foo\", ""),
            f("steam:2", r"D:\G\Bar\", ""),
        ]);
        assert_eq!((found.len(), found[0].exe.as_str()), (2, r"D:\G\Foo\foo.exe"));
        let mut m = Map::new();
        set_enabled(&mut m, "steam:2", false);
        push(&mut m, "ManualGames", json!({"Name": "Мой", "Path": "", "ProcessName": "Quake.exe"}));
        let l = build(&found, &m);
        assert!(l[0].manual && l[0].key == "proc:quake");
        assert_eq!(judge(&l, r"d:\g\foo\bin\foo.exe", "foo"), Verdict::Found);
        assert_eq!(judge(&l, r"d:\g\bar\bar.exe", "bar"), Verdict::Disabled);
        assert_eq!(judge(&l, r"c:\q\quake.exe", "quake"), Verdict::Manual);
        assert_eq!(judge(&l, "", "foo"), Verdict::Found);
        assert_eq!(judge(&l, r"c:\x.exe", "x"), Verdict::Unknown);
        remove(&mut m, "proc:quake");
        set_enabled(&mut m, "STEAM:2", true);
        assert!(m["ManualGames"].as_array().unwrap().is_empty() && m["DisabledGames"].as_array().unwrap().is_empty());
    }
}
