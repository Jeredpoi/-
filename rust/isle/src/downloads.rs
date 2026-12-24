//! Загрузки в чёлке: игры Steam (по его журналу и описаниям игр) и файлы браузеров (по их истории загрузок и по
//! недокачанным файлам в «Загрузках»). Как `SteamDownloadService`, `BrowserDownloadService` и `PartialDownloadService`
//! C#-версии. Адреса страниц и история посещений не читаются; имена файлов и игр в журнал Isle не пишутся.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::media::Cover;
use crate::noteopen::Sqlite;
use crate::{journal, sysctl};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::w;

/// Главному окну: новости о загрузках (`take`).
pub const WM_LOADS: u32 = WM_APP + 0x44;

#[derive(Clone, Default)]
pub struct Down {
    pub name: String,
    /// «Steam», «Chrome»…
    pub source: &'static str,
    /// этап, если его сказал сам Steam
    pub phase: &'static str,
    /// доля 0…1; None — размер неизвестен
    pub progress: Option<f64>,
    pub speed: String,
    pub eta: String,
    pub got: u64,
    pub total: u64,
    pub done: bool,
    pub folder: Option<PathBuf>,
    /// обложка игры или миниатюра скачанной картинки
    pub art: Option<Arc<Cover>>,
}

impl Down {
    pub fn steam(&self) -> bool {
        self.source == "Steam"
    }

    /// Серая строка под названием (без скорости).
    pub fn sub(&self) -> String {
        if self.done {
            let what = if self.steam() { "Установлена" } else { "Загружено" };
            return if self.total > 0 {
                format!("{what} · {}", size(self.total))
            } else {
                what.into()
            };
        }
        let mut v = Vec::new();
        if self.speed.is_empty() {
            v.push(if self.phase.is_empty() { self.source } else { self.phase }.to_string());
        }
        // время важнее размера: не хватит места — обрежется размер
        if !self.eta.is_empty() {
            v.push(format!("осталось {}", self.eta));
        }
        if self.total > 0 {
            v.push(pair(self.got.min(self.total), self.total));
        } else if self.got > 0 {
            v.push(size(self.got));
        }
        let s = v.join(" · ");
        if self.speed.is_empty() || s.is_empty() { s } else { format!("· {s}") }
    }
}

pub enum News {
    /// что качается сейчас
    Now(Option<Down>),
    Done(Down),
    Paused(Down),
}

static NEWS: Mutex<Vec<News>> = Mutex::new(Vec::new());

pub fn take() -> Vec<News> {
    std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn start(hwnd: HWND) {
    let hwnd = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("isle-loads".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut w = Watch::default();
        let mut busy = false;
        loop {
            let (now, mut news) = w.look();
            let was = std::mem::replace(&mut busy, now.is_some());
            if busy || was {
                news.push(News::Now(now));
            }
            if !news.is_empty() {
                NEWS.lock().unwrap_or_else(|e| e.into_inner()).extend(news);
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_LOADS, WPARAM(0), LPARAM(0));
                }
            }
            // скорость и остаток — дважды в секунду, а в простое только заглядываем
            std::thread::sleep(Duration::from_millis(if busy { 500 } else { 2000 }));
        }
    });
}

#[derive(Default)]
struct Watch {
    steam: Steam,
    web: Web,
    files: Files,
    /// о каких файлах уже сказали: история браузера пишется позже, чем исчезает недокачанный файл
    told: HashMap<String, Instant>,
}

impl Watch {
    fn look(&mut self) -> (Option<Down>, Vec<News>) {
        let mut news = Vec::new();
        let steam = self.steam.look(&mut news);
        let web = self.web.look();
        let files = self.files.look(&self.web.folders());
        self.told.retain(|_, t| t.elapsed() < Duration::from_secs(60));
        for d in web.1.into_iter().chain(files.1) {
            if self.told.insert(d.name.to_lowercase(), Instant::now()).is_none() {
                journal::info("loads", "загрузка браузера закончена");
                news.push(News::Done(d));
            }
        }
        let now = steam.or_else(|| match (web.0, files.0) {
            (Some(mut w), f) => {
                // в истории скорость рваная — по росту файла она точнее
                if let Some(f) = f.filter(|f| !f.speed.is_empty()) {
                    w.speed = f.speed;
                }
                Some(w)
            }
            (None, f) => f,
        });
        (now, news)
    }
}

// ---------- слова и числа ----------

fn unit(v: u64) -> (f64, &'static str) {
    match v {
        v if v >= 1 << 30 => (1073741824.0, "ГБ"),
        v if v >= 1 << 20 => (1048576.0, "МБ"),
        _ => (1024.0, "КБ"),
    }
}

/// «12,4», но «12» вместо «12,0».
fn num(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map_or_else(|| s.replace('.', ","), String::from)
}

pub fn size(v: u64) -> String {
    let (d, u) = unit(v);
    format!("{} {u}", num(v as f64 / d))
}

