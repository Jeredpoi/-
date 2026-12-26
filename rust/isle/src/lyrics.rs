//! Текст песни: Lastwave (`lastwave.rs`), LRCLIB, запасным Spicy Lyrics (`spicy.rs`). Как `LyricsService` в C#-версии: поиск в фоновом потоке, разбор LRC.
//! Готовый результат забирается опросом из такта панели — своих таймеров нет.
//! В журнал — только числа: названия треков и тексты не пишем.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// Чей текст.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Credit {
    /// сервис и его сайт
    pub from: &'static str,
    pub site: &'static str,
    /// откуда текст у самого сервиса
    pub by: &'static str,
    pub writers: String,
    pub uploader: String,
    pub maker: String,
}

/// Когда загорается каждая буква (единица UTF-16): начало и конец.
pub type Times = Vec<(f64, f64)>;

impl Line {
    /// Строка из слов: текст собирается из них же, чтобы буквы и время не разошлись.
    pub fn sung(at: f64, end: Option<f64>, text: &str, mut words: Vec<Word>) -> Option<Self> {
        let text: String = if words.is_empty() {
            text.into()
        } else {
            words.iter().map(|w| w.text.as_str()).collect()
        };
        let text = text.trim().to_string();
        for w in &mut words {
            w.text = w.text.trim().into();
        }
        let at = words.first().map_or(at, |w| w.at.min(at));
        // «♪» и прочие значки вместо слов — это проигрыш, а не строка
        text.contains(char::is_alphanumeric).then(|| Self {
            at,
            text,
            end: end.filter(|e| *e > at),
            words,
        })
    }

    /// `pace` — сколько секунд в этой песне уходит на букву (см. `pace`).
    pub fn times(&self, next: Option<f64>, pace: f64) -> Times {
        let text: Vec<u16> = self.text.encode_utf16().collect();
        if !self.words.is_empty() {
            return self.by_words(&text, next);
        }
        let gap = next.map_or(4.0, |n| n - self.at);
        let span = match self.end {
            Some(e) => e - self.at,
            // после строки часто проигрыш: длину берём по скорости песни, а не до самой следующей строки
            None => (text.len() as f64 * pace * 1.1).max(0.8).min((gap * 0.92).max(0.3)),
        };
        // гласные тянутся, согласные коротки, пробел не поётся
        let step = span / text.iter().map(|c| heft(*c)).sum::<f64>().max(1.0);
        let mut t = self.at;
        let mut one = |c: &u16| {
            let a = t;
            t += heft(*c) * step;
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
            // пробел перед словом граница проезжает, а не перепрыгивает
            let gap = (w.at - 0.08).max(out.last().map_or(w.at, |t| t.1)).min(w.at);
            out.resize(at, (gap, w.at));
            let step = (end - w.at) / len as f64;
            out.extend((0..len).map(|i| (w.at + step * i as f64, w.at + step * (i + 1) as f64)));
        }
        let e = out.last().map_or(last, |t| t.1);
        out.resize(text.len(), (e, e));
        out
    }
}

/// По порядку, а длинный проигрыш между строками — отдельной пустой строкой, иначе прошлая горит всё это время.
pub fn with_gaps(mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut all: Vec<Line> = Vec::with_capacity(lines.len() + 8);
    for l in lines {
        if let Some(end) = all.last().and_then(|p| p.end)
            && l.at - end >= 4.0
        {
            all.push(Line {
                at: end + 0.3,
                ..Default::default()
            });
        }
        all.push(l);
    }
    all
}

