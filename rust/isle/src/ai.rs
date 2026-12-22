//! Сервисы ИИ: адреса и ключи из настроек, тексты ошибок, лимиты и расстановка знаков — как `AiService` C#-версии.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::http::{Reply, Session};
use crate::settings::Settings;
use serde_json::{Value, json};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

const GROQ: &str = "https://api.groq.com/openai/v1";
const AGENT: &str = "Isle";

/// Поле настроек строкой; нет или пусто — `or`.
pub fn text(s: &Settings, key: &str, or: &str) -> String {
    match s.rest.get(key).and_then(Value::as_str) {
        Some(v) if !v.trim().is_empty() => v.trim().into(),
        _ => or.into(),
    }
}

pub fn flag(s: &Settings, key: &str, or: bool) -> bool {
    s.rest.get(key).and_then(Value::as_bool).unwrap_or(or)
}

/// Ключ, который C#-версия положила в настройки под защитой Windows (DPAPI).
pub fn secret(s: &Settings, key: &str) -> String {
    let open = || -> Option<String> {
        let mut raw = unbase64(s.rest.get(key)?.as_str()?)?;
        let from = CRYPT_INTEGER_BLOB {
            cbData: raw.len() as u32,
            pbData: raw.as_mut_ptr(),
        };
        let mut to = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&from, None, None, None, None, 0, &mut to).ok()?;
            let v = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(to.pbData.cast())));
            String::from_utf8(v).ok()
        }
    };
    open().unwrap_or_default().trim().to_string()
}

fn unbase64(s: &str) -> Option<Vec<u8>> {
    let (mut acc, mut bits, mut out) = (0u32, 0, Vec::new());
    for c in s.trim().trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |u| u.1);
    rest.split(['/', ':']).next().unwrap_or("")
}

/// Куда отправлять голос: (адрес, ключ, модель).
pub fn voice(s: &Settings) -> (String, String, String) {
    let base = text(s, "VoiceBaseUrl", GROQ);
    let mut key = secret(s, "VoiceKeyProtected");
    // один ключ подходит и для чата, и для диктовки
    if key.is_empty() && host(&base) == host(&text(s, "AiBaseUrl", GROQ)) {
        key = secret(s, "AiKeyProtected");
    }
    let model = text(s, "VoiceModel", "whisper-large-v3");
    let model = if model == "whisper-large-v3-turbo" {
        "whisper-large-v3".into()
    } else {
        model
    };
    (base.trim_end_matches('/').into(), key, model)
}

pub fn session(timeout_ms: i32) -> std::result::Result<Session, String> {
    Session::new(AGENT, timeout_ms).map_err(offline)
}

/// Нет ответа от сервера — понятной фразой; в журнал только код.
pub fn offline(e: windows::core::Error) -> String {
    crate::journal::warn("ai", &format!("нет ответа: {:#x}", e.code().0));
    // 12002 — истёк срок ожидания WinHTTP
    if e.code().0 as u32 == 0x8007_2EE2 {
        "Не дождался ответа"
    } else {
        "Нет связи"
    }
    .into()
}

/// Разбор ответа: вместо JSON иногда приходит страница блокировки.
pub fn parse(r: &Reply) -> std::result::Result<Value, String> {
    let v: Value = serde_json::from_str(&r.body).map_err(|_| format!("Сервис ответил не по делу (код {}) — попробуй ещё раз или включи VPN", r.status))?;
    if (200..300).contains(&r.status) {
        Ok(v)
    } else {
        Err(error_text(&v, r.status))
    }
}

fn error_text(v: &Value, code: u32) -> String {
    let e = &v.get(0).unwrap_or(v)["error"];
    if let Some(s) = e.as_str().or_else(|| e["message"].as_str()) {
        return s.into();
    }
    match code {
        401 => "Неверный ключ (HTTP 401)".into(),
        403 => "Доступ запрещён — возможно, сервис недоступен в вашей стране, попробуйте VPN (HTTP 403)".into(),
        _ => format!("HTTP {code}"),
    }
}

/// Лимит кончился или почти кончился: (заголовок, подпись). Не чаще раза в 10 минут.
pub fn limits(r: &Reply) -> Option<(String, String)> {
    static WARNED: Mutex<Option<Instant>> = Mutex::new(None);
    let msg = limit_text(r.status, |h| r.header(h))?;
    let mut w = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if w.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
        return None;
    }
    *w = Some(Instant::now());
    Some(msg)
}