fn pair(got: u64, total: u64) -> String {
    let (d, u) = unit(total);
    format!("{} из {} {u}", num(got as f64 / d), num(total as f64 / d))
}

/// Как в Steam: мегабайт — миллион байт.
fn steam_speed(v: f64) -> String {
    if v >= 1e6 {
        format!("{:.1} МБ/с", v / 1e6).replace('.', ",")
    } else {
        format!("{:.0} КБ/с", (v / 1e3).max(1.0))
    }
}

fn left(secs: f64) -> String {
    let s = secs as u64;
    match s {
        3600.. => format!("{} ч {} мин", s / 3600, s / 60 % 60),
        60.. => format!("{} мин", s.div_ceil(60)),
        _ => format!("{} с", s.max(1)),
    }
}

// ---------- Steam ----------

#[derive(Clone, Copy, Default, Debug)]
struct App {
    active: bool,
    paused: bool,
    cancelled: bool,
    finished: bool,
    downloading: bool,
    staging: bool,
    /// игра уже стоит: это обновление
    installed: bool,
    done: u64,
    total: u64,
    updated: i64,
}

#[derive(Default)]
struct Manifest {
    name: String,
    dir: Option<PathBuf>,
    got: u64,
    total: u64,
    staged: u64,
    stage_total: u64,
}

#[derive(Default)]
struct Steam {
    root: Option<PathBuf>,
    root_at: Option<Instant>,
    /// размер и время журнала при прошлом разборе
    seen: Option<(u64, SystemTime)>,
    apps: HashMap<u32, App>,
    rates: Vec<(i64, f64)>,
    /// у этих игр при нас шла загрузка
    ours: HashSet<u32>,
    art: HashMap<u32, (Option<Arc<Cover>>, Instant)>,
    net: Option<(u64, Instant)>,
    net_rate: f64,
    /// рост скачанного по описанию игры: сколько было, когда, скорость
    grow: HashMap<u32, (u64, Instant, f64)>,
    /// плавный прогресс и остаток
    est: HashMap<u32, (u64, f64, Instant)>,
    eta: HashMap<u32, (f64, Instant)>,
}

