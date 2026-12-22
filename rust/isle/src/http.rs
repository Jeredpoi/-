//! Простой HTTPS GET через WinHTTP — синхронный, со своими тайм-аутами, для фоновых потоков.
//! WinRT `HttpClient` (он на WinINet) на части ПК отказывает в TLS (0x80072F8F), хотя .NET и curl в той же сети работают.

use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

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
        let ua = HSTRING::from(agent);
        unsafe {
            let h = WinHttpOpen(&ua, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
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
        let rest = url
            .strip_prefix("https://")
            .ok_or_else(|| Error::new(windows::Win32::Foundation::E_INVALIDARG, "нужен https"))?;
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let path = if path.is_empty() { "/" } else { path };
        let (host, path) = (HSTRING::from(host), HSTRING::from(path));
        unsafe {
            let conn = check(WinHttpConnect(self.0, &host, INTERNET_DEFAULT_HTTPS_PORT, 0))?;
            let req = check(WinHttpOpenRequest(
                conn.0,
                w!("GET"),
                &path,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            WinHttpSendRequest(req.0, None, None, 0, 0, 0)?;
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
            if !(200..300).contains(&status) {
                return Err(Error::new(windows::Win32::Foundation::E_FAIL, format!("HTTP {status}")));
            }
            let mut body = Vec::new();
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req.0, &mut avail)?;
                if avail == 0 {
                    break;
                }
                let start = body.len();
                body.resize(start + avail as usize, 0u8);
                let mut read = 0u32;
                WinHttpReadData(req.0, body[start..].as_mut_ptr().cast(), avail, &mut read)?;
                body.truncate(start + read as usize);
                if read == 0 {
                    break;
                }
            }
            Ok(String::from_utf8_lossy(&body).into_owned())
        }
    }
}
