//! Индикатор VPN (как `VpnService` + чип `VpnChip` в C#-версии).
//! Фоновый поток ищет среди сетевых адаптеров туннель VPN-клиента: сразу при смене адресов
//! (NotifyAddrChange) и страховочно раз в 30 с. При подключении узнаёт страну выхода по IP.
//! В раскрытой панели — зелёный чип «VPN» (или код страны), при наведении — карточка с подробностями.
//! Клик — открыть окно VPN-клиента, Shift+клик — закрыть клиент (выключить VPN), правый клик — проверить заново.

use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::gfx::{self, Gfx};
use crate::journal;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GEO_FRIENDLYNAME, GetGeoInfoEx};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::IO::OVERLAPPED;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};

/// Слова в имени или описании адаптера, по которым узнаём туннель VPN-клиента.
const MARKERS: [&str; 24] = [
    "vpn",
    "wireguard",
    "openvpn",
    "tap-windows",
    "tap-win",
    "wintun",
    "outline",
    "amnezia",
    "proton",
    "nord",
    "mullvad",
    "windscribe",
    "surfshark",
    "expressvpn",
    "hotspot shield",
    "cloudflare warp",
    "warp",
    "tunnel",
    "sing-box",
    "v2ray",
    "hiddify",
    "clash",
    "zerotier",
    "tailscale",
];

/// Имена процессов VPN-клиентов (без .exe): их окно открываем по клику, их закрываем, чтобы выключить туннель.
const CLIENTS: [&str; 31] = [
    "happ",
    "v2rayn",
    "v2rayng",
    "xray",
    "v2ray",
    "sing-box",
    "hiddify",
    "hiddifynext",
    "nekoray",
    "nekobox",
    "throne",
    "clash-verge",
    "clash-verge-rev",
    "verge-mihomo",
    "mihomo",
    "clash",
    "amneziavpn",
    "amneziawg",
    "outline",
    "outlineclient",
    "protonvpn",
    "protonvpn.client",
    "nordvpn",
    "windscribe",
    "surfshark",
    "expressvpn",
    "hotspotshield",
    "mullvad vpn",
    "adguardvpn",
    "karing",
    "flclash",
];

/// Ядра без своего окна: перезапускать их ради «показать окно» бессмысленно.
const CORES: [&str; 4] = ["xray", "sing-box", "v2ray", "mihomo"];

/// Тип интерфейса PPP (dial-up/встроенный VPN Windows).
const IF_TYPE_PPP: u32 = 23;

/// Показ включён (настройка `VpnStatus`).
static ENABLED: AtomicBool = AtomicBool::new(true);
/// Отключаем сами — пропажу адаптера не подтверждаем шестью секундами ожидания.
static FAST: AtomicBool = AtomicBool::new(false);

/// Панель открыта: чип на виду, страну держим свежей. Закрыта — в сеть не ходим.
static OPEN: AtomicBool = AtomicBool::new(false);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Что известно о VPN сейчас.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Info {
    pub active: bool,
    /// имя адаптера
    pub name: String,
    /// протокол, если его видно по адаптеру: «WireGuard»
    pub kind: &'static str,
    /// код страны выхода (NL)
    pub country: String,
    pub country_name: String,
    pub ip: String,
}

#[derive(Default)]
struct Shared {
    info: Info,
    ppp: bool,
    /// плашки (заголовок, текст) для главного потока
    toasts: Vec<(String, String)>,
    /// сколько проверок завершено
    checks: u64,
    /// забыть прошлый результат и проверить заново
    force: bool,
}

struct Ctx {
    shared: Arc<Mutex<Shared>>,
    wake: isize,
    hwnd: isize,
    msg: u32,
}

impl Ctx {
    fn post(&self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), self.msg, WPARAM(0), LPARAM(0));
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn toast(&self, title: &str, sub: &str) {
        self.lock().toasts.push((title.into(), sub.into()));
        self.post();
    }
    fn recheck(&self) {
        self.lock().force = true;
        unsafe {
            let _ = SetEvent(HANDLE(self.wake as *mut _));
        }
    }
}

pub struct Vpn {
    ctx: Arc<Ctx>,
}

