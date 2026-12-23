//! Индекс файлов и папок на локальных дисках для строки по Alt+Пробел: поиск мгновенный и без прав администратора.
//! Обход — фоновыми потоками (Windows пропускает вперёд всех остальных), готовый индекс лежит в
//! `%LocalAppData%\Isle\files.idx` в формате C#-версии. Изменения ловит слежение за дисками, раз в 6 часов — пересбор.
//! Ни имена файлов, ни запросы в журнал не пишутся — только количество и время.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant, SystemTime};

use crate::journal;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::*;
use windows::core::HSTRING;

/// Старший бит номера имени: запись — папка.
const DIR: u32 = 1 << 31;
/// Родитель корня диска.
const ROOT: u32 = u32::MAX;
const HOUR: Duration = Duration::from_secs(3600);

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub dir: bool,
    score: i32,
}

#[cfg(test)]
impl Hit {
    pub fn sample(name: &str, path: &str, dir: bool) -> Hit {
        Hit {
            path: path.into(),
            name: name.into(),
            dir,
            score: 0,
        }
    }
}

/// Снимок дисков. Одинаковые имена хранятся один раз: все подряд в `pool`, границы — в `off`.
#[derive(Default)]
struct Snap {
    pool: String,
    off: Vec<u32>,
    /// у записи: номер имени и `DIR`
    name: Vec<u32>,
    parent: Vec<u32>,
}

impl Snap {
    fn names(&self) -> usize {
        self.off.len().saturating_sub(1)
    }

    fn text(&self, id: u32) -> &str {
        let id = (id & !DIR) as usize;
        &self.pool[self.off[id] as usize..self.off[id + 1] as usize]
    }

    fn depth(&self, i: u32) -> i32 {
        let (mut d, mut k) = (0, self.parent[i as usize]);
        while k != ROOT {
            (d, k) = (d + 1, self.parent[k as usize]);
        }
        d
    }

    fn path(&self, i: u32) -> String {
        let (mut parts, mut k) = (Vec::new(), i);
        while k != ROOT {
            parts.push(self.text(self.name[k as usize]));
            k = self.parent[k as usize];
        }
        // корень уже с чертой: «C:\»
        let mut s = parts.pop().unwrap_or("").to_string();
        while let Some(p) = parts.pop() {
            if !s.ends_with('\\') {
                s.push('\\');
            }
            s += p;
        }
        s
    }

    fn write(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&1i32.to_le_bytes())?; // версия формата
        w.write_all(&(self.names() as i32).to_le_bytes())?;
        for id in 0..self.names() as u32 {
            // строка .NET: длина по 7 бит, потом сами байты
            let s = self.text(id);
            let mut n = s.len();
            while n >= 0x80 {
                w.write_all(&[n as u8 | 0x80])?;
                n >>= 7;
            }
            w.write_all(&[n as u8])?;
            w.write_all(s.as_bytes())?;
        }
        w.write_all(&(self.name.len() as i32).to_le_bytes())?;
        for (n, p) in self.name.iter().zip(&self.parent) {
            w.write_all(&(n & !DIR).to_le_bytes())?;
            w.write_all(&p.to_le_bytes())?; // у корня −1, как в C#
            w.write_all(&[(n & DIR != 0) as u8])?;
        }
        Ok(())
    }

    /// Испорченный файл — ошибка, а не паника при поиске.
    fn read(r: &mut impl Read) -> io::Result<Snap> {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let int = |r: &mut dyn Read| -> io::Result<u32> {
            let mut b = [0; 4];
            r.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b))
        };
        if int(r)? != 1 {
            return Err(bad());
        }
        let names = int(r)?;
        let mut s = Snap {
            off: vec![0],
            ..Default::default()
        };
        let mut buf = Vec::new();
        for _ in 0..names {
            let (mut n, mut shift) = (0usize, 0);
            loop {
                let mut b = [0];
                r.read_exact(&mut b)?;
                n |= ((b[0] & 0x7F) as usize) << shift;
                shift += 7;
                if b[0] & 0x80 == 0 {
                    break;
                }
                if shift > 21 {
                    return Err(bad());
                }
            }
            buf.resize(n, 0);
            r.read_exact(&mut buf)?;
            s.pool += std::str::from_utf8(&buf).map_err(|_| bad())?;
            s.off.push(u32::try_from(s.pool.len()).map_err(|_| bad())?);
        }
        let count = int(r)?;
        for i in 0..count {
            let (n, p) = (int(r)?, int(r)?);
            let mut d = [0];
            r.read_exact(&mut d)?;
            // родитель всегда раньше ребёнка — путь вверх не зациклится
            if n >= names || p != ROOT && p >= i {
                return Err(bad());
            }
            s.name.push(n | if d[0] != 0 { DIR } else { 0 });
            s.parent.push(p);
        }
        s.pool.shrink_to_fit();
        Ok(s)
    }
}

