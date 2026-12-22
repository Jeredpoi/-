//! HTTPS для странички телефона без предупреждений браузера. Браузеры доверяют только сертификатам на домен, а адрес
//! компьютера — 192.168.1.5, поэтому берём бесплатный local-ip.sh: имя 192-168-1-5.local-ip.sh указывает на этот же
//! адрес в домашней сети, а сертификат Let's Encrypt на *.local-ip.sh сервис раздаёт открыто. Ключ у него публичный —
//! шифрование формальное, защита по-прежнему держится на случайном ключе в ссылке. Нет сервиса — обычный http.
//! Само шифрование — SChannel, встроенный в Windows.

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use crate::{http::Session, journal, storage};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authentication::Identity::*;
use windows::Win32::Security::Credentials::SecHandle;
use windows::Win32::Security::Cryptography::*;
use windows::core::{Error, PCWSTR, PWSTR, Result, w};

pub const DOMAIN: &str = "local-ip.sh";
const KEY_NAME: &str = "Isle phone https";

/// Готовый к работе сертификат.
pub struct Cert {
    cred: SecHandle,
    ctx: *const CERT_CONTEXT,
}

// SAFETY: описатели SChannel и контекст сертификата после создания только читаются, это разрешено из любого потока.
unsafe impl Send for Cert {}
unsafe impl Sync for Cert {}

impl Drop for Cert {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeCredentialsHandle(&self.cred);
            let _ = CertFreeCertificateContext(Some(self.ctx));
        }
    }
}

static CERT: RwLock<Option<Arc<Cert>>> = RwLock::new(None);

pub fn cert() -> Option<Arc<Cert>> {
    CERT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 192.168.1.5 → 192-168-1-5.local-ip.sh
pub fn host(ip: &str) -> String {
    format!("{}.{DOMAIN}", ip.replace('.', "-"))
}

/// Взять сертификат из кэша, при необходимости скачать свежий. Можно звать сколько угодно раз.
pub fn ensure() {
    static BUSY: Mutex<()> = Mutex::new(());
    let Ok(_one) = BUSY.try_lock() else { return };
    let dir = storage::dir().join("phone-tls");
    let (pem, key) = (dir.join("server.pem"), dir.join("server.key"));
    if cert().is_none() {
        use_files(&pem, &key, "из кэша");
    }
    let age = |p: &PathBuf| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
    };
    let week = Duration::from_secs(7 * 86_400);
    if cert().is_some_and(|c| c.lives(20)) && age(&pem).is_some_and(|a| a < week) {
        return;
    }
    let fetch = || -> std::result::Result<(), String> {
        let http = Session::new("Isle", 15_000).map_err(|e| e.code().to_string())?;
        let get = |name: &str| http.get(&format!("https://{DOMAIN}/{name}")).map_err(|e| e.code().to_string());
        let (p, k) = (get("server.pem")?, get("server.key")?);
        if !p.contains("BEGIN CERTIFICATE") || !k.contains("PRIVATE KEY") {
            return Err("не сертификат".into());
        }
        let _ = std::fs::create_dir_all(&dir);
        let (np, nk) = (dir.join("server.pem.new"), dir.join("server.key.new"));
        let io = |e: io::Error| format!("{:?}", e.kind());
        std::fs::write(&np, p).map_err(io)?;
        std::fs::write(&nk, k).map_err(io)?;
        if use_files(&np, &nk, "скачан") {
            std::fs::rename(&np, &pem).map_err(io)?;
            std::fs::rename(&nk, &key).map_err(io)?;
        }
        Ok(())
    };
    if let Err(e) = fetch() {
        let then = if cert().is_some() {
            "работаю со старым"
        } else {
            "страничка будет по http"
        };
        journal::warn("phone", &format!("сертификат для https не скачался: {e} — {then}"));
    }
}