impl Vpn {
    /// Запускает фоновую проверку; о переменах поток сообщает окну `hwnd` сообщением `msg`.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let wake = unsafe { CreateEventW(None, false, false, PCWSTR::null()).unwrap_or_default() };
        let ctx = Arc::new(Ctx {
            shared: Arc::default(),
            wake: wake.0 as isize,
            hwnd: hwnd.0 as isize,
            msg,
        });
        let c = ctx.clone();
        let _ = thread::Builder::new().name("vpn".into()).spawn(move || watch(&c));
        Self { ctx }
    }

    /// Текущее состояние и накопившиеся плашки.
    pub fn take(&self) -> (Info, Vec<(String, String)>) {
        let mut s = self.ctx.lock();
        (s.info.clone(), std::mem::take(&mut s.toasts))
    }

    /// Панель открылась или закрылась. Открылась — сразу смотрим, не сменился ли сервер.
    pub fn watched(&self, on: bool) {
        if OPEN.swap(on, Ordering::Relaxed) != on && on {
            unsafe {
                let _ = SetEvent(HANDLE(self.ctx.wake as *mut _));
            }
        }
    }

    /// Правый клик: проверить заново.
    pub fn recheck(&self) {
        self.ctx.recheck();
    }

    /// Клик: показать окно VPN-клиента. `Some` — текст ошибки для плашки.
    pub fn open_client(&self) -> Option<&'static str> {
        for (pid, pn) in clients() {
            if let Some(h) = main_window(pid) {
                unsafe {
                    let _ = ShowWindow(h, SW_RESTORE);
                    let _ = SetForegroundWindow(h);
                }
                return None;
            }
            // окна нет (сидит в трее) — повторный запуск обычно показывает уже открытый клиент
            if CORES.iter().any(|c| pn.starts_with(c)) {
                continue;
            }
            if let Some(exe) = exe_path(pid)
                && std::process::Command::new(exe).spawn().is_ok()
            {
                return None;
            }
        }
        Some("Не нашёл окно VPN-клиента — открой его из трея")
    }

    /// Shift+клик: выключить VPN (закрыть клиент, rasdial или warp-cli). Итог придёт плашкой.
    pub fn disconnect(&self) {
        let c = self.ctx.clone();
        let _ = thread::Builder::new().name("vpn-off".into()).spawn(move || disconnect(&c));
    }
}

fn disconnect(c: &Ctx) {
    let (name, ppp) = {
        let s = c.lock();
        (s.info.name.to_lowercase(), s.ppp)
    };
    let res = if ppp {
        run("rasdial", &["/disconnect"])
    } else if name.contains("warp") || name.contains("cloudflare") {
        run("warp-cli", &["disconnect"])
    } else if close_clients() == 0 {
        Err("Не нашёл программу VPN — отключи его в самом клиенте".into())
    } else {
        Ok(())
    };
    if let Err(e) = res {
        c.toast(&e, "");
        return;
    }
    journal::debug("vpn", "отключение: клиент закрыт, проверяю");
    FAST.store(true, Ordering::Relaxed);
    thread::sleep(Duration::from_millis(1200));
    let before = c.lock().checks;
    c.recheck();
    let until = Instant::now() + Duration::from_secs(15);
    while c.lock().checks == before && Instant::now() < until {
        thread::sleep(Duration::from_millis(100));
    }
    FAST.store(false, Ordering::Relaxed);
    // если отключился — плашку «VPN отключён» уже показала проверка
    if c.lock().info.active {
        c.toast("VPN всё ещё подключён — отключи его в самом клиенте", "");
    }
}

fn run(exe: &str, args: &[&str]) -> std::result::Result<(), String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|_| ())
        .map_err(|e| format!("Не получилось: {e}"))
}

// ---------- поток проверки ----------

