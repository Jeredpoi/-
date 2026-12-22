//! Громкость поменяли кнопками, колесом или в другой программе — плашка с полоской, как `VolumeChanged` в C#.
//! Windows сообщает сама; то, что сдвинул Isle, помечено своим номером (`OURS`) и плашки не вызывает.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::core::{GUID, Result, implement};

/// Отметка на изменениях, которые сделал сам Isle.
pub const OURS: GUID = GUID::from_u128(0x7b1f3c52_90ad_4e0e_a6c1_1d5e60f2b984);

type Tell = fn(f32, bool);

#[implement(IAudioEndpointVolumeCallback)]
struct Ear {
    /// последнее, что слышали: Windows повторяет событие и без перемен
    last: Mutex<(i32, bool)>,
    tell: Tell,
}

fn seen(level: f32, muted: bool) -> (i32, bool) {
    ((level * 1000.0).round() as i32, muted)
}

impl IAudioEndpointVolumeCallback_Impl for Ear_Impl {
    fn OnNotify(&self, d: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        let Some(d) = (unsafe { d.as_ref() }) else { return Ok(()) };
        let now = seen(d.fMasterVolume, d.bMuted.as_bool());
        let was = std::mem::replace(&mut *self.last.lock().unwrap_or_else(|e| e.into_inner()), now);
        if was != now && d.guidEventContext != OURS {
            (self.tell)(d.fMasterVolume, now.1);
        }
        Ok(())
    }
}

/// Слушаем устройство вывода по умолчанию; сменилось — переходим на новое.
pub struct Watch {
    en: Option<IMMDeviceEnumerator>,
    on: Option<(String, IAudioEndpointVolume, IAudioEndpointVolumeCallback)>,
    at: Option<Instant>,
    tell: Tell,
}

impl Watch {
    /// Звать в том же потоке, где потом `tick`.
    pub fn new(tell: Tell) -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Self {
            en: None,
            on: None,
            at: None,
            tell,
        }
    }

    pub fn tick(&mut self, want: bool) {
        if !want {
            self.drop_ear();
            self.at = None;
            return;
        }
        if self.at.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.at = Some(Instant::now());
        if self.en.is_none() {
            self.en = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
        }
        let dev = self.en.as_ref().and_then(|e| unsafe { e.GetDefaultAudioEndpoint(eRender, eConsole).ok() });
        let id = dev.as_ref().and_then(id_of);
        if id.as_deref() == self.on.as_ref().map(|o| o.0.as_str()) {
            return;
        }
        self.drop_ear();
        if let (Some(d), Some(id)) = (dev, id) {
            match self.listen(&d) {
                Ok((v, c)) => self.on = Some((id, v, c)),
                Err(e) => crate::journal::debug("audio", &format!("громкость не слушается ({})", e.code())),
            }
        }
    }

    fn listen(&self, d: &IMMDevice) -> Result<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)> {
        unsafe {
            let v = d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
            let now = seen(v.GetMasterVolumeLevelScalar()?, v.GetMute()?.as_bool());
            let ear: IAudioEndpointVolumeCallback = Ear {
                last: Mutex::new(now),
                tell: self.tell,
            }
            .into();
            v.RegisterControlChangeNotify(&ear)?;
            Ok((v, ear))
        }
    }

    fn drop_ear(&mut self) {
        if let Some((_, v, c)) = self.on.take() {
            unsafe {
                let _ = v.UnregisterControlChangeNotify(&c);
            }
        }
    }
}

fn id_of(d: &IMMDevice) -> Option<String> {
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}
