//! Привязка Spotify — по желанию (OAuth PKCE, без секрета). Как `SpotifyAuth` и `SpotifyControl` в C#.
//! Даёт точный номер трека для текста, очередь, а с Premium — повтор и перемешивание самого Spotify.
//! Пауза, треки и перемотка всегда идут через Windows: так быстрее и работает без Premium.
//! Токены в настройках зашифрованы (DPAPI); в журнал — только статусы.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::http::Session;
use crate::lyrics::enc;
use crate::media::Repeat;
use crate::{ai, journal};
use serde_json::Value;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const PORT: u16 = 47533;
pub const REDIRECT: &str = "http://127.0.0.1:47533/spotify-callback";
pub const DASHBOARD: &str = "https://developer.spotify.com/dashboard";
const CONTROL: &str = "user-modify-playback-state";
const READ: &str = "user-read-currently-playing user-read-playback-state";
const TOKEN: &str = "https://accounts.spotify.com/api/token";
const API: &str = "https://api.spotify.com/v1/me";

/// Музыка сейчас играет в приложении Spotify.
pub static PLAYING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
static LINKING: AtomicBool = AtomicBool::new(false);
static SYNCING: AtomicBool = AtomicBool::new(false);
static OWNER: AtomicIsize = AtomicIsize::new(0);
static MSG: AtomicU32 = AtomicU32::new(0);

#[derive(Clone)]
struct Auth {
    client: String,
    refresh: String,
    scopes: String,
}

#[derive(Clone)]
pub struct Track {
    pub title: String,
    pub artist: String,
}

