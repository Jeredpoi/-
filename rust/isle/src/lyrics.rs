//! Текст песни из LRCLIB (как `LyricsService` в C#-версии): поиск в фоновом потоке, разбор LRC.
//! Готовый результат забирается опросом из такта панели — своих таймеров нет.
//! В журнал — только числа: названия треков и тексты не пишем.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Строка песни: с какой секунды и что поют. Пустой текст — проигрыш.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: f64,
    pub text: String,
}

pub type Lines = Arc<Vec<Line>>;

/// Ответ потока: ключ трека и строки (None — текста нет, Err — сеть упала).
type Reply = (String, Result<Option<Lines>, ()>);

#[derive(Default)]
pub struct Lyrics {
    key: String,
    reply: Arc<Mutex<Option<Reply>>>,
    cache: HashMap<String, Option<Lines>>,
    /// Ищем текст для текущего трека.
    pub loading: bool,
    /// Строки текущего трека; None — текста нет (или ещё ищем).
    pub lines: Option<Lines>,
}

impl Lyrics {
    /// Сменился трек: взять текст из запомненных или пустить поиск. `true` — состояние поменялось.
    pub fn want(&mut self, artist: &str, title: &str, dur: f64) -> bool {
        let title = clean_title(title);
        let key = format!("{artist}|{title}");
        if key == self.key {
            return false;
        }
        self.key = key.clone();
        if title.is_empty() {
            self.loading = false;
            self.lines = None;
            return true;
        }
        if let Some(c) = self.cache.get(&key) {
            self.loading = false;
            self.lines = c.clone();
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
            let r = fetch(&artist, &title, dur);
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
        let lines = r.unwrap_or(None);
        if ok {
            // программа работает днями — не копим тексты всех песен подряд
            if self.cache.len() >= 300 {
                self.cache.clear();
            }
            self.cache.insert(key.clone(), lines.clone());
        }
        if key != self.key {
            return false; // ответ на прошлый трек
        }
        self.loading = false;
        self.lines = lines;
        true
    }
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
    fn чистка_названия() {
        assert_eq!(clean_title("Song (Official Video)"), "Song");
        assert_eq!(clean_title("Song [Lyrics] (feat. X)"), "Song (feat. X)");
        assert_eq!(clean_artist("Artist - Topic"), "Artist");
        assert_eq!(enc("a b/ё"), "a%20b%2F%D1%91");
    }
}
