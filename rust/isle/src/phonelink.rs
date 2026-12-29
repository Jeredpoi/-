//! Связь с телефоном без приложений: маленький веб-сервер в домашней сети. Телефон сканирует QR-код, открывает страничку
//! (`phone.html`) и отправляет фото, файлы и текст — или скачивает то, что предложил компьютер. В адресе — случайный
//! ключ: без него сервер ничего не отдаёт и не принимает. Имена файлов и тексты в журнал не пишутся.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::media::Cover;
use crate::{journal, phonetls, texttools};
use serde_json::json;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Главному окну: с телефона что-то пришло (`take`).
pub const WM_PHONE: u32 = WM_APP + 0x47;

const PAGE: &str = include_str!("phone.html");
/// Больше разом не обслуживаем: страничке хватает нескольких.
const MAX_CLIENTS: usize = 48;

pub enum News {
    /// страничку открыли: «iPhone · Safari»
    Opened(String),
    Text(String),
    /// путь, размер и маленькая картинка, если это фото
    File(PathBuf, u64, Option<Cover>),
    /// готов сертификат или сменилась сеть
    Changed,
    /// файл положен в буфер обмена (вышло ли, фото ли)
    Copied(bool, bool),
    /// картинка из буфера записана в файл — путь к нему
    Picture(Option<String>),
}

/// Файл, который компьютер предлагает телефону.
#[derive(Clone, PartialEq, Debug)]
pub struct Out {
    pub id: String,
    pub path: PathBuf,
}

impl Out {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

#[derive(Default)]
struct State {
    hwnd: isize,
    token: String,
    port: u16,
    out: Vec<Out>,
    text: String,
    /// последний запрос с верным ключом
    last: Option<Instant>,
    news: Vec<News>,
    nets: Vec<(String, String)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static CLIENTS: AtomicUsize = AtomicUsize::new(0);
/// номер запуска: потоки прошлого запуска по нему узнают, что пора закончить
static RUN: AtomicU32 = AtomicU32::new(0);
/// Поток, который держит порт: `stop` дожидается его, чтобы порт был уже свободен.
static DOOR: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn with<R: Default>(f: impl FnOnce(&mut State) -> R) -> R {
    state().as_mut().map(f).unwrap_or_default()
}

fn tell(n: News) {
    with(|s| {
        s.news.push(n);
        unsafe {
            let _ = PostMessageW(Some(HWND(s.hwnd as *mut _)), WM_PHONE, WPARAM(0), LPARAM(0));
        }
    });
}

/// Случайная строка из `n` байт.
pub fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    let ok = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok();
    assert!(ok, "нет случайных чисел"); // предсказуемый ключ хуже, чем никакого
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Поднять сервер на порту `port` (занят — на любом свободном). Уже работает — ничего.
pub fn start(hwnd: HWND, token: &str, port: u16) -> bool {
    if state().is_some() {
        return true;
    }
    let listen = |p| TcpListener::bind((Ipv4Addr::UNSPECIFIED, p));
    let l = match listen(port).or_else(|_| listen(0)) {
        Ok(l) => l,
        Err(e) => {
            journal::warn("phone", &format!("сервер не запустился: {:?}", e.kind()));
            return false;
        }
    };
    let port = l.local_addr().map_or(0, |a| a.port());
    *state() = Some(State {
        hwnd: hwnd.0 as isize,
        token: token.into(),
        port,
        nets: scan(),
        ..Default::default()
    });
    let run = RUN.fetch_add(1, AcqRel) + 1;
    journal::info("phone", &format!("сервер для телефона запущен, порт {port}"));
    let door = std::thread::Builder::new().name("isle-phone".into()).spawn(move || {
        for c in l.incoming() {
            if RUN.load(Acquire) != run {
                break;
            }
            let Ok(c) = c else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if CLIENTS.fetch_add(1, AcqRel) >= MAX_CLIENTS {
                CLIENTS.fetch_sub(1, AcqRel);
                continue;
            }
            std::thread::spawn(move || {
                // молчащие запасные соединения браузера сюда же: разрыв и тишина — не ошибка
                if let Err(e) = client(c)
                    && e.kind() == io::ErrorKind::Other
                {
                    journal::debug("phone", &format!("запрос не удался: {e}"));
                }
                CLIENTS.fetch_sub(1, AcqRel);
            });
        }
    });
    *DOOR.lock().unwrap_or_else(|e| e.into_inner()) = door.ok();
    // сертификат, а потом — смена сети: перебор адаптеров с VPN небыстрый, в потоке окна его не делаем
    let _ = std::thread::Builder::new().name("isle-phone-net".into()).spawn(move || {
        phonetls::ensure();
        tell(News::Changed);
        for tick in 1u32.. {
            std::thread::sleep(Duration::from_secs(15));
            if RUN.load(Acquire) != run {
                break;
            }
            let nets = scan();
            if with(|s| std::mem::replace(&mut s.nets, nets.clone()) != nets) {
                tell(News::Changed);
            }
            if tick.is_multiple_of(4 * 60 * 12) {
                phonetls::ensure();
            }
        }
    });
    true
}

/// Выключить: порт закрывается, предложенные файлы забываются.
pub fn stop() {
    let Some(s) = state().take() else { return };
    RUN.fetch_add(1, AcqRel);
    // поток ждёт соединения — будим его последним
    let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, s.port).into(), Duration::from_millis(300));
    // без этого новый запуск мог застать порт занятым и уйти на другой; поток окна надолго не держим
    if let Some(t) = DOOR.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let since = Instant::now();
        while !t.is_finished() && since.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if !t.is_finished() {
            journal::warn("phone", "порт ещё не закрылся");
        }
    }
    journal::info("phone", "сервер для телефона остановлен");
}