fn use_files(pem: &Path, key: &Path, how: &str) -> bool {
    let (Ok(p), Ok(k)) = (std::fs::read_to_string(pem), std::fs::read_to_string(key)) else {
        return false;
    };
    match Cert::load(&p, &k, KEY_NAME) {
        Ok(c) if c.lives(0) && c.name().ends_with(DOMAIN) => {
            journal::info("phone", &format!("https для телефона: сертификат {how}"));
            *CERT.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(c));
            true
        }
        Ok(_) => {
            journal::warn("phone", "сертификат https не подходит: просрочен или на чужое имя");
            false
        }
        Err(e) => {
            journal::warn("phone", &format!("сертификат https не загрузился: {}", e.code()));
            false
        }
    }
}

/// Куски PEM: (название, содержимое DER).
fn blocks(pem: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut rest = pem;
    while let Some(i) = rest.find("-----BEGIN ") {
        rest = &rest[i + 11..];
        let Some((kind, body)) = rest.split_once("-----") else { break };
        let Some((body, tail)) = body.split_once("-----END ") else { break };
        let clean: String = body.split_whitespace().collect();
        if let Some(der) = crate::ai::unbase64(&clean) {
            out.push((kind.to_string(), der));
        }
        rest = tail;
    }
    out
}

fn der(tag: u8, body: &[&[u8]]) -> Vec<u8> {
    let body = body.concat();
    let mut out = vec![tag];
    match body.len() {
        n if n < 0x80 => out.push(n as u8),
        n if n < 0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend(body);
    out
}

/// Содержимое внешней оболочки DER.
fn inner(b: &[u8]) -> Option<&[u8]> {
    match *b.get(1)? {
        0x81 => b.get(3..),
        0x82 => b.get(4..),
        n if n < 0x80 => b.get(2..),
        _ => None,
    }
}

/// Закрытый ключ любого вида → PKCS#8. Ключу EC приписываем «для подписи», иначе Windows сочтёт его ключом обмена.
fn pkcs8(kind: &str, key: &[u8]) -> Option<Vec<u8>> {
    const RSA: &[u8] = &[0x30, 0x0D, 6, 9, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 1, 1, 5, 0];
    const EC: &[u8] = &[6, 7, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 2, 1];
    const P256: &[u8] = &[6, 8, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 3, 1, 7];
    const P384: &[u8] = &[6, 5, 0x2B, 0x81, 4, 0, 0x22];
    const USAGE: &[u8] = &[0xA0, 0x0D, 0x30, 0x0B, 6, 3, 0x55, 0x1D, 0x0F, 0x31, 4, 3, 2, 7, 0x80];
    const VERSION: &[u8] = &[2, 1, 0];
    let has = |b: &[u8]| key.windows(b.len()).any(|w| w == b);
    match kind {
        "RSA PRIVATE KEY" => Some(der(0x30, &[VERSION, RSA, &der(4, &[key])])),
        "EC PRIVATE KEY" => {
            let curve = if has(P256) { P256 } else { P384 };
            Some(der(0x30, &[VERSION, &der(0x30, &[EC, curve]), &der(4, &[key]), USAGE]))
        }
        "PRIVATE KEY" if has(EC) && !has(&USAGE[2..]) => Some(der(0x30, &[inner(key)?, USAGE])),
        "PRIVATE KEY" => Some(key.to_vec()),
        _ => None,
    }
}

impl Cert {
    fn load(pem: &str, key: &str, name: &str) -> Result<Cert> {
        let bad = || Error::from_hresult(CRYPT_E_NOT_FOUND);
        let certs: Vec<_> = blocks(pem).into_iter().filter(|b| b.0 == "CERTIFICATE").map(|b| b.1).collect();
        let (leaf, chain) = certs.split_first().ok_or_else(bad)?;
        let key = blocks(key).iter().find_map(|(k, d)| pkcs8(k, d)).ok_or_else(bad)?;
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            // SChannel работает в другом процессе и ключ «из памяти» не видит — кладём в хранилище пользователя
            let mut provider = NCRYPT_PROV_HANDLE::default();
            NCryptOpenStorageProvider(&mut provider, MS_KEY_STORAGE_PROVIDER, 0)?;
            let mut buf = BCryptBuffer {
                cbBuffer: (name.len() * 2) as u32,
                BufferType: NCRYPTBUFFER_PKCS_KEY_NAME,
                pvBuffer: name.as_ptr() as *mut c_void,
            };
            let list = BCryptBufferDesc {
                ulVersion: 0,
                cBuffers: 1,
                pBuffers: &mut buf,
            };
            let mut h = NCRYPT_KEY_HANDLE::default();
            let flags = NCRYPT_FLAGS(NCRYPT_OVERWRITE_KEY_FLAG.0 | NCRYPT_SILENT_FLAG.0);
            let r = NCryptImportKey(provider, None, NCRYPT_PKCS8_PRIVATE_KEY_BLOB, Some(&list), &mut h, &key, flags);
            if r.is_ok() {
                let _ = NCryptFreeObject(NCRYPT_HANDLE(h.0));
            }
            let _ = NCryptFreeObject(NCRYPT_HANDLE(provider.0));
            r?;

            // промежуточные сертификаты SChannel ищет только в хранилище Windows
            if let Ok(store) = CertOpenSystemStoreW(None, w!("CA")) {
                for c in chain {
                    let _ = CertAddEncodedCertificateToStore(Some(store), X509_ASN_ENCODING, c, CERT_STORE_ADD_USE_EXISTING, None);
                }
                let _ = CertCloseStore(Some(store), 0);
            }

            let ctx = CertCreateCertificateContext(X509_ASN_ENCODING, leaf);
            if ctx.is_null() {
                return Err(Error::from_thread());
            }
            // дальше контекст освободит Drop
            let mut me = Cert {
                cred: SecHandle::default(),
                ctx,
            };
            let info = CRYPT_KEY_PROV_INFO {
                pwszContainerName: PWSTR(name.as_ptr() as *mut _),
                pwszProvName: PWSTR(MS_KEY_STORAGE_PROVIDER.as_ptr() as *mut _),
                ..Default::default()
            };
            CertSetCertificateContextProperty(ctx, CERT_KEY_PROV_INFO_PROP_ID, 0, Some((&raw const info).cast()))?;
            let mut list = [ctx as *mut CERT_CONTEXT];
            let data = SCHANNEL_CRED {
                dwVersion: SCHANNEL_CRED_VERSION,
                cCreds: 1,
                paCred: list.as_mut_ptr(),
                ..Default::default()
            };
            AcquireCredentialsHandleW(
                PCWSTR::null(),
                UNISP_NAME_W,
                SECPKG_CRED_INBOUND,
                None,
                Some((&raw const data).cast()),
                None,
                None,
                &mut me.cred,
                None,
            )?;
            Ok(me)
        }
    }

    fn name(&self) -> String {
        let mut b = [0u16; 256];
        let n = unsafe { CertGetNameStringW(self.ctx, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut b)) } as usize;
        String::from_utf16_lossy(&b[..n.saturating_sub(1)])
    }

    /// Будет ли действовать ещё столько дней.
    fn lives(&self, days: u64) -> bool {
        unsafe {
            let end = (*(*self.ctx).pCertInfo).NotAfter;
            let end = (end.dwHighDateTime as u64) << 32 | end.dwLowDateTime as u64;
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            // FILETIME — сотни наносекунд с 1601 года
            end / 10_000_000 > now + 11_644_473_600 + days * 86_400
        }
    }
}

