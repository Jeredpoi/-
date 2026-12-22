//! Текст песни: сначала Spicy Lyrics (по слогам, `spicy.rs`), потом LRCLIB. Как `LyricsService` в C#-версии: поиск в фоновом потоке, разбор LRC.
//! Готовый результат забирается опросом из такта панели — своих таймеров нет.
//! В журнал — только числа: названия треков и тексты не пишем.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::DirectWrite::{DWRITE_HIT_TEST_METRICS, IDWriteTextLayout};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Строка песни: с какой секунды и что поют. Пустой текст — проигрыш.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Line {
    pub at: f64,
    pub text: String,
    /// когда допевают, если сервис это знает
    pub end: Option<f64>,
    /// слова или слоги со временем; пусто — время букв прикидываем
    pub words: Vec<Word>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub at: f64,
    pub end: Option<f64>,
    pub text: String,
}

/// Чей текст (у LRCLIB подписи нет).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Credit {
    pub by: &'static str,
    pub writers: String,
    pub uploader: String,
    pub maker: String,
}

/// Когда загорается каждая буква (единица UTF-16): начало и конец.
pub type Times = Vec<(f64, f64)>;

impl Line {
    pub fn times(&self, next: Option<f64>) -> Times {
        let text: Vec<u16> = self.text.encode_utf16().collect();
        if !self.words.is_empty() {
            return self.by_words(&text, next);
        }
        // строку поют почти всю паузу до следующей, но не медленнее 0,22 с на букву
        let gap = next.map_or(4.0, |n| n - self.at);
        let span = match self.end {
            Some(e) => e - self.at,
            None => (gap * 0.85).min((text.len() as f64 * 0.22).max(1.5)).max(0.8),
        };
        // пробел не поётся
        let space = |c: u16| c == 32 || c == 160;
        let step = span / text.iter().filter(|c| !space(**c)).count().max(1) as f64;
        let mut t = self.at;
        let mut one = |c: &u16| {
            let a = t;
            t += if space(*c) { 0.0 } else { step };
            (a, t)
        };
        text.iter().map(&mut one).collect()
    }

    fn by_words(&self, text: &[u16], next: Option<f64>) -> Times {
        let last = self.end.or(next).unwrap_or(self.at + 4.0);
        let mut out: Times = Vec::with_capacity(text.len());
        for (n, w) in self.words.iter().enumerate() {
            let word: Vec<u16> = w.text.trim().encode_utf16().collect();
            let from = out.len();
            if word.is_empty() || from >= text.len() {
                continue;
            }
            // слово чуть отличается от строки — идём по порядку
            let at = text[from..].windows(word.len()).position(|x| x == word).map_or(from, |i| i + from);
            let len = word.len().min(text.len() - at);
            let mut end = self.words.get(n + 1).map_or(last, |x| x.at);
            end = w.end.map_or(end, |e| e.min(end));
            // протяжная нота не должна «висеть» дольше разумного
            end = end.min(w.at + (len as f64 * 0.35 + 0.3).max(0.35));
            if end <= w.at {
                end = w.at + 0.2;
            }
            out.resize(at, (w.at, w.at));
            let step = (end - w.at) / len as f64;
            out.extend((0..len).map(|i| (w.at + step * i as f64, w.at + step * (i + 1) as f64)));
        }
        let e = out.last().map_or(last, |t| t.1);
        out.resize(text.len(), (e, e));
        out
    }
}

/// Сколько букв уже спето — с долей текущей.
pub fn sung(t: &[(f64, f64)], pos: f64) -> f32 {
    let Some(i) = t.iter().rposition(|x| x.0 < pos) else { return 0.0 };
    let (a, b) = t[i];
    i as f32 + ((pos - a) / (b - a).max(0.001)).clamp(0.0, 1.0) as f32
}

/// Где в раскладке граница спетого: (x, верх строки, высота строки).
pub fn edge(lay: &IDWriteTextLayout, n: f32) -> Option<(f32, f32, f32)> {
    let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
    unsafe { lay.HitTestTextPosition(n as u32, false, &mut x, &mut y, &mut m).ok()? };
    Some((m.left + m.width * n.fract(), m.top, m.height))
}

pub type Lines = Arc<Vec<Line>>;

/// Ответ потока: ключ трека и строки (None — текста нет, Err — сеть упала).
type Reply = (String, Result<Song, ()>);

/// Строки и подпись; `Later` в ответе — не запоминать: в другой раз сервис может ответить.
#[derive(Clone, Default)]
struct Song {
    lines: Option<Lines>,
    credit: Option<Arc<Credit>>,
    later: bool,
}

#[derive(Default)]
pub struct Lyrics {
    key: String,
    reply: Arc<Mutex<Option<Reply>>>,
    cache: HashMap<String, Song>,
    /// с каким ключом Spicy Lyrics искали
    spicy: u32,
    /// Ищем текст для текущего трека.
    pub loading: bool,
    /// Строки текущего трека; None — текста нет (или ещё ищем).
    pub lines: Option<Lines>,
    /// Подпись Spicy Lyrics; None — LRCLIB.
    pub credit: Option<Arc<Credit>>,
}