fn watch(c: &Ctx) {
    let wake = HANDLE(c.wake as *mut _);
    let change = unsafe { CreateEventW(None, false, false, PCWSTR::null()).unwrap_or_default() };
    // OVERLAPPED живёт, пока ждёт NotifyAddrChange, — держим его в куче на всё время потока
    let ov = Box::new(OVERLAPPED {
        hEvent: change,
        ..Default::default()
    });
    let mut armed = false;
    let mut last: Option<bool> = None;
    let mut geo = Geo::default();
    loop {
        if !armed {
            let mut h = HANDLE::default();
            armed = unsafe { NotifyAddrChange(&mut h, &*ov) } == ERROR_IO_PENDING.0;
        }
        if std::mem::take(&mut c.lock().force) {
            last = None;
        }
        check(c, &mut last, &mut geo);
        c.lock().checks += 1;
        // ждём смену адресов, просьбу проверить заново или страховочные 30 с
        let r = unsafe { WaitForMultipleObjects(&[change, wake], false, 30_000) };
        if r == WAIT_OBJECT_0 {
            // адреса меняются пачкой — даём улечься и съедаем повторные сигналы
            geo.at = None;
            let mut h = HANDLE::default();
            armed = unsafe { NotifyAddrChange(&mut h, &*ov) } == ERROR_IO_PENDING.0;
            thread::sleep(Duration::from_millis(800));
            if unsafe { WaitForSingleObject(change, 0) } == WAIT_OBJECT_0 {
                armed = false;
            }
        }
    }
}