struct State {
    /// прочитано из настроек (None — ещё не читали, Some(None) — не привязан)
    auth: Option<Option<Auth>>,
    access: Option<(String, Instant)>,
    /// Spotify отказал в управлении (обычно нет Premium) — до новой привязки или перезапуска
    off: bool,
    shuffle: Option<bool>,
    repeat: Option<Repeat>,
    set_at: Option<Instant>,
    asked: Option<Instant>,
    queue: Vec<Track>,
    /// ждёт записи в настройки: файл пишет только поток интерфейса
    unsaved: Vec<(&'static str, String)>,
}

const EMPTY: State = State {
    auth: None,
    access: None,
    off: false,
    shuffle: None,
    repeat: None,
    set_at: None,
    asked: None,
    queue: Vec::new(),
    unsaved: Vec::new(),
};

static STATE: Mutex<State> = Mutex::new(EMPTY);
/// токен обновляет кто-то один: старый ключ обновления после этого уже не действует
static REFRESH: Mutex<()> = Mutex::new(());

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Кого будить, когда появилось что записать в настройки.
pub fn owner(hwnd: HWND, msg: u32) {
    OWNER.store(hwnd.0 as isize, Relaxed);
    MSG.store(msg, Relaxed);
}

/// Забрать то, что надо записать в настройки (только из потока интерфейса).
pub fn unsaved() -> Vec<(&'static str, String)> {
    std::mem::take(&mut state().unsaved)
}

fn save(list: Vec<(&'static str, String)>) {
    state().unsaved.extend(list);
    unsafe {
        let _ = PostMessageW(Some(HWND(OWNER.load(Relaxed) as *mut _)), MSG.load(Relaxed), WPARAM(0), LPARAM(0));
    }
}

fn auth() -> Option<Auth> {
    if let Some(a) = &state().auth {
        return a.clone();
    }
    let s = crate::settings::load();
    let a = Auth {
        client: ai::text(&s, "SpotifyClientId", "").trim().into(),
        refresh: ai::secret(&s, "SpotifyRefreshProtected"),
        scopes: ai::text(&s, "SpotifyScopes", ""),
    };
    let a = (!a.client.is_empty() && !a.refresh.is_empty()).then_some(a);
    state().auth.get_or_insert(a).clone()
}

pub fn linked() -> bool {
    auth().is_some()
}

pub fn linking() -> bool {
    LINKING.load(Relaxed)
}

pub fn cancel() {
    CANCEL.store(true, Relaxed);
}

/// Управлять повтором и перемешиванием через Spotify.
pub fn controls() -> bool {
    PLAYING.load(Relaxed) && auth().is_some_and(|a| a.scopes.split(' ').any(|s| s == CONTROL)) && !state().off
}

/// «Отвязать»: что стереть в настройках. Client ID остаётся — привязать заново можно в один щелчок.
pub fn unlink() -> Vec<(&'static str, String)> {
    cancel();
    *state() = State { auth: Some(None), ..EMPTY };
    journal::info("spotify", "отвязано");
    let keys = ["SpotifyRefreshProtected", "SpotifyAccessProtected", "SpotifyUserName", "SpotifyScopes"];
    keys.map(|k| (k, String::new())).to_vec()
}

// ── привязка ──

/// Открыть вход Spotify в браузере и дождаться ответа. Ошибка — готовый текст для человека.
pub fn link(client: &str) -> Result<String, String> {
    if !(20..=64).contains(&client.len()) || !client.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("сначала вставь Client ID".into());
    }
    if LINKING.swap(true, Relaxed) {
        return Err("вход уже открыт в браузере".into());
    }
    CANCEL.store(false, Relaxed);
    let r = link_with(client);
    LINKING.store(false, Relaxed);
    if let Err(e) = &r {
        journal::warn("spotify", &format!("привязка не удалась: {e}"));
    }
    r
}

fn link_with(client: &str) -> Result<String, String> {
    let (verifier, mark) = (random()?, random()?);
    let mut hash = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, verifier.as_bytes(), &mut hash) }
        .ok()
        .map_err(|_| "Windows не посчитала ключ")?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).map_err(|_| format!("порт {PORT} занят другой программой"))?;
    listener.set_nonblocking(true).map_err(|e| e.kind().to_string())?;
    let url = format!(
        "https://accounts.spotify.com/authorize?response_type=code&client_id={client}&scope={}&redirect_uri={}\
         &code_challenge_method=S256&code_challenge={}&state={mark}",
        enc(&format!("{READ} {CONTROL}")),
        enc(REDIRECT),
        url64(&hash)
    );
    journal::info("spotify", "привязка: открываю вход в браузере");
    crate::cliptab::shell(&url, None);

    let end = Instant::now() + Duration::from_secs(180);
    let code = loop {
        if CANCEL.load(Relaxed) {
            return Err("вход отменён".into());
        }
        if Instant::now() > end {
            return Err("не дождался ответа из браузера".into());
        }
        match listener.accept() {
            Ok((s, _)) => {
                if let Some(r) = callback(s, &mark) {
                    break r?;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(60)),
            Err(e) => return Err(e.kind().to_string()),
        }
    };
    drop(listener);

    let body = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={client}&code_verifier={verifier}",
        enc(&code),
        enc(REDIRECT)
    );
    let (status, v) = post_token(&body).ok_or("Spotify не ответил")?;
    if status != 200 {
        return Err(format!("Spotify не выдал токен ({status}), проверь Client ID и адрес"));
    }
    let refresh = v["refresh_token"].as_str().unwrap_or("").to_string();
    let access = v["access_token"].as_str().unwrap_or("").to_string();
    let scopes = v["scope"].as_str().unwrap_or("").to_string();
    let hidden = ai::protect(&refresh).filter(|_| !refresh.is_empty()).ok_or("ключ не удалось сохранить")?;
    *state() = State {
        auth: Some(Some(Auth {
            client: client.into(),
            refresh,
            scopes: scopes.clone(),
        })),
        access: Some((access, expires(&v))),
        ..EMPTY
    };
    let me = call("GET", "").1;
    let name = ["display_name", "id"].iter().find_map(|k| me[*k].as_str().filter(|n| !n.is_empty()));
    let name = name.unwrap_or("аккаунт Spotify").to_string();
    save(vec![
        ("SpotifyClientId", client.into()),
        ("SpotifyRefreshProtected", hidden),
        // C#-версия возьмёт свой токен доступа сама
        ("SpotifyAccessProtected", String::new()),
        ("SpotifyScopes", scopes),
        ("SpotifyUserName", name.clone()),
    ]);
    deny(false);
    journal::info("spotify", "привязано");
    Ok(format!("Привязан: {name}"))
}

