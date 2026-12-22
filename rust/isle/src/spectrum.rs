//! Спектр музыки для полосок и танцев Клоди: слушает, что играет в колонках (петля WASAPI), и считает БПФ.
//! Работает, только пока музыка играет и остров свёрнут; без звуковой карты тихо молчит.
//! Математика — в `Analyzer`, без Windows: её проверяют тесты.

use crate::journal;
use std::f32::consts::PI;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::core::Result;

const FFT: usize = 2048;
const HOP: usize = 1024;
pub const BANDS: usize = 28;
/// показываем верхние столько децибел
const RANGE: f32 = 42.0;

/// Что услышано к этому моменту.
#[derive(Clone, Copy, Debug)]
pub struct Heard {
    /// полосы от басов к высоким, 0..1
    pub bands: [f32; BANDS],
    /// темп, 0 — ещё не понят
    pub bpm: f64,
    /// плотность музыки, 0..1
    pub energy: f64,
    pub beat_at: Option<Instant>,
}

impl Heard {
    pub const SILENCE: Self = Self {
        bands: [0.0; BANDS],
        bpm: 0.0,
        energy: 0.0,
        beat_at: None,
    };

    pub fn since_beat(&self) -> f64 {
        self.beat_at.map_or(99.0, |t| t.elapsed().as_secs_f64())
    }
}

/// Быстрое преобразование Фурье на месте; длина — степень двойки.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = -2.0 * PI / len as f32;
        for k in 0..len / 2 {
            let (s, c) = (step * k as f32).sin_cos();
            for i in (k..n).step_by(len) {
                let o = i + len / 2;
                let (x, y) = (re[o] * c - im[o] * s, re[o] * s + im[o] * c);
                (re[o], im[o]) = (re[i] - x, im[i] - y);
                re[i] += x;
                im[i] += y;
            }
        }
        len *= 2;
    }
}

/// Из звука — полосы, удары и темп. Время считает по числу отсчётов, а не по часам.
pub struct Analyzer {
    rate: f32,
    hann: Vec<f32>,
    edges: [(usize, usize); BANDS],
    buf: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    pub bands: [f32; BANDS],
    norm: [f32; BANDS],
    peak_db: f32,
    /// секунд услышано
    pub time: f64,
    pub beat_at: Option<f64>,
    avg: f32,
    gaps: Vec<f64>,
    pub bpm: f64,
    pub energy: f64,
}

impl Analyzer {
    pub fn new(rate: f32) -> Self {
        let (lo, hi) = (40.0f32, (rate / 2.0).min(16000.0));
        let bin = rate / FFT as f32;
        let edges = std::array::from_fn(|b| {
            let f = |b: usize| lo * (hi / lo).powf(b as f32 / BANDS as f32);
            let from = ((f(b) / bin) as usize).max(1);
            (from, ((f(b + 1) / bin) as usize).max(from + 1).min(FFT / 2))
        });
        Self {
            rate,
            hann: (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (FFT - 1) as f32).cos()).collect(),
            edges,
            buf: Vec::with_capacity(FFT * 2),
            re: vec![0.0; FFT],
            im: vec![0.0; FFT],
            bands: [0.0; BANDS],
            norm: [0.3; BANDS],
            peak_db: -60.0,
            time: 0.0,
            beat_at: None,
            avg: 0.0,
            gaps: Vec::new(),
            bpm: 0.0,
            energy: 0.0,
        }
    }

    /// Следующий отсчёт (моно). `true` — готов новый кадр спектра.
    pub fn push(&mut self, v: f32) -> bool {
        self.buf.push(v);
        if self.buf.len() < FFT {
            return false;
        }
        self.analyze();
        self.buf.drain(..HOP);
        self.time += HOP as f64 / self.rate as f64;
        true
    }

    fn analyze(&mut self) {
        for i in 0..FFT {
            self.re[i] = self.buf[i] * self.hann[i] / FFT as f32;
        }
        self.im.fill(0.0);
        fft(&mut self.re, &mut self.im);
        // децибелы; высоким частотам чуть помогаем — их энергия меньше
        let db: [f32; BANDS] = std::array::from_fn(|b| {
            let (from, to) = self.edges[b];
            let top = (from..to).map(|i| self.re[i].hypot(self.im[i])).fold(0.0, f32::max);
            20.0 * (top + 1e-12).log10() + b as f32 * 0.55
        });
        let loudest = db.iter().copied().fold(-200.0, f32::max);
        // шкала идёт от недавней самой громкой полосы: полоски одинаково живые на любой громкости
        self.peak_db = loudest.max(self.peak_db - 0.15);
        let silent = loudest < -125.0;
        for (b, &d) in db.iter().enumerate() {
            let v = if silent {
                0.0
            } else {
                ((d - (self.peak_db - RANGE)) / RANGE).clamp(0.0, 1.0)
            };
            // своя громкость у каждой полосы, иначе высокие всегда внизу, а басы — в потолке
            self.norm[b] = v.max(self.norm[b] * 0.99).max(0.3);
            let floor = self.norm[b] * 0.3;
            let v = ((v - floor) / (self.norm[b] - floor).max(0.12)).clamp(0.0, 1.0);
            let cur = &mut self.bands[b];
            *cur += (v - *cur) * if v > *cur { 0.7 } else { 0.18 };
        }
        self.beat(silent, &db);
    }

    /// Удар — бас заметно громче своего среднего; темп — по медиане промежутков.
    fn beat(&mut self, silent: bool, db: &[f32; BANDS]) {
        if silent {
            self.energy *= 0.95;
            return;
        }
        let bass: f32 = db[..5].iter().map(|d| 10f32.powf((d - self.peak_db) / 20.0)).sum();
        let all = self.bands.iter().sum::<f32>() / BANDS as f32;
        self.energy = self.energy * 0.9 + all as f64 * 0.1;
        let hit = bass > self.avg * 1.45 && bass > 0.05;
        self.avg = self.avg * 0.96 + bass * 0.04;
        let gap = self.beat_at.map_or(99.0, |t| self.time - t);
        if !hit || gap < 0.28 {
            return;
        }
        self.beat_at = Some(self.time);
        if gap < 1.6 {
            self.gaps.push(gap);
            if self.gaps.len() > 16 {
                self.gaps.remove(0);
            }
            if self.gaps.len() >= 4 {
                let mut s = self.gaps.clone();
                s.sort_by(f64::total_cmp);
                let mut bpm = 60.0 / s[s.len() / 2];
                while bpm < 70.0 {
                    bpm *= 2.0;
                }
                while bpm > 180.0 {
                    bpm /= 2.0;
                }
                self.bpm = if self.bpm <= 0.0 { bpm } else { self.bpm * 0.8 + bpm * 0.2 };
            }
        }
    }
}

