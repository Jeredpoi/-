//! Системная половина вкладки «Управление»: сеть и Wi-Fi, Bluetooth, тема, питание, нагрузка ПК.
//! Как `SystemControls`, `BluetoothDevices` и `SystemLoad` C#-версии, только Wi-Fi — через `wlanapi`, а не разбором
//! вывода `netsh`: не зависит от языка Windows, и пароль не попадает во временный файл.
//! Всё, кроме темы, может думать долго — звать из фонового потока.

use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::journal;
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, IInspectable, Interface, PCWSTR, Result, w};

// ---------- тема ----------

const PERSONALIZE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

pub fn dark() -> bool {
    let (mut v, mut size) = (1u32, 4u32);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PERSONALIZE,
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS && v == 0
}

pub fn set_dark(dark: bool) {
    let v = !dark as u32;
    for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PERSONALIZE, name, REG_DWORD.0, Some((&raw const v).cast()), 4) };
        if r != ERROR_SUCCESS {
            journal::warn("theme", &format!("тема не записалась: {}", r.0));
        }
    }
    // окна отвечают на смену темы по очереди, зависшее ждём до 0,2 с — не в потоке острова
    thread::spawn(|| unsafe {
        let area = w!("ImmersiveColorSet");
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(area.0 as isize),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    });
}

// ---------- питание и параметры ----------

fn run(exe: &'static str, args: &'static [&'static str]) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    thread::spawn(move || {
        if let Err(e) = std::process::Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW).spawn() {
            journal::warn("shell", &format!("{exe}: {:?}", e.kind()));
        }
    });
}

/// 0 — блокировка, 1 — сон, 2 — перезагрузка, 3 — выключение.
pub fn power(what: u8) {
    match what {
        0 => {
            let _ = unsafe { LockWorkStation() };
        }
        // вызов возвращается уже после пробуждения
        1 => {
            thread::spawn(|| unsafe { SetSuspendState(0, 0, 0) });
        }
        2 => run("shutdown", &["/r", "/t", "0"]),
        _ => run("shutdown", &["/s", "/t", "0"]),
    }
}

/// Открыть страницу Параметров или программу.
pub fn open(target: &'static str) {
    thread::spawn(move || {
        let t = HSTRING::from(target);
        let r = unsafe { ShellExecuteW(None, w!("open"), &t, None, None, SW_SHOWNORMAL) };
        if r.0 as isize <= 32 {
            journal::warn("shell", &format!("{target} не открылось"));
        }
    });
}

// ---------- сеть ----------

#[derive(Clone, Default, PartialEq)]
pub struct Net {
    pub name: String,
    pub status: String,
    pub up: bool,
}

const IF_ETHERNET: u32 = 6;
const IF_LOOPBACK: u32 = 24;
const IF_WIFI: u32 = 71;
const IF_TUNNEL: u32 = 131;

/// Работающие адаптеры без служебных: (тип, описание, принято байт, отправлено байт).
fn adapters() -> Vec<(u32, String, u64, u64)> {
    let mut table = std::ptr::null_mut();
    let mut out = Vec::new();
    unsafe {
        if GetIfTable2(&mut table) != ERROR_SUCCESS || table.is_null() {
            return out;
        }
        let rows = std::slice::from_raw_parts((&raw const (*table).Table).cast::<MIB_IF_ROW2>(), (*table).NumEntries as usize);
        for r in rows {
            // бит 1 — слой-фильтр поверх настоящего адаптера: те же байты второй раз
            let filter = r.InterfaceAndOperStatusFlags._bitfield & 2 != 0;
            if r.OperStatus == IfOperStatusUp && !filter && r.Type != IF_LOOPBACK && r.Type != IF_TUNNEL {
                out.push((r.Type, wide(&r.Description).to_lowercase(), r.InOctets, r.OutOctets));
            }
        }
        FreeMibTable(table.cast());
    }
    out
}

/// Всего принято рабочими адаптерами. Через VPN байты идут дважды (сам он и настоящая карта), поэтому берём больший.
pub fn received() -> u64 {
    adapters().iter().map(|a| a.2).max().unwrap_or(0)
}

fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