impl Steam {
    fn look(&mut self, news: &mut Vec<News>) -> Option<Down> {
        if self.root_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            (self.root, self.root_at) = (steam_root(), Some(Instant::now()));
        }
        let root = self.root.clone()?;
        let log = root.join("logs").join("content_log.txt");
        let meta = std::fs::metadata(&log).ok()?;
        let key = (meta.len(), meta.modified().ok()?);
        if self.seen != Some(key) {
            self.seen = Some(key);
            (self.apps, self.rates) = parse(&tail(&log, 600_000)?);
        }
        for (&id, a) in &self.apps.clone() {
            if a.active && !a.paused && !a.cancelled {
                self.ours.insert(id);
            } else if (a.paused || a.cancelled || a.finished) && self.ours.remove(&id) && !(a.cancelled && !a.paused) {
                let m = manifest(&root, id);
                let (got, total, _, _) = counters(a, m.as_ref());
                let done = !a.paused;
                journal::info(
                    "loads",
                    if done {
                        "Steam: загрузка закончена"
                    } else {
                        "Steam: загрузка на паузе"
                    },
                );
                let d = Down {
                    name: title(m.as_ref(), id),
                    source: "Steam",
                    progress: Some(if done { 1.0 } else { shown(got, total, a, m.as_ref()) }),
                    total: if done { m.as_ref().map_or(0, |m| m.total) } else { total },
                    done,
                    folder: m.and_then(|m| m.dir),
                    art: self.cover(&root, id),
                    ..Default::default()
                };
                news.push(if done { News::Done(d) } else { News::Paused(d) });
            }
        }
        // сводка от самого Steam точнее журнала
        if let Some(o) = crate::steamlive::last() {
            if !o.active() {
                return None;
            }
            let m = manifest(&root, o.app);
            // Steam ещё не посчитал сам — делим остаток на скорость
            let need = o.total.saturating_sub(o.got) as f64;
            let eta = match o.left {
                s if s > 0.0 => left(s),
                _ if o.net >= 1000.0 && need > 0.0 => left(self.calm(o.app, need / o.net)),
                _ => String::new(),
            };
            return Some(Down {
                name: title(m.as_ref(), o.app),
                source: "Steam",
                phase: o.phase(),
                progress: Some(o.progress()),
                speed: if o.net >= 1.0 { steam_speed(o.net) } else { String::new() },
                eta,
                got: o.got,
                total: o.total,
                art: self.cover(&root, o.app),
                folder: m.and_then(|m| m.dir),
                done: false,
            });
        }
        let live = |a: &App| a.active && !a.paused && !a.cancelled && !a.finished && a.updated > 0;
        let (&id, &a) = self.apps.iter().filter(|(_, a)| live(a)).max_by_key(|(_, a)| a.updated)?;
        // журнал остаётся «на загрузке», если Steam закрыли посреди неё
        if !crate::running::process(&["steam.exe"]) {
            self.ours.remove(&id);
            return None;
        }
        let m = manifest(&root, id);
        let grow = self.grown(id, m.as_ref().map_or(0, |m| m.got));
        let net = self.net();
        let now = local_secs();
        let mut rate = net;
        if rate <= 0.0 && a.downloading {
            let fresh: Vec<f64> = self.rates.iter().rev().filter(|r| now - r.0 < 20).take(3).map(|r| r.1).collect();
            rate = fresh.iter().sum::<f64>() / fresh.len().max(1) as f64;
        }
        if rate <= 0.0 {
            rate = grow;
        }
        let (got, total, stage, rest) = counters(&a, m.as_ref());
        if stage && rest == 0 {
            rate = 0.0; // всё скачано, идёт установка — сеть ни при чём
        }
        let real = if grow > 0.0 { grow } else { rate };
        let got = if stage { got } else { self.smooth(id, got, total, real) };
        let need = if stage { rest } else { total.saturating_sub(got) };
        let eta = if real > 0.0 && need > 0 {
            left(self.calm(id, need as f64 / real))
        } else {
            String::new()
        };
        Some(Down {
            name: title(m.as_ref(), id),
            source: "Steam",
            progress: Some(shown(got, total, &a, m.as_ref())),
            phase: "",
            speed: if rate > 0.0 { sysctl::speed(rate) } else { String::new() },
            eta,
            got,
            total,
            art: self.cover(&root, id),
            folder: m.and_then(|m| m.dir),
            done: false,
        })
    }

    /// Входящий трафик — то, что Steam показывает как «Сеть»; без заголовков пакетов и сглаженный.
    fn net(&mut self) -> f64 {
        let (rx, at) = (sysctl::received(), Instant::now());
        let was = self.net.replace((rx, at));
        let fresh = was.map_or(0.0, |(r, t)| {
            let s = (at - t).as_secs_f64();
            if (0.3..15.0).contains(&s) {
                rx.saturating_sub(r) as f64 / s * 1448.0 / 1500.0
            } else {
                0.0
            }
        });
        self.net_rate = match (fresh > 0.0, self.net_rate > 0.0) {
            (false, _) => self.net_rate * 0.6,
            (true, false) => fresh,
            _ => self.net_rate * 0.85 + fresh * 0.15,
        };
        if self.net_rate < 1000.0 { 0.0 } else { self.net_rate }
    }

    /// Скорость по описанию игры: Steam пишет его редко, поэтому делим на время с прошлого изменения.
    fn grown(&mut self, id: u32, got: u64) -> f64 {
        let now = Instant::now();
        match self.grow.get(&id).copied() {
            Some((b, at, r)) if got == b => {
                if at.elapsed().as_secs() <= 45 {
                    r
                } else {
                    0.0
                }
            }
            Some((b, at, r)) if got > b => {
                let s = at.elapsed().as_secs_f64();
                let fresh = if s >= 1.0 { (got - b) as f64 / s } else { r };
                let r = if r > 0.0 { r * 0.4 + fresh * 0.6 } else { fresh };
                self.grow.insert(id, (got, now, r));
                r
            }
            _ => {
                self.grow.insert(id, (got, now, 0.0));
                0.0
            }
        }
    }

    /// Между редкими записями Steam прогресс досчитывается по скорости: не назад, не дальше 90 с вперёд и не до 100 %.
    fn smooth(&mut self, id: u32, real: u64, total: u64, rate: f64) -> u64 {
        if total == 0 {
            return real;
        }
        let r = real as f64;
        let (was, est, at) = self
            .est
            .get(&id)
            .copied()
            .filter(|e| real + total / 100 >= e.0)
            .unwrap_or((real, r, Instant::now()));
        let mut e = est.max(r);
        if rate > 0.0 {
            e = (e + rate * at.elapsed().as_secs_f64().min(10.0)).min(r + rate * 90.0);
        }
        e = e.min(total as f64 * 0.999).max(r);
        self.est.insert(id, (real.max(was), e, Instant::now()));
        e as u64
    }

    /// Остаток времени тикает вниз сам, к новой оценке подтягивается понемногу.
    fn calm(&mut self, id: u32, to: f64) -> f64 {
        let v = match self.eta.get(&id) {
            Some((sec, at)) if at.elapsed().as_secs() < 15 => {
                let dt = at.elapsed().as_secs_f64();
                let t = (sec - dt).max(0.0);
                t + (to - t) * (0.16 * dt.max(0.25)).min(1.0)
            }
            _ => to,
        };
        self.eta.insert(id, (v, Instant::now()));
        v
    }

    /// Обложка игры; нет — заглянем снова через 10 с.
    fn cover(&mut self, root: &Path, id: u32) -> Option<Arc<Cover>> {
        if let Some((c, at)) = self.art.get(&id)
            && (c.is_some() || at.elapsed().as_secs() < 10)
        {
            return c.clone();
        }
        let c = art_files(root, id).iter().find_map(|p| crate::clipimg::thumb(p, 192)).map(Arc::new);
        self.art.insert(id, (c.clone(), Instant::now()));
        c
    }
}

