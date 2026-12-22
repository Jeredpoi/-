//! Тексты с разметкой по слогам из Spicy Lyrics (developers.spicylyrics.org). Как `SpicyLyrics` в C#.
//! Сервис отказал или текста нет — берётся LRCLIB. По условиям сервиса источник всегда подписан рядом с текстом.
//! В журнал — только статусы: ни названий, ни текстов.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::http::Session;
use crate::journal;
use crate::lyrics::{Credit, Line, Word, enc};
use serde_json::Value;

pub const SITE: &str = "https://spicylyrics.org";
pub const KEYS: &str = "https://developers.spicylyrics.org/dashboard/applications";
const API: &str = "https://api.spicylyrics.org/v1";
/// Публичный ключ Isle: по задумке сервиса он лежит в самой программе, лимит считается по адресу.
const BUILT_IN: &str = "sl_pk_cfLOB_sPC_eCLc_-E5Y_ftVlz-6OO2K7RZGvDgdOP4M";

struct State {
    until: Option<Instant>,
    backoff: Duration,
    /// свой ключ не принят
    refused: bool,
}

const MINUTE: Duration = Duration::from_secs(60);

static STATE: Mutex<State> = Mutex::new(State {
    until: None,
    backoff: MINUTE,
    refused: false,
});
/// меняется вместе с ключом
static VERSION: AtomicU32 = AtomicU32::new(0);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn version() -> u32 {
    VERSION.load(Relaxed)
}

pub fn refused() -> bool {
    state().refused
}

/// Ключ сменили: забыть отказ и спросить текст заново.
pub fn key_changed() {
    *state() = State {
        until: None,
        backoff: MINUTE,
        refused: false,
    };
    VERSION.fetch_add(1, Relaxed);
}

pub enum Answer {
    Ok(Vec<Line>, Credit),
    None,
    /// не вышло сейчас — в другой раз может получиться
    Later,
}

pub fn find(artist: &str, title: &str, dur: f64) -> Answer {
    if state().until.is_some_and(|t| t > Instant::now()) {
        return Answer::Later;
    }
    let own = crate::ai::secret(&crate::settings::load(), "SpicyKeyProtected");
    let key = if own.is_empty() { BUILT_IN } else { &own };
    match ask(key, artist, title, dur) {
        Ok(a) => {
            let mut s = state();
            (s.backoff, s.refused) = (MINUTE, false);
            a
        }
        Err((status, wait)) => {
            let mut s = state();
            s.refused = matches!(status, 401 | 403) && !own.is_empty();
            let pause = match status {
                401 | 403 => MINUTE * 360,
                400 => MINUTE * 30,
                _ => {
                    let p = s.backoff.max(wait);
                    s.backoff = (s.backoff * 2).min(MINUTE * 15);
                    p
                }
            };
            s.until = Some(Instant::now() + pause);
            journal::info("spicy", &format!("статус {status}, пауза {} мин", pause.as_secs() / 60));
            Answer::Later
        }
    }
}

type Fail = (u32, Duration);

fn ask(key: &str, artist: &str, title: &str, dur: f64) -> Result<Answer, Fail> {
    let s = Session::new("Isle/0.4 (desktop island app)", 10_000).map_err(|_| (0, MINUTE))?;
    let get = |path: &str| -> Result<(u32, Value), Fail> {
        let head = format!("Bearer {key}");
        let r = s
            .send("GET", &format!("{API}/{path}"), &[("Authorization", &head)], &[])
            .map_err(|_| (0, MINUTE))?;
        let wait = r.header("Retry-After").and_then(|v| v.parse().ok()).unwrap_or(0);
        match r.status {
            200 => {
                let mut v: Value = serde_json::from_str(&r.body).unwrap_or_default();
                Ok((200, v["Body"].take()))
            }
            404 => Ok((404, Value::Null)),
            n => Err((n, Duration::from_secs(wait))),
        }
    };
    if let Some(id) = crate::spotify::track_id(title) {
        return text(&get, &id);
    }
    let mut q = format!("tracks/search?title={}&limit=3", enc(title));
    if !artist.is_empty() {
        q += &format!("&artist={}", enc(artist));
    }
    if dur > 5.0 {
        q += &format!("&duration={dur:.3}");
    }
    let (_, found) = get(&q)?;
    let first = &found["results"][0];
    // только точное совпадение: у другой версии песни другое время
    let Some(id) = first["id"].as_str().filter(|_| first["tier"] == "exact") else {
        journal::debug("spicy", "точного совпадения нет");
        return Ok(Answer::None);
    };
    text(&get, id)
}