pub fn network() -> Net {
    let list = adapters();
    let real = |t: u32| list.iter().any(|a| a.0 == t && !a.1.contains("virtual") && !a.1.contains("hyper-v"));
    let net = |name: &str, status: String, up| Net { name: name.into(), status, up };
    if real(IF_WIFI) {
        net("Wi-Fi", wifi_name().unwrap_or_else(|| "Подключено".into()), true)
    } else if real(IF_ETHERNET) {
        net("Ethernet", "Подключено".into(), true)
    } else {
        net("Сеть", "Нет подключения".into(), false)
    }
}

/// Имя сети Wi-Fi, к которой подключён компьютер.
fn wifi_name() -> Option<String> {
    if let Some(s) = Wlan::open().ok().and_then(|w| w.ifaces().iter().find_map(|i| w.current(i))) {
        return Some(s);
    }
    // без доступа к расположению Windows 11 прячет имя сети от wlanapi, а профиль подключения ещё показывает
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let name = p.ProfileName().ok()?.to_string_lossy();
    (!name.trim().is_empty()).then_some(name)
}

#[derive(Clone, Default, PartialEq)]
pub struct WifiNet {
    pub ssid: String,
    pub signal: u32,
    pub secured: bool,
    /// защита для профиля Windows; `None` — корпоративная сеть, вход только через Параметры
    auth: Option<&'static str>,
    tkip: bool,
    /// Windows уже знает эту сеть
    profile: Option<String>,
    iface: GUID,
    raw: Vec<u8>,
}

impl WifiNet {
    pub fn password_ok(&self) -> bool {
        !self.secured || self.auth.is_some()
    }

    #[cfg(test)]
    pub fn fake(ssid: &str, signal: u32, secured: bool) -> Self {
        Self {
            ssid: ssid.into(),
            signal,
            secured,
            auth: Some("WPA2PSK"),
            raw: ssid.as_bytes().to_vec(),
            ..Default::default()
        }
    }
}

fn auth_name(a: DOT11_AUTH_ALGORITHM) -> Option<&'static str> {
    Some(match a {
        DOT11_AUTH_ALGO_80211_OPEN => "open",
        DOT11_AUTH_ALGO_WPA_PSK => "WPAPSK",
        DOT11_AUTH_ALGO_RSNA_PSK => "WPA2PSK",
        DOT11_AUTH_ALGO_WPA3_SAE => "WPA3SAE",
        DOT11_AUTH_ALGO_OWE => "OWE",
        _ => return None,
    })
}

const NO_LOCATION: &str = "Windows не даёт список сетей без доступа к расположению — включи его в Параметрах → Конфиденциальность";

/// Сети рядом: подключённая — первой, дальше по силе сигнала. И имя подключённой.
pub fn wifi_scan() -> std::result::Result<(Vec<WifiNet>, String), String> {
    let fail = |e: u32| {
        if e == ERROR_ACCESS_DENIED.0 {
            NO_LOCATION.to_string()
        } else {
            journal::warn("wifi", &format!("список сетей: код {e}"));
            "Не удалось получить список сетей: нет Wi-Fi или выключена его служба".into()
        }
    };
    let w = Wlan::open().map_err(fail)?;
    let ifaces = w.ifaces();
    if ifaces.is_empty() {
        return Err("Wi-Fi адаптер не найден".into());
    }
    for i in &ifaces {
        unsafe { WlanScan(w.0, i, None, None, None) };
    }
    // список — это прошлый поиск, новому нужно время
    thread::sleep(Duration::from_millis(1800));
    let mut nets: Vec<WifiNet> = Vec::new();
    let mut err = None;
    for i in &ifaces {
        match w.networks(i) {
            Ok(list) => list.into_iter().for_each(|n| merge(&mut nets, n)),
            Err(e) => err = Some(e),
        }
    }
    if let (true, Some(e)) = (nets.is_empty(), err) {
        return Err(fail(e));
    }
    let current = wifi_name().unwrap_or_default();
    nets.sort_by_key(|n| (n.ssid != current, std::cmp::Reverse(n.signal)));
    Ok((nets, current))
}

/// Одна сеть — одна строка: берём лучший сигнал и помним, что Windows её знает.
fn merge(all: &mut Vec<WifiNet>, n: WifiNet) {
    match all.iter_mut().find(|a| a.ssid == n.ssid) {
        Some(a) => {
            let known = a.profile.is_some();
            if (n.profile.is_some(), n.signal) > (known, a.signal) {
                let signal = a.signal.max(n.signal);
                *a = WifiNet { signal, ..n };
            } else {
                a.signal = a.signal.max(n.signal);
            }
        }
        None => all.push(n),
    }
}

