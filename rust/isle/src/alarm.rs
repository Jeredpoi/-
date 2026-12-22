//! Звонок таймера и напоминаний — как `AlarmService` в C#-версии: пищит, пока не нажмут, но не дольше минуты.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_LOOP, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

pub const MAX: Duration = Duration::from_secs(60);

static RINGING: AtomicBool = AtomicBool::new(false);
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

pub fn ringing() -> bool {
    RINGING.load(Ordering::Relaxed)
}

pub fn ring() {
    // Windows читает звук из этой памяти, пока он играет, — она живёт до конца программы
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    let wav = WAV.get_or_init(beep);
    let ok = unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_LOOP | SND_NODEFAULT) };
    if !ok.as_bool() {
        crate::journal::debug("alarm", "звук не заиграл");
    }
    RINGING.store(true, Ordering::Relaxed);
    *SINCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

pub fn stop() {
    if RINGING.swap(false, Ordering::Relaxed) {
        unsafe {
            let _ = PlaySoundW(PCWSTR::null(), None, SND_ASYNC);
        }
    }
}

/// Звонит уже минуту — за компьютером никого, замолкаем. `true` — замолчали только что.
pub fn tick() -> bool {
    let old = SINCE.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() >= MAX);
    let quit = ringing() && old;
    if quit {
        stop();
    }
    quit
}

/// Мягкий двухтональный сигнал «пи-пи … пи-пи», WAV 22 кГц моно.
fn beep() -> Vec<u8> {
    const RATE: f64 = 22050.0;
    let mut pcm: Vec<i16> = Vec::new();
    // (частота, длительность); ноль — тишина
    for (hz, sec) in [
        (988.0, 0.12),
        (0.0, 0.06),
        (1319.0, 0.14),
        (0.0, 0.14),
        (988.0, 0.12),
        (0.0, 0.06),
        (1319.0, 0.14),
        (0.0, 0.7),
    ] {
        let n = (RATE * sec) as usize;
        for i in 0..n {
            // плавные края — без щелчков
            let env = (i as f64 / (RATE * 0.01)).min((n - i) as f64 / (RATE * 0.02)).min(1.0);
            let v = (std::f64::consts::TAU * hz * i as f64 / RATE).sin() * 0.45 * env;
            pcm.push((v * i16::MAX as f64) as i16);
        }
    }
    let len = pcm.len() as u32 * 2;
    let rate = RATE as u32;
    let mut w = Vec::with_capacity(44 + len as usize);
    w.extend(b"RIFF");
    w.extend((36 + len).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    for v in [1u16, 1] {
        w.extend(v.to_le_bytes());
    }
    w.extend(rate.to_le_bytes());
    w.extend((rate * 2).to_le_bytes());
    for v in [2u16, 16] {
        w.extend(v.to_le_bytes());
    }
    w.extend(b"data");
    w.extend(len.to_le_bytes());
    w.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
    w
}

#[cfg(test)]
mod tests {
    #[test]
    fn звук_цел() {
        let w = super::beep();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
    }
}
