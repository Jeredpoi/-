//! Системная громкость и устройство вывода по умолчанию (Core Audio), как `AppHost.Audio` в C#-версии.
//! Опрашивается только пока «Главная» на экране — в покое ничего не работает.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ};
use windows::core::GUID;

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

    pub fn set_level(&mut self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        if let Some(vol) = &self.vol {
            unsafe {
                let _ = vol.SetMasterVolumeLevelScalar(v, std::ptr::null());
            }
            self.level = v;
        }
    }

    pub fn toggle_mute(&mut self) {
        if let Some(vol) = &self.vol {
            unsafe {
                let _ = vol.SetMute(!self.muted, std::ptr::null());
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