/// Подключиться к сети, которую Windows уже знает, или к открытой. `false` — нужен пароль.
pub fn wifi_join(n: &WifiNet) -> bool {
    let Ok(w) = Wlan::open() else { return false };
    match &n.profile {
        Some(p) => w.connect(n, p) && w.wait(n, 12),
        // OWE шифрует без пароля
        None if !n.secured || n.auth == Some("OWE") => wifi_login(n, "").is_ok(),
        None => false,
    }
}

/// Новая сеть с паролем: профиль Windows, как при вводе в системном меню. Не подключилось — профиль убираем,
/// чтобы не остался неверный пароль.
pub fn wifi_login(n: &WifiNet, password: &str) -> std::result::Result<(), String> {
    if n.secured && n.auth != Some("OWE") && !(8..=63).contains(&password.chars().count()) {
        return Err("Пароль Wi-Fi — от 8 до 63 символов".into());
    }
    if profile_xml(n, &n.ssid, password, true).is_none() {
        return Err("Эту сеть можно подключить только через Параметры Windows".into());
    }
    let w = Wlan::open().map_err(|_| "Служба Wi-Fi не отвечает".to_string())?;
    let set = |name: &str, auto: bool| -> std::result::Result<(), String> {
        let xml = HSTRING::from(profile_xml(n, name, password, auto).unwrap_or_default());
        let mut reason = 0;
        let r = unsafe { WlanSetProfile(w.0, &n.iface, WLAN_PROFILE_USER, &xml, None, true, None, &mut reason) };
        if r != 0 {
            journal::warn("wifi", &format!("профиль не принят: код {r}, причина {reason}"));
            return Err("Windows не принял настройки сети".into());
        }
        Ok(())
    };
    let forget = |name: &str| unsafe {
        WlanDeleteProfile(w.0, &n.iface, &HSTRING::from(name), None);
    };
    match &n.profile {
        // сеть уже знакома: новый пароль сначала пробуем отдельным профилем, прежний остаётся цел
        Some(old) => {
            let trial = format!("{} (проверка Isle)", n.ssid);
            set(&trial, false)?;
            if w.connect(n, &trial) && w.wait_profile(n, &trial, 15) {
                if set(old, true).is_ok() {
                    // пароль верный: переходим на обычный профиль, пробный больше не нужен
                    let _ = w.connect(n, old) && w.wait_profile(n, old, 15);
                    forget(&trial);
                } else {
                    let _ = set(&trial, true); // прежний профиль не даётся (его завёл администратор) — остаёмся на этом
                }
                return Ok(());
            }
            forget(&trial);
        }
        None => {
            set(&n.ssid, true)?;
            if w.connect(n, &n.ssid) && w.wait(n, 15) {
                return Ok(());
            }
            forget(&n.ssid);
        }
    }
    Err(if n.secured {
        "Не подключилось — проверь пароль"
    } else {
        "Не удалось подключиться"
    }
    .into())
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c => o.push(c),
        }
    }
    o
}

/// XML профиля (схема Microsoft WLANProfile v1).
fn profile_xml(n: &WifiNet, name: &str, password: &str, auto: bool) -> Option<String> {
    let auth = if n.secured { n.auth? } else { "open" };
    let enc = match auth {
        "open" => "none",
        "WPAPSK" if n.tkip => "TKIP",
        _ => "AES",
    };
    let key = if matches!(auth, "open" | "OWE") {
        String::new()
    } else {
        format!(
            "<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            esc(password)
        )
    };
    let hex: String = n.raw.iter().map(|b| format!("{b:02X}")).collect();
    let (name, net) = (esc(name), esc(&n.ssid));
    let mode = if auto { "auto" } else { "manual" };
    Some(format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{name}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex><name>{net}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>{mode}</connectionMode>\
         <MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption>\
         <useOneX>false</useOneX></authEncryption>{key}</security></MSM></WLANProfile>"
    ))
}

/// Служба Wi-Fi; закрывается сама.
struct Wlan(HANDLE);

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