impl Lyrics {
    /// Сменился трек: взять текст из запомненных или пустить поиск. `true` — состояние поменялось.
    pub fn want(&mut self, artist: &str, title: &str, dur: f64) -> bool {
        let title = clean_title(title);
        let key = format!("{artist}|{title}");
        let v = crate::spicy::version();
        if v != self.spicy {
            self.spicy = v;
            self.cache.clear();
        } else if key == self.key {
            return false;
        }
        self.key = key.clone();
        self.credit = None;
        if title.is_empty() {
            self.loading = false;
            self.lines = None;
            return true;
        }
        if let Some(c) = self.cache.get(&key) {
            self.loading = false;
            (self.lines, self.credit) = (c.lines.clone(), c.credit.clone());
            return true;
        }
        // тесты в сеть не ходят
        if cfg!(test) {
            self.loading = false;
            self.lines = None;
            return true;
        }
        self.loading = true;
        let reply = self.reply.clone();
        let artist = clean_artist(artist);
        std::thread::spawn(move || {
            let r = song(&artist, &title, dur);
            if let Ok(mut g) = reply.lock() {
                *g = Some((key, r));
            }
        });
        true
    }

    /// Забрать готовый ответ потока. `true` — текст пришёл (или выяснилось, что его нет).
    pub fn poll(&mut self) -> bool {
        let Some((key, r)) = self.reply.try_lock().ok().and_then(|mut g| g.take()) else {
            return false;
        };
        let ok = r.is_ok();
        let r = r.unwrap_or_default();
        if ok && !r.later {
            // программа работает днями — не копим тексты всех песен подряд
            if self.cache.len() >= 300 {
                self.cache.clear();
            }
            self.cache.insert(key.clone(), r.clone());
        }
        if key != self.key {
            return false; // ответ на прошлый трек
        }
        self.loading = false;
        (self.lines, self.credit) = (r.lines, r.credit);
        true
    }

    #[cfg(test)]
    pub fn pretend(&mut self, lines: Lines, credit: Credit) {
        (self.lines, self.credit, self.loading) = (Some(lines), Some(Arc::new(credit)), false);
    }
}

fn song(artist: &str, title: &str, dur: f64) -> Result<Song, ()> {
    use crate::spicy::Answer;
    let later = match crate::spicy::find(artist, title, dur) {
        Answer::Ok(l, c) => {
            return Ok(Song {
                lines: Some(Arc::new(l)),
                credit: Some(Arc::new(c)),
                later: false,
            });
        }
        a => matches!(a, Answer::Later),
    };
    Ok(Song {
        lines: fetch(artist, title, dur)?,
        credit: None,
        later,
    })
}

fn fetch(artist: &str, title: &str, dur: f64) -> Result<Option<Lines>, ()> {
    let t0 = std::time::Instant::now();
    let mut path = format!("/api/search?track_name={}", enc(title));
    if !artist.is_empty() {
        path += &format!("&artist_name={}", enc(artist));
    }
    let mut body = http_get("lrclib.net", &path).ok_or(())?;
    // по исполнителю ничего (у плеера бывает «Исполнитель — Topic», feat. и т. п.) — ищем общим запросом
    if !artist.is_empty() && !contains(&body, b"syncedLyrics\":\"") {
        body = http_get("lrclib.net", &format!("/api/search?q={}", enc(&format!("{artist} {title}")))).ok_or(())?;
    }
    crate::journal::debug("lyrics", &format!("поиск за {} мс, {} КБ", t0.elapsed().as_millis(), body.len() / 1024));
    let json: serde_json::Value = serde_json::from_slice(&body).map_err(|_| ())?;
    let lines = pick(&json, dur).map(|s| parse(&s)).filter(|l| !l.is_empty());
    crate::journal::debug("lyrics", &format!("lrclib: {} строк", lines.as_ref().map_or(0, Vec::len)));
    Ok(lines.map(Arc::new))
}

/// Из найденного — синхронизированный текст с длительностью ближе всего к треку.
fn pick(json: &serde_json::Value, dur: f64) -> Option<String> {
    let mut best: Option<(f64, &str)> = None;
    for it in json.as_array()? {
        let Some(s) = it.get("syncedLyrics").and_then(|v| v.as_str()) else { continue };
        let d = it.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let diff = if dur > 0.0 { (d - dur).abs() } else { 0.0 };
        if best.is_none_or(|(b, _)| diff < b) {
            best = Some((diff, s));
        }
    }
    best.map(|(_, s)| s.to_string())
}