struct Shared {
    want: Mutex<bool>,
    wake: Condvar,
    heard: Mutex<Heard>,
}

impl Shared {
    fn wanted(&self) -> bool {
        *self.want.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn put(&self, h: Heard) {
        *self.heard.lock().unwrap_or_else(|e| e.into_inner()) = h;
    }
}

pub struct Spectrum {
    shared: Arc<Shared>,
    started: bool,
}

impl Spectrum {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                want: Mutex::new(false),
                wake: Condvar::new(),
                heard: Mutex::new(Heard::SILENCE),
            }),
            started: false,
        }
    }

    /// Нужен ли сейчас спектр. Поток заводится при первой надобности и спит, пока не нужен.
    pub fn want(&mut self, on: bool) {
        let mut w = self.shared.want.lock().unwrap_or_else(|e| e.into_inner());
        if *w == on {
            return;
        }
        *w = on;
        drop(w);
        self.shared.wake.notify_all();
        if on && !self.started {
            self.started = true;
            let s = self.shared.clone();
            let _ = std::thread::Builder::new().name("spectrum".into()).spawn(move || worker(&s));
        }
    }

    pub fn heard(&self) -> Heard {
        *self.shared.heard.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn worker(s: &Shared) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let (mut said, mut tries) = (false, 0);
    loop {
        {
            let mut w = s.want.lock().unwrap_or_else(|e| e.into_inner());
            while !*w {
                w = s.wake.wait(w).unwrap_or_else(|e| e.into_inner());
            }
        }
        let r = listen(s, &mut tries);
        s.put(Heard::SILENCE);
        if let Err(e) = r {
            // звуковой карты нет или она занята — попробуем ещё, в журнал пишем один раз
            if !std::mem::replace(&mut said, true) {
                journal::debug("spectrum", &format!("звук не слышно: {:#010X}", e.code().0));
            }
            let w = s.want.lock().unwrap_or_else(|e| e.into_inner());
            let _ = s.wake.wait_timeout_while(w, Duration::from_secs(3), |w| *w);
        } else {
            said = false;
        }
    }
}

/// Устройство вывода по умолчанию и его идентификатор.
fn output(e: &IMMDeviceEnumerator) -> Result<(IMMDevice, String)> {
    unsafe {
        let d = e.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let id = d.GetId()?;
        let name = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok((d, name))
    }
}