impl Wlan {
    fn open() -> std::result::Result<Self, u32> {
        let (mut ver, mut h) = (0, HANDLE::default());
        match unsafe { WlanOpenHandle(2, None, &mut ver, &mut h) } {
            0 => Ok(Self(h)),
            e => Err(e),
        }
    }

    fn ifaces(&self) -> Vec<GUID> {
        let mut p = std::ptr::null_mut();
        unsafe {
            if WlanEnumInterfaces(self.0, None, &mut p) != 0 || p.is_null() {
                return Vec::new();
            }
            let first = (&raw const (*p).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            let v = (0..(*p).dwNumberOfItems as usize).map(|i| (*first.add(i)).InterfaceGuid).collect();
            WlanFreeMemory(p.cast());
            v
        }
    }

    fn networks(&self, iface: &GUID) -> std::result::Result<Vec<WifiNet>, u32> {
        let mut p = std::ptr::null_mut();
        unsafe {
            let r = WlanGetAvailableNetworkList(self.0, iface, 0, None, &mut p);
            if r != 0 || p.is_null() {
                return Err(r);
            }
            let first = (&raw const (*p).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            let v = (0..(*p).dwNumberOfItems as usize)
                .map(|i| &*first.add(i))
                .filter_map(|n| {
                    let raw = ssid(&n.dot11Ssid);
                    let name = String::from_utf8_lossy(&raw).into_owned();
                    (!name.trim_matches(['\0', ' ']).is_empty()).then(|| WifiNet {
                        ssid: name,
                        signal: n.wlanSignalQuality.min(100),
                        secured: n.bSecurityEnabled.as_bool(),
                        auth: auth_name(n.dot11DefaultAuthAlgorithm),
                        tkip: n.dot11DefaultCipherAlgorithm == DOT11_CIPHER_ALGO_TKIP,
                        profile: (n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0).then(|| wide(&n.strProfileName)),
                        iface: *iface,
                        raw,
                    })
                })
                .collect();
            WlanFreeMemory(p.cast());
            Ok(v)
        }
    }

    /// Имя сети, к которой подключён адаптер.
    fn current(&self, iface: &GUID) -> Option<String> {
        self.connected(iface).map(|c| c.0)
    }

    /// Каким профилем он подключён.
    fn via(&self, iface: &GUID) -> Option<String> {
        self.connected(iface).map(|c| c.1)
    }

    /// Сеть и профиль текущего подключения.
    fn connected(&self, iface: &GUID) -> Option<(String, String)> {
        let (mut size, mut p) = (0u32, std::ptr::null_mut::<c_void>());
        unsafe {
            let r = WlanQueryInterface(self.0, iface, wlan_intf_opcode_current_connection, None, &mut size, &mut p, None);
            if r != 0 || p.is_null() {
                return None;
            }
            let a = &*p.cast::<WLAN_CONNECTION_ATTRIBUTES>();
            let up = a.isState == wlan_interface_state_connected;
            let name = String::from_utf8_lossy(&ssid(&a.wlanAssociationAttributes.dot11Ssid)).into_owned();
            let prof = &a.strProfileName;
            let prof = String::from_utf16_lossy(&prof[..prof.iter().position(|&c| c == 0).unwrap_or(prof.len())]);
            WlanFreeMemory(p);
            (up && !name.is_empty()).then_some((name, prof))
        }
    }

    fn connect(&self, n: &WifiNet, profile: &str) -> bool {
        let name = HSTRING::from(profile);
        let c = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(name.as_ptr()),
            dot11BssType: dot11_BSS_type_infrastructure,
            ..Default::default()
        };
        let r = unsafe { WlanConnect(self.0, &n.iface, &c, None) };
        if r != 0 {
            journal::warn("wifi", &format!("подключение: код {r}"));
        }
        r == 0
    }

    /// Подключились именно этим профилем: по одному имени сети не понять — Windows могла вернуться на прежний.
    fn wait_profile(&self, n: &WifiNet, profile: &str, secs: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            thread::sleep(Duration::from_millis(500));
            if self.via(&n.iface).as_deref() == Some(profile) {
                return true;
            }
        }
        false
    }

    fn wait(&self, n: &WifiNet, secs: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            thread::sleep(Duration::from_millis(500));
            if self.current(&n.iface).or_else(wifi_name).as_deref() == Some(n.ssid.as_str()) {
                return true;
            }
        }
        false
    }
}