fn check(c: &Ctx, last: &mut Option<bool>, geo: &mut Geo) {
    if !ENABLED.load(Ordering::Relaxed) {
        // включат снова — проверим с чистого листа
        *last = None;
        let mut s = c.lock();
        if s.info.active {
            s.info = Info::default();
            drop(s);
            c.post();
        }
        return;
    }
    let mut nic = find();
    let mut active = nic.is_some();
    if Some(active) == *last {
        if active {
            refresh(c, geo);
        }
        return;
    }
    // VPN-клиент при переподключении (смена сервера, обновление) на 2–5 с убирает адаптер —
    // пропажу подтверждаем повторной проверкой через 6 с, иначе мигали бы плашки «отключён»/«подключён»
    if !active && *last == Some(true) && !FAST.load(Ordering::Relaxed) {
        for _ in 0..60 {
            if FAST.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        nic = find();
        active = nic.is_some();
        if active {
            journal::debug("vpn", "адаптер пропадал на пару секунд — это переподключение, не отключение");
            geo.at = None;
            refresh(c, geo);
            return;
        }
    }
    let first = last.is_none();
    *last = Some(active);
    {
        let mut s = c.lock();
        s.ppp = nic.as_ref().is_some_and(|n| n.ppp);
        s.info = Info {
            active,
            kind: nic.as_ref().map_or("", |n| n.kind),
            name: nic.map(|n| n.name).unwrap_or_default(),
            ..Default::default()
        };
    }
    c.post();
    journal::info(
        "vpn",
        &format!("{}{}", if active { "подключён" } else { "отключён" }, if first { " (при запуске)" } else { "" }),
    );
    if !active && first {
        return;
    }
    // Одна плашка, а не две: при подключении ждём страну до 3,5 с и показываем сразу с ней.
    // При отключении — сразу: сеть перестраивается, и запрос страны может висеть до таймаута.
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new().name("vpn-geo".into()).spawn(move || {
        if active {
            thread::sleep(Duration::from_millis(1200)); // даём туннелю подняться
            let _ = tx.send(locate(trace()));
        }
    });
    let mut got = if active && !first {
        rx.recv_timeout(Duration::from_millis(3500)).ok()
    } else {
        None
    };
    let mut set = |r: Place| {
        (geo.key, geo.at) = (r.key.clone(), Some(Instant::now()));
        r.put(&mut c.lock().info);
    };
    if let Some(r) = got.take() {
        set(r);
    }
    if !first {
        let (title, sub) = {
            let i = &c.lock().info;
            if active {
                ("VPN подключён".to_string(), about(i))
            } else {
                ("VPN отключён".to_string(), "Трафик идёт напрямую".to_string())
            }
        };
        c.lock().toasts.push((title, sub));
    }
    c.post();
    if let Ok(r) = rx.recv() {
        set(r);
        c.post();
    }
}

/// «Нидерланды · 203.0.113.7 · WireGuard»: что узнали.
fn about(i: &Info) -> String {
    // длинный адрес IPv6 в строку не поместится
    let ip = if i.ip.contains(':') { "" } else { &i.ip };
    let place = if i.country_name.is_empty() { &i.name } else { &i.country_name };
    [place, ip, i.kind].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Протокол по названию драйвера и адаптера; не видно — пусто.
fn protocol(low: &str) -> &'static str {
    [
        ("amneziawg", "AmneziaWG"),
        ("warp", "WARP"),
        ("tailscale", "Tailscale"),
        ("wireguard", "WireGuard"),
        ("openvpn", "OpenVPN"),
        ("ovpn", "OpenVPN"),
        ("tap-windows", "OpenVPN"),
        ("sing-tun", "sing-box"),
        ("xray", "Xray"),
        ("ikev2", "IKEv2"),
        ("l2tp", "L2TP"),
        ("sstp", "SSTP"),
        ("pptp", "PPTP"),
    ]
    .into_iter()
    .find(|p| low.contains(p.0))
    .map_or("", |p| p.1)
}

struct Adapter {
    kind: &'static str,
    name: String,
    ppp: bool,
}

/// Работающий адаптер VPN с настоящим IPv4-адресом.
fn find() -> Option<Adapter> {
    let flags = GET_ADAPTERS_ADDRESSES_FLAGS(GAA_FLAG_SKIP_ANYCAST.0 | GAA_FLAG_SKIP_MULTICAST.0 | GAA_FLAG_SKIP_DNS_SERVER.0);
    let mut size = 32 * 1024u32;
    let mut buf: Vec<u64>;
    let mut tries = 0;
    loop {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        let r = unsafe { GetAdaptersAddresses(0, flags, None, Some(buf.as_mut_ptr().cast()), &mut size) };
        if r == ERROR_BUFFER_OVERFLOW.0 && tries < 3 {
            tries += 1;
            continue;
        }
        if r != NO_ERROR.0 {
            return None;
        }
        break;
    }
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !p.is_null() {
        let a = unsafe { &*p };
        p = a.Next;
        if a.OperStatus != IfOperStatusUp || !has_address(a) {
            continue;
        }
        let desc = unsafe { a.Description.to_string() }.unwrap_or_default();
        let name = unsafe { a.FriendlyName.to_string() }.unwrap_or_default();
        let low = format!("{desc} {name}").to_lowercase();
        let dl = desc.to_lowercase();
        if dl.contains("hyper-v") || dl.contains("teredo") {
            continue;
        }
        let ppp = a.IfType == IF_TYPE_PPP;
        if ppp || MARKERS.iter().any(|m| low.contains(m)) {
            return Some(Adapter {
                kind: protocol(&low),
                name,
                ppp,
            });
        }
    }
    None
}

/// Есть настоящий IPv4-адрес. Некоторые клиенты при отключении оставляют адаптер «включённым», но без адреса.
fn has_address(a: &IP_ADAPTER_ADDRESSES_LH) -> bool {
    let mut u = a.FirstUnicastAddress;
    while !u.is_null() {
        let ua = unsafe { &*u };
        u = ua.Next;
        let sa = ua.Address.lpSockaddr as *const u8;
        if sa.is_null() {
            continue;
        }
        // sockaddr_in: семейство (2 байта), порт (2), адрес (4)
        let fam = unsafe { (sa as *const u16).read_unaligned() };
        if fam != 2 {
            continue;
        }
        let (b0, b1) = unsafe { (*sa.add(4), *sa.add(5)) };
        if !(b0 == 169 && b1 == 254) {
            return true;
        }
    }
    false
}

/// Что узнали об адресе выхода: страна, её название, адрес и адрес, по которому замечаем смену сервера.
#[derive(Clone, Default)]
struct Place {
    country: String,
    country_name: String,
    ip: String,
    key: String,
}

impl Place {
    fn put(self, i: &mut Info) {
        (i.country, i.country_name, i.ip) = (self.country, self.country_name, self.ip);
    }
}

/// Последний узнанный адрес и когда его проверяли.
#[derive(Default)]
struct Geo {
    key: String,
    at: Option<Instant>,
}

/// Панель на виду, VPN тот же: не сменился ли сервер. Адаптер при этом часто остаётся на месте.
fn refresh(c: &Ctx, geo: &mut Geo) {
    if !OPEN.load(Ordering::Relaxed) || geo.at.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
        return;
    }
    geo.at = Some(Instant::now());
    let seen = trace();
    // не ответили — судить не о чем; адрес прежний и страна известна — тоже
    let Some((ip, _)) = &seen else { return };
    if *ip == geo.key && !c.lock().info.country.is_empty() {
        return;
    }
    let place = locate(seen);
    journal::debug("vpn", "адрес выхода сменился — страна определена заново");
    geo.key = place.key.clone();
    {
        let mut s = c.lock();
        if !s.info.active {
            return;
        }
        place.put(&mut s.info);
    }
    c.post();
}

