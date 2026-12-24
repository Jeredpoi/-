//! Простые HTTPS-запросы через WinHTTP — синхронный, со своими тайм-аутами, для фоновых потоков.
//! WinRT `HttpClient` (он на WinINet) на части ПК отказывает в TLS (0x80072F8F), хотя .NET и curl в той же сети работают.

use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, Result};

pub struct Session(*mut core::ffi::c_void);

// дескриптор сессии WinHTTP можно использовать из любого потока
unsafe impl Send for Session {}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn check(h: *mut core::ffi::c_void) -> Result<Handle> {
    if h.is_null() { Err(Error::from_thread()) } else { Ok(Handle(h)) }
}

impl Session {
    /// `agent` — заголовок User-Agent, `timeout_ms` — срок на каждый шаг (соединение, отправка, ответ).
    pub fn new(agent: &str, timeout_ms: i32) -> Result<Self> {
        Self::open(agent, timeout_ms, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY)
    }

    /// То же мимо системного прокси.
    pub fn direct(agent: &str, timeout_ms: i32) -> Result<Self> {
        Self::open(agent, timeout_ms, WINHTTP_ACCESS_TYPE_NO_PROXY)
    }

    fn open(agent: &str, timeout_ms: i32, proxy: WINHTTP_ACCESS_TYPE) -> Result<Self> {
        let ua = HSTRING::from(agent);
        unsafe {
            let h = WinHttpOpen(&ua, proxy, PCWSTR::null(), PCWSTR::null(), 0);
            if h.is_null() {
                return Err(Error::from_thread());
            }
            let s = Self(h);
            WinHttpSetTimeouts(s.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)?;
            Ok(s)
        }
    }

    /// GET по адресу `https://хост/путь?запрос`; тело ответа строкой. Не 2xx — ошибка с кодом.
    pub fn get(&self, url: &str) -> Result<String> {
        let r = self.send("GET", url, &[], &[])?;
        if !(200..300).contains(&r.status) {
            return Err(Error::new(windows::Win32::Foundation::E_FAIL, format!("HTTP {}", r.status)));
        }
        Ok(r.body)
    }

    /// Любой запрос; ответ отдаётся как есть, с кодом и заголовками. `http://` — для своих серверов (Ollama).
    pub fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<Reply> {
        let (status, out, headers) = self.raw(method, url, headers, body, &mut |_| {})?;
        Ok(Reply {
            status,
            body: String::from_utf8_lossy(&out).into_owned(),
            headers,
        })
    }

    /// GET файла: код ответа и содержимое как есть; `got` узнаёт, сколько байт уже пришло.
    pub fn bytes(&self, url: &str, headers: &[(&str, &str)], got: &mut dyn FnMut(u64)) -> Result<(u32, Vec<u8>)> {
        self.raw("GET", url, headers, &[], got).map(|r| (r.0, r.1))
    }

    fn raw(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], got: &mut dyn FnMut(u64)) -> Result<(u32, Vec<u8>, String)> {
        let bad = || Error::new(windows::Win32::Foundation::E_INVALIDARG, "нужен адрес https:// или http://");
        let (secure, host, port, path) = split(url).ok_or_else(bad)?;
        let (host, path, method) = (HSTRING::from(host), HSTRING::from(path), HSTRING::from(method));
        // перенос строки в значении (криво вставленный ключ) добавил бы чужой заголовок
        let head: String = headers.iter().map(|(k, v)| format!("{k}: {}\r\n", v.replace(['\r', '\n'], ""))).collect();
        let head: Vec<u16> = head.encode_utf16().collect();
        unsafe {
            let conn = check(WinHttpConnect(self.0, &host, port, 0))?;
            let req = check(WinHttpOpenRequest(
                conn.0,
                &method,
                &path,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) },
            ))?;
            let data = (!body.is_empty()).then_some(body.as_ptr().cast());
            let head = (!head.is_empty()).then_some(head.as_slice());
            WinHttpSendRequest(req.0, head, data, body.len() as u32, body.len() as u32, 0)?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())?;
            let mut status = 0u32;
            let mut len = size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut _),
                &mut len,
                std::ptr::null_mut(),
            )?;
            let mut out = Vec::new();
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req.0, &mut avail)?;
                if avail == 0 {
                    break;
                }
                let start = out.len();
                out.resize(start + avail as usize, 0u8);
                let mut read = 0u32;
                WinHttpReadData(req.0, out[start..].as_mut_ptr().cast(), avail, &mut read)?;
                out.truncate(start + read as usize);
                if read == 0 {
                    break;
                }
                got(out.len() as u64);
            }
            Ok((status, out, raw_headers(req.0)))
        }
    }
}