fn ssid(s: &DOT11_SSID) -> Vec<u8> {
    s.ucSSID[..(s.uSSIDLength as usize).min(32)].to_vec()
}

// ---------- Bluetooth ----------

fn radio() -> Result<Option<Radio>> {
    for r in Radio::GetRadiosAsync()?.join()? {
        if r.Kind()? == RadioKind::Bluetooth {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// Включён ли Bluetooth; `None` — нет адаптера.
pub fn bluetooth() -> Option<bool> {
    let r = radio().ok()??;
    Some(r.State().ok()? == RadioState::On)
}

/// Переключить; `None` — Windows не дала.
pub fn toggle_bluetooth() -> Option<bool> {
    let go = || -> Result<Option<bool>> {
        if Radio::RequestAccessAsync()?.join()? != RadioAccessStatus::Allowed {
            return Ok(None);
        }
        let Some(r) = radio()? else { return Ok(None) };
        let on = r.State()? != RadioState::On;
        let done = r.SetStateAsync(if on { RadioState::On } else { RadioState::Off })?.join()?;
        Ok((done == RadioAccessStatus::Allowed).then_some(on))
    };
    go().unwrap_or_else(|e| {
        journal::warn("bluetooth", &format!("переключение: {:#x}", e.code().0));
        None
    })
}

/// Имена подключённых сейчас устройств.
pub fn bt_connected() -> Vec<String> {
    let on = BluetoothConnectionStatus::Connected;
    let mut out: Vec<String> = Vec::new();
    for sel in [
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(on),
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(on),
    ]
    .into_iter()
    .flatten()
    {
        let Ok(list) = DeviceInformation::FindAllAsyncAqsFilter(&sel).and_then(|o| o.join()) else {
            continue;
        };
        for d in list {
            let name = d.Name().unwrap_or_default().to_string_lossy();
            if !name.trim().is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Other,
    Audio,
    Mouse,
    Keyboard,
    Phone,
    Computer,
    Gamepad,
}

#[derive(Clone, Default, PartialEq)]
pub struct Device {
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    pub battery: Option<u8>,
    pub container: String,
}

const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const COD_MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const COD_MINOR: &str = "System.Devices.Aep.Bluetooth.Cod.Minor";
const APPEARANCE: &str = "System.Devices.Aep.Bluetooth.Le.Appearance";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";
/// заряд, который Windows показывает в Параметрах
const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";

fn prop(d: &DeviceInformation, key: &str) -> Option<IPropertyValue> {
    let v: IInspectable = d.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?;
    v.cast().ok()
}

fn number(v: Option<IPropertyValue>) -> u32 {
    let Some(v) = v else { return 0 };
    v.GetUInt32()
        .or_else(|_| v.GetInt32().map(|n| n.max(0) as u32))
        .or_else(|_| v.GetUInt16().map(u32::from))
        .or_else(|_| v.GetUInt8().map(u32::from))
        .unwrap_or(0)
}

fn find(filter: &HSTRING, props: &[&str], kind: DeviceInformationKind) -> Result<Vec<DeviceInformation>> {
    let props: Vec<HSTRING> = props.iter().map(|p| HSTRING::from(*p)).collect();
    let props = windows_collections::IIterable::<HSTRING>::from(props);
    let list = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(filter, &props, kind)?.join()?;
    Ok(list.into_iter().collect())
}

/// Сопряжённые устройства: подключённые — первыми, дальше по имени.
pub fn bt_paired() -> Vec<Device> {
    let mut by: HashMap<String, Device> = HashMap::new();
    let mut collect = |le: bool| -> Result<()> {
        let (sel, props): (_, &[&str]) = if le {
            (BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?, &[CONNECTED, APPEARANCE, CONTAINER])
        } else {
            (
                BluetoothDevice::GetDeviceSelectorFromPairingState(true)?,
                &[CONNECTED, COD_MAJOR, COD_MINOR, CONTAINER],
            )
        };
        for i in find(&sel, props, DeviceInformationKind::AssociationEndpoint)? {
            let name = i.Name()?.to_string_lossy();
            if name.trim().is_empty() {
                continue;
            }
            let connected = prop(&i, CONNECTED).and_then(|v| v.GetBoolean().ok()).unwrap_or(false);
            let container = prop(&i, CONTAINER).and_then(|v| v.GetGuid().ok()).map(|g| format!("{g:?}")).unwrap_or_default();
            let kind = if le {
                from_appearance(number(prop(&i, APPEARANCE)))
            } else {
                from_class(number(prop(&i, COD_MAJOR)), number(prop(&i, COD_MINOR)))
            };
            // двухрежимное устройство видно дважды — одна строка на контейнер
            let key = if container.is_empty() { i.Id()?.to_string_lossy() } else { container.clone() };
            let d = by.entry(key).or_insert(Device {
                name,
                kind,
                container,
                ..Default::default()
            });
            d.connected |= connected;
            if d.kind == Kind::Other {
                d.kind = kind;
            }
        }
        Ok(())
    };
    for le in [false, true] {
        if let Err(e) = collect(le) {
            journal::warn("bluetooth", &format!("перечисление не удалось: {:#x}", e.code().0));
        }
    }
    let mut out: Vec<Device> = by.into_values().collect();
    for d in &mut out {
        d.battery = battery(&d.container);
    }
    out.sort_by_key(|d| (!d.connected, d.name.to_lowercase()));
    out
}

/// Звать `hit`, когда подключается сопряжённое устройство. Наблюдатели живут, пока жив ответ.
pub fn bt_watch(hit: impl Fn() + Send + Sync + Clone + 'static) -> Vec<DeviceWatcher> {
    let make = |le: bool| -> Result<DeviceWatcher> {
        let sel = if le {
            BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?
        } else {
            BluetoothDevice::GetDeviceSelectorFromPairingState(true)?
        };
        let props = windows_collections::IIterable::<HSTRING>::from(vec![HSTRING::from(CONNECTED)]);
        let kind = DeviceInformationKind::AssociationEndpoint;
        let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(&sel, &props, kind)?;
        // без обработчиков «появилось» и «пропало» Windows не присылает и изменений
        w.Added(&TypedEventHandler::new(|_, _| Ok(())))?;
        w.Removed(&TypedEventHandler::new(|_, _| Ok(())))?;
        let hit = hit.clone();
        w.Updated(&TypedEventHandler::new(move |_, u: windows::core::Ref<DeviceInformationUpdate>| {
            let on = || -> Result<bool> {
                let v: IPropertyValue = u.ok()?.Properties()?.Lookup(&HSTRING::from(CONNECTED))?.cast()?;
                v.GetBoolean()
            };
            if on().unwrap_or(false) {
                hit();
            }
            Ok(())
        }))?;
        w.Start()?;
        Ok(w)
    };
    [false, true]
        .into_iter()
        .filter_map(|le| {
            make(le)
                .inspect_err(|e| journal::warn("bluetooth", &format!("наблюдатель не запустился: {:#x}", e.code().0)))
                .ok()
        })
        .collect()
}

fn battery(container: &str) -> Option<u8> {
    if container.is_empty() {
        return None;
    }
    let f = HSTRING::from(format!("System.Devices.ContainerId:=\"{{{container}}}\""));
    let nodes = find(&f, &[BATTERY], DeviceInformationKind::Device).ok()?;
    nodes
        .iter()
        .find_map(|n| prop(n, BATTERY))
        .map(|v| number(Some(v)))
        .filter(|p| *p <= 100)
        .map(|p| p as u8)
}

/// Class of Device: 1 — компьютер, 2 — телефон, 4 — звук, 5 — периферия.
fn from_class(major: u32, minor: u32) -> Kind {
    match major {
        1 => Kind::Computer,
        2 => Kind::Phone,
        4 => Kind::Audio,
        5 if minor & 0x10 != 0 => Kind::Keyboard,
        5 if minor & 0x20 != 0 => Kind::Mouse,
        5 if matches!(minor & 0x0F, 1 | 2) => Kind::Gamepad,
        _ => Kind::Other,
    }
}

/// Внешний вид BLE (GAP Appearance): категория — старшие биты с шестого.
fn from_appearance(a: u32) -> Kind {
    match (a >> 6, a & 0x3F) {
        (1, _) => Kind::Phone,
        (2, _) => Kind::Computer,
        (15, 1) => Kind::Keyboard,
        (15, 2) => Kind::Mouse,
        (15, 3 | 4) => Kind::Gamepad,
        (33 | 34 | 37, _) => Kind::Audio,
        _ => Kind::Other,
    }
}

// ---------- нагрузка ----------

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Load {
    /// номер замера; 0 — ещё не было
    pub seq: u32,
    pub cpu: u32,
    pub ram: u32,
    /// `None` — счётчиков видеокарты нет
    pub gpu: Option<u32>,
    pub down: f64,
    pub up: f64,
}

struct Shared {
    load: Load,
    /// когда вкладка последний раз спрашивала
    asked: Instant,
    alive: bool,
}

/// Замеры раз в секунду в фоне — только пока их спрашивают: вкладку скрыли, и поток сам заканчивается.
pub struct Meter(Arc<Mutex<Shared>>);

impl Meter {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Shared {
            load: Load::default(),
            asked: Instant::now(),
            alive: false,
        })))
    }

    pub fn get(&self) -> Load {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.asked = Instant::now();
        if !s.alive {
            s.alive = true;
            let to = self.0.clone();
            thread::spawn(move || sample(&to));
        }
        s.load
    }
}

fn sample(to: &Mutex<Shared>) {
    let mut gpu = Gpu::open();
    let (mut cpu, mut net) = (None, None);
    for tick in 1u32.. {
        // новые программы появляются в счётчике видеокарты только в новом запросе
        if tick.is_multiple_of(15) && gpu.is_some() {
            gpu = Gpu::open().map(|g| Gpu {
                last: gpu.as_ref().map_or(0, |o| o.last),
                ..g
            });
        }
        let now = times();
        let used = cpu.zip(now).map(|(a, b)| busy(a, b));
        cpu = now;
        let (rx, tx) = adapters().iter().fold((0u64, 0u64), |s, a| (s.0 + a.2, s.1 + a.3));
        let at = Instant::now();
        let speed = net.map(|(r, t, was): (u64, u64, Instant)| {
            let s = (at - was).as_secs_f64().max(0.001);
            (rx.saturating_sub(r) as f64 / s, tx.saturating_sub(t) as f64 / s)
        });
        net = Some((rx, tx, at));
        let video = gpu.as_mut().map(Gpu::read);
        {
            let mut s = to.lock().unwrap_or_else(|e| e.into_inner());
            if s.asked.elapsed() > Duration::from_secs(3) {
                s.alive = false;
                return;
            }
            let l = &mut s.load;
            l.ram = memory().unwrap_or(l.ram);
            // первый замер — только точка отсчёта: процессор и сеть считаются как разность двух
            if let (Some(c), Some((d, u))) = (used, speed) {
                (l.cpu, l.down, l.up) = (c, d, u);
                l.gpu = video;
                l.seq += 1;
            }
        }
        // второй замер — скоро, чтобы цифры появились сразу
        thread::sleep(Duration::from_millis(if tick == 1 { 250 } else { 1000 }));
    }
}

/// (простой, всего) в долях времени процессора.
fn times() -> Option<(u64, u64)> {
    let (mut i, mut k, mut u) = Default::default();
    unsafe { GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).ok()? };
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    Some((n(i), n(k) + n(u))) // время ядра уже включает простой
}

