//! Тексты со временем каждого слова из Lastwave Lyrics (clashgram.org): открытый каталог без ключа.
//! По условиям сервиса рядом с текстом стоит его имя со ссылкой, а на отказ 429 мы ждём, сколько он просит.
//! В журнал — только статусы: ни названий, ни текстов.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::http::Session;
use crate::journal;
use crate::lyrics::{Line, Word, enc, with_gaps};
use serde_json::Value;

pub const SITE: &str = "https://clashgram.org";
const MINUTE: Duration = Duration::from_secs(60);

/// До какого времени не спрашивать: сервис отказал или не ответил.
static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

pub enum Answer {
    Ok(Vec<Line>),
    None,
    /// не вышло сейчас — в другой раз может получиться
    Later,
}

pub fn find(artist: &str, title: &str, dur: f64) -> Answer {
    let until = || UNTIL.lock().unwrap_or_else(|e| e.into_inner());
    if until().is_some_and(|t| t > Instant::now()) {
        return Answer::Later;
    }
    // без исполнителя сервис не ищет, а угадывать не надо
    if artist.is_empty() {
        return Answer::None;
    }
    match ask(artist, title, dur) {
        Ok(a) => a,
        Err((status, wait)) => {
            let pause = wait.clamp(MINUTE, MINUTE * 60);
            *until() = Some(Instant::now() + pause);
            journal::info("lastwave", &format!("статус {status}, пауза {} мин", pause.as_secs() / 60));
            Answer::Later
        }
    }
}

fn ask(artist: &str, title: &str, dur: f64) -> Result<Answer, (u32, Duration)> {
    let s = Session::new("Isle/0.4 (desktop island app)", 8_000).map_err(|_| (0, MINUTE))?;
    let mut url = format!("{SITE}/v1/lyrics?title={}&artist={}", enc(title), enc(artist));
    if dur > 5.0 {
        url += &format!("&duration={dur:.0}");
    }
    let t0 = Instant::now();
    let r = s.send("GET", &url, &[], &[]).map_err(|_| (0, MINUTE))?;
    match r.status {
        200 => {}
        400 | 404 => {
            journal::debug("lastwave", "текста нет");
            return Ok(Answer::None);
        }
        n => {
            let wait = r.header("Retry-After").and_then(|v| v.parse().ok()).unwrap_or(0);
            return Err((n, Duration::from_secs(wait)));
        }
    }
    let v: Value = serde_json::from_str(&r.body).unwrap_or_default();
    // у другой версии песни другое время строк
    let len = v["durationMs"].as_f64().unwrap_or(0.0) / 1000.0;
    if dur > 5.0 && len > 0.0 && (len - dur).abs() > 3.0 {
        journal::debug("lastwave", "только другая версия песни");
        return Ok(Answer::None);
    }
    let lines = map(&v);
    let words = lines.iter().any(|l| !l.words.is_empty());
    journal::info(
        "lastwave",
        &format!(
            "{} строк, по словам: {}, {} мс",
            lines.len(),
            if words { "да" } else { "нет" },
            t0.elapsed().as_millis()
        ),
    );
    Ok(if lines.is_empty() { Answer::None } else { Answer::Ok(lines) })
}

/// Ответ сервиса → наши строки. Подпевка идёт поверх основной строки, её пропускаем.
fn map(v: &Value) -> Vec<Line> {
    let sec = |v: &Value| v.as_f64().map(|t| t / 1000.0);
    let mut out = Vec::new();
    for l in v["lines"].as_array().into_iter().flatten().filter(|l| l["isBg"] != true) {
        let Some(at) = sec(&l["start"]) else { continue };
        let words: Vec<Word> = l["words"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| {
                let at = sec(&w["start"])?;
                let text = w["text"].as_str()?.to_string();
                let end = sec(&w["end"]).filter(|e| *e > at);
                (!text.trim().is_empty()).then_some(Word { at, end, text })
            })
            .collect();
        out.extend(Line::sung(at, sec(&l["end"]), l["text"].as_str().unwrap_or(""), words));
    }
    with_gaps(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn строки_и_слова() {
        let v = serde_json::json!({"syncType": "word", "lines": [
            {"start": 20000, "end": 22000, "text": "Да", "isBg": false},
            {"start": 10500, "end": 11000, "text": "(эй)", "isBg": true},
            {"start": 10000, "end": 12000, "text": "Привет, мир", "isBg": false,
             "words": [{"text": "Привет, ", "start": 10000}, {"text": "мир", "start": 11200, "end": 12000}]}]});
        let l = map(&v);
        assert_eq!(l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Привет, мир", "", "Да"]);
        assert_eq!(
            l[0].words[1],
            Word {
                at: 11.2,
                end: Some(12.0),
                text: "мир".into()
            }
        );
        assert_eq!((l[0].end, l[1].at), (Some(12.0), 12.3));
        assert!(l[2].words.is_empty());
        assert!(map(&serde_json::json!({"error": "not found"})).is_empty());
    }
}