/// Разговор по websocket со своим компьютером (G HUB): мимо системного прокси.
pub struct Socket {
    ws: Handle,
    // закрываются после самого сокета
    _conn: Handle,
    _session: Session,
}

impl Socket {
    /// `headers` — готовые строки с переносами; `timeout_ms` — срок на каждый шаг, и на ожидание сообщения тоже.
    pub fn open(host: &str, port: u16, path: &str, headers: &str, timeout_ms: i32) -> Result<Self> {
        let head: Vec<u16> = headers.encode_utf16().collect();
        let (host, path) = (HSTRING::from(host), HSTRING::from(path));
        unsafe {
            let h = WinHttpOpen(windows::core::w!("Isle"), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            if h.is_null() {
                return Err(Error::from_thread());
            }
            let session = Session(h);
            WinHttpSetTimeouts(h, timeout_ms, timeout_ms, timeout_ms, timeout_ms)?;
            let conn = check(WinHttpConnect(h, &host, port, 0))?;
            let get = windows::core::w!("GET");
            let none = PCWSTR::null();
            let req = check(WinHttpOpenRequest(
                conn.0,
                get,
                &path,
                none,
                none,
                std::ptr::null(),
                WINHTTP_OPEN_REQUEST_FLAGS(0),
            ))?;
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None)?;
            // у пустого списка указатель не нулевой, а мусорный: WinHTTP читает по нему и роняет программу
            let head = (!head.is_empty()).then_some(head.as_slice());
            WinHttpSendRequest(req.0, head, None, 0, 0, 0)?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())?;
            let ws = check(WinHttpWebSocketCompleteUpgrade(req.0, None))?;
            Ok(Self {
                ws,
                _conn: conn,
                _session: session,
            })
        }
    }

    pub fn send(&self, text: &str) -> Result<()> {
        code(unsafe { WinHttpWebSocketSend(self.ws.0, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, Some(text.as_bytes())) })
    }

    /// Одно сообщение целиком (может прийти кусками), не больше мегабайта; `None` — разговор закрыт.
    pub fn receive(&self) -> Result<Option<String>> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let (mut n, mut kind) = (0u32, WINHTTP_WEB_SOCKET_BUFFER_TYPE::default());
            code(unsafe { WinHttpWebSocketReceive(self.ws.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n, &mut kind) })?;
            if kind == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE || out.len() > 1 << 20 {
                return Ok(None);
            }
            out.extend_from_slice(&buf[..n as usize]);
            if kind == WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE || kind == WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE {
                return Ok(Some(String::from_utf8_lossy(&out).into_owned()));
            }
        }
    }
}

fn code(e: u32) -> Result<()> {
    windows::Win32::Foundation::WIN32_ERROR(e).ok()
}

pub struct Reply {
    pub status: u32,
    pub body: String,
    headers: String,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

fn raw_headers(req: *mut core::ffi::c_void) -> String {
    let mut len = 0u32;
    unsafe {
        let _ = WinHttpQueryHeaders(req, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), None, &mut len, std::ptr::null_mut());
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let p = Some(buf.as_mut_ptr().cast());
        if buf.is_empty() || WinHttpQueryHeaders(req, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), p, &mut len, std::ptr::null_mut()).is_err() {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize / 2])
    }
}

/// Адрес → (защищён, хост, порт, путь).
fn split(url: &str) -> Option<(bool, &str, u16, &str)> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(r) => (true, r),
        None => (false, url.strip_prefix("http://")?),
    };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let path = if path.is_empty() { "/" } else { path };
    let (host, port) = match host.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (host, if secure { 443 } else { 80 }),
    };
    (!host.is_empty()).then_some((secure, host, port, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn адреса() {
        assert_eq!(split("https://api.groq.com/openai/v1"), Some((true, "api.groq.com", 443, "/openai/v1")));
        assert_eq!(split("http://localhost:11434/v1"), Some((false, "localhost", 11434, "/v1")));
        assert_eq!(split("ftp://x"), None);
    }

    #[test]
    fn сокет_без_заголовков_не_роняет() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 1024];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = c.read(&mut buf).unwrap();
                assert!(n > 0, "запрос оборвался");
                got.extend_from_slice(&buf[..n]);
            }
            c.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            String::from_utf8_lossy(&got).to_lowercase()
        });
        // так подключаемся к Steam; здесь сервер отказывает — должна быть ошибка, а не падение
        assert!(Socket::open("127.0.0.1", port, "/devtools/page/1", "", 5000).is_err());
        assert!(server.join().unwrap().contains("upgrade: websocket"));
    }

    #[test]
    fn заголовки() {
        let r = Reply {
            status: 200,
            body: String::new(),
            headers: "HTTP/1.1 200 OK\r\nRetry-After: 12\r\n\r\n".into(),
        };
        assert_eq!(r.header("retry-after"), Some("12"));
    }
}
