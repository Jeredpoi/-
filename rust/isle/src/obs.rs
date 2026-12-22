//! Запись через OBS (28+): встроенный obs-websocket, протокол v5. В OBS: Инструменты → Настройки сервера WebSocket.
//! Как `ObsService` C#-версии: OBS запущен — старт и стоп в нём, идущая запись и эфир видны в чёлке.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::recorder::{self, News};
use crate::settings::{self, Settings};
use crate::{ai, journal};
use serde_json::{Value, json};
use windows::Win32::Foundation::HWND;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

type Res<T> = std::result::Result<T, String>;

pub static RECORDING: AtomicBool = AtomicBool::new(false);
pub static STREAMING: AtomicBool = AtomicBool::new(false);

pub fn running() -> bool {
    crate::running::process(&["obs64.exe", "obs32.exe", "obs.exe"])
}

fn hash(s: &str) -> String {
    let mut out = [0u8; 32];
    unsafe {
        let _ = BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, s.as_bytes(), &mut out);
    }
    ai::base64(&out)
}

/// Ответ на вызов пароля.
fn answer(pass: &str, salt: &str, challenge: &str) -> String {
    hash(&format!("{}{challenge}", hash(&format!("{pass}{salt}"))))
}

struct Socket(TcpStream);

impl Socket {
    fn open(port: u16) -> Res<Self> {
        let off = |_| format!("Нет связи с OBS на порту {port} — включи сервер WebSocket в OBS");
        let wait = Duration::from_secs(6);
        let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), wait).map_err(off)?;
        let _ = s.set_read_timeout(Some(wait));
        let _ = s.set_write_timeout(Some(wait));
        let ask = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: SXNsZUlzbGVJc2xlSXNsZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        s.write_all(ask.as_bytes()).map_err(off)?;
        let mut head = Vec::new();
        let mut b = [0u8];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).map_err(off)?;
            head.push(b[0]);
            if head.len() > 8192 {
                return Err("OBS ответил не по делу".into());
            }
        }
        if !head.starts_with(b"HTTP/1.1 101") {
            return Err("OBS не принял подключение".into());
        }
        Ok(Self(s))
    }

    fn frame(&mut self, op: u8, data: &[u8]) -> Res<()> {
        let mut f = vec![0x80 | op];
        // от клиента кадры обязаны быть «под маской»; нулевая маска данных не меняет
        match data.len() {
            n if n < 126 => f.push(0x80 | n as u8),
            n if n < 65536 => {
                f.push(0x80 | 126);
                f.extend((n as u16).to_be_bytes());
            }
            n => {
                f.push(0x80 | 127);
                f.extend((n as u64).to_be_bytes());
            }
        }
        f.extend([0u8; 4]);
        f.extend(data);
        self.0.write_all(&f).map_err(|_| "OBS закрыл подключение".into())
    }

    fn send(&mut self, v: &Value) -> Res<()> {
        self.frame(1, v.to_string().as_bytes())
    }

    fn bytes(&mut self, n: usize) -> Res<Vec<u8>> {
        let mut b = vec![0u8; n];
        self.0.read_exact(&mut b).map_err(|_| "OBS не ответил".to_string())?;
        Ok(b)
    }

    fn read(&mut self) -> Res<Value> {
        let mut all = Vec::new();
        loop {
            let h = self.bytes(2)?;
            let n = match h[1] & 127 {
                126 => u16::from_be_bytes(self.bytes(2)?.try_into().unwrap()) as usize,
                127 => u64::from_be_bytes(self.bytes(8)?.try_into().unwrap()) as usize,
                n => n as usize,
            };
            if n > 16 << 20 {
                return Err("OBS ответил не по делу".into());
            }
            let data = self.bytes(n)?;
            match h[0] & 15 {
                8 => return Err("OBS закрыл подключение".into()),
                9 => self.frame(10, &data)?,
                0 | 1 => {
                    all.extend(data);
                    if h[0] & 0x80 != 0 {
                        return serde_json::from_slice(&all).map_err(|_| "OBS ответил не по делу".into());
                    }
                }
                _ => {}
            }
        }
    }
}

fn request(s: &Settings, kind: &str, data: Option<Value>) -> Res<Value> {
    let port = s.rest.get("ObsPort").and_then(Value::as_u64).unwrap_or(4455) as u16;
    let mut ws = Socket::open(port)?;
    let hello = ws.read()?;
    let mut me = json!({"rpcVersion": 1});
    if let Some(a) = hello["d"].get("authentication") {
        let pass = ai::secret(s, "ObsPasswordProtected");
        if pass.is_empty() {
            return Err("В OBS включён пароль — впиши его в Настройки → Запись экрана".into());
        }
        let part = |k: &str| a[k].as_str().unwrap_or("");
        me["authentication"] = answer(&pass, part("salt"), part("challenge")).into();
    }
    ws.send(&json!({"op": 1, "d": me}))?;
    if ws.read().map_err(|_| "OBS не принял подключение — проверь пароль".to_string())?["op"] != 2 {
        return Err("OBS не принял подключение — проверь пароль".into());
    }
    let mut d = json!({"requestType": kind, "requestId": "isle-1"});
    if let Some(x) = data {
        d["requestData"] = x;
    }
    ws.send(&json!({"op": 6, "d": d}))?;
    for _ in 0..10 {
        let m = ws.read()?;
        if m["op"] == 7 {
            let _ = ws.frame(8, &1000u16.to_be_bytes());
            let st = &m["d"]["requestStatus"];
            return if st["result"] == true {
                Ok(m["d"]["responseData"].clone())
            } else {
                Err(st["comment"].as_str().unwrap_or("OBS отказал").into())
            };
        }
    }
    Err("OBS не ответил".into())
}