/// Сколько телефон молчит (никогда не приходил — очень долго).
pub fn idle() -> Duration {
    with(|s| s.last).map_or(Duration::MAX, |t| t.elapsed())
}

/// Итог копирования файла из фонового потока.
pub fn copied(ok: bool, photo: bool) {
    tell(News::Copied(ok, photo));
}

/// Картинка из буфера записана в файл (или не вышло).
pub fn pictured(path: Option<String>) {
    tell(News::Picture(path));
}

pub fn running() -> bool {
    state().is_some()
}

pub fn take() -> Vec<News> {
    with(|s| std::mem::take(&mut s.news))
}

/// Новый ключ: старая ссылка больше не откроется.
pub fn set_token(t: &str) {
    with(|s| (s.token, s.last) = (t.into(), None));
}

/// Страничка открыта: она спрашивает каждые 2,5 секунды.
pub fn online() -> bool {
    with(|s| s.last.is_some_and(|t| t.elapsed().as_secs() < 15))
}

/// Адреса компьютера: (IP, «Wi-Fi · имя»), первый — самый подходящий.
pub fn nets() -> Vec<(String, String)> {
    with(|s| s.nets.clone())
}

pub fn https_ready() -> bool {
    phonetls::cert().is_some()
}

/// Адрес для QR.
pub fn url(ip: &str, https: bool) -> String {
    let site = if https && https_ready() {
        format!("https://{}", phonetls::host(ip))
    } else {
        format!("http://{ip}")
    };
    with(|s| format!("{site}:{}/{}/", s.port, s.token))
}

/// Предложить файлы телефону; папки и повторы пропускаются. Сколько добавилось.
pub fn offer(paths: &[String]) -> usize {
    let files: Vec<PathBuf> = paths.iter().map(PathBuf::from).filter(|p| p.is_file()).collect();
    with(|s| {
        let was = s.out.len();
        for path in files {
            let low = path.to_string_lossy().to_lowercase();
            if s.out.iter().all(|o| o.path.to_string_lossy().to_lowercase() != low) {
                s.out.insert(0, Out { id: random(4), path });
            }
        }
        s.out.len() - was
    })
}

pub fn unoffer(id: &str) {
    with(|s| s.out.retain(|o| o.id != id));
}