/// Слушать, пока нужно. Возвращается, когда спектр больше не нужен (через 2 с) или сменилось устройство.
fn listen(s: &Shared, tries: &mut u32) -> Result<()> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let (device, id) = output(&devices)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt = client.GetMixFormat()?;
        let (rate, chans, bits) = ((*fmt).nSamplesPerSec, (*fmt).nChannels.max(1) as usize, (*fmt).wBitsPerSample);
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as *const _));
        init?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        journal::debug("spectrum", &format!("слушаю: {rate} Гц, каналов {chans}, бит {bits}"));

        let mut an = Analyzer::new(rate as f32);
        let mut last_packet = Instant::now();
        let mut checked = Instant::now();
        let mut unwanted: Option<Instant> = None;
        let mut heard_at = Instant::now();
        let done = |r| {
            let _ = client.Stop();
            r
        };
        loop {
            std::thread::sleep(Duration::from_millis(15));
            let now = Instant::now();
            if s.wanted() {
                unwanted = None;
            } else if now - *unwanted.get_or_insert(now) > Duration::from_secs(2) {
                return done(Ok(()));
            }
            // подключили наушники — слушаем уже их
            if now - checked > Duration::from_secs(1) {
                checked = now;
                if output(&devices)?.1 != id {
                    journal::debug("spectrum", "сменилось устройство вывода");
                    return done(Ok(()));
                }
            }
            let mut fresh = false;
            loop {
                let n = match cap.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) => return done(Err(e)),
                };
                let (mut data, mut got, mut flags) = (std::ptr::null_mut(), n, 0u32);
                cap.GetBuffer(&mut data, &mut got, &mut flags, None, None)?;
                let quiet = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                for i in 0..got as usize {
                    let at = |c: usize| match bits {
                        32 => (data as *const f32).add(i * chans + c).read_unaligned(),
                        16 => (data as *const i16).add(i * chans + c).read_unaligned() as f32 / 32768.0,
                        _ => 0.0,
                    };
                    let v = if quiet { 0.0 } else { (0..chans).map(at).sum::<f32>() / chans as f32 };
                    if v.abs() > 1e-6 {
                        heard_at = now;
                        *tries = 0;
                    }
                    fresh |= an.push(v);
                }
                cap.ReleaseBuffer(got)?;
                last_packet = now;
            }
            // плеер играет, а звука нет 4 с — петля могла «заснуть»: открыть её заново, но не больше трёх раз подряд
            if now - heard_at > Duration::from_secs(4) && *tries < 3 {
                *tries += 1;
                return done(Ok(()));
            }
            // никто не играет — пакетов нет совсем: полоски опускаются по настоящей тишине
            let gap = now - last_packet;
            if gap > Duration::from_millis(60) {
                last_packet = now;
                for _ in 0..(gap.as_secs_f64() * rate as f64) as usize {
                    fresh |= an.push(0.0);
                }
            }
            if fresh {
                s.put(Heard {
                    bands: an.bands,
                    bpm: an.bpm,
                    energy: an.energy,
                    beat_at: an.beat_at.and_then(|b| now.checked_sub(Duration::from_secs_f64((an.time - b).max(0.0)))),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn бпф_находит_частоту() {
        let (mut re, mut im): (Vec<f32>, Vec<f32>) = ((0..FFT).map(|i| (2.0 * PI * 64.0 * i as f32 / FFT as f32).sin()).collect(), vec![0.0; FFT]);
        fft(&mut re, &mut im);
        let amp: Vec<f32> = (0..FFT / 2).map(|i| re[i].hypot(im[i]) / FFT as f32).collect();
        assert!((amp[64] - 0.5).abs() < 1e-3);
        assert!(amp.iter().enumerate().all(|(i, &a)| i == 64 || a < 1e-3));
    }

    /// Тон частоты `f` полторы секунды.
    fn tone(f: f32, vol: f32) -> Analyzer {
        let mut a = Analyzer::new(48000.0);
        for i in 0..72000 {
            a.push((2.0 * PI * f * i as f32 / 48000.0).sin() * vol);
        }
        a
    }

    #[test]
    fn полосы_от_басов_к_высоким() {
        let top = |a: &Analyzer| (0..BANDS).max_by(|&x, &y| a.bands[x].total_cmp(&a.bands[y])).unwrap();
        let (low, mid, high) = (tone(60.0, 0.5), tone(1000.0, 0.5), tone(12000.0, 0.5));
        assert!(top(&low) < 6 && (10..20).contains(&top(&mid)) && top(&high) > 23);
        // на тихой громкости полоски такие же живые
        let quiet = tone(1000.0, 0.01);
        assert!((quiet.bands[top(&mid)] - mid.bands[top(&mid)]).abs() < 0.1);
    }

    #[test]
    fn темп_по_ударам() {
        for want in [90.0, 120.0, 150.0] {
            let mut a = Analyzer::new(48000.0);
            let period = 48000.0 * 60.0 / want as f32;
            for i in 0..48000 * 14 {
                let t = (i as f32 % period) / 48000.0;
                let kick = (2.0 * PI * 60.0 * t).sin() * (-t * 22.0).exp() * 0.8;
                a.push(kick + (2.0 * PI * 800.0 * i as f32 / 48000.0).sin() * 0.02);
            }
            assert!((a.bpm - want).abs() < 5.0, "ждали {want}, вышло {}", a.bpm);
            assert!(a.beat_at.is_some_and(|b| a.time - b < 0.8));
        }
    }

    #[test]
    fn в_тишине_всё_опускается() {
        let mut a = tone(1000.0, 0.5);
        assert!(a.bands.iter().any(|&b| b > 0.5));
        for _ in 0..48000 * 2 {
            a.push(0.0);
        }
        assert!(a.bands.iter().all(|&b| b < 0.01));
        assert_eq!(a.bpm, 0.0);
    }
}