/// Адрес выхода и страна по версии Cloudflare — лёгкий запрос.
fn trace() -> Option<(String, String)> {
    let body = http_get("www.cloudflare.com", "/cdn-cgi/trace")?;
    parse_trace(&String::from_utf8_lossy(&body))
}

fn parse_trace(s: &str) -> Option<(String, String)> {
    let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string());
    Some((get("ip=")?, get("loc=").unwrap_or_default()))
}

/// Страна выхода. Базы адресов про серверы VPN часто врут, поэтому спрашиваем три и верим большинству.
fn locate(seen: Option<(String, String)>) -> Place {
    let json = |host: &str, path: &str| -> serde_json::Value { http_get(host, path).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
    let (info, who) = thread::scope(|t| {
        let info = t.spawn(|| json("ipinfo.io", "/json"));
        let who = json("ipwho.is", "/?lang=ru&fields=country_code,country,ip");
        (info.join().unwrap_or_default(), who)
    });
    let get = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let (key, cloud) = seen.unwrap_or_default();
    let votes = [get(&info, "country"), cloud, get(&who, "country_code")];
    let country = vote(&votes);
    if votes.iter().any(|v| !v.is_empty() && *v != country) {
        journal::debug("vpn", "базы адресов расходятся в стране — взято большинство");
    }
    if country.is_empty() {
        journal::debug("vpn", "страна по IP: запрос не удался");
    }
    let country_name = if country == votes[2] { get(&who, "country") } else { country_name(&country) };
    let ip = [get(&who, "ip"), get(&info, "ip"), key.clone()];
    Place {
        country,
        country_name,
        ip: ip.into_iter().find(|s| !s.is_empty()).unwrap_or_default(),
        key,
    }
}

/// Большинство; все разошлись — первая из ответивших (самая точная для серверов).
fn vote(v: &[String]) -> String {
    let real = |s: &&String| s.len() == 2 && *s != "XX" && *s != "T1";
    let known: Vec<&String> = v.iter().filter(real).collect();
    let many = known.iter().find(|a| known.iter().filter(|b| b == a).count() > 1);
    many.or(known.first()).map_or(String::new(), |s| s.to_string())
}

/// «LT» → «Литва» на языке Windows; не знает — сам код.
fn country_name(code: &str) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetGeoInfoEx(&HSTRING::from(code), GEO_FRIENDLYNAME, Some(&mut buf)) };
    if n > 1 {
        String::from_utf16_lossy(&buf[..n as usize - 1])
    } else {
        code.to_string()
    }
}

/// Простой HTTPS GET через WinHTTP (с системным прокси).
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
        let s = H(WinHttpOpen(w!("Isle"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if s.0.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(s.0, 5000, 5000, 5000, 5000);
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
        let mut buf = [0u8; 4096];
        loop {
            let mut n = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).ok()?;
            if n == 0 || out.len() > 64 * 1024 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
        Some(out)
    }
}

// ---------- процессы VPN-клиентов ----------

/// Запущенные VPN-клиенты: (pid, имя процесса без .exe в нижнем регистре).
fn clients() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&ch| ch == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            let pn = exe.strip_suffix(".exe").unwrap_or(&exe);
            if CLIENTS
                .iter()
                .any(|c| pn == *c || pn.starts_with(&format!("{c}-")) || pn.starts_with(&format!("{c}.")))
            {
                out.push((e.th32ProcessID, pn.to_string()));
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Видимые окна верхнего уровня процесса без владельца.
fn windows_of(pid: u32) -> Vec<HWND> {
    struct Find {
        pid: u32,
        found: Vec<HWND>,
    }
    extern "system" fn each(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        let mut p = 0u32;
        unsafe {
            GetWindowThreadProcessId(h, Some(&mut p));
            if p == f.pid && IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() {
                f.found.push(h);
            }
        }
        true.into()
    }
    let mut f = Find { pid, found: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut Find as isize));
    }
    f.found
}

fn main_window(pid: u32) -> Option<HWND> {
    windows_of(pid).into_iter().next()
}

fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// Закрывает клиенты: сначала вежливо (WM_CLOSE окну), через 1,5 с — принудительно. Возвращает сколько нашёл.
fn close_clients() -> usize {
    let list = clients();
    for (pid, _) in &list {
        for h in windows_of(*pid) {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, *pid) {
                if WaitForSingleObject(h, 1500) != WAIT_OBJECT_0 {
                    let _ = TerminateProcess(h, 0);
                }
                let _ = CloseHandle(h);
            }
        }
    }
    list.len()
}

// ---------- отрисовка ----------

/// Высота чипа, DIP.
pub const H: f32 = 26.0;
const PAD: f32 = 10.0;
const ICON: f32 = 12.0;
const GAP: f32 = 5.0;
const CARD_W: f32 = 330.0;
const CARD_H: f32 = 200.0;
const HINTS: [(&str, &str); 3] = [
    ("Клик", "открыть VPN-клиент"),
    ("Shift + клик", "выключить VPN"),
    ("Правый клик", "проверить заново"),
];
const CHIP_BG: Rgba = (0x12 as f32 / 255.0, 0x3A as f32 / 255.0, 0x26 as f32 / 255.0, 1.0);
const CHIP_BG_HOVER: Rgba = (0x18 as f32 / 255.0, 0x4A as f32 / 255.0, 0x31 as f32 / 255.0, 1.0);
const SUCCESS: Rgba = (0x4A as f32 / 255.0, 0xDE as f32 / 255.0, 0x80 as f32 / 255.0, 1.0);
pub const SHIELD: &str = "M12 3l7 3v5.5c0 4.2-2.9 7.9-7 9.5c-4.1-1.6-7-5.3-7-9.5V6z";

pub struct View {
    pub info: Info,
    /// идёт отключение — вместо подписи «…»
    pub busy: bool,
    kit: Kit,
    shield: ID2D1PathGeometry,
    chip_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    small_fmt: IDWriteTextFormat,
    row_fmt: IDWriteTextFormat,
    value_fmt: IDWriteTextFormat,
    label_w: f32,
}