/// Сколько времени берёт буква рядом с другими: слог держится на гласной.
fn heft(c: u16) -> f64 {
    match char::from_u32(c as u32).unwrap_or(' ').to_lowercase().next().unwrap_or(' ') {
        'а' | 'е' | 'ё' | 'и' | 'о' | 'у' | 'ы' | 'э' | 'ю' | 'я' | 'і' | 'ї' | 'є' | 'a' | 'e' | 'i' | 'o' | 'u' | 'y' => 1.7,
        // запятая — короткий вдох
        ',' | '.' | '!' | '?' | '…' | '—' => 0.6,
        'ь' | 'ъ' => 0.1,
        c if c.is_alphanumeric() => 1.0,
        _ => 0.0,
    }
}

/// Скорость пения, секунд на букву: по самым плотным строкам, где следующая начинается сразу за этой.
pub fn pace(lines: &[Line]) -> f64 {
    let mut v: Vec<f64> = lines
        .windows(2)
        .filter_map(|w| {
            let n = w[0].text.chars().count();
            (n >= 8 && w[1].at > w[0].at).then(|| (w[1].at - w[0].at) / n as f64)
        })
        .collect();
    if v.len() < 4 {
        return 0.11;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 4].clamp(0.05, 0.17)
}

/// Сколько букв уже спето — с долей текущей.
pub fn sung(t: &[(f64, f64)], pos: f64) -> f32 {
    let Some(i) = t.iter().rposition(|x| x.0 < pos) else { return 0.0 };
    let (a, b) = t[i];
    i as f32 + ((pos - a) / (b - a).max(0.001)).clamp(0.0, 1.0) as f32
}

/// Насколько буква «на голосе»: растёт, пока её поют, и плавно опадает следом. 0 — обычная, 1 — самая большая.
pub fn swell((a, b): (f64, f64), pos: f64) -> f32 {
    let soft = |p: f64| {
        let p = p.clamp(0.0, 1.0);
        p * p * (3.0 - 2.0 * p)
    };
    let up = soft((pos - a + 0.12) / 0.2);
    let down = soft((pos - b) / FADE);
    // долгую ноту подчёркиваем сильнее, скороговорку — едва
    let held = 0.6 + 0.4 * ((b - a - 0.06) / 0.2).clamp(0.0, 1.0);
    (up * (1.0 - down) * held) as f32
}

/// За сколько секунд спетая буква возвращается к обычному размеру.
pub const FADE: f64 = 0.45;

/// Три точки проигрыша: насколько горит каждая. `p` — пройденная доля проигрыша.
pub fn dots(p: f32) -> [f32; 3] {
    std::array::from_fn(|i| (p * 3.0 - i as f32).clamp(0.0, 1.0))
}

/// Слова строки: с какой буквы и по какую.
pub fn spans(text: &[u16]) -> Vec<std::ops::Range<usize>> {
    let mut at = 0;
    text.split(|c| *c == 32)
        .map(|w| {
            at += w.len() + 1;
            at - w.len() - 1..at - 1
        })
        .filter(|r| !r.is_empty())
        .collect()
}

/// Место буквы в раскладке: (x, верх строки, ширина, высота).
pub fn cell(lay: &IDWriteTextLayout, i: usize) -> Option<(f32, f32, f32, f32)> {
    let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
    unsafe { lay.HitTestTextPosition(i as u32, false, &mut x, &mut y, &mut m).ok()? };
    Some((m.left, m.top, m.width, m.height))
}

/// Где в раскладке граница спетого: (x, верх строки, высота строки).
pub fn edge(lay: &IDWriteTextLayout, n: f32) -> Option<(f32, f32, f32)> {
    let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
    unsafe { lay.HitTestTextPosition(n as u32, false, &mut x, &mut y, &mut m).ok()? };
    Some((m.left + m.width * n.fract(), m.top, m.height))
}

pub type Lines = Arc<Vec<Line>>;

/// Ответ потока: ключ трека, его длина при поиске и строки (None — текста нет, Err — сеть упала).
type Reply = (String, f64, Result<Song, ()>);

/// Сколько раз спросить ещё, если сеть подвела, и через сколько секунд.
const RETRIES: u32 = 3;
const RETRY: u64 = 15;