/// Сборка снимка: имена повторяются часто, поэтому каждое — один раз.
#[derive(Default)]
struct Build {
    snap: Snap,
    ids: HashMap<Box<str>, u32>,
}

impl Build {
    fn add(&mut self, name: &str, parent: u32, dir: bool) -> u32 {
        if self.snap.off.is_empty() {
            self.snap.off.push(0);
        }
        let id = match self.ids.get(name) {
            Some(id) => *id,
            None => {
                let id = self.ids.len() as u32;
                self.snap.pool += name;
                self.snap.off.push(self.snap.pool.len() as u32);
                self.ids.insert(name.into(), id);
                id
            }
        };
        self.snap.name.push(id | if dir { DIR } else { 0 });
        self.snap.parent.push(parent);
        self.snap.name.len() as u32 - 1
    }
}

/// Что поменялось после снимка; ключ — путь строчными буквами, время — чтобы пересбор не потерял свежее.
#[derive(Default)]
struct Delta {
    added: HashMap<String, (String, bool, Instant)>,
    removed: HashMap<String, Instant>,
}

impl Delta {
    fn add(&mut self, path: String, dir: bool) {
        let key = path.to_lowercase();
        self.removed.remove(&key);
        self.added.insert(key, (path, dir, Instant::now()));
    }

    fn remove(&mut self, path: &str) {
        let key = path.to_lowercase();
        self.added.remove(&key);
        self.removed.insert(key, Instant::now());
    }

    /// Удалён сам или папка над ним.
    fn gone(&self, path: &str) -> bool {
        let key = path.to_lowercase();
        !self.removed.is_empty() && (self.removed.contains_key(&key) || key.match_indices('\\').any(|(i, _)| self.removed.contains_key(&key[..i])))
    }

    fn len(&self) -> usize {
        self.added.len() + self.removed.len()
    }
}

static SNAP: RwLock<Option<Arc<Snap>>> = RwLock::new(None);
static DELTA: Mutex<Option<Delta>> = Mutex::new(None);
/// слежение захлебнулось — нужен новый обход
static LOST: AtomicBool = AtomicBool::new(false);
/// номер последнего запроса: новый ввод отменяет прежний поиск
static ASK: AtomicU64 = AtomicU64::new(0);

fn delta() -> MutexGuard<'static, Option<Delta>> {
    DELTA.lock().unwrap_or_else(|e| e.into_inner())
}

fn snap() -> Option<Arc<Snap>> {
    SNAP.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Кэш, свежий обход, слежение за дисками. Зовётся один раз.
pub fn start() {
    let _ = std::thread::Builder::new().name("isle-files".into()).spawn(|| {
        let t = Instant::now();
        let age = std::fs::metadata(cache())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok());
        let cached = std::fs::File::open(cache())
            .and_then(|f| Snap::read(&mut io::BufReader::with_capacity(1 << 16, f)))
            .ok();
        let had = cached.is_some();
        if let Some(s) = cached {
            journal::info("files", &format!("индекс из кэша: {} записей за {} мс", s.name.len(), t.elapsed().as_millis()));
            *SNAP.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(s));
        }
        *delta() = Some(Delta::default());
        for root in roots() {
            let _ = std::thread::Builder::new().name("isle-files-watch".into()).spawn(move || watch(&root));
        }
        // свежий кэш (до 2 часов) не пересобираем; нет кэша — обходим почти сразу и в полную силу
        let fresh = had && age.is_some_and(|a| a < 2 * HOUR);
        let mut built = Instant::now();
        if !fresh {
            std::thread::sleep(Duration::from_secs(if had { 60 } else { 5 }));
            rescan(had);
            built = Instant::now();
        }
        loop {
            std::thread::sleep(Duration::from_secs(600));
            let many = LOST.load(Relaxed) || delta().as_ref().is_some_and(|d| d.len() > 50_000);
            if built.elapsed() > 6 * HOUR || many && built.elapsed() > HOUR / 2 {
                rescan(true);
                built = Instant::now();
            }
        }
    });
}

