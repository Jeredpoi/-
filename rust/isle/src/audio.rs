//! Системная громкость и устройство вывода по умолчанию (Core Audio), как `AppHost.Audio` в C#-версии.
//! Опрашивается только пока «Главная» на экране — в покое ничего не работает.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, interface};

/// Недокументированный, но неизменный с Windows 7 интерфейс смены устройства по умолчанию (им же пользуется C#-версия).
/// Нужен один метод, остальные держат его на своём месте.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn m0(&self) -> HRESULT;
    fn m1(&self) -> HRESULT;
    fn m2(&self) -> HRESULT;
    fn m3(&self) -> HRESULT;
    fn m4(&self) -> HRESULT;
    fn m5(&self) -> HRESULT;
    fn m6(&self) -> HRESULT;
    fn m7(&self) -> HRESULT;
    fn m8(&self) -> HRESULT;
    fn m9(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Программа со звуком в микшере: все её звуковые сессии вместе.
pub struct App {
    pub key: String,
    pub name: String,
    /// путь к программе — для значка; у системных звуков пусто
    pub exe: String,
    pub active: bool,
    pub volume: f32,
    pub muted: bool,
    pub peak: f32,
    vols: Vec<ISimpleAudioVolume>,
    meters: Vec<IAudioMeterInformation>,
}

impl App {
    #[cfg(test)]
    pub fn fake(name: &str, volume: f32, peak: f32) -> Self {
        Self {
            key: name.into(),
            name: name.into(),
            exe: String::new(),
            active: true,
            volume,
            muted: false,
            peak,
            vols: Vec::new(),
            meters: Vec::new(),
        }
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = quiet(v);
        for s in &self.vols {
            unsafe {
                let _ = s.SetMasterVolume(self.volume, std::ptr::null());
            }
        }
        // на нуле — тишина, подняли — снимаем «выключено»
        if self.muted != (self.volume == 0.0) {
            self.toggle_mute();
        }
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        for s in &self.vols {
            unsafe {
                let _ = s.SetMute(self.muted, std::ptr::null());
            }
        }
    }

    pub fn measure(&mut self) {
        // Windows меряет звук до ползунка программы — умножаем, чтобы видеть то, что слышно
        let raw = self.meters.iter().filter_map(|m| unsafe { m.GetPeakValue().ok() }).fold(0.0, f32::max);
        self.peak = if self.muted { 0.0 } else { raw.min(1.0) * self.volume };
    }
}

/// Громкость в пределах 0…1; то, что на экране уже «0 %», — ровно ноль.
fn quiet(v: f32) -> f32 {
    if v < 0.005 { 0.0 } else { v.min(1.0) }
}

pub fn exe_of(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = windows::Win32::Foundation::CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// PKEY_Device_FriendlyName — «Динамики (Realtek…)».
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

#[derive(Default)]
pub struct Audio {
    en: Option<IMMDeviceEnumerator>,
    vol: Option<IAudioEndpointVolume>,
    id: String,
    /// Имя устройства вывода; пусто — не узнали.
    pub name: String,
    /// Громкость 0…1.
    pub level: f32,
    pub muted: bool,
}

impl Audio {
    /// Перечитать устройство по умолчанию, громкость и «без звука». `true` — что-то поменялось.
    pub fn refresh(&mut self) -> bool {
        unsafe {
            if self.en.is_none() {
                // поток окна: COM может быть ещё не поднят; если уже поднят в другом режиме — тоже работает
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                self.en = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok();
            }
            let Some(en) = &self.en else { return false };
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok();
            let id = dev.as_ref().map(device_id).unwrap_or_default();
            let mut changed = false;
            if id != self.id || self.vol.is_none() {
                self.id = id;
                self.vol = dev.as_ref().and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok());
                self.name = dev.as_ref().map(friendly_name).unwrap_or_default();
                changed = true;
            }
            let (level, muted) = match &self.vol {
                Some(v) => (v.GetMasterVolumeLevelScalar().unwrap_or(0.0), v.GetMute().map(|b| b.as_bool()).unwrap_or(false)),
                None => (0.0, false),
            };
            if (level - self.level).abs() > 0.001 || muted != self.muted {
                self.level = level;
                self.muted = muted;
                changed = true;
            }
            changed
        }
    }

    /// Устройства вывода: (id, имя).
    pub fn devices(&self) -> Vec<(String, String)> {
        let Some(en) = &self.en else { return Vec::new() };
        unsafe {
            let Ok(all) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
                return Vec::new();
            };
            (0..all.GetCount().unwrap_or(0))
                .filter_map(|i| all.Item(i).ok())
                .map(|d| (device_id(&d), friendly_name(&d)))
                .collect()
        }
    }

    pub fn device(&self) -> &str {
        &self.id
    }

    /// Сделать устройство основным для всего (музыка, система, звонки).
    pub fn set_device(&mut self, id: &str) -> bool {
        let id = HSTRING::from(id);
        let ok = unsafe {
            CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG, None, CLSCTX_ALL)
                .map(|p| {
                    [eConsole, eMultimedia, eCommunications]
                        .into_iter()
                        .all(|r| p.set_default_endpoint(PCWSTR(id.as_ptr()), r).is_ok())
                })
                .unwrap_or(false)
        };
        self.refresh();
        ok
    }

    /// Программы, у которых сейчас есть звук, — для микшера.
    pub fn apps(&self) -> Vec<App> {
        let mut out: Vec<App> = Vec::new();
        let read = || -> windows::core::Result<Vec<(IAudioSessionControl2, bool)>> {
            let en = self.en.as_ref().ok_or_else(windows::core::Error::empty)?;
            unsafe {
                let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let list = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
                let mut v = Vec::new();
                for i in 0..list.GetCount()? {
                    let s = list.GetSession(i)?;
                    let st = s.GetState()?;
                    if st != AudioSessionStateExpired {
                        v.push((s.cast()?, st == AudioSessionStateActive));
                    }
                }
                Ok(v)
            }
        };
        for (s, active) in read().unwrap_or_default() {
            // S_OK — системные звуки
            let system = unsafe { s.IsSystemSoundsSession() }.0 == 0;
            let pid = unsafe { s.GetProcessId() }.unwrap_or(0);
            let (key, name, exe) = if system {
                ("system".to_string(), "Системные звуки".to_string(), String::new())
            } else {
                if pid == 0 || pid == std::process::id() {
                    continue;
                }
                let Some(exe) = exe_of(pid) else { continue };
                let name = crate::media::pretty_app(&exe);
                (name.to_lowercase(), name, exe)
            };
            let i = out.iter().position(|a| a.key == key).unwrap_or_else(|| {
                out.push(App {
                    key,
                    name,
                    exe,
                    active: false,
                    volume: 0.0,
                    muted: true,
                    peak: 0.0,
                    vols: Vec::new(),
                    meters: Vec::new(),
                });
                out.len() - 1
            });
            let a = &mut out[i];
            a.active |= active;
            if let Ok(v) = s.cast::<ISimpleAudioVolume>() {
                unsafe {
                    a.volume = a.volume.max(v.GetMasterVolume().unwrap_or(0.0));
                    a.muted &= v.GetMute().map(|m| m.as_bool()).unwrap_or(false);
                }
                a.vols.push(v);
            }
            a.meters.extend(s.cast::<IAudioMeterInformation>());
        }
        out.sort_by_key(|a| (a.key == "system", !a.active, a.name.to_lowercase()));
        out
    }

    pub fn set_level(&mut self, v: f32) {
        let v = quiet(v);
        if let Some(vol) = &self.vol {
            unsafe {
                let _ = vol.SetMasterVolumeLevelScalar(v, &crate::volume::OURS);
            }
            self.level = v;
            // ноль у многих устройств — лишь «очень тихо»: Windows на нуле ещё и выключает звук, делаем так же
            if self.muted != (v == 0.0) {
                self.toggle_mute();
            }
        }
    }

    fn mic(&self) -> Option<IAudioEndpointVolume> {
        let dev = unsafe { self.en.as_ref()?.GetDefaultAudioEndpoint(eCapture, eCommunications).ok()? };
        unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok() }
    }

    /// Микрофон выключен? Нет микрофона — считаем, что включён, как в C#-версии.
    pub fn mic_muted(&self) -> bool {
        self.mic().and_then(|m| unsafe { m.GetMute().ok() }).is_some_and(|b| b.as_bool())
    }

    pub fn set_mic_muted(&self, on: bool) {
        if let Some(m) = self.mic() {
            unsafe {
                let _ = m.SetMute(on, std::ptr::null());
            }
        }
    }

    pub fn toggle_mute(&mut self) {
        if let Some(vol) = &self.vol {
            unsafe {
                let _ = vol.SetMute(!self.muted, &crate::volume::OURS);
            }
            self.muted = !self.muted;
        }
    }
}

fn device_id(d: &IMMDevice) -> String {
    unsafe {
        match d.GetId() {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                s
            }
            Err(_) => String::new(),
        }
    }
}

fn friendly_name(d: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = d.OpenPropertyStore(STGM_READ) else { return String::new() };
        let Ok(v) = store.GetValue(&FRIENDLY_NAME) else { return String::new() };
        match PropVariantToStringAlloc(&v) {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                s
            }
            Err(_) => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn на_нуле_тишина() {
        let mut a = App::fake("плеер", 0.4, 0.0);
        a.set_volume(0.004);
        assert!(a.muted && a.volume == 0.0);
        a.set_volume(0.02);
        assert!(!a.muted);
    }
}