fn title(m: Option<&Manifest>, id: u32) -> String {
    m.map(|m| m.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("Игра Steam {id}"))
}

/// (готово, всего, это установка, сколько ещё качать).
fn counters(a: &App, m: Option<&Manifest>) -> (u64, u64, bool, u64) {
    let none = Manifest::default();
    let m = m.unwrap_or(&none);
    let (got, total) = if m.total > 0 { (m.got, m.total) } else { (a.done, a.total) };
    let rest = total.saturating_sub(got);
    // обновление берётся в основном с диска, и главный процент — установка; у новой игры главное — скачивание
    let stage = m.stage_total > 0
        && if a.installed {
            a.staging || (!a.downloading && m.staged > 0)
        } else {
            rest == 0 && m.staged < m.stage_total
        };
    if stage {
        (m.staged, m.stage_total, true, rest)
    } else {
        (got, total, false, rest)
    }
}

fn shown(got: u64, total: u64, a: &App, m: Option<&Manifest>) -> f64 {
    let part = |a: u64, b: u64| if b > 0 { (a as f64 / b as f64).min(1.0) } else { 0.0 };
    let p = part(got, total);
    if a.installed {
        p
    } else {
        p.max(m.map_or(0.0, |m| part(m.staged, m.stage_total)))
    }
}

pub fn steam_root() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut n = size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut n),
        )
    };
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]).replace('/', "\\"));
    (r == ERROR_SUCCESS && len > 0 && path.is_dir()).then_some(path)
}

fn tail(p: &Path, max: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(max))).ok()?;
    let mut b = Vec::new();
    f.take(max).read_to_end(&mut b).ok()?;
    Some(String::from_utf8_lossy(&b).into_owned())
}

/// Местное время в секундах — в той же шкале, что и отметки журнала Steam.
fn local_secs() -> i64 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let d = crate::caldata::days_from_civil(t.wYear as i64, t.wMonth as u32, t.wDay as u32);
    d * 86400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60 + t.wSecond as i64
}

/// «[2025-12-14 12:34:56]».
fn stamp(line: &str) -> i64 {
    let Some(s) = line.find('[').and_then(|i| line.get(i + 1..i + 20)) else {
        return 0;
    };
    let v: Vec<i64> = s.split(['-', ' ', ':']).filter_map(|x| x.parse().ok()).collect();
    let [y, m, d, h, min, sec] = v[..] else { return 0 };
    crate::caldata::days_from_civil(y, m as u32, d as u32) * 86400 + h * 3600 + min * 60 + sec
}

/// Состояние игр и скорости (байт/с) из хвоста `content_log.txt`.
fn parse(log: &str) -> (HashMap<u32, App>, Vec<(i64, f64)>) {
    let (mut apps, mut rates) = (HashMap::<u32, App>::new(), Vec::new());
    for line in log.lines() {
        let low = line.to_ascii_lowercase();
        let at = || stamp(line);
        if let Some(r) = low.split_once("current download rate:")
            && let Some(v) = r.1.split_once("mbps").and_then(|v| v.0.trim().replace(',', ".").parse::<f64>().ok())
        {
            rates.push((at(), v * 125_000.0));
        }
        let Some((_, rest)) = low.split_once("appid ") else { continue };
        let mut words = rest.split_whitespace();
        let Some(id) = words.next().and_then(|w| w.parse::<u32>().ok()) else {
            continue;
        };
        let mut kind = words.next().unwrap_or("");
        if kind == "app" || kind == "workshop" {
            kind = words.next().unwrap_or("");
        }
        let action = words.next().unwrap_or("").trim_end_matches(':');
        if !matches!(kind, "update" | "state") || !matches!(action, "started" | "changed" | "canceled" | "finished" | "paused") {
            continue;
        }
        let text = words.collect::<Vec<_>>().join(" ");
        let has = |s: &str| text.contains(s);
        let s = apps.entry(id).or_default();
        s.updated = at();
        if let Some((got, total)) = text.split("download ").skip(1).find_map(bytes) {
            (s.done, s.total) = (got, total);
        }
        let stop = has("suspend") || has("paus");
        match (kind, action) {
            ("update", "started") => {
                *s = App {
                    active: true,
                    downloading: has("download"),
                    staging: has("stage"),
                    paused: false,
                    cancelled: false,
                    finished: false,
                    ..*s
                }
            }
            ("update", "canceled") => (s.active, s.paused, s.cancelled) = (false, stop, !stop),
            ("update", "finished") => (s.active, s.paused, s.cancelled, s.finished) = (false, false, false, true),
            ("update", "paused") => (s.active, s.paused) = (false, true),
            ("update", "changed") if stop => (s.active, s.paused) = (false, true),
            ("update", "changed") if has("stopping") || text == "none" => s.active = false,
            ("update", "changed") if has("running update") && ["download", "stag", "preallocat", "verifying"].iter().any(|x| has(x)) => {
                (s.active, s.paused, s.cancelled, s.finished) = (true, false, false, false);
                (s.downloading, s.staging) = (has("download"), has("stag"));
            }
            ("state", "changed") => {
                s.installed = has("fully installed");
                if has("update paused") || has("suspended") {
                    (s.active, s.paused) = (false, true);
                } else if s.cancelled {
                    (s.active, s.paused) = (false, false);
                } else if has("update running") {
                    (s.active, s.paused) = (true, false);
                } else if s.installed && !["required", "queued", "started"].iter().any(|x| has(&format!("update {x}"))) {
                    (s.active, s.paused, s.finished) = (false, false, true);
                }
            }
            _ => {}
        }
    }
    rates.retain(|r| r.0 > 0);
    (apps, rates)
}