fn cache() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join(r"Isle\files.idx")
}

fn rescan(quiet: bool) {
    let t = Instant::now();
    LOST.store(false, Relaxed);
    let s = Arc::new(scan(roots(), quiet));
    *SNAP.write().unwrap_or_else(|e| e.into_inner()) = Some(s.clone());
    if let Some(d) = &mut *delta() {
        // менявшееся во время обхода могло в снимок не попасть
        d.added.retain(|_, v| v.2 >= t);
        d.removed.retain(|_, at| *at >= t);
    }
    journal::info("files", &format!("обход: {} записей за {:.1} с", s.name.len(), t.elapsed().as_secs_f32()));
    let (path, tmp) = (cache(), cache().with_extension("idx.tmp"));
    let save = || -> io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        let mut w = io::BufWriter::with_capacity(1 << 16, std::fs::File::create(&tmp)?);
        s.write(&mut w)?;
        w.flush()?;
        drop(w);
        std::fs::rename(&tmp, &path)
    };
    if let Err(e) = save() {
        journal::debug("files", &format!("кэш не сохранён: {:?}", e.kind()));
    }
}

fn roots() -> Vec<String> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        // 3 — встроенный диск; сеть, флешки и дисководы не трогаем
        .filter(|r| unsafe { GetDriveTypeW(&HSTRING::from(r.as_str())) } == 3 && std::fs::read_dir(r).is_ok())
        .collect()
}

/// Мусор сборок и системное: сами папки находятся, их содержимое — нет.
fn skip(name: &str) -> bool {
    const SKIP: [&str; 11] = [
        "node_modules",
        ".git",
        ".svn",
        ".hg",
        "__pycache__",
        ".gradle",
        ".vs",
        "$recycle.bin",
        "system volume information",
        "$winreagent",
        "config.msi",
    ];
    SKIP.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// Windows и временные файлы, строчными.
fn closed() -> [String; 2] {
    let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    [win, std::env::temp_dir().to_string_lossy().into_owned()].map(|s| s.trim_end_matches('\\').to_lowercase())
}

fn background(on: bool) {
    unsafe {
        let mode = if on { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_PRIORITY_BELOW_NORMAL };
        let _ = SetThreadPriority(GetCurrentThread(), mode);
    }
}

/// Обход в несколько потоков: папка читается целиком и добавляется одним куском, подпапки уходят в общую очередь.
fn scan(roots: Vec<String>, quiet: bool) -> Snap {
    let build = Mutex::new(Build::default());
    let queue: Mutex<Vec<(u32, String)>> = Mutex::default();
    let left = AtomicUsize::new(roots.len());
    let closed = closed();
    for r in roots {
        let i = lock(&build).add(&r, ROOT, true);
        lock(&queue).push((i, r));
    }
    let work = || {
        background(quiet);
        let mut found: Vec<(String, bool)> = Vec::new();
        while left.load(Acquire) > 0 {
            let Some((parent, path)) = lock(&queue).pop() else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            found.clear();
            if !closed.contains(&path.to_lowercase()) {
                for e in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                    // на Windows это данные самого обхода, лишних обращений к диску нет
                    let Ok(m) = e.metadata() else { continue };
                    if m.file_attributes() & (FILE_ATTRIBUTE_SYSTEM.0 | FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
                        found.push((e.file_name().to_string_lossy().into_owned(), m.is_dir()));
                    }
                }
            }
            let mut subs = Vec::new();
            if !found.is_empty() {
                let mut b = lock(&build);
                for (name, dir) in &found {
                    let i = b.add(name, parent, *dir);
                    if *dir && !skip(name) {
                        subs.push((i, format!("{}\\{name}", path.trim_end_matches('\\'))));
                    }
                }
            }
            left.fetch_add(subs.len(), AcqRel);
            lock(&queue).append(&mut subs);
            left.fetch_sub(1, AcqRel);
        }
    };
    std::thread::scope(|s| {
        for _ in 0..threads().clamp(2, 8) {
            s.spawn(work);
        }
    });
    let mut s = build.into_inner().unwrap_or_else(|e| e.into_inner()).snap;
    s.pool.shrink_to_fit();
    s.off.shrink_to_fit();
    s.name.shrink_to_fit();
    s.parent.shrink_to_fit();
    s
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get() / 2).max(1)
}