/// Соединение TLS поверх TCP, наша сторона — сервер.
pub struct Tls {
    tcp: TcpStream,
    _cert: Arc<Cert>,
    ctx: SecHandle,
    sizes: SecPkgContext_StreamSizes,
    /// пришло, но ещё не расшифровано
    raw: Vec<u8>,
    /// расшифровано, но ещё не прочитано
    plain: Vec<u8>,
    at: usize,
    eof: bool,
}

fn fail(what: &str) -> io::Error {
    io::Error::other(what.to_string())
}

fn part(kind: u32, b: &mut [u8]) -> SecBuffer {
    SecBuffer {
        cbBuffer: b.len() as u32,
        BufferType: kind,
        pvBuffer: b.as_mut_ptr().cast(),
    }
}

fn desc(b: &mut [SecBuffer]) -> SecBufferDesc {
    SecBufferDesc {
        ulVersion: SECBUFFER_VERSION,
        cBuffers: b.len() as u32,
        pBuffers: b.as_mut_ptr(),
    }
}

fn more(tcp: &mut TcpStream, raw: &mut Vec<u8>) -> io::Result<usize> {
    let mut b = [0u8; 16 * 1024];
    let n = tcp.read(&mut b)?;
    raw.extend_from_slice(&b[..n]);
    Ok(n)
}