fn text(get: &impl Fn(&str) -> Result<(u32, Value), Fail>, id: &str) -> Result<Answer, Fail> {
    let (_, body) = get(&format!("lyrics/{}", enc(id)))?;
    let lines = map(&body);
    let by_word = lines.iter().any(|l| !l.words.is_empty());
    journal::info("spicy", &format!("{} строк, по словам: {}", lines.len(), if by_word { "да" } else { "нет" }));
    Ok(if lines.is_empty() { Answer::None } else { Answer::Ok(lines, credit(&body)) })
}

fn credit(body: &Value) -> Credit {
    let who = |k: &str| body["UploadAttribution"][k]["username"].as_str().unwrap_or("").trim().to_string();
    let ours = body["source"] == "spicy_lyrics";
    let writers: Vec<_> = body["SongWriters"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).collect();
    Credit {
        by: match body["source"].as_str() {
            Some("apple_music") => "Apple Music",
            Some("spotify") => "Spotify",
            Some("spicy_lyrics") => "сообщество",
            _ => "",
        },
        writers: writers.join(", "),
        uploader: if ours { who("Uploader") } else { String::new() },
        maker: if ours { who("Maker") } else { String::new() },
    }
}

/// Разметка сервиса → наши строки. Текст без времени не подходит — пусто.
fn map(body: &Value) -> Vec<Line> {
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str()?.parse().ok());
    let syllables = body["Type"] == "Syllable";
    if !syllables && body["Type"] != "Line" {
        return Vec::new();
    }
    let mut out = Vec::new();
    for g in body["Content"].as_array().into_iter().flatten().filter(|g| g["Type"] == "Vocal") {
        let src = if syllables { &g["Lead"] } else { g };
        let mut line = Line {
            end: num(&src["EndTime"]),
            ..Default::default()
        };
        if syllables {
            for s in src["Syllables"].as_array().into_iter().flatten() {
                let (Some(t), Some(at)) = (s["Text"].as_str().map(str::trim).filter(|t| !t.is_empty()), num(&s["StartTime"])) else {
                    continue;
                };
                line.text += t;
                // слоги одного слова идут без пробела
                if s["IsPartOfWord"] != true {
                    line.text.push(' ');
                }
                line.words.push(Word {
                    at,
                    end: num(&s["EndTime"]).filter(|e| *e > at),
                    text: t.into(),
                });
            }
        } else {
            line.text = src["Text"].as_str().unwrap_or("").into();
        }
        line.text = line.text.trim().into();
        let first = line.words.first().map(|w| w.at);
        let Some(at) = num(&src["StartTime"]).into_iter().chain(first).reduce(f64::min) else {
            continue;
        };
        if line.text.is_empty() {
            continue;
        }
        line.at = at;
        line.end = line.end.filter(|e| *e > at);
        out.push(line);
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    // длинный проигрыш между строками — отдельной пустой строкой, иначе прошлая горит всё это время
    let mut all: Vec<Line> = Vec::with_capacity(out.len() + 8);
    for l in out {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn разметка_по_слогам() {
        let v = serde_json::json!({"Type": "Syllable", "source": "spicy_lyrics", "SongWriters": ["А", "Б"],
            "UploadAttribution": {"Maker": {"username": "кто-то"}},
            "Content": [
                {"Type": "Vocal", "Lead": {"StartTime": 20.0, "EndTime": 22.0, "Syllables": [{"Text": "Да", "StartTime": 20.0, "EndTime": 22.0}]}},
                {"Type": "Vocal", "Lead": {"StartTime": 10.0, "EndTime": 12.0, "Syllables": [
                    {"Text": "При", "StartTime": 10.0, "EndTime": 10.5, "IsPartOfWord": true},
                    {"Text": "вет", "StartTime": 10.5, "EndTime": 11.0},
                    {"Text": "мир", "StartTime": 11.2, "EndTime": 12.0}]}}]});
        let l = map(&v);
        assert_eq!(l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Привет мир", "", "Да"]);
        assert_eq!((l[0].words.len(), l[1].at), (3, 12.3));
        let c = credit(&v);
        assert_eq!((c.by, c.writers.as_str(), c.maker.as_str()), ("сообщество", "А, Б", "кто-то"));
        assert!(map(&serde_json::json!({"Type": "Static", "Lines": []})).is_empty());
    }
}