/// «1,234/5,678 …» → числа.
fn bytes(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.split_once('/')?;
    let b: String = b.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == ',').collect();
    let n = |s: &str| s.trim().replace(',', "").parse().ok();
    Some((n(a)?, n(&b)?))
}

/// Значение `"ключ" "значение"` из файлов Steam.
pub fn vdf<'a>(text: &'a str, key: &str) -> impl Iterator<Item = &'a str> {
    let key = format!("\"{}\"", key.to_ascii_lowercase());
    text.lines().filter_map(move |l| {
        let l = l.trim();
        let k = l.get(..key.len())?;
        (k.to_ascii_lowercase() == key).then(|| l[key.len()..].trim().trim_matches('"'))
    })
}

pub fn libraries(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![root.to_path_buf()];
    if let Ok(t) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        for p in vdf(&t, "path") {
            let p = PathBuf::from(p.replace("\\\\", "\\"));
            if p.is_dir() && !v.iter().any(|x| x.as_os_str().eq_ignore_ascii_case(p.as_os_str())) {
                v.push(p);
            }
        }
    }
    v
}

fn manifest(root: &Path, id: u32) -> Option<Manifest> {
    libraries(root).iter().find_map(|lib| {
        let apps = lib.join("steamapps");
        let t = std::fs::read_to_string(apps.join(format!("appmanifest_{id}.acf"))).ok()?;
        let one = |k: &str| vdf(&t, k).next().unwrap_or("");
        let n = |k: &str| one(k).parse().unwrap_or(0);
        let dir = one("installdir");
        Some(Manifest {
            name: one("name").into(),
            dir: (!dir.is_empty()).then(|| apps.join("common").join(dir)).filter(|d| d.is_dir()),
            got: n("BytesDownloaded"),
            total: n("BytesToDownload"),
            staged: n("BytesStaged"),
            stage_total: n("BytesToStage"),
        })
    })
}

/// Картинки игры из кэша библиотеки Steam, лучшие для маленького кружка — первыми.
fn art_files(root: &Path, id: u32) -> Vec<PathBuf> {
    const NAMES: [&str; 5] = ["library_600x900.jpg", "library_capsule.jpg", "library_header.jpg", "header.jpg", "logo.png"];
    let cache = root.join("appcache").join("librarycache");
    let mut all = Vec::new();
    // новый Steam: <номер>\<хэш>\имя
    let mut dirs = vec![cache.join(id.to_string())];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { dirs.push(p) } else { all.push(p) }
        }
    }
    let named = |n: &str| {
        all.iter()
            .filter(|p| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n)))
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut v: Vec<PathBuf> = NAMES.iter().flat_map(|n| named(n)).collect();
    v.extend(
        ["library_600x900.jpg", "header.jpg", "icon.jpg"]
            .iter()
            .map(|n| cache.join(format!("{id}_{n}"))),
    );
    v.retain(|p| p.is_file());
    v
}

// ---------- история браузеров ----------

struct Row {
    id: i64,
    path: String,
    got: u64,
    total: u64,
    state: i64,
    start: i64,
    end: i64,
}