/// Один запрос браузера. `None` — это не ответ Spotify (значок сайта, пустое соединение), ждём дальше.
fn callback(mut s: TcpStream, mark: &str) -> Option<Result<String, String>> {
    let _ = s.set_nonblocking(false);
    // браузер открывает и запасные соединения, в которые ничего не шлёт
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut part = [0u8; 2048];
    while buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut part) {
            Ok(n) if n > 0 => buf.extend_from_slice(&part[..n]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let path = head.split(' ').nth(1).unwrap_or("");
    let Some(query) = path.strip_prefix("/spotify-callback") else {
        reply(&mut s, "404 Not Found", "", "");
        return None;
    };
    let get = |k: &str| {
        let q = query.trim_start_matches('?').split('&').filter_map(|p| p.split_once('='));
        q.filter(|p| p.0 == k).map(|p| crate::texttools::url_decode(p.1)).next().unwrap_or_default()
    };
    if get("state") != mark {
        // чужая или старая ссылка не должна обрывать настоящий вход
        reply(&mut s, "400 Bad Request", "Ссылка устарела", "Вернись в Isle и нажми «Привязать» ещё раз.");
        return None;
    }
    let code = get("code");
    if code.is_empty() {
        reply(&mut s, "200 OK", "Не получилось", "Spotify не дал доступ. Вкладку можно закрыть.");
        return Some(Err("Spotify не дал доступ".into()));
    }
    reply(&mut s, "200 OK", "Готово", "Spotify привязан к Isle. Вкладку можно закрыть.");
    Some(Ok(code))
}

fn reply(s: &mut TcpStream, status: &str, title: &str, text: &str) {
    let page = format!(
        "<!doctype html><html lang=\"ru\"><meta charset=\"utf-8\"><title>Isle</title>\
         <body style=\"background:#000;color:#EDEDF2;font-family:Segoe UI,sans-serif;display:grid;place-items:center;height:100vh;margin:0\">\
         <div style=\"text-align:center\"><h2 style=\"font-weight:600\">{title}</h2><p style=\"color:#8A8A96\">{text}</p></div></body></html>"
    );
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
}

fn random() -> Result<String, String> {
    let mut b = [0u8; 48];
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|_| "Windows не дала случайных чисел")?;
    Ok(url64(&b))
}

fn url64(b: &[u8]) -> String {
    ai::base64(b).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

// ── токены и запросы ──

fn session() -> Option<Session> {
    if cfg!(test) {
        return None; // тесты в сеть не ходят
    }
    Session::new(concat!("Isle/", env!("CARGO_PKG_VERSION")), 6_000).ok()
}

fn post_token(body: &str) -> Option<(u32, Value)> {
    let head = [("Content-Type", "application/x-www-form-urlencoded")];
    let r = session()?.send("POST", TOKEN, &head, body.as_bytes()).ok()?;
    journal::info("spotify", &format!("токен: {}", r.status));
    Some((r.status, serde_json::from_str(&r.body).unwrap_or_default()))
}

fn expires(v: &Value) -> Instant {
    Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).clamp(120, 86_400) - 60)
}

/// Действующий токен доступа. `stale` — токен, который Spotify только что не принял.
fn access(stale: Option<&str>) -> Option<String> {
    let ready = || {
        let s = state();
        let (t, end) = s.access.as_ref()?;
        (*end > Instant::now() && Some(t.as_str()) != stale).then(|| t.clone())
    };
    auth()?;
    if let Some(t) = ready() {
        return Some(t);
    }
    let _one = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    // пока ждали, токен мог обновить другой запрос
    if let Some(t) = ready() {
        return Some(t);
    }
    let a = auth()?;
    let body = format!("grant_type=refresh_token&refresh_token={}&client_id={}", enc(&a.refresh), enc(&a.client));
    let (status, v) = post_token(&body)?;
    // пока ждали ответа, могли отвязать или привязать заново
    if auth().is_none_or(|n| n.refresh != a.refresh) {
        return None;
    }
    if matches!(status, 400 | 401) && matches!(v["error"].as_str(), Some("invalid_grant" | "invalid_client")) {
        // доступ отозвали на стороне Spotify
        save(unlink());
        return None;
    }
    let token = v["access_token"].as_str().filter(|_| status == 200)?.to_string();
    let mut keep = Vec::new();
    {
        let mut s = state();
        s.access = Some((token.clone(), expires(&v)));
        if let Some(Some(n)) = &mut s.auth {
            if let Some(r) = v["refresh_token"].as_str().filter(|r| !r.is_empty() && *r != a.refresh) {
                n.refresh = r.into();
                keep.extend(ai::protect(r).map(|h| ("SpotifyRefreshProtected", h)));
            }
            if let Some(sc) = v["scope"].as_str().filter(|sc| *sc != a.scopes) {
                n.scopes = sc.into();
                keep.push(("SpotifyScopes", sc.into()));
            }
        }
    }
    if !keep.is_empty() {
        save(keep);
    }
    Some(token)
}