pub fn offer_text(t: &str) {
    with(|s| s.text = t.into());
}

/// Что ждёт телефон: файлы и есть ли текст.
pub fn waiting() -> (Vec<Out>, bool) {
    with(|s| (s.out.clone(), !s.text.is_empty()))
}

pub fn save_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("isle-phone-{}", std::process::id()));
    }
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(r"Downloads\Isle с телефона")
}

pub fn is_photo(p: &Path) -> bool {
    let e = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    matches!(e.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif")
}

/// Домашние сети: Wi-Fi, кабель, точка доступа телефона, USB-модем. До VPN и виртуальных адаптеров телефон не достучится.
fn scan() -> Vec<(String, String)> {
    const SKIP: [&str; 25] = [
        "vpn",
        "tap",
        "tun",
        "wintun",
        "wireguard",
        "xray",
        "v2ray",
        "sing",
        "clash",
        "hiddify",
        "happ",
        "outline",
        "zerotier",
        "tailscale",
        "default switch",
        "virtualbox",
        "vmware",
        "loopback",
        "bluetooth",
        "teredo",
        "vethernet",
        "wsl",
        "hyper-v",
        "docker",
        "amnezia",
    ];
    let flags = GET_ADAPTERS_ADDRESSES_FLAGS(GAA_FLAG_SKIP_ANYCAST.0 | GAA_FLAG_SKIP_MULTICAST.0 | GAA_FLAG_SKIP_DNS_SERVER.0 | GAA_FLAG_INCLUDE_GATEWAYS.0);
    let mut size = 32 * 1024u32;
    let mut buf = Vec::new();
    for _ in 0..4 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        let r = unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(buf.as_mut_ptr().cast()), &mut size) };
        match WIN32_ERROR(r) {
            NO_ERROR => break,
            ERROR_BUFFER_OVERFLOW => continue,
            _ => return Vec::new(),
        }
    }
    let mut found: Vec<(u32, String, String)> = Vec::new();
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !p.is_null() {
        let a = unsafe { &*p };
        p = a.Next;
        let (desc, name) = unsafe { (a.Description.to_string().unwrap_or_default(), a.FriendlyName.to_string().unwrap_or_default()) };
        let low = format!("{desc} {name}").to_lowercase();
        let tunnel = matches!(a.IfType, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL | IF_TYPE_PPP);
        if a.OperStatus != IfOperStatusUp || tunnel || SKIP.iter().any(|s| low.contains(s)) {
            continue;
        }
        let wifi = a.IfType == IF_TYPE_IEEE80211;
        let kind = match () {
            _ if wifi => "Wi-Fi",
            _ if low.contains("ndis") || low.contains("usb") => "USB-модем телефона",
            _ => "кабель",
        };
        let rank = if a.FirstGatewayAddress.is_null() { 10 } else { 0 } + u32::from(!wifi);
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() {
            let ua = unsafe { &*u };
            u = ua.Next;
            let sa = ua.Address.lpSockaddr;
            if sa.is_null() || unsafe { (*sa).sa_family } != AF_INET {
                continue;
            }
            let ip = Ipv4Addr::from(unsafe { (*sa.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr }.to_ne_bytes());
            if ip.is_private() {
                found.push((rank, ip.to_string(), format!("{kind} · {name}")));
            }
        }
    }
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| (f.1, f.2)).collect()
}

// ---------- HTTP ----------

pub struct Head {
    pub method: String,
    pub target: String,
    agent: String,
    pub length: Option<u64>,
    /// начало тела, пришедшее вместе с заголовками
    pub rest: Vec<u8>,
}