#[derive(Default)]
struct Web {
    profiles: Vec<(&'static str, PathBuf)>,
    dirs: Vec<PathBuf>,
    found_at: Option<Instant>,
    read_at: Option<Instant>,
    /// когда меняли файл истории при прошлом чтении
    seen: HashMap<PathBuf, Option<SystemTime>>,
    active: HashMap<(PathBuf, i64), Down>,
    told: HashSet<(PathBuf, i64)>,
    rate: HashMap<(PathBuf, i64), (u64, Instant, f64)>,
    /// время в шкале Chromium, когда Isle запустился: старые загрузки — не новость
    since: i64,
}

impl Web {
    /// Идущая загрузка и только что законченные.
    fn look(&mut self) -> (Option<Down>, Vec<Down>) {
        if self.found_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            self.found_at = Some(Instant::now());
            self.profiles = profiles();
            self.dirs = folders(&self.profiles);
        }
        if self.since == 0 {
            self.since = chrome_now();
        }
        let mut done = Vec::new();
        if self.read_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(1900)) {
            self.read_at = Some(Instant::now());
            for (name, db) in self.profiles.clone() {
                let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
                let changed = time(&db).max(time(&db.with_file_name("History-journal")));
                let loading = self.active.keys().any(|k| k.0 == db);
                if self.seen.get(&db) == Some(&changed) && !loading {
                    continue;
                }
                self.seen.insert(db.clone(), changed);
                let Some(rows) = read(&db) else { continue };
                let was: HashSet<_> = self.active.keys().filter(|k| k.0 == db).cloned().collect();
                self.active.retain(|k, _| k.0 != db);
                for r in rows {
                    let key = (db.clone(), r.id);
                    if r.state == 0 {
                        // брошенную загрузку браузер так и оставляет «идущей»
                        if r.start >= self.since - 6 * 3_600_000_000 {
                            let d = self.down(name, &key, &r);
                            self.active.insert(key, d);
                        }
                    } else if r.state == 1 && self.told.insert(key.clone()) && (was.contains(&key) || r.end >= self.since) {
                        let p = PathBuf::from(&r.path);
                        done.push(Down {
                            name: file_name(&r.path),
                            source: name,
                            progress: Some(1.0),
                            total: r.total.max(r.got),
                            done: true,
                            art: picture(&p),
                            folder: p.parent().map(Path::to_path_buf),
                            ..Default::default()
                        });
                    }
                }
            }
            self.rate.retain(|k, _| self.active.contains_key(k));
        }
        (self.active.iter().max_by_key(|(k, _)| k.1).map(|(_, d)| d.clone()), done)
    }

    fn down(&mut self, name: &'static str, key: &(PathBuf, i64), r: &Row) -> Down {
        let now = Instant::now();
        // браузер пишет байты рывками: скорость — от прошлого изменения, и держится до нового
        let (b, at, v) = self.rate.get(key).copied().unwrap_or((r.got, now, 0.0));
        let s = at.elapsed().as_secs_f64();
        let rate = match r.got.cmp(&b) {
            std::cmp::Ordering::Greater if s >= 0.5 => {
                let f = (r.got - b) as f64 / s;
                let v = if v > 0.0 { v * 0.4 + f * 0.6 } else { f };
                self.rate.insert(key.clone(), (r.got, now, v));
                v
            }
            std::cmp::Ordering::Less => {
                self.rate.insert(key.clone(), (r.got, now, 0.0));
                0.0
            }
            _ => {
                self.rate.entry(key.clone()).or_insert((r.got, now, 0.0));
                if s <= 15.0 { v } else { 0.0 }
            }
        };
        Down {
            name: file_name(&r.path),
            source: name,
            progress: (r.total > 0).then(|| (r.got as f64 / r.total as f64).min(1.0)),
            speed: if rate > 0.0 { sysctl::speed(rate) } else { String::new() },
            eta: if rate > 0.0 && r.total > r.got {
                left((r.total - r.got) as f64 / rate)
            } else {
                String::new()
            },
            got: r.got,
            total: r.total,
            ..Default::default()
        }
    }

    fn folders(&self) -> Vec<PathBuf> {
        self.dirs.clone()
    }
}

fn file_name(p: &str) -> String {
    p.rsplit(['\\', '/']).next().filter(|n| !n.is_empty()).unwrap_or("Файл").into()
}

/// Сейчас — в микросекундах с 1601 года, как в базе Chromium.
fn chrome_now() -> i64 {
    let unix = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    unix.as_micros() as i64 + 11_644_473_600_000_000
}

fn profiles() -> Vec<(&'static str, PathBuf)> {
    const LOCAL: [(&str, &str); 8] = [
        ("Chrome", r"Google\Chrome\User Data"),
        ("Edge", r"Microsoft\Edge\User Data"),
        ("Brave", r"BraveSoftware\Brave-Browser\User Data"),
        ("Vivaldi", r"Vivaldi\User Data"),
        ("Яндекс Браузер", r"Yandex\YandexBrowser\User Data"),
        ("Comet", r"Perplexity\Comet\User Data"),
        ("Comet", r"Comet\User Data"),
        ("Chromium", r"Chromium\User Data"),
    ];
    const ROAMING: [(&str, &str); 2] = [("Opera", r"Opera Software\Opera Stable"), ("Opera GX", r"Opera Software\Opera GX Stable")];
    let env = |k| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
    let (local, roaming) = (env("LOCALAPPDATA"), env("APPDATA"));
    let mut v = Vec::new();
    for (name, root) in LOCAL
        .map(|(n, p)| (n, local.join(p)))
        .into_iter()
        .chain(ROAMING.map(|(n, p)| (n, roaming.join(p))))
    {
        let subs = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path());
        for d in std::iter::once(root.clone()).chain(subs) {
            let h = d.join("History");
            if h.is_file() {
                v.push((name, h));
            }
        }
    }
    v
}