/// Разбор LRC: «[мм:сс.хх]текст» построчно.
pub fn parse(lrc: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for raw in lrc.split('\n') {
        let t = raw.trim();
        let Some(rest) = t.strip_prefix('[') else { continue };
        let Some(close) = rest.find(']') else { continue };
        let (stamp, text) = (&rest[..close], &rest[close + 1..]);
        let Some((m, s)) = stamp.split_once(':') else { continue };
        let (Ok(m), Ok(s)) = (m.parse::<u32>(), s.parse::<f64>()) else { continue };
        if !m_digits(stamp) {
            continue;
        }
        out.push(Line {
            at: m as f64 * 60.0 + s,
            text: text.trim().to_string(),
            ..Default::default()
        });
    }
    out
}

/// В метке только цифры, двоеточие и точка (как регулярка C#-версии).
fn m_digits(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.')
}

/// Убрать из названия «(Official Video)», «[Lyrics]» и т. п.
fn clean_title(t: &str) -> String {
    const TAGS: [&str; 8] = ["official", "lyric", "audio", "video", "mv", "clip", "hd", "4k"];
    let mut s = t.to_string();
    let mut from = 0;
    while let Some(i) = s[from..].find(['(', '[']).map(|i| i + from) {
        let close = if s[i..].starts_with('(') { ')' } else { ']' };
        let Some(j) = s[i..].find(close).map(|j| j + i) else { break };
        let inner = s[i + 1..j].to_lowercase();
        if TAGS.iter().any(|k| inner.starts_with(k)) {
            let start = s[..i].trim_end().len();
            s.replace_range(start..=j, "");
            from = start;
        } else {
            from = j + 1;
        }
    }
    s.trim().to_string()
}

/// «Исполнитель - Topic» (так подписывает YouTube) → «Исполнитель».
fn clean_artist(a: &str) -> String {
    let t = a.trim();
    let low = t.to_lowercase();
    if low.ends_with("topic")
        && let Some(i) = t.rfind('-')
        && t[i + 1..].trim().eq_ignore_ascii_case("topic")
    {
        return t[..i].trim().to_string();
    }
    t.to_string()
}

fn contains(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

/// Кодирование для адреса (RFC 3986, байты UTF-8).
pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o += &format!("%{b:02X}");
        }
    }
    o
}

/// HTTPS GET через WinHTTP (системный прокси). Ответы с разметкой бывают по нескольку мегабайт.
fn http_get(host: &str, path: &str) -> Option<Vec<u8>> {
    struct H(*mut core::ffi::c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }
    unsafe {
        let s = H(WinHttpOpen(
            w!("Isle/0.4 (desktop island app)"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if s.0.is_null() {
            return None;
        }
        // через VPN 10 с не хватало
        let _ = WinHttpSetTimeouts(s.0, 30000, 30000, 30000, 30000);
        let c = H(WinHttpConnect(s.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if c.0.is_null() {
            return None;
        }
        let r = H(WinHttpOpenRequest(
            c.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if r.0.is_null() {
            return None;
        }
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).ok()?;
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).ok()?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > 32 * 1024 * 1024 {
                return None;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn разбор_lrc() {
        let l = parse("[00:12.50] Первая\n[01:02.00]Вторая\r\n[ar:кто-то]\nмусор\n[02:00.00]");
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].at, 12.5);
        assert_eq!(l[0].text, "Первая");
        assert_eq!(l[1].at, 62.0);
        assert_eq!(l[2].text, "");
    }

    #[test]
    fn караоке_по_словам() {
        let w = |at: f64, end: f64, t: &str| Word {
            at,
            end: Some(end),
            text: t.into(),
        };
        let l = Line {
            at: 10.0,
            text: "Привет, мир".into(),
            end: Some(13.0),
            words: vec![w(10.0, 10.6, "При"), w(10.6, 11.2, "вет,"), w(12.0, 12.6, "мир")],
        };
        let t = l.times(None);
        assert_eq!(t.len(), 11);
        assert_eq!(sung(&t, 9.0), 0.0);
        assert!((sung(&t, 10.3) - 1.5).abs() < 0.01);
        // между словами закраска ждёт на границе
        assert!((sung(&t, 11.8) - 7.0).abs() < 0.01);
        assert!((sung(&t, 12.3) - 9.5).abs() < 0.01);
        assert!((sung(&t, 20.0) - 11.0).abs() < 0.01);
        // без разметки время делится по буквам
        let l = Line {
            at: 5.0,
            text: "аб вг".into(),
            ..Default::default()
        };
        let t = l.times(Some(7.0));
        assert!((t[4].1 - 6.5).abs() < 0.01 && t[2].0 == t[2].1);
    }

    #[test]
    fn чистка_названия() {
        assert_eq!(clean_title("Song (Official Video)"), "Song");
        assert_eq!(clean_title("Song [Lyrics] (feat. X)"), "Song (feat. X)");
        assert_eq!(clean_artist("Artist - Topic"), "Artist");
        assert_eq!(enc("a b/ё"), "a%20b%2F%D1%91");
    }
}