/// Запрос к Web API; 0 — нет связи или привязки.
fn call(method: &str, path: &str) -> (u32, Value) {
    let once = |t: &str| {
        let head = format!("Bearer {t}");
        // без тела Spotify требует Content-Length: 0 — WinHTTP ставит его сам
        let r = session()?.send(method, &format!("{API}{path}"), &[("Authorization", &head)], &[]).ok()?;
        Some((r.status, serde_json::from_str(&r.body).unwrap_or_default()))
    };
    let run = || {
        let t = access(None)?;
        match once(&t)? {
            (401, _) => once(&access(Some(&t))?),
            r => Some(r),
        }
    };
    run().unwrap_or((0, Value::Null))
}

// ── текущий трек, режимы, очередь ──

/// Когда Spotify отказал (нет Premium или прав): спрашиваем снова не раньше чем через полчаса.
static DENIED: Mutex<Option<Instant>> = Mutex::new(None);

fn deny(on: bool) {
    *DENIED.lock().unwrap_or_else(|e| e.into_inner()) = on.then(Instant::now);
}

fn denied() -> bool {
    let at = *DENIED.lock().unwrap_or_else(|e| e.into_inner());
    at.is_some_and(|t| t.elapsed() < Duration::from_secs(1800))
}

/// Номер трека, который сейчас играет, — только если его название совпало с тем, что видит Windows.
pub fn track_id(title: &str) -> Option<String> {
    if !PLAYING.load(Relaxed) || !linked() || denied() {
        return None;
    }
    // Spotify сообщает о смене трека чуть позже Windows
    for wait in [0, 1500] {
        std::thread::sleep(Duration::from_millis(wait));
        let (status, v) = call("GET", "/player/currently-playing");
        if !matches!(status, 200 | 204) {
            journal::info("spotify", &format!("сейчас играет: {status}"));
            if status == 403 {
                deny(true);
            }
            return None;
        }
        let t = &v["item"];
        if t["type"] == "track" && t["is_local"] != true && same(t["name"].as_str().unwrap_or(""), title) {
            return t["id"].as_str().map(Into::into);
        }
    }
    journal::debug("spotify", "трек не совпал с плеером Windows");
    None
}

/// Режимы самого Spotify, если они известны и ими можно управлять.
pub fn modes() -> Option<(bool, Repeat)> {
    if !controls() {
        return None;
    }
    let s = state();
    Some((s.shuffle?, s.repeat?))
}

pub fn queue() -> Vec<Track> {
    if PLAYING.load(Relaxed) { state().queue.clone() } else { Vec::new() }
}

/// Перечитать режимы и очередь в фоне. `now` — сменился трек; иначе раз в полминуты.
pub fn sync(now: bool, done: impl FnOnce() + Send + 'static) {
    if denied() {
        return;
    }
    if !linked() || (!now && state().asked.is_some_and(|t| t.elapsed() < Duration::from_secs(30))) || SYNCING.swap(true, Relaxed) {
        return;
    }
    state().asked = Some(Instant::now());
    std::thread::spawn(move || {
        if now {
            std::thread::sleep(Duration::from_millis(1200));
        }
        let (status, v) = call("GET", "/player");
        if status == 200 {
            let mut s = state();
            // только что переключили сами — Spotify мог ещё не заметить
            if s.set_at.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
                s.shuffle = v["shuffle_state"].as_bool();
                s.repeat = match v["repeat_state"].as_str() {
                    Some("track") => Some(Repeat::One),
                    Some("context") => Some(Repeat::All),
                    Some(_) => Some(Repeat::Off),
                    None => None,
                };
            }
        }
        let (code, q) = call("GET", "/player/queue");
        if code == 200 {
            state().queue = tracks(&q);
        }
        deny(status == 403 && code == 403);
        journal::debug("spotify", &format!("состояние: {status}, очередь: {code}"));
        SYNCING.store(false, Relaxed);
        done();
    });
}