/// Последние загрузки профиля. Открытый браузер держит базу занятой — тогда читаем её без блокировок.
fn read(db: &Path) -> Option<Vec<Row>> {
    const SQL: &str = "SELECT id, received_bytes, total_bytes, state, start_time, end_time, \
                       COALESCE(NULLIF(target_path, ''), current_path, '') FROM downloads ORDER BY id DESC LIMIT 50";
    let sql = Sqlite::load()?;
    let path = db.to_string_lossy();
    let row = |r: &crate::noteopen::Cells| Row {
        id: r.int(0),
        got: r.int(1).max(0) as u64,
        total: r.int(2).max(0) as u64,
        state: r.int(3),
        start: r.int(4),
        end: r.int(5),
        path: r.text(6),
    };
    let mut url = String::from("file:///");
    for b in path.replace('\\', "/").bytes() {
        match b {
            b'/' | b':' | b'.' | b'-' | b'_' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => url.push(b as char),
            _ => url += &format!("%{b:02X}"),
        }
    }
    sql.query(&path, SQL, None, row).or_else(|| sql.query(&(url + "?immutable=1"), SQL, None, row))
}

// ---------- недокачанные файлы ----------

const PARTIAL: [&str; 5] = [".crdownload", ".part", ".opdownload", ".download", ".partial"];

/// Куда качают браузеры: «Загрузки» Windows и папки из настроек профилей.
fn folders(profiles: &[(&'static str, PathBuf)]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if p.is_dir() && !v.iter().any(|x| x.as_os_str().eq_ignore_ascii_case(p.as_os_str())) {
            v.push(p);
        }
    };
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            add(PathBuf::from(p.to_string().unwrap_or_default()));
            CoTaskMemFree(Some(p.0 as *const _));
        }
    }
    for (_, h) in profiles {
        let prefs = std::fs::read(h.with_file_name("Preferences")).ok();
        let prefs = prefs.and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        if let Some(d) = prefs.as_ref().and_then(|p| p["download"]["default_directory"].as_str()) {
            add(PathBuf::from(d));
        }
    }
    v
}

struct Track {
    bytes: u64,
    at: Instant,
    grew: Instant,
    rate: f64,
}

#[derive(Default)]
struct Files {
    tracks: HashMap<PathBuf, Track>,
}

fn partial(p: &Path) -> Option<&'static str> {
    let n = p.file_name()?.to_string_lossy().to_lowercase();
    PARTIAL.into_iter().find(|e| n.ends_with(e))
}

impl Files {
    fn look(&mut self, dirs: &[PathBuf]) -> (Option<Down>, Vec<Down>) {
        let (now, clock) = (Instant::now(), SystemTime::now());
        let old = |t: SystemTime, s| clock.duration_since(t).is_ok_and(|d| d.as_secs() > s);
        let mut seen = HashSet::new();
        for e in dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
            let p = e.path();
            if partial(&p).is_none() {
                continue;
            }
            // длину открытого файла папка показывает с опозданием — спрашиваем у самого файла
            let Ok(m) = std::fs::metadata(&p) else { continue };
            if m.modified().is_ok_and(|t| old(t, 120)) && !self.tracks.contains_key(&p) {
                continue; // брошенный недокачанный файл
            }
            seen.insert(p.clone());
            let n = m.len();
            let t = self.tracks.entry(p).or_insert(Track {
                bytes: n,
                at: now,
                grew: now,
                rate: 0.0,
            });
            let s = (now - t.at).as_secs_f64();
            if n > t.bytes && s >= 0.3 {
                let r = (n - t.bytes) as f64 / s;
                t.rate = if t.rate > 0.0 { (t.rate + r) / 2.0 } else { r };
                (t.bytes, t.at, t.grew) = (n, now, now);
            } else if t.grew.elapsed().as_secs() > 4 {
                t.rate *= 0.5; // файл не растёт
            }
        }
        let mut done = Vec::new();
        let gone: Vec<PathBuf> = self.tracks.keys().filter(|k| !seen.contains(*k)).cloned().collect();
        for p in gone {
            let t = self.tracks.remove(&p);
            // отменённая загрузка исчезает без готового файла
            if let Some(f) = t.and_then(|t| ready(&p, t.bytes)) {
                done.push(Down {
                    name: f.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    source: browser(&p),
                    progress: Some(1.0),
                    total: f.metadata().map_or(0, |m| m.len()),
                    done: true,
                    art: picture(&f),
                    folder: f.parent().map(Path::to_path_buf),
                    ..Default::default()
                });
            }
        }
        let live = self.tracks.iter().filter(|(_, t)| t.grew.elapsed().as_secs() < 30).max_by_key(|(_, t)| t.grew);
        let now = live.map(|(p, t)| Down {
            name: clean(p),
            source: browser(p),
            speed: if t.rate > 1.0 { sysctl::speed(t.rate) } else { String::new() },
            got: t.bytes,
            ..Default::default()
        });
        (now, done)
    }
}

fn browser(p: &Path) -> &'static str {
    match partial(p) {
        Some(".part") => "Firefox",
        Some(".opdownload") => "Opera",
        _ => "Браузер",
    }
}