impl View {
    pub fn new(g: &Gfx) -> Result<Self> {
        let l = DWRITE_TEXT_ALIGNMENT_LEADING;
        let mut v = Self {
            info: Info::default(),
            busy: false,
            kit: Kit::new(g)?,
            shield: ui::geo(g, SHIELD)?,
            chip_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_BOLD, l)?,
            title_fmt: ui::one_line(g, 14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?,
            small_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, l)?,
            row_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, l)?,
            value_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?,
            label_w: 0.0,
        };
        v.measure(g);
        Ok(v)
    }

    /// Новое состояние из фонового потока. `true` — что-то поменялось.
    pub fn set(&mut self, g: &Gfx, info: Info) -> bool {
        // пришло что-то, пока шло отключение (итог плашкой), — «…» убираем в любом случае
        if info == self.info && !self.busy {
            return false;
        }
        self.info = info;
        self.busy = false;
        self.measure(g);
        true
    }

    pub fn set_busy(&mut self, g: &Gfx) {
        self.busy = true;
        self.measure(g);
    }

    fn label(&self) -> &str {
        if self.busy {
            "…"
        } else if self.info.country.is_empty() {
            "VPN"
        } else {
            &self.info.country
        }
    }

    fn measure(&mut self, g: &Gfx) {
        let wide: Vec<u16> = self.label().encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Ok(layout) = unsafe { g.dwrite.CreateTextLayout(&wide, &self.chip_fmt, 1000.0, 100.0) } {
            let _ = unsafe { layout.GetMetrics(&mut m) };
        }
        self.label_w = m.widthIncludingTrailingWhitespace.ceil();
    }

    /// Ширина чипа; 0 — чип скрыт (VPN выключен).
    pub fn width(&self) -> f32 {
        if self.info.active { PAD * 2.0 + ICON + GAP + self.label_w } else { 0.0 }
    }

    pub fn draw_chip(&self, g: &Gfx, x: f32, y: f32, hover: bool, alpha: f32) {
        if !self.info.active {
            return;
        }
        let w = self.width();
        self.kit.fill_round(g, x, y, w, H, H / 2.0, if hover { CHIP_BG_HOVER } else { CHIP_BG }, alpha);
        self.kit.icon(g, &self.shield, x + PAD, y + (H - ICON) / 2.0, ICON, 2.0, SUCCESS, alpha);
        let tx = x + PAD + ICON + GAP;
        self.kit.text(
            g,
            self.label(),
            &self.chip_fmt,
            gfx::rect(tx, y, tx + self.label_w + 4.0, y + H),
            SUCCESS,
            alpha,
        );
    }

    /// Карточка с подробностями под чипом. (right, top) — правый нижний угол чипа; `min_l` — левый край, за который не вылезать.
    pub fn draw_card(&self, g: &Gfx, right: f32, top: f32, min_l: f32, alpha: f32) {
        if !self.info.active {
            return;
        }
        let i = &self.info;
        let l = (right - CARD_W).max(min_l);
        let t = top + 8.0;
        self.kit.fill_round(g, l, t, CARD_W, CARD_H, 14.0, theme::CARD, alpha);
        self.kit.stroke_round(g, l, t, CARD_W, CARD_H, 14.0, theme::CARD_BORDER, alpha);
        let (px, py) = (l + 16.0, t + 15.0);
        self.kit.fill_round(g, px, py, 34.0, 34.0, 10.0, CHIP_BG, alpha);
        self.kit.icon(g, &self.shield, px + 8.0, py + 8.0, 18.0, 2.0, SUCCESS, alpha);
        let tx = px + 46.0;
        let r = l + CARD_W - 16.0;
        self.kit
            .text(g, "VPN подключён", &self.title_fmt, gfx::rect(tx, py - 1.0, r, py + 18.0), SUCCESS, alpha);
        let name = if i.name.is_empty() {
            "сетевой адаптер не определён"
        } else {
            &i.name
        };
        self.kit
            .text(g, name, &self.small_fmt, gfx::rect(tx, py + 18.0, r, py + 34.0), theme::MUTED, alpha);
        let country = if i.country_name.is_empty() {
            "определяю…".to_string()
        } else if i.country.is_empty() {
            i.country_name.clone()
        } else {
            format!("{} · {}", i.country_name, i.country)
        };
        let ip = if i.ip.is_empty() { "—" } else { &i.ip };
        let vx = px + 102.0;
        for (k, (label, value)) in [("Страна", country.as_str()), ("Адрес", ip)].into_iter().enumerate() {
            let y = py + 45.0 + k as f32 * 22.0;
            self.kit.text(g, label, &self.row_fmt, gfx::rect(px, y, vx, y + 19.0), theme::MUTED, alpha);
            self.kit.text(g, value, &self.value_fmt, gfx::rect(vx, y, r, y + 19.0), theme::FG, alpha);
        }
        // что можно сделать с чипом
        let y = py + 97.0;
        self.kit.line(g, (px, y), (r, y), 1.0, theme::CARD_BORDER, alpha);
        for (k, (press, what)) in HINTS.into_iter().enumerate() {
            let y = y + 9.0 + k as f32 * 20.0;
            self.kit.text(g, press, &self.value_fmt, gfx::rect(px, y, vx, y + 18.0), theme::CHIP_FG, alpha);
            self.kit.text(g, what, &self.row_fmt, gfx::rect(vx, y, r, y + 18.0), theme::MUTED, alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn страна_по_большинству() {
        let v = |a: [&str; 3]| vote(&a.map(String::from));
        assert_eq!(v(["LT", "LT", "DE"]), "LT");
        assert_eq!(v(["DE", "LT", "LT"]), "LT");
        assert_eq!(v(["LT", "DE", "NL"]), "LT"); // спорят все — верим первой
        assert_eq!(v(["", "", "DE"]), "DE");
        assert_eq!(v(["", "XX", ""]), "");
        let t = parse_trace("fl=1\nip=192.0.2.7\nts=1\nloc=LT\n");
        assert_eq!(t, Some(("192.0.2.7".into(), "LT".into())));
        assert_eq!(parse_trace("<html>"), None);
        assert_eq!(
            (protocol("wireguard tunnel home"), protocol("wan miniport (ikev2)"), protocol("tun0")),
            ("WireGuard", "IKEv2", "")
        );
        let mut i = Info {
            name: "Дом".into(),
            kind: "WireGuard",
            ip: "192.0.2.7".into(),
            country_name: "Литва".into(),
            ..Default::default()
        };
        assert_eq!(about(&i), "Литва · 192.0.2.7 · WireGuard");
        (i.country_name, i.ip) = (String::new(), "2001:db8::1".into());
        assert_eq!(about(&i), "Дом · WireGuard");
        assert!(!country_name("LT").is_empty());
    }
}