fn busy(a: (u64, u64), b: (u64, u64)) -> u32 {
    let (idle, total) = (b.0.saturating_sub(a.0) as f64, b.1.saturating_sub(a.1) as f64);
    if total <= 0.0 {
        return 0;
    }
    (100.0 * (total - idle) / total).clamp(0.0, 100.0).round() as u32
}

fn memory() -> Option<u32> {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut m).ok()? };
    Some(m.dwMemoryLoad)
}

/// Загрузка 3D-движков видеокарты всеми программами — то же число, что в диспетчере задач.
struct Gpu {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    last: u32,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl Gpu {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        unsafe {
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            let mut g = Self {
                query,
                counter: PDH_HCOUNTER::default(),
                last: 0,
            };
            let path = w!(r"\GPU Engine(*engtype_3D)\Utilization Percentage");
            if PdhAddEnglishCounterW(query, path, 0, &mut g.counter) != 0 {
                return None;
            }
            PdhCollectQueryData(query);
            Some(g)
        }
    }

    fn read(&mut self) -> u32 {
        const OK: [u32; 2] = [0, 1]; // верное значение и новое значение
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return self.last;
            }
            let (mut size, mut n) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut n, None);
            if size == 0 {
                return self.last;
            }
            // в буфер кроме структур ложатся имена, поэтому размер — в байтах; u64 даёт нужное выравнивание
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let p = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut n, Some(p)) != 0 {
                return self.last;
            }
            let sum: f64 = std::slice::from_raw_parts(p, n as usize)
                .iter()
                .filter(|i| OK.contains(&i.FmtValue.CStatus))
                .map(|i| i.FmtValue.Anonymous.doubleValue)
                .sum();
            self.last = sum.clamp(0.0, 100.0).round() as u32;
        }
        self.last
    }
}