fn client(mut tcp: TcpStream) -> io::Result<()> {
    let wait = Some(Duration::from_secs(30));
    tcp.set_read_timeout(wait)?;
    tcp.set_write_timeout(wait)?;
    let _ = tcp.set_nodelay(true);
    let mut first = [0u8; 1];
    if tcp.read(&mut first)? == 0 {
        return Ok(());
    }
    let end = tcp.try_clone()?;
    // 0x16 — начало TLS, иначе обычный http
    if first[0] == 0x16 {
        let Some(cert) = phonetls::cert() else { return Ok(()) };
        serve(&mut phonetls::Tls::accept(tcp, cert, first.to_vec())?, Vec::new())?;
    } else {
        serve(&mut tcp, first.to_vec())?;
    }
    let _ = end.shutdown(Shutdown::Write);
    Ok(())
}

pub fn head(s: &mut impl Read, mut buf: Vec<u8>) -> io::Result<Option<Head>> {
    let until = Instant::now() + Duration::from_secs(30);
    let mut b = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        // слишком длинные заголовки или тянут по байту
        if buf.len() > 16 * 1024 || Instant::now() > until {
            return Ok(None);
        }
        match s.read(&mut b)? {
            0 => return Ok(None),
            n => buf.extend_from_slice(&b[..n]),
        }
    };
    let text = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = text.split("\r\n");
    let mut start = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (start.next(), start.next()) else {
        return Ok(None);
    };
    let mut h = Head {
        method: method.into(),
        target: target.into(),
        agent: String::new(),
        length: None,
        rest: buf[end + 4..].to_vec(),
    };
    for (k, v) in lines.filter_map(|l| l.split_once(':')) {
        match k.trim().to_ascii_lowercase().as_str() {
            "user-agent" => h.agent = v.trim().into(),
            "content-length" => h.length = v.trim().parse().ok(),
            _ => {}
        }
    }
    Ok(Some(h))
}

/// Сравнение за одинаковое время: по задержке ключ не подобрать.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && !a.is_empty() && a.bytes().zip(b.bytes()).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

fn serve(s: &mut (impl Read + Write), begun: Vec<u8>) -> io::Result<()> {
    let Some(h) = head(s, begun)? else { return Ok(()) };
    let (path, query) = h.target.split_once('?').unwrap_or((&h.target, ""));
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let key = parts.next().unwrap_or("").to_string();
    // без ключа — как будто здесь ничего нет
    let known = with(|st| {
        let ok = same(&key, &st.token);
        if ok {
            st.last = Some(Instant::now());
        }
        ok
    });
    if !known {
        return send(s, 404, "text/plain", b"Not found");
    }
    let (route, id) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    match (h.method.as_str(), route) {
        ("GET", "") => {
            send(s, 200, "text/html; charset=utf-8", PAGE.as_bytes())?;
            tell(News::Opened(device(&h.agent)));
            Ok(())
        }
        ("GET", "list") => {
            let (out, text) = with(|st| (st.out.clone(), st.text.clone()));
            let files: Vec<_> = out
                .iter()
                .map(|o| {
                    let size = std::fs::metadata(&o.path).map_or(0, |m| m.len());
                    json!({ "id": o.id, "name": o.name(), "size": size, "img": image_type(&o.path).is_some() })
                })
                .collect();
            send(s, 200, "application/json", json!({ "files": files, "text": text }).to_string().as_bytes())
        }
        ("GET", "f") => {
            let f = with(|st| st.out.iter().find(|o| o.id == id).cloned());
            give(s, f, arg(query, "view").as_deref() == Some("1"))
        }
        ("POST", "up") => receive(s, h.length, &h.rest, &arg(query, "name").unwrap_or_default()),
        ("POST", "text") => receive_text(s, h.length, h.rest),
        _ => send(s, 404, "text/plain", b"Not found"),
    }
}

pub fn send(s: &mut impl Write, code: u16, kind: &str, body: &[u8]) -> io::Result<()> {
    let word = if code == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {code} {word}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    s.flush()
}

fn arg(query: &str, key: &str) -> Option<String> {
    let v = query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key)?.1;
    Some(unescape(v))
}

fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(b.get(i + 1)), hex(b.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn image_type(p: &Path) -> Option<&'static str> {
    let e = p.extension()?.to_string_lossy().to_lowercase();
    Some(match e.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// Отдать файл: `view` — картинкой прямо на страничке, иначе — скачать.
fn give(s: &mut impl Write, f: Option<Out>, view: bool) -> io::Result<()> {
    let open = f.and_then(|f| std::fs::File::open(&f.path).ok().map(|h| (f, h)));
    let Some((f, mut file)) = open else {
        return send(s, 404, "text/plain; charset=utf-8", "Файл больше не доступен".as_bytes());
    };
    let kind = match (view, image_type(&f.path)) {
        (false, _) => format!(
            "application/octet-stream\r\nContent-Disposition: attachment; filename*=UTF-8''{}",
            texttools::url_encode(&f.name())
        ),
        (true, Some(t)) => format!("{t}\r\nCache-Control: max-age=3600"),
        (true, None) => return send(s, 404, "text/plain", b""),
    };
    let size = file.metadata()?.len();
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
    s.write_all(head.as_bytes())?;
    let mut b = vec![0u8; 64 * 1024];
    let mut left = size;
    while left > 0 {
        let n = file.read(&mut b)?.min(left as usize);
        if n == 0 {
            break;
        }
        s.write_all(&b[..n])?;
        left -= n as u64;
        // большой файл качается дольше 15 секунд — телефон всё это время на связи
        with(|st| st.last = Some(Instant::now()));
    }
    s.flush()?;
    if !view {
        journal::info("phone", &format!("телефон скачал файл ({} КБ)", size / 1024));
    }
    Ok(())
}

/// Новый файл в `dir`: занято — «имя (2).jpg».
fn create(dir: &Path, name: &str) -> io::Result<(PathBuf, std::fs::File)> {
    std::fs::create_dir_all(dir)?;
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    for i in 1..10_000 {
        let p = dir.join(if i == 1 { name.to_string() } else { format!("{stem} ({i}){ext}") });
        // создаём сразу: два одинаковых имени одновременно не затрут друг друга
        match std::fs::File::create_new(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn receive(s: &mut (impl Read + Write), total: Option<u64>, rest: &[u8], name: &str) -> io::Result<()> {
    let Some(total) = total else {
        return send(s, 411, "text/plain", b"");
    };
    let (path, mut f) = create(&save_dir(), &safe_name(name))?;
    let mut body = || -> io::Result<u64> {
        let n = rest.len().min(total as usize);
        f.write_all(&rest[..n])?;
        let mut got = n as u64;
        let mut b = vec![0u8; 64 * 1024];
        while got < total {
            let want = b.len().min((total - got).min(1 << 20) as usize);
            let n = s.read(&mut b[..want])?;
            if n == 0 {
                break;
            }
            f.write_all(&b[..n])?;
            got += n as u64;
            with(|st| st.last = Some(Instant::now()));
        }
        Ok(got)
    };
    let got = body();
    drop(f);
    if !matches!(got, Ok(n) if n == total) {
        let _ = std::fs::remove_file(&path); // половина файла никому не нужна
        journal::warn("phone", "передача файла оборвалась");
        return got.map(|_| ());
    }
    send(s, 200, "application/json", b"{\"ok\":true}")?;
    journal::info("phone", &format!("с телефона: файл, {} КБ", total / 1024));
    let pic = is_photo(&path).then(|| crate::clipimg::square(&path, 48)).flatten();
    tell(News::File(path, total, pic));
    Ok(())
}

fn receive_text(s: &mut (impl Read + Write), total: Option<u64>, mut body: Vec<u8>) -> io::Result<()> {
    let Some(total) = total.filter(|n| *n <= 1_000_000) else {
        return send(s, 411, "text/plain", b"");
    };
    body.truncate(total as usize);
    let from = body.len();
    body.resize(total as usize, 0);
    // оборвалось — обрезанный текст за полученный не выдаём
    s.read_exact(&mut body[from..])?;
    send(s, 200, "application/json", b"{\"ok\":true}")?;
    let text = String::from_utf8_lossy(&body).into_owned();
    if !text.trim().is_empty() {
        journal::info("phone", &format!("с телефона: текст, {} симв.", text.chars().count()));
        tell(News::Text(text));
    }
    Ok(())
}

/// Имя с телефона — только имя: ни папок, ни устройств Windows, ни скрытых точек.
fn safe_name(n: &str) -> String {
    let bad = |c: char| c < ' ' || r#"<>:"/\|?*"#.contains(c);
    let n: String = n.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    let n = n.trim().trim_start_matches('.').trim_end_matches(['.', ' ']);
    if n.is_empty() {
        return "файл с телефона".into();
    }
    // длинное режем до расширения
    let (stem, ext) = match n.rfind('.') {
        Some(i) if n.len() - i <= 12 => n.split_at(i),
        _ => (n, ""),
    };
    let stem: String = stem.chars().take(110).collect();
    let first = stem.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let port = first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.ends_with(|c: char| c.is_ascii_digit());
    let device = port || matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL");
    format!("{}{stem}{ext}", if device { "_" } else { "" })
}

/// Имя телефона по заголовку браузера: «iPhone · Safari», «Android · Chrome».
fn device(ua: &str) -> String {
    let pick = |l: &[(&str, &'static str)]| l.iter().find(|(k, _)| ua.contains(k)).map_or("", |x| x.1);
    let dev = pick(&[
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Компьютер"),
        ("", "Телефон"),
    ]);
    let br = pick(&[
        ("YaBrowser", "Яндекс"),
        ("SamsungBrowser", "Samsung"),
        ("Firefox", "Firefox"),
        ("FxiOS", "Firefox"),
        ("EdgiOS", "Edge"),
        ("EdgA", "Edge"),
        ("CriOS", "Chrome"),
        ("Chrome", "Chrome"),
        ("Safari", "Safari"),
    ]);
    if br.is_empty() { dev.into() } else { format!("{dev} · {br}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(port: u16, req: &str, body: &[u8]) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(
            format!(
                "{req} HTTP/1.1\r\nHost: x\r\nUser-Agent: iPhone Safari\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        )
        .unwrap();
        c.write_all(body).unwrap();
        let mut r = Vec::new();
        c.read_to_end(&mut r).unwrap();
        let i = r.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&r[..i]).into_owned(), r[i + 4..].to_vec())
    }

    /// Весь путь: страничка, список, скачать, прислать файл и текст; потом то же через https настоящим curl.
    /// Сеть своя (127.0.0.1); с `#[ignore]` — чтобы не спрашивать брандмауэр у того, кто гоняет обычные тесты.
    #[test]
    #[ignore]
    fn snapshots_телефон() {
        let dir = save_dir();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let give = dir.join("Отдать.png");
        let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&give, &data).unwrap();
        assert!(start(HWND::default(), "0123456789abcdef", 0));
        let port = with(|s| s.port);
        assert_eq!(offer(&[give.to_string_lossy().into(), dir.to_string_lossy().into()]), 1);
        offer_text("привет");

        assert!(ask(port, "GET /", b"").0.contains("404"));
        assert!(ask(port, "GET /0123456789abcdee/", b"").0.contains("404") && !online());
        let (h, page) = ask(port, "GET /0123456789abcdef/", b"");
        assert!(h.contains("200 OK") && page == PAGE.as_bytes() && online());
        let list: serde_json::Value = serde_json::from_slice(&ask(port, "GET /0123456789abcdef/list", b"").1).unwrap();
        assert_eq!((&list["text"], &list["files"][0]["name"]), (&json!("привет"), &json!("Отдать.png")));
        let id = list["files"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(ask(port, &format!("GET /0123456789abcdef/f/{id}"), b"").1, data);
        let up = format!("POST /0123456789abcdef/up?name={}", texttools::url_encode("..\\Фото 1.jpg"));
        ask(port, &up, &data);
        ask(port, &up, b"2");
        ask(port, "POST /0123456789abcdef/text", "текст с телефона".as_bytes());
        assert_eq!(std::fs::read(dir.join("_Фото 1.jpg")).unwrap(), data);
        assert_eq!(std::fs::read(dir.join("_Фото 1 (2).jpg")).unwrap(), b"2");

        // https: сертификат делаем сами, ключ — и EC, и RSA
        let ssl = r"C:\Program Files\Git\usr\bin\openssl.exe";
        let (pem, key) = (dir.join("c.pem"), dir.join("k.pem"));
        for alg in [&["ec", "-pkeyopt", "ec_paramgen_curve:P-256"][..], &["rsa:2048"][..]] {
            let made = std::process::Command::new(ssl)
                .args(["req", "-x509", "-nodes", "-days", "30", "-subj", "/CN=*.local-ip.sh", "-newkey"])
                .args(alg)
                .arg("-keyout")
                .arg(&key)
                .arg("-out")
                .arg(&pem)
                .output()
                .unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            phonetls::test_cert(&std::fs::read_to_string(&pem).unwrap(), &std::fs::read_to_string(&key).unwrap());
            let site = format!("https://127.0.0.1:{port}/0123456789abcdef");
            let curl = |args: &[&str]| {
                let o = std::process::Command::new("curl.exe")
                    .args(["-sSk", "--max-time", "20"])
                    .args(args)
                    .output()
                    .unwrap();
                assert!(o.status.success(), "{alg:?} {}", String::from_utf8_lossy(&o.stderr));
                o.stdout
            };
            assert_eq!(curl(&[&format!("{site}/")]), PAGE.as_bytes());
            assert_eq!(curl(&[&format!("{site}/f/{id}")]), data);
            let from = format!("@{}", give.display());
            let r = curl(&["--data-binary", &from, &format!("{site}/up?name={}.bin", alg.len())]);
            assert_eq!(r, b"{\"ok\":true}");
            assert_eq!(std::fs::read(dir.join(format!("{}.bin", alg.len()))).unwrap(), data);
        }
        let news = take();
        assert!(matches!(&news[0], News::Opened(d) if d == "iPhone · Safari"));
        assert!(news.iter().any(|n| matches!(n, News::Text(t) if t == "текст с телефона")));
        assert_eq!(news.iter().filter(|n| matches!(n, News::File(..))).count(), 4);
        std::fs::remove_dir_all(dir).unwrap();
        stop();
        assert!(!running() && TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn имена_с_телефона() {
        for (from, to) in [
            (r"..\..\Windows\a.txt", r"_.._Windows_a.txt"),
            ("C:evil.txt", "C_evil.txt"),
            ("nul.txt", "_nul.txt"),
            ("COM1", "_COM1"),
            ("Комната.jpg", "Комната.jpg"),
            (" .. ", "файл с телефона"),
            ("файл. ", "файл"),
        ] {
            assert_eq!(safe_name(from), to);
        }
        let long = safe_name(&format!("{}.jpeg", "я".repeat(300)));
        assert!(long.chars().count() == 115 && long.ends_with(".jpeg"));
    }

    #[test]
    fn разбор_запроса() {
        assert_eq!(arg("a=1&name=%D0%AF+1%2", "name").as_deref(), Some("Я 1%2"));
        assert_eq!(arg("name", "name"), None);
        let h = head(&mut &b"T /x HTTP/1.1\r\ncontent-LENGTH: 5\r\n\r\nab"[..], b"POS".to_vec())
            .unwrap()
            .unwrap();
        assert_eq!(
            (h.method.as_str(), h.target.as_str(), h.length, h.rest),
            ("POST", "/x", Some(5), b"ab".to_vec())
        );
        assert!(head(&mut &b"GET / HTTP/1.1\r\n"[..], Vec::new()).unwrap().is_none());
        assert!(same("ab", "ab") && !same("ab", "ac") && !same("", "") && !same("ab", "abc"));
        assert_eq!(device("Mozilla Linux; Android 14 Chrome Safari"), "Android · Chrome");
        assert_eq!(device("?"), "Телефон");
    }
}