/// Оставить только хвост, который SChannel не тронул.
fn keep_extra(raw: &mut Vec<u8>, bufs: &[SecBuffer]) {
    let extra = bufs.iter().find(|b| b.BufferType == SECBUFFER_EXTRA).map_or(0, |b| b.cbBuffer as usize);
    raw.drain(..raw.len().saturating_sub(extra));
}

impl Tls {
    /// `raw` — уже прочитанное начало (по нему узнали TLS).
    pub fn accept(mut tcp: TcpStream, cert: Arc<Cert>, mut raw: Vec<u8>) -> io::Result<Tls> {
        let ask = ASC_REQ_SEQUENCE_DETECT | ASC_REQ_REPLAY_DETECT | ASC_REQ_CONFIDENTIALITY | ASC_REQ_EXTENDED_ERROR | ASC_REQ_ALLOCATE_MEMORY | ASC_REQ_STREAM;
        let mut ctx: Option<SecHandle> = None;
        let done = loop {
            let mut input = [part(SECBUFFER_TOKEN, &mut raw), part(SECBUFFER_EMPTY, &mut [])];
            let mut output = [part(SECBUFFER_TOKEN, &mut [])];
            output[0].pvBuffer = std::ptr::null_mut();
            let (i, mut o) = (desc(&mut input), desc(&mut output));
            let mut next = ctx.unwrap_or_default();
            let mut got = 0;
            let old = ctx.as_ref().map(|c| c as *const SecHandle);
            let r = unsafe {
                AcceptSecurityContext(
                    Some(&cert.cred),
                    old,
                    Some(&i),
                    ask,
                    SECURITY_NATIVE_DREP,
                    Some(&mut next),
                    Some(&mut o),
                    &mut got,
                    None,
                )
            };
            if r == SEC_E_INCOMPLETE_MESSAGE {
                match more(&mut tcp, &mut raw) {
                    Ok(n) if n > 0 && raw.len() < 128 * 1024 => continue,
                    _ => break Err(fail("рукопожатие оборвалось")),
                }
            }
            if r.is_ok() {
                ctx = Some(next);
            }
            let mut sent = Ok(());
            if !output[0].pvBuffer.is_null() {
                unsafe {
                    let b = std::slice::from_raw_parts(output[0].pvBuffer.cast::<u8>(), output[0].cbBuffer as usize);
                    sent = tcp.write_all(b);
                    let _ = FreeContextBuffer(output[0].pvBuffer);
                }
            }
            if let Err(e) = sent {
                break Err(e);
            }
            if r.is_err() {
                break Err(fail(&format!("рукопожатие: {r}")));
            }
            keep_extra(&mut raw, &input);
            if r == SEC_E_OK {
                break Ok(());
            }
            if raw.is_empty() && more(&mut tcp, &mut raw)? == 0 {
                break Err(fail("рукопожатие оборвалось"));
            }
        };
        let Some(ctx) = ctx else {
            return Err(done.err().unwrap_or_else(|| fail("нет соединения")));
        };
        // дальше описатель закроет Drop
        let mut me = Tls {
            tcp,
            _cert: cert,
            ctx,
            sizes: Default::default(),
            raw,
            plain: Vec::new(),
            at: 0,
            eof: false,
        };
        done?;
        let sizes = (&raw mut me.sizes).cast();
        unsafe { QueryContextAttributesW(&me.ctx, SECPKG_ATTR_STREAM_SIZES, sizes) }.map_err(|e| fail(&e.code().to_string()))?;
        Ok(me)
    }
}

impl Drop for Tls {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteSecurityContext(&self.ctx);
        }
    }
}