fn tidy(p: &str) -> PathBuf {
    // путь из OBS — с прямыми слешами, Проводник такого не понимает
    PathBuf::from(p.replace('/', "\\"))
}

/// Включить или выключить запись: идёт ли она теперь и готовый файл.
fn toggle(s: &Settings) -> Res<(bool, Option<PathBuf>)> {
    if request(s, "GetRecordStatus", None)?["outputActive"] == true {
        let r = request(s, "StopRecord", None)?;
        return Ok((false, r["outputPath"].as_str().map(tidy).or_else(|| last(s))));
    }
    // своя папка записей из настроек Isle
    let dir = ai::text(s, "ObsRecordFolder", "");
    if !dir.is_empty() && (std::fs::create_dir_all(&dir).is_err() || request(s, "SetRecordDirectory", Some(json!({"recordDirectory": dir}))).is_err()) {
        journal::warn("obs", "не удалось задать папку записей");
    }
    request(s, "StartRecord", None)?;
    Ok((true, None))
}

/// Самый свежий файл в папке записей OBS.
fn last(s: &Settings) -> Option<PathBuf> {
    const VIDEO: [&str; 8] = ["mkv", "mp4", "mov", "flv", "ts", "m3u8", "fmp4", "webm"];
    let r = request(s, "GetRecordDirectory", None).ok()?;
    let files = std::fs::read_dir(tidy(r["recordDirectory"].as_str()?)).ok()?;
    files
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| VIDEO.iter().any(|v| e.eq_ignore_ascii_case(v))))
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

/// Проверка подключения из настроек.
pub fn test(s: &Settings) -> Res<String> {
    if !running() {
        return Err("OBS не запущен".into());
    }
    let v = request(s, "GetVersion", None)?;
    Ok(format!("Подключено: OBS {}", v["obsVersion"].as_str().unwrap_or("")))
}

/// Старт или стоп по кнопке — в фоне.
pub fn press(hwnd: HWND, s: &Settings) {
    let (s, hwnd) = (s.clone(), hwnd.0 as isize);
    std::thread::spawn(move || {
        let hwnd = HWND(hwnd as *mut _);
        match toggle(&s) {
            Ok((true, _)) => recorder::push(hwnd, News::ObsOn),
            Ok((false, f)) => saved(hwnd, f),
            Err(e) => {
                journal::warn("obs", "не ответил — пишу сам");
                recorder::push(hwnd, News::ObsSilent(e));
            }
        }
    });
}

/// Кнопка и слежение не дублируют друг друга; но точный путь важнее догадки.
fn saved(hwnd: HWND, f: Option<PathBuf>) {
    static SHOWN: Mutex<Option<(Instant, Option<PathBuf>)>> = Mutex::new(None);
    let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, was)) = &*s
        && at.elapsed() < Duration::from_secs(10)
        && (f.is_none() || f == *was)
    {
        return;
    }
    *s = Some((Instant::now(), f.clone()));
    recorder::push(hwnd, News::ObsSaved(f));
}

/// Следить за OBS: идёт ли запись и эфир. Не запущен — заглядываем раз в 10 секунд.
pub fn watch(hwnd: HWND) {
    let hwnd = hwnd.0 as isize;
    std::thread::spawn(move || {
        let hwnd = HWND(hwnd as *mut _);
        loop {
            let s = settings::load();
            let up = ai::flag(&s, "ObsStatus", true) && running();
            let active = |k| request(&s, k, None).map(|v| v["outputActive"] == true);
            let now = if up {
                active("GetRecordStatus").and_then(|r| Ok((r, active("GetStreamStatus")?)))
            } else {
                Ok((false, false))
            };
            if let Ok((rec, live)) = now {
                let (was_rec, was_live) = (RECORDING.swap(rec, Relaxed), STREAMING.swap(live, Relaxed));
                if (rec, live) != (was_rec, was_live) {
                    recorder::push(hwnd, News::ObsState);
                }
                // «сохранена» — только если OBS сам остановил запись, а не упал и не закрыт
                if was_rec && !rec && up {
                    saved(hwnd, last(&s));
                }
            }
            std::thread::sleep(Duration::from_secs(if up { 3 } else { 10 }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ответ_на_пароль() {
        // пример из описания протокола obs-websocket
        let a = answer(
            "supersecretpassword",
            "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
            "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=",
        );
        assert_eq!(a, "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
    }
}