/// Строки и подпись; `Later` в ответе — не запоминать: в другой раз сервис может ответить.
#[derive(Clone, Default)]
struct Song {
    lines: Option<Lines>,
    credit: Option<Arc<Credit>>,
    later: bool,
    dur: f64,
}

/// Длины одной и той же записи: плеер узнаёт её не сразу и округляет.
fn close(a: f64, b: f64) -> bool {
    a <= 0.0 || b <= 0.0 || (a - b).abs() <= 2.0
}

#[derive(Default)]
pub struct Lyrics {
    key: String,
    /// исполнитель, название и длина для поиска
    ask: (String, String, f64),
    /// когда спросить ещё раз и сколько попыток было
    again: Option<Instant>,
    tries: u32,
    /// сколько раз уточняли длину
    moved: u32,
    /// ответы копятся: прошлый поиск не должен затереть нынешний
    reply: Arc<Mutex<Vec<Reply>>>,
    cache: HashMap<String, Song>,
    /// с каким ключом Spicy Lyrics искали
    spicy: u32,
    /// Ищем текст для текущего трека.
    pub loading: bool,
    /// Строки текущего трека; None — текста нет (или ещё ищем).
    pub lines: Option<Lines>,
    /// Чей это текст.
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
            // плеер прислал настоящую длину — у другой версии песни другое время строк
            // (у эфира длина растёт без конца — больше трёх раз не уточняем)
            if title.is_empty() || dur <= 0.0 || self.moved >= 3 || self.ask.2 > 0.0 && close(dur, self.ask.2) {
                return false;
            }
            self.ask.2 = dur;
            self.moved += 1;
            self.search();
            return false;
        }
        self.key = key.clone();
        self.ask = (clean_artist(artist), title.clone(), dur);
        (self.again, self.tries, self.moved) = (None, 0, 0);
        self.credit = None;
        if title.is_empty() {
            self.loading = false;
            self.lines = None;
            return true;
        }
        if let Some(c) = self.cache.get(&key).filter(|c| close(c.dur, dur)) {
            self.loading = false;
            (self.lines, self.credit) = (c.lines.clone(), c.credit.clone());
            return true;
        }
        // текст прошлой песни не держим: у новой его может и не быть
        self.lines = None;
        // тесты в сеть не ходят
        if cfg!(test) {
            self.loading = false;
            return true;
        }
        self.loading = true;
        self.search();
        true
    }

    fn search(&self) {
        if cfg!(test) {
            return;
        }
        let (reply, key, (artist, title, dur)) = (self.reply.clone(), self.key.clone(), self.ask.clone());
        std::thread::spawn(move || {
            let r = song(&artist, &title, dur);
            reply.lock().unwrap_or_else(|e| e.into_inner()).push((key, dur, r));
        });
    }

    /// Забрать готовый ответ потока. `true` — текст пришёл (или выяснилось, что его нет).
    pub fn poll(&mut self) -> bool {
        if self.again.is_some_and(|t| t <= Instant::now()) {
            self.again = None;
            self.search();
        }
        let got = self.reply.try_lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
        got.into_iter().fold(false, |any, r| self.accept(r) | any)
    }

    fn accept(&mut self, (key, dur, r): Reply) -> bool {
        let ok = r.is_ok();
        let mut r = r.unwrap_or_default();
        r.dur = dur;
        if ok && !r.later {
            // программа работает днями — не копим тексты всех песен подряд
            if self.cache.len() >= 300 {
                self.cache.clear();
            }
            self.cache.insert(key.clone(), r.clone());
        }
        if key != self.key || !close(dur, self.ask.2) {
            return false; // ответ на прошлый трек или на прежнюю длину
        }
        // не ответили — спросим ещё, а не оставим песню без слов до конца
        if (!ok || r.later && r.lines.is_none()) && self.tries < RETRIES {
            self.tries += 1;
            self.again = Some(Instant::now() + Duration::from_secs(RETRY));
        }
        if r.lines.is_none() && self.lines.is_some() {
            return false; // уточняли длину и ничего лучше не нашли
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

/// Сначала ищем время каждого слова: Lastwave, LRCLIB, Spicy Lyrics. Ни у кого нет — берём текст по строкам.
fn song(artist: &str, title: &str, dur: f64) -> Result<Song, ()> {
    use crate::{lastwave, spicy};
    let by_word = |l: &[Line]| l.iter().any(|l| !l.words.is_empty());
    let made = |lines: Vec<Line>, credit: Credit, later: bool| {
        Ok(Song {
            lines: Some(Arc::new(lines)),
            credit: Some(Arc::new(credit)),
            later,
            ..Default::default()
        })
    };
    let from = |from: &'static str, site: &'static str| Credit {
        from,
        site,
        ..Default::default()
    };
    let wave = || from("Lastwave Lyrics", lastwave::SITE);
    let lrc = || from("LRCLIB", "https://lrclib.net");
    let (mut later, mut plain) = (false, None);
    match lastwave::find(artist, title, dur) {
        lastwave::Answer::Ok(l) if by_word(&l) => return made(l, wave(), false),
        lastwave::Answer::Ok(l) => plain = Some(l),
        lastwave::Answer::None => {}
        lastwave::Answer::Later => later = true,
    }
    let open = fetch(artist, title, dur);
    if let Ok(Some(l)) = &open
        && by_word(l)
    {
        return made(l.clone(), lrc(), false);
    }
    // не от сообщества — время у Spicy Lyrics часто врёт: такой текст берём, только если другого нет совсем
    let mut spare = None;
    match spicy::find(artist, title, dur) {
        spicy::Answer::Ok(l, c) if c.by == spicy::PEOPLE && by_word(&l) => return made(l, c, later),
        spicy::Answer::Ok(l, c) => spare = Some((l, c)),
        spicy::Answer::None => {}
        spicy::Answer::Later => later = true,
    }
    if let Some(l) = plain {
        return made(l, wave(), later);
    }
    if let Ok(Some(l)) = open {
        return made(l, lrc(), later);
    }
    if let Some((l, c)) = spare {
        return made(l, c, later || open.is_err());
    }
    match open? {
        Some(l) => made(l, lrc(), later),
        None => Ok(Song { later, ..Default::default() }),
    }
}

fn fetch(artist: &str, title: &str, dur: f64) -> Result<Option<Vec<Line>>, ()> {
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
    let words = pick_words(&json, dur);
    let by_word = words.is_some();
    let lines = words.or_else(|| pick(&json, dur).map(|s| parse(&s)).filter(|l| !l.is_empty()));
    crate::journal::debug(
        "lyrics",
        &format!(
            "lrclib: {} строк, по словам: {}",
            lines.as_ref().map_or(0, Vec::len),
            if by_word { "да" } else { "нет" }
        ),
    );
    Ok(lines)
}

/// Из найденного — разметка по словам, если она от записи той же длины.
fn pick_words(json: &serde_json::Value, dur: f64) -> Option<Vec<Line>> {
    let far = |it: &serde_json::Value| (it["duration"].as_f64().unwrap_or(0.0) - dur).abs();
    let mut all: Vec<_> = json.as_array()?.iter().filter(|it| it["hasWordSync"] == true).collect();
    if dur > 0.0 {
        all.retain(|it| far(it) <= 2.0);
        all.sort_by(|a, b| far(a).total_cmp(&far(b)));
    }
    all.iter()
        .map(|it| parse_words(it["lyricsfile"].as_str().unwrap_or("")))
        .find(|l| l.iter().any(|l| !l.words.is_empty()))
}

/// Разбор Lyricsfile (YAML от LRCLIB): нужны только строки, слова и их время.
fn parse_words(file: &str) -> Vec<Line> {
    /// значение после «ключ:», без кавычек YAML; пробел в конце слова важен
    fn plain(v: &str) -> String {
        let v = v.trim();
        if let Some(s) = v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            return s.replace("''", "'");
        }
        if v.starts_with('"') {
            return serde_json::from_str(v).unwrap_or_default();
        }
        v.into()
    }
    #[derive(Default)]
    struct Raw {
        text: String,
        at: Option<f64>,
        end: Option<f64>,
        words: Vec<(String, Option<f64>, Option<f64>)>,
    }
    let mut raw: Vec<Raw> = Vec::new();
    // отступ строк песни; глубже — их слова
    let (mut inside, mut base) = (false, None);
    for l in file.lines() {
        let body = l.trim_start();
        let pad = l.len() - body.len();
        if pad == 0 && !body.starts_with('-') && !body.is_empty() {
            inside = body.trim_end() == "lines:";
            continue;
        }
        if !inside {
            continue;
        }
        let (new, body) = body.strip_prefix("- ").map_or((false, body), |b| (true, b));
        let deep = pad > *base.get_or_insert(pad) && (new || pad > base.unwrap_or(0) + 2);
        // у слова «- text» отступ больше, чем у строки, или такой же, как у ключа «words»
        let word = deep || !new && pad > base.unwrap_or(0) + 2;
        if new && word {
            if let Some(r) = raw.last_mut() {
                r.words.push(Default::default());
            }
        } else if new {
            raw.push(Raw::default());
        }
        let (Some(r), Some((k, v))) = (raw.last_mut(), body.split_once(':')) else {
            continue;
        };
        let ms = || v.trim().parse::<f64>().ok().map(|t| t / 1000.0);
        match (k, word, r.words.last_mut()) {
            ("text", true, Some(w)) => w.0 = plain(v),
            ("start_ms", true, Some(w)) => w.1 = ms(),
            ("end_ms", true, Some(w)) => w.2 = ms(),
            ("text", false, _) => r.text = plain(v),
            ("start_ms", false, _) => r.at = ms(),
            ("end_ms", false, _) => r.end = ms(),
            _ => {}
        }
    }
    let lines = raw.into_iter().filter_map(|r| {
        let words = r.words.into_iter().filter_map(|(text, at, end)| {
            let at = at?;
            let end = end.filter(|e| *e > at);
            (!text.trim().is_empty()).then_some(Word { at, end, text })
        });
        Line::sung(r.at?, r.end, &r.text, words.collect())
    });
    with_gaps(lines.collect())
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
        let t = l.times(None, 0.1);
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
        let t = l.times(Some(7.0), 0.2);
        assert!((t[4].1 - 6.1).abs() < 0.01 && t[2].0 == t[2].1);
        // дальше длинный проигрыш — строка не растягивается на него
        assert_eq!(l.times(Some(30.0), 0.2), t);
    }

    #[test]
    fn гласные_тянутся_дольше() {
        let l = Line {
            text: "та, т".into(),
            ..Default::default()
        };
        let t = l.times(Some(60.0), 0.3);
        let len = |i: usize| t[i].1 - t[i].0;
        assert!(len(1) > len(0) * 1.5 && len(2) < len(0) && len(3) == 0.0);
        assert!((len(0) - len(4)).abs() < 1e-9);
    }

    #[test]
    fn скорость_песни_по_плотным_строкам() {
        let line = |at: f64| Line {
            at,
            text: "двадцать букв строка".into(),
            ..Default::default()
        };
        let l: Vec<_> = [0.0, 2.0, 4.0, 14.0, 16.0, 30.0].map(line).into();
        assert!((pace(&l) - 0.1).abs() < 1e-9);
        assert_eq!(pace(&l[..3]), 0.11);
    }

    #[test]
    fn ответы_не_теряются_и_сеть_спрашивают_снова() {
        let lines = |t: &str| {
            Some(Arc::new(vec![Line {
                text: t.into(),
                ..Default::default()
            }]))
        };
        let song = |t: &str| {
            Ok(Song {
                lines: lines(t),
                ..Default::default()
            })
        };
        let mut l = Lyrics::default();
        l.want("а", "первая", 100.0);
        l.want("а", "вторая", 200.0);
        // ответ на прошлую песню пришёл последним — нынешний на месте
        l.reply
            .lock()
            .unwrap()
            .extend([("а|вторая".into(), 200.0, song("вторая")), ("а|первая".into(), 100.0, song("первая"))]);
        assert!(l.poll());
        assert_eq!(l.lines, lines("вторая"));
        // вторая попытка после сбоя сети назначена, найденное не пропало
        l.reply.lock().unwrap().push(("а|вторая".into(), 200.0, Err(())));
        assert!(!l.poll() && l.again.is_some() && l.lines.is_some());
        // следующая песня без слов: чужой текст ушёл сразу, и поиск закончился, а не висит
        l.want("а", "без слов", 300.0);
        assert!(l.lines.is_none());
        l.loading = true;
        l.reply.lock().unwrap().push(("а|без слов".into(), 300.0, Ok(Song::default())));
        assert!(l.poll() && !l.loading && l.lines.is_none());
    }

    #[test]
    fn слова_из_lyricsfile() {
        let head = "version: '1.0'\nmetadata:\n  title: Имя\n  duration_ms: 9000\nlines:\n";
        let tail = "plain: |-\n  - text: не сюда\n  start_ms: 5\n";
        // слова на одном отступе с ключом «words» и глубже — в YAML можно и так и так
        for pad in ["  ", "    "] {
            let w = |t: &str, at: u32| format!("{pad}- text: {t}\n{pad}  start_ms: {at}\n");
            let file = format!(
                "{head}- text: Don''t\n  start_ms: 1000\n  end_ms: 3000\n  words:\n{}{}- text: 'Да: нет'\n  start_ms: 8000\n{tail}",
                w("'Don''t '", 1100),
                w("\"stop\"", 2000),
            );
            let l = parse_words(&file);
            assert_eq!(l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Don't stop", "", "Да: нет"]);
            assert_eq!((l[0].at, l[0].end, l[0].words.len()), (1.0, Some(3.0), 2));
            assert_eq!((l[0].words[1].at, l[0].words[1].text.as_str()), (2.0, "stop"));
            // версия другой длины не подходит
            let json = serde_json::json!([{"duration": 200.0, "hasWordSync": true, "lyricsfile": file}]);
            assert!(pick_words(&json, 230.0).is_none() && pick_words(&json, 201.0).is_some());
        }
    }

    #[test]
    fn буква_растёт_и_опадает() {
        let t = (10.0, 10.3);
        assert_eq!((swell(t, 9.8), swell(t, 10.3 + FADE)), (0.0, 0.0));
        assert!(swell(t, 10.2) > 0.95);
        assert!(swell(t, 10.5) < swell(t, 10.35));
        // скороговорка подрастает слабее протяжной ноты
        assert!(swell((10.0, 10.06), 10.06) < 0.65);
        let line: Vec<u16> = "Да  же ты".encode_utf16().collect();
        assert_eq!(spans(&line), [0..2, 4..6, 7..9]);
        assert_eq!(dots(0.0), [0.0; 3]);
        assert_eq!(dots(0.5), [1.0, 0.5, 0.0]);
        assert_eq!(dots(1.0), [1.0; 3]);
    }

    #[test]
    fn чистка_названия() {
        assert_eq!(clean_title("Song (Official Video)"), "Song");
        assert_eq!(clean_title("Song [Lyrics] (feat. X)"), "Song (feat. X)");
        assert_eq!(clean_artist("Artist - Topic"), "Artist");
        assert_eq!(enc("a b/ё"), "a%20b%2F%D1%91");
    }
}