/// Изменения на одном диске, пока работает Isle.
fn watch(root: &str) {
    background(true);
    let closed = closed();
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let dir = unsafe {
        CreateFileW(
            &HSTRING::from(root),
            FILE_LIST_DIRECTORY.0,
            share,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    };
    let Ok(dir) = dir else { return };
    // записи выровнены по 4 байта
    let mut buf = vec![0u32; 16 * 1024];
    let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;
    loop {
        let mut n = 0;
        let size = (buf.len() * 4) as u32;
        let ok = unsafe { ReadDirectoryChangesW(dir, buf.as_mut_ptr().cast(), size, true, what, Some(&mut n), None, None) };
        if ok.is_err() {
            break; // диск отключили
        }
        if n == 0 {
            LOST.store(true, Relaxed);
            continue;
        }
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n as usize) };
        for (gone, rel) in changes(bytes) {
            let path = format!("{root}{rel}");
            let low = path.to_lowercase();
            let inner = Path::new(&rel).parent().is_some_and(|p| p.iter().any(|c| skip(&c.to_string_lossy())));
            if inner || closed.iter().any(|c| low.starts_with(c.as_str())) {
                continue;
            }
            // диск спрашиваем до замка
            let is_dir = !gone && Path::new(&path).is_dir();
            if let Some(d) = &mut *delta() {
                if gone { d.remove(&path) } else { d.add(path, is_dir) }
            }
        }
    }
    unsafe {
        let _ = CloseHandle(dir);
    }
}