/// Коротко для чёлки: «2,6М», «340К», «0».
pub fn speed_short(b: f64) -> String {
    const K: f64 = 1024.0;
    match b {
        b if b < K => "0".into(),
        b if b < K * 1000.0 => format!("{:.0}К", b / K),
        b if b < K * K * 99.5 => format!("{:.1}М", b / K / K).replace('.', ","),
        b => format!("{:.0}М", b / K / K),
    }
}

/// «2,6 МБ/с», «340 КБ/с», «0 Б/с».
pub fn speed(b: f64) -> String {
    const K: f64 = 1024.0;
    let (v, unit) = if b < 1000.0 {
        return format!("{} Б/с", b.round());
    } else if b < K * 1000.0 {
        (b / K, "КБ/с")
    } else if b < K * K * 1000.0 {
        (b / K / K, "МБ/с")
    } else {
        (b / K / K / K, "ГБ/с")
    };
    let digits = if v < 99.5 { 1 } else { 0 };
    format!("{v:.digits$} {unit}").replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn скорость() {
        assert_eq!(speed(0.0), "0 Б/с");
        assert_eq!((speed_short(2.6 * 1048576.0), speed_short(500.0)), ("2,6М".into(), "0".into()));
        assert_eq!(speed(3.0 * 1024.0 * 1024.0), "3,0 МБ/с");
        assert_eq!(speed(340.0 * 1024.0), "340 КБ/с");
    }

    #[test]
    fn процессор() {
        assert_eq!(busy((0, 0), (75, 100)), 25);
        assert_eq!(busy((5, 100), (5, 100)), 0);
    }

    #[test]
    fn профиль_сети() {
        let n = WifiNet::fake("Дом & <1>", 50, true);
        let x = profile_xml(&n, "Дом <2>", "a<b&\"12345", false).unwrap();
        // у профиля своё имя, у сети — своё; пробный сам не подключается
        assert!(x.contains("<name>Дом &lt;2&gt;</name><SSIDConfig>"));
        assert!(x.contains("</hex><name>Дом &amp; &lt;1&gt;</name>"));
        assert!(x.contains("<connectionMode>manual</connectionMode>"));
        assert!(x.contains("<keyMaterial>a&lt;b&amp;&quot;12345</keyMaterial>"));
        assert!(x.contains("<authentication>WPA2PSK</authentication><encryption>AES</encryption>"));
        let corp = WifiNet { auth: None, ..n.clone() };
        assert!(profile_xml(&corp, "x", "12345678", true).is_none() && !corp.password_ok());
        let open = WifiNet { secured: false, ..n };
        assert!(!profile_xml(&open, "x", "", true).unwrap().contains("sharedKey"));
    }

    #[test]
    fn одна_строка_на_сеть() {
        let mut v = Vec::new();
        merge(&mut v, WifiNet::fake("a", 40, true));
        let known = WifiNet {
            profile: Some("a".into()),
            ..WifiNet::fake("a", 30, true)
        };
        merge(&mut v, known);
        merge(&mut v, WifiNet::fake("a", 80, true));
        assert_eq!(v.len(), 1);
        assert!(v[0].signal == 80 && v[0].profile.is_some());
    }

    #[test]
    fn типы_устройств() {
        assert_eq!(from_class(5, 0x20), Kind::Mouse);
        assert_eq!(from_class(4, 6), Kind::Audio);
        assert_eq!(from_appearance(15 << 6 | 1), Kind::Keyboard);
        assert_eq!(from_appearance(0), Kind::Other);
    }
}