impl Read for Tls {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at == self.plain.len() && !self.eof {
            if self.raw.is_empty() && more(&mut self.tcp, &mut self.raw)? == 0 {
                self.eof = true;
                break;
            }
            let mut bufs = [
                part(SECBUFFER_DATA, &mut self.raw),
                part(SECBUFFER_EMPTY, &mut []),
                part(SECBUFFER_EMPTY, &mut []),
                part(SECBUFFER_EMPTY, &mut []),
            ];
            let r = unsafe { DecryptMessage(&self.ctx, &desc(&mut bufs), 0, None) };
            match r {
                SEC_E_OK => {
                    self.plain.clear();
                    self.at = 0;
                    if let Some(b) = bufs.iter().find(|b| b.BufferType == SECBUFFER_DATA) {
                        // расшифровано на месте, внутри raw
                        let b = unsafe { std::slice::from_raw_parts(b.pvBuffer.cast::<u8>(), b.cbBuffer as usize) };
                        self.plain.extend_from_slice(b);
                    }
                    keep_extra(&mut self.raw, &bufs);
                }
                SEC_E_INCOMPLETE_MESSAGE => {
                    if more(&mut self.tcp, &mut self.raw)? == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                }
                SEC_I_CONTEXT_EXPIRED => self.eof = true,
                r => return Err(fail(&format!("расшифровка: {r}"))),
            }
        }
        let n = out.len().min(self.plain.len() - self.at);
        out[..n].copy_from_slice(&self.plain[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Write for Tls {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let b = &b[..b.len().min(self.sizes.cbMaximumMessage as usize)];
        if b.is_empty() {
            return Ok(0);
        }
        let (head, tail) = (self.sizes.cbHeader as usize, self.sizes.cbTrailer as usize);
        let mut m = vec![0u8; head + b.len() + tail];
        m[head..head + b.len()].copy_from_slice(b);
        let (h, rest) = m.split_at_mut(head);
        let (d, t) = rest.split_at_mut(b.len());
        let mut bufs = [
            part(SECBUFFER_STREAM_HEADER, h),
            part(SECBUFFER_DATA, d),
            part(SECBUFFER_STREAM_TRAILER, t),
            part(SECBUFFER_EMPTY, &mut []),
        ];
        let r = unsafe { EncryptMessage(&self.ctx, 0, &desc(&mut bufs), 0) };
        if r.is_err() {
            return Err(fail(&format!("шифрование: {r}")));
        }
        let n = bufs[..3].iter().map(|b| b.cbBuffer as usize).sum();
        self.tcp.write_all(&m[..n])?;
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// Сертификат из файлов — для проверки настоящим браузерным клиентом.
#[cfg(test)]
pub fn test_cert(pem: &str, key: &str) {
    let c = Cert::load(pem, key, "Isle phone test").unwrap();
    assert!(c.lives(0) && !c.lives(4000), "{}", c.name());
    *CERT.write().unwrap() = Some(Arc::new(c));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn куски_pem_и_ключи() {
        let b = blocks("мусор\n-----BEGIN A-----\nAQID\n-----END A-----\n-----BEGIN PRIVATE KEY-----\r\nBAU=\r\n-----END PRIVATE KEY-----\n");
        assert_eq!(b, [("A".to_string(), vec![1, 2, 3]), ("PRIVATE KEY".to_string(), vec![4, 5])]);
        assert_eq!(der(4, &[&[0; 200]])[..3], [4, 0x81, 200]);
        assert_eq!(der(4, &[&[0; 300]])[..4], [4, 0x82, 1, 44]);
        // ключ RSA: версия, алгоритм, содержимое
        let k = pkcs8("RSA PRIVATE KEY", &[9; 3]).unwrap();
        assert_eq!((k[0], k[1] as usize, &k[k.len() - 5..]), (0x30, k.len() - 2, &[4, 3, 9, 9, 9][..]));
        assert!(pkcs8("DH PARAMETERS", &[]).is_none());
        assert_eq!(host("192.168.1.5"), "192-168-1-5.local-ip.sh");
    }
}