fn clean(p: &Path) -> String {
    let n = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    // «Неподтверждённый 12345» — настоящего имени браузер ещё не дал
    let low = n.to_lowercase().replace('ё', "е");
    if n.is_empty() || ["unconfirmed ", "не подтвержден", "неподтвержденн"].iter().any(|s| low.starts_with(s)) {
        return "Новый файл".into();
    }
    n
}

/// Готовый файл на месте недокачанного.
fn ready(p: &Path, bytes: u64) -> Option<PathBuf> {
    let direct = p.with_extension("");
    if direct.is_file() {
        return Some(direct);
    }
    // «Неподтверждённый» переименован: берём самый свежий файл подходящего размера
    let fresh = |p: &PathBuf| {
        let m = p.metadata().ok()?;
        let t = m.modified().ok()?;
        let ok = m.is_file() && partial(p).is_none() && m.len() as f64 >= bytes as f64 * 0.9 && t.elapsed().map_or(0, |d| d.as_secs()) < 20;
        ok.then_some(t)
    };
    std::fs::read_dir(p.parent()?)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| Some((fresh(&p)?, p)))
        .max()
        .map(|x| x.1)
}

/// Миниатюра скачанной картинки.
fn picture(p: &Path) -> Option<Arc<Cover>> {
    let e = crate::badge::ext_of(&p.to_string_lossy());
    let ok = matches!(e.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp") && p.metadata().is_ok_and(|m| m.len() < 40 << 20);
    ok.then(|| crate::clipimg::thumb(p, 192)).flatten().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn журнал_steam() {
        let log = "[2025-12-14 12:00:00] AppID 730 update started : download 0/2,000, store 0/0, reuse 0/0, delta 0/0, stage 0/4,000\n\
                   [2025-12-14 12:00:05] Current download rate: 80.000 Mbps\n\
                   [2025-12-14 12:00:05] AppID 730 App update changed : Running Update,Downloading,Staging,\n";
        let (apps, rates) = parse(log);
        let a = apps[&730];
        assert!(a.active && a.downloading && a.staging && !a.installed);
        assert_eq!((a.total, rates[0].1), (2000, 10_000_000.0));
        assert_eq!(a.updated % 86400, 12 * 3600 + 5);
        let more = |s: &str| parse(&format!("{log}[2025-12-14 12:01:00] AppID 730 {s}")).0[&730];
        assert!(more("update canceled : Suspended (Suspended)").paused);
        assert!(more("update canceled : Failed (Cancelled)").cancelled);
        let f = more("state changed : Fully Installed,");
        assert!(f.finished && !f.active);
        assert!(!more("state changed : Fully Installed,Update Required,Update Started,").finished);
    }

    #[test]
    fn что_считать() {
        let m = Manifest {
            got: 500,
            total: 1000,
            staged: 100,
            stage_total: 4000,
            ..Default::default()
        };
        let new = App::default();
        assert_eq!(counters(&new, Some(&m)), (500, 1000, false, 500));
        let update = App {
            installed: true,
            staging: true,
            ..new
        };
        assert_eq!(counters(&update, Some(&m)), (100, 4000, true, 500));
    }

    #[test]
    fn слова() {
        let d = Down {
            source: "Chrome",
            speed: "2,6 МБ/с".into(),
            got: 5 << 20,
            total: 12 << 20,
            eta: left(75.0),
            ..Default::default()
        };
        assert_eq!(d.sub(), "· осталось 2 мин · 5 из 12 МБ");
        assert_eq!(size(13_314_398_618), "12,4 ГБ");
        assert_eq!(clean(Path::new("Неподтверждённый 12.crdownload")), "Новый файл");
        assert_eq!(clean(Path::new("отчёт.pdf.crdownload")), "отчёт.pdf");
        let t = "\"AppState\"\n{\n\t\"name\"\t\t\"Игра\"\n\t\"BytesToDownload\"\t\t\"42\"\n}";
        assert_eq!((vdf(t, "Name").next(), vdf(t, "bytestodownload").next()), (Some("Игра"), Some("42")));
    }

    /// Файл появился, вырос и превратился в готовый.
    #[test]
    fn недокачанный_файл() {
        let dir = std::env::temp_dir().join(format!("isle-loads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (part, full) = (dir.join("a.zip.crdownload"), dir.join("a.zip"));
        std::fs::write(&part, vec![0u8; 1000]).unwrap();
        let mut f = Files::default();
        let dirs = [dir.clone()];
        assert_eq!(f.look(&dirs).0.unwrap().name, "a.zip");
        std::thread::sleep(Duration::from_millis(350));
        std::fs::write(&part, vec![0u8; 900_000]).unwrap();
        assert!(!f.look(&dirs).0.unwrap().speed.is_empty());
        std::fs::rename(&part, &full).unwrap();
        let (now, done) = f.look(&dirs);
        assert!(now.is_none() && done.len() == 1 && done[0].name == "a.zip" && done[0].total == 900_000);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