fn tracks(v: &Value) -> Vec<Track> {
    let list = v["queue"].as_array().into_iter().flatten();
    let track = |t: &Value| {
        let names: Vec<_> = t["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
        Some(Track {
            title: t["name"].as_str().filter(|n| !n.is_empty())?.into(),
            artist: if names.is_empty() {
                t["show"]["name"].as_str().unwrap_or("").into()
            } else {
                names.join(", ")
            },
        })
    };
    list.filter_map(track).take(10).collect()
}

pub fn set_shuffle(on: bool) -> bool {
    let ok = command(&format!("/player/shuffle?state={on}"));
    if ok {
        let mut s = state();
        (s.shuffle, s.set_at) = (Some(on), Some(Instant::now()));
    }
    ok
}

pub fn set_repeat(r: Repeat) -> bool {
    let name = match r {
        Repeat::Off => "off",
        Repeat::All => "context",
        Repeat::One => "track",
    };
    let ok = command(&format!("/player/repeat?state={name}"));
    if ok {
        let mut s = state();
        (s.repeat, s.set_at) = (Some(r), Some(Instant::now()));
    }
    ok
}

/// `false` — не вышло, то же самое надо попросить у Windows.
fn command(path: &str) -> bool {
    if !controls() {
        return false;
    }
    let (status, v) = call("PUT", path);
    let ok = (200..300).contains(&status);
    if !ok {
        let why = v["error"]["reason"].as_str().unwrap_or("");
        journal::info("spotify", &format!("управление: {status} {why}"));
        // сеть, перегрузка и уснувшее устройство — временно, остальное — до новой привязки
        if !matches!(status, 0 | 404 | 429 | 500..) {
            state().off = true;
        }
    }
    ok
}

/// Одно ли это название: без регистра, скобок, «feat.» и хвостов вроде «- Remastered 2011».
fn same(a: &str, b: &str) -> bool {
    let letters = |s: &str| -> String { s.to_lowercase().replace('ё', "е").chars().filter(|c| c.is_alphanumeric()).collect() };
    let short = |s: &str| {
        let mut deep = 0;
        let mut out = String::new();
        for c in s.chars() {
            match c {
                '(' | '[' | '{' => deep += 1,
                ')' | ']' | '}' => deep = (deep - 1).max(0),
                _ if deep == 0 => out.push(c),
                _ => {}
            }
        }
        let low = out.to_lowercase();
        let cut = [" - ", " – ", " — ", " feat", " ft.", " при уч"].iter().filter_map(|m| low.find(m)).min();
        letters(&low[..cut.unwrap_or(low.len())])
    };
    let near = |a: String, b: String| {
        let (s, l) = if a.len() <= b.len() { (a, b) } else { (b, a) };
        // «Ты» нашлось бы внутри чего угодно
        !s.is_empty() && (s == l || s.chars().count() >= 4 && l.contains(&s))
    };
    near(short(a), short(b)) || near(letters(a), letters(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn названия_сравниваются_нестрого() {
        assert!(same("Песня (feat. Кто-то)", "песня"));
        assert!(same("Ёлка - Remastered 2011", "Елка"));
        assert!(same("(Скобки)", "(скобки)"));
        assert!(!same("Ты", "Мечты"));
        assert!(!same("", "Песня"));
    }

    #[test]
    fn ответ_браузера() {
        let ask = |path: &str| {
            let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
            write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            callback(l.accept().unwrap().0, "метка")
        };
        let mark = enc("метка");
        assert!(ask("/favicon.ico").is_none());
        assert!(ask("/spotify-callback?code=1&state=other").is_none());
        assert_eq!(ask(&format!("/spotify-callback?code=a%2Fb&state={mark}")), Some(Ok("a/b".into())));
        assert!(ask(&format!("/spotify-callback?error=access_denied&state={mark}")).unwrap().is_err());
    }

    #[test]
    fn очередь_разбирается() {
        let v = serde_json::json!({"queue": [
            {"name": "Один", "artists": [{"name": "А"}, {"name": "Б"}]},
            {"name": ""},
            {"name": "Выпуск", "show": {"name": "Подкаст"}}]});
        let q = tracks(&v);
        assert_eq!(q.iter().map(|t| t.artist.as_str()).collect::<Vec<_>>(), ["А, Б", "Подкаст"]);
        assert_eq!(url64(&[251, 255]), "-_8");
    }
}