/// Записи `FILE_NOTIFY_INFORMATION`: (исчез, путь от корня).
fn changes(b: &[u8]) -> Vec<(bool, String)> {
    let int = |at: usize| b.get(at..at + 4).map_or(0, |v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
    let (mut out, mut at) = (Vec::new(), 0);
    loop {
        let (next, action, len) = (int(at) as usize, int(at + 4), int(at + 8) as usize);
        if let Some(name) = b.get(at + 12..at + 12 + len) {
            let name: Vec<u16> = name.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            // 1 — появился, 2 — удалён, 4 и 5 — старое и новое имя
            if matches!(action, 1 | 2 | 4 | 5) && !name.is_empty() {
                out.push((matches!(action, 2 | 4), String::from_utf16_lossy(&name)));
            }
        }
        if next == 0 || at + next >= b.len() {
            return out;
        }
        at += next;
    }
}

/// Строчными и без «ё» — в `out`.
fn fold(s: &str, out: &mut String) {
    out.clear();
    if s.is_ascii() {
        out.push_str(s);
        out.make_ascii_lowercase();
    } else {
        out.extend(s.chars().flat_map(char::to_lowercase).map(|c| if c == 'ё' { 'е' } else { c }));
    }
}

/// Оценка имени: целиком, без расширения, начало, начало слова, подстрока; 0 — не подходит. Оба уже `fold`.
fn rate(name: &str, q: &str) -> i32 {
    match name.find(q) {
        None => 0,
        Some(0) if name.len() == q.len() => 1000,
        Some(0) if name.rfind('.') == Some(q.len()) => 900,
        Some(0) => 700,
        Some(i) if b" -_.([".contains(&name.as_bytes()[i - 1]) => 500,
        Some(_) => 300,
    }
}

/// Служебные места — сильно ниже пользовательских папок.
fn penalty(path: &str) -> i32 {
    const JUNK: [&str; 14] = [
        r"\appdata\",
        r"\programdata\",
        r"\program files",
        r"\steamapps\",
        r"\site-packages\",
        r"\.venv\",
        r"\venv\",
        r"\node_modules\",
        r"\.nuget\",
        r"\windows\",
        r"\$",
        r"\steamlibrary\",
        r"\epic games\",
        r"\.cache\",
    ];
    let p = path.to_lowercase();
    if JUNK.iter().any(|j| p.contains(j)) { 400 } else { 0 }
}

/// Лучшие совпадения с любым из запросов (как набран и в другой раскладке — второй, если первый пуст).
/// `None` — начали искать что-то новое.
pub fn search(q: &str, other: Option<&str>, max: usize) -> Option<Vec<Hit>> {
    let ask = ASK.fetch_add(1, AcqRel) + 1;
    // пока печатают — не ищем на каждую букву
    std::thread::sleep(Duration::from_millis(60));
    let mut s = snap();
    while s.is_none() && ASK.load(Relaxed) == ask {
        std::thread::sleep(Duration::from_millis(300)); // индекс ещё собирается — файлы появятся сами
        s = snap();
    }
    let s = s?;
    let mut hits = find(&s, q, max, || ASK.load(Relaxed) != ask)?;
    if (hits.is_empty() || hits.len() < max && q.chars().count() > 2)
        && let Some(o) = other
    {
        // набранное как есть — первым, следом то же в другой раскладке
        for h in find(&s, o, max, || ASK.load(Relaxed) != ask)? {
            if hits.len() < max && !hits.iter().any(|x| x.path == h.path) {
                hits.push(h);
            }
        }
    }
    Some(hits)
}

/// Отменить поиск.
pub fn cancel() {
    ASK.fetch_add(1, AcqRel);
}

fn find(s: &Snap, q: &str, max: usize, stop: impl Fn() -> bool + Sync) -> Option<Vec<Hit>> {
    let mut low = String::new();
    fold(q.trim(), &mut low);
    let q = low;
    if q.chars().count() < 2 {
        return Some(Vec::new());
    }
    // сперва имена: их в разы меньше, чем файлов
    let mut rates = vec![0i16; s.names()];
    let part = rates.len().div_ceil(threads()).max(1);
    std::thread::scope(|t| {
        for (k, out) in rates.chunks_mut(part).enumerate() {
            let (q, stop) = (&q, &stop);
            t.spawn(move || {
                let mut buf = String::new();
                for (i, r) in out.iter_mut().enumerate() {
                    if i % 8192 == 0 && stop() {
                        return;
                    }
                    fold(s.text((k * part + i) as u32), &mut buf);
                    *r = rate(&buf, q) as i16;
                }
            });
        }
    });
    if stop() {
        return None;
    }
    let mut cands: Vec<(i32, u32)> = Vec::new();
    for (i, (n, p)) in s.name.iter().zip(&s.parent).enumerate() {
        let r = rates[(n & !DIR) as usize] as i32;
        if r > 0 && *p != ROOT {
            // ближе к корню — выше
            cands.push((r + if n & DIR != 0 { 60 } else { 0 } - s.depth(i as u32) * 12, i as u32));
        }
    }
    let keep = max * 40;
    if cands.len() > keep {
        cands.select_nth_unstable_by(keep, |a, b| b.cmp(a));
        cands.truncate(keep);
    }
    if stop() {
        return None;
    }
    let guard = delta();
    let none = Delta::default();
    let d = guard.as_ref().unwrap_or(&none);
    let mut out = Vec::new();
    for (score, i) in cands {
        let path = s.path(i);
        if d.gone(&path) {
            continue;
        }
        let n = s.name[i as usize];
        out.push(Hit {
            score: score - penalty(&path),
            name: s.text(n).to_string(),
            dir: n & DIR != 0,
            path,
        });
    }
    let mut buf = String::new();
    for (path, dir, _) in d.added.values() {
        let name = path.rsplit('\\').next().unwrap_or(path);
        fold(name, &mut buf);
        let r = rate(&buf, &q);
        if r > 0 {
            let deep = path.matches('\\').count() as i32 * 12;
            out.push(Hit {
                score: r + if *dir { 60 } else { 0 } - deep - penalty(path),
                name: name.to_string(),
                dir: *dir,
                path: path.clone(),
            });
        }
    }
    drop(guard);
    out.sort_by(|a, b| (b.score, a.path.len(), &a.path).cmp(&(a.score, b.path.len(), &b.path)));
    // одно и то же место — раз, одинаковых имён (папка «dev» в десятке мест) — не больше двух
    let (mut paths, mut names) = (HashSet::new(), HashMap::<String, u32>::new());
    out.retain(|h| {
        paths.insert(h.path.to_lowercase()) && {
            let n = names.entry(h.name.to_lowercase()).or_default();
            *n += 1;
            *n <= 2
        }
    });
    out.truncate(max);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snap {
        let mut b = Build::default();
        let c = b.add("C:\\", ROOT, true);
        let docs = b.add("Документы", c, true);
        b.add("Отчёт.docx", docs, false);
        b.add("мой отчет за год.txt", docs, false);
        let app = b.add("AppData", c, true);
        for i in 0..4 {
            let d = b.add(&format!("x{i}"), app, true);
            b.add("отчет", d, true);
        }
        b.snap
    }

    #[test]
    fn поиск_по_имени() {
        let s = sample();
        let names = |q: &str| find(&s, q, 5, || false).unwrap().into_iter().map(|h| h.path).collect::<Vec<_>>();
        let v = names("ОТЧЁТ");
        assert_eq!(v[..2], [r"C:\Документы\Отчёт.docx", r"C:\AppData\x0\отчет"]);
        assert_eq!(v.len(), 4); // одинаковых имён — не больше двух
        assert!(names("о").is_empty() && names("нет такого").is_empty());
        assert!(find(&s, "отчет", 5, || true).is_none());
    }

    #[test]
    fn кэш_туда_и_обратно() {
        let s = sample();
        let mut b = Vec::new();
        s.write(&mut b).unwrap();
        let r = Snap::read(&mut b.as_slice()).unwrap();
        assert_eq!((&r.pool, &r.off, &r.name, &r.parent), (&s.pool, &s.off, &s.name, &s.parent));
        assert!(Snap::read(&mut &b[..b.len() - 3]).is_err());
        let last = b.len() - 9;
        b[last] = 0xEE; // номер имени, которого нет
        assert!(Snap::read(&mut b.as_slice()).is_err());
    }

    #[test]
    fn удалённое_не_находится() {
        let mut d = Delta::default();
        d.remove(r"C:\Папка");
        assert!(d.gone(r"c:\папка\файл.txt") && !d.gone(r"C:\Папка2\файл.txt"));
        d.add(r"C:\Папка".into(), true);
        assert!(!d.gone(r"C:\Папка\файл.txt"));
    }

    #[test]
    fn обход_настоящей_папки() {
        let dir = std::env::temp_dir().join(format!("isle-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(r"а\node_modules\внутри")).unwrap();
        std::fs::write(dir.join(r"а\файл.txt"), "").unwrap();
        let s = scan(vec![dir.to_string_lossy().into_owned()], false);
        let mut v: Vec<_> = (1..s.name.len() as u32).map(|i| s.path(i).replace(&*dir.to_string_lossy(), "")).collect();
        v.sort();
        assert_eq!(v, [r"\а", r"\а\node_modules", r"\а\файл.txt"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn записи_об_изменениях() {
        let mut b = Vec::new();
        for (next, action, name) in [(20u32, 1u32, "а.t"), (0, 4, "b")] {
            let n: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            for v in [next, action, n.len() as u32] {
                b.extend(v.to_le_bytes());
            }
            b.extend(&n);
            b.resize(b.len().next_multiple_of(4), 0);
        }
        assert_eq!(changes(&b), [(false, "а.t".into()), (true, "b".into())]);
    }
}