fn limit_text<'a>(status: u32, h: impl Fn(&str) -> Option<&'a str>) -> Option<(String, String)> {
    let num = |n: &str| h(n)?.parse::<f64>().ok();
    if status == 429 {
        let sub = match num("retry-after") {
            Some(t) if t >= 60.0 => format!("Сервис снова ответит через {} мин", (t / 60.0).ceil()),
            Some(t) if t > 0.0 => format!("Сервис снова ответит через {} с", t.ceil()),
            _ => "Подожди немного или выбери другую модель в настройках ИИ".into(),
        };
        return Some(("Лимит ИИ закончился".into(), sub));
    }
    for (rem, lim, what) in [
        ("x-ratelimit-remaining-requests", "x-ratelimit-limit-requests", "запросов"),
        ("x-ratelimit-remaining-tokens", "x-ratelimit-limit-tokens", "токенов"),
        ("anthropic-ratelimit-requests-remaining", "anthropic-ratelimit-requests-limit", "запросов"),
        ("anthropic-ratelimit-tokens-remaining", "anthropic-ratelimit-tokens-limit", "токенов"),
        ("x-ratelimit-remaining", "x-ratelimit-limit", "запросов"),
    ] {
        if let (Some(left), Some(max)) = (num(rem), num(lim))
            && max > 0.0
            && left / max <= 0.1
        {
            let sub = format!("Осталось {:.0} из {max:.0} {what}", left.max(0.0));
            return Some(("Лимит ИИ почти закончился".into(), sub));
        }
    }
    None
}

/// Рассуждения модели пользователю не нужны; обрезанные лимитом — тоже.
pub fn strip_thinking(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(a) = rest.find("<think>") {
        out.push_str(&rest[..a]);
        match rest[a..].find("</think>") {
            Some(b) => rest = &rest[a + b + 8..],
            None => rest = "",
        }
    }
    out.push_str(rest);
    out.trim().into()
}

/// Расставить знаки препинания. Не вышло или модель «переписала» текст — остаётся исходный.
pub fn punctuate(s: &Settings, t: &str) -> String {
    const SYS: &str = "Ты корректор. Расставь знаки препинания и заглавные буквы в тексте пользователя. \
        Не меняй, не добавляй и не убирай слова, не переводи, не отвечай на текст. Верни только исправленный текст.";
    let key = secret(s, "AiKeyProtected");
    let preset = text(s, "AiPreset", "groq");
    let len = t.chars().count();
    if len == 0 || len > 4000 || (key.is_empty() && preset != "ollama") {
        return t.into();
    }
    let model = text(s, "AiModel", "llama-3.3-70b-versatile");
    let ask = || -> Option<String> {
        let http = session(12_000).ok()?;
        let kind = ("Content-Type", "application/json");
        let answer = if preset == "anthropic" {
            let body = json!({"model": model, "max_tokens": 600, "system": SYS, "messages": [{"role": "user", "content": t}]});
            let head = [kind, ("x-api-key", key.as_str()), ("anthropic-version", "2023-06-01")];
            let r = http
                .send("POST", "https://api.anthropic.com/v1/messages", &head, body.to_string().as_bytes())
                .ok()?;
            let v = parse(&r).ok()?;
            v["content"].as_array()?.iter().filter_map(|b| b["text"].as_str()).collect::<String>()
        } else {
            let body = json!({"model": model, "max_tokens": 600, "temperature": 0,
                "messages": [{"role": "system", "content": SYS}, {"role": "user", "content": t}]});
            let auth = format!("Bearer {key}");
            let head = [kind, ("Authorization", auth.as_str())];
            let url = format!("{}/chat/completions", text(s, "AiBaseUrl", GROQ).trim_end_matches('/'));
            let r = http
                .send("POST", &url, &head[..1 + !key.is_empty() as usize], body.to_string().as_bytes())
                .ok()?;
            parse(&r).ok()?["choices"][0]["message"]["content"].as_str()?.to_string()
        };
        Some(strip_thinking(&answer).trim_matches(['"', '«', '»']).to_string())
    };
    match ask() {
        Some(r) if similar(&r, len) => r,
        _ => t.into(),
    }
}

/// Длина почти не изменилась — значит, модель только расставила знаки.
fn similar(r: &str, len: usize) -> bool {
    let n = r.chars().count();
    n > 0 && (n.abs_diff(len) as f32) < len as f32 * 0.35 + 12.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn рассуждения_убираются() {
        assert_eq!(strip_thinking("<think>а</think> Ответ"), "Ответ");
        assert_eq!(strip_thinking("Да <think>обрезано"), "Да");
    }

    #[test]
    fn ошибки_сервиса() {
        assert_eq!(error_text(&json!({"error": {"message": "нет"}}), 400), "нет");
        assert_eq!(error_text(&json!([{"error": "нет"}]), 400), "нет");
        assert!(error_text(&json!({}), 401).contains("ключ"));
    }

    #[test]
    fn предупреждение_о_лимите() {
        let low = |h: &str| match h {
            "x-ratelimit-remaining-requests" => Some("5"),
            "x-ratelimit-limit-requests" => Some("100"),
            _ => None,
        };
        assert_eq!(limit_text(200, low).unwrap().1, "Осталось 5 из 100 запросов");
        assert_eq!(limit_text(200, |_| None), None);
        assert!(limit_text(429, |h| (h == "retry-after").then_some("90")).unwrap().1.contains("2 мин"));
    }

    #[test]
    fn адрес_и_base64() {
        assert_eq!(host("https://api.groq.com/openai/v1"), "api.groq.com");
        assert_eq!(unbase64("YWI="), Some(b"ab".to_vec()));
        assert!(similar("Привет, мир!", 10) && !similar("", 10));
    }
}
