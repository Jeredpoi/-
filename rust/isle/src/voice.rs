//! Голос в текст: запись с микрофона → Whisper (Groq бесплатно или другой сервис из настроек) → текст в буфер и
//! в окно, где стоит курсор. Как `VoiceService` C#-версии. Сам текст и ошибки сервиса в журнал не пишем.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::settings::Settings;
use crate::{ai, journal};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const RATE: usize = 16_000;
const MAX: Duration = Duration::from_secs(300);
const PREVIEW: usize = 200;

/// Что сказать острову.
pub enum Say {
    /// микрофон не открылся
    NoMic,
    /// запись кончилась сама (5 минут) или остановлена — идёт распознавание
    Working,
    /// не вышло: заголовок и подпись
    Fail(&'static str, String),
    Text(String),
    /// распознана голосовая команда ИИ
    Command(String),
    /// ИИ ответил на команду: что просили и ответ
    Answer(String, std::result::Result<String, String>),
    /// ИИ переписывает текст из поля: просьба и сколько символов
    Rewriting(String, usize),
    /// текст в поле переписан; `false` — остался в буфере
    Edited(std::result::Result<bool, (&'static str, String)>),
    /// заканчивается лимит сервиса
    Limit(String, String),
}

const RUN: u8 = 0;
const STOP: u8 = 1;
const CANCEL: u8 = 2;
/// закончить: это была команда для ИИ
const COMMAND: u8 = 3;

struct Take {
    state: AtomicU8,
    /// самый громкий отсчёт с прошлого вопроса (биты f32)
    peak: AtomicU32,
}

pub struct Voice {
    hwnd: isize,
    msg: u32,
    tx: Sender<Say>,
    rx: Receiver<Say>,
    now: Option<Arc<Take>>,
}

impl Voice {
    pub fn new(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = channel();
        Self {
            hwnd: hwnd.0 as isize,
            msg,
            tx,
            rx,
            now: None,
        }
    }

    pub fn recording(&self) -> bool {
        self.now.is_some()
    }

    pub fn start(&mut self, s: &Settings) {
        let t = Arc::new(Take {
            state: AtomicU8::new(RUN),
            peak: AtomicU32::new(0),
        });
        self.now = Some(t.clone());
        journal::info("voice", "запись голоса: старт");
        self.job(s, move |s, say| work(&t, s, say));
    }

    /// Работа в фоне, о которой узнаёт остров.
    pub fn job(&self, s: &Settings, f: impl FnOnce(&Settings, &dyn Fn(Say)) + Send + 'static) {
        let (tx, hwnd, msg, s) = (self.tx.clone(), self.hwnd, self.msg, s.clone());
        thread::spawn(move || {
            f(&s, &|m: Say| {
                let _ = tx.send(m);
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
            });
        });
    }

    /// Закончить: сказанное — команда для ИИ.
    pub fn finish_command(&mut self) {
        if let Some(t) = self.now.take() {
            journal::info("voice", "запись голоса: стоп, команда");
            t.state.store(COMMAND, Ordering::Relaxed);
        }
    }

    /// То же из другого потока: клавишу отпустили. Уже остановленную запись не трогает.
    pub fn command_end(&self) -> Option<impl FnOnce() + Send + 'static> {
        let t = self.now.clone()?;
        Some(move || {
            let _ = t.state.compare_exchange(RUN, COMMAND, Ordering::Relaxed, Ordering::Relaxed);
        })
    }

    /// Закончить: `true` — распознать, `false` — выбросить.
    pub fn stop(&mut self, keep: bool) {
        if let Some(t) = self.now.take() {
            journal::info(
                "voice",
                if keep {
                    "запись голоса: стоп"
                } else {
                    "запись голоса: отменена"
                },
            );
            t.state.store(if keep { STOP } else { CANCEL }, Ordering::Relaxed);
        }
    }

    pub fn take(&mut self) -> Vec<Say> {
        let all: Vec<Say> = self.rx.try_iter().collect();
        if all.iter().any(|s| matches!(s, Say::NoMic)) {
            self.now = None;
        }
        // запись упёрлась в 5 минут и остановилась сама
        if self.now.as_ref().is_some_and(|t| t.state.load(Ordering::Relaxed) != RUN) {
            self.now = None;
        }
        all
    }

    /// Громкость 0…1 с прошлого вопроса.
    pub fn level(&self) -> f32 {
        self.now.as_ref().map_or(0.0, |t| f32::from_bits(t.peak.swap(0, Ordering::Relaxed)))
    }
}

fn work(t: &Take, s: &Settings, say: &dyn Fn(Say)) {
    let pcm = match record(t) {
        Ok(p) => p,
        Err(e) => {
            journal::warn("voice", &format!("микрофон: {:#x}", e.code().0));
            if t.state.load(Ordering::Relaxed) != CANCEL {
                say(Say::NoMic);
            }
            return;
        }
    };
    if t.state.load(Ordering::Relaxed) == CANCEL {
        return;
    }
    let Some(pcm) = trim(&pcm) else {
        return say(Say::Fail("Тишина — ничего не услышал", String::new()));
    };
    if pcm.len() < RATE / 2 {
        return say(Say::Fail("Слишком коротко", String::new()));
    }
    say(Say::Working);
    let command = t.state.load(Ordering::Relaxed) == COMMAND;
    let to = if command { ai::voice_command(s) } else { ai::voice(s) };
    match transcribe(s, to, pcm, say) {
        Err(e) => say(Say::Fail("Не удалось распознать", e)),
        Ok(x) if x.is_empty() => say(Say::Fail("Тишина — ничего не услышал", String::new())),
        Ok(x) if command => say(Say::Command(x)),
        Ok(x) => {
            let x = if ai::flag(s, "VoicePunctuate", true) { ai::punctuate(s, &x) } else { x };
            journal::debug("voice", &format!("распознано, симв.: {}", x.chars().count()));
            say(Say::Text(x));
        }
    }
}

/// Запись до команды «стоп»: 16 кГц, моно, 16 бит — пересчёт делает сама Windows.
fn record(t: &Take) -> windows::core::Result<Vec<i16>> {
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Com;
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = en.GetDefaultAudioEndpoint(eCapture, eCommunications)?.Activate(CLSCTX_ALL, None)?;
        let f = WAVEFORMATEX {
            wFormatTag: 1, // PCM
            nChannels: 1,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &f, None)?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut out: Vec<i16> = Vec::with_capacity(RATE * 10);
        let begin = Instant::now();
        let mut until = None;
        loop {
            thread::sleep(Duration::from_millis(15));
            while cap.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut fl) = (std::ptr::null_mut(), 0u32, 0u32);
                cap.GetBuffer(&mut p, &mut n, &mut fl, None, None)?;
                let at = out.len();
                if fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() {
                    out.resize(at + n as usize, 0);
                } else {
                    out.extend_from_slice(std::slice::from_raw_parts(p.cast::<i16>(), n as usize));
                }
                cap.ReleaseBuffer(n)?;
                let peak = out[at..].iter().map(|v| v.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0;
                let was = f32::from_bits(t.peak.load(Ordering::Relaxed));
                t.peak.store(peak.max(was).to_bits(), Ordering::Relaxed);
            }
            // забытая запись останавливается сама
            if begin.elapsed() > MAX {
                let _ = t.state.compare_exchange(RUN, STOP, Ordering::Relaxed, Ordering::Relaxed);
            }
            match (t.state.load(Ordering::Relaxed), until) {
                (CANCEL, _) => break,
                // последние куски звука ещё в пути
                (STOP, None) => until = Some(Instant::now() + Duration::from_millis(150)),
                (STOP, Some(u)) if Instant::now() >= u => break,
                _ => {}
            }
        }
        client.Stop()?;
        Ok(out)
    }
}

/// Обрезать тишину по краям: на ней Whisper выдумывает фразы. Речи нет совсем — `None`.
fn trim(pcm: &[i16]) -> Option<&[i16]> {
    const WIN: usize = 320; // окна по 20 мс
    let lvl: Vec<f64> = pcm
        .as_chunks::<WIN>()
        .0
        .iter()
        .map(|w| (w.iter().map(|v| (*v as f64 / 32768.0).powi(2)).sum::<f64>() / WIN as f64).sqrt())
        .collect();
    let max = lvl.iter().copied().fold(0.0, f64::max);
    if max < 0.012 {
        return None; // только шум микрофона
    }
    let gate = (max * 0.08).max(0.008);
    // запас 0,3 с до и 0,4 с после
    let first = lvl.iter().position(|v| *v >= gate)?.saturating_sub(15) * WIN;
    let last = (lvl.iter().rposition(|v| *v >= gate)? + 21).min(lvl.len()) * WIN;
    // совсем короткие куски Whisper не любит
    Some(&pcm[first..last.max(first + RATE / 2).min(pcm.len())])
}

fn wav(pcm: &[i16]) -> Vec<u8> {
    let n = pcm.len() as u32 * 2;
    let mut o = Vec::with_capacity(44 + n as usize);
    o.extend_from_slice(b"RIFF");
    o.extend_from_slice(&(36 + n).to_le_bytes());
    o.extend_from_slice(b"WAVEfmt ");
    o.extend_from_slice(&16u32.to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes());
    o.extend_from_slice(&(RATE as u32).to_le_bytes());
    o.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    o.extend_from_slice(&2u16.to_le_bytes());
    o.extend_from_slice(&16u16.to_le_bytes());
    o.extend_from_slice(b"data");
    o.extend_from_slice(&n.to_le_bytes());
    pcm.iter().for_each(|v| o.extend_from_slice(&v.to_le_bytes()));
    o
}

/// Принимает ли сервис запись: отправляем секунду тишины.
pub fn test(s: &Settings) -> std::result::Result<String, String> {
    transcribe(s, ai::voice(s), &[0; 16_000], &|_| {}).map(|_| format!("Работает: {} приняла запись", crate::ai::voice(s).2))
}

fn transcribe(s: &Settings, to: (String, String, String), pcm: &[i16], say: &dyn Fn(Say)) -> std::result::Result<String, String> {
    let (base, key, model) = to;
    if key.is_empty() {
        return Err("Нужен ключ: Настройки → Голос в текст".into());
    }
    let lang = ai::text(s, "VoiceLanguage", "");
    // образец с пунктуацией: Whisper подстраивается под стиль и сам ставит знаки
    let hint = if lang == "en" {
        "Hello! How are you? I'm fine, thanks. Let's meet tomorrow at nine, okay?"
    } else {
        "Привет! Как дела? У меня всё хорошо, спасибо. Давай встретимся завтра в девять, хорошо?"
    };
    const EDGE: &str = "----isle-voice-4b1f";
    let mut body = Vec::new();
    for (k, v) in [("model", model.as_str()), ("language", &lang), ("response_format", "json"), ("prompt", hint)] {
        if !v.is_empty() {
            body.extend_from_slice(format!("--{EDGE}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
        }
    }
    body.extend_from_slice(
        format!("--{EDGE}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(&wav(pcm));
    body.extend_from_slice(format!("\r\n--{EDGE}--\r\n").as_bytes());
    let auth = format!("Bearer {key}");
    let kind = format!("multipart/form-data; boundary={EDGE}");
    let head = [("Authorization", auth.as_str()), ("Content-Type", kind.as_str())];
    let r = ai::session(90_000)?
        .send("POST", &format!("{base}/audio/transcriptions"), &head, &body)
        .map_err(ai::offline)?;
    journal::debug("voice", &format!("ответ сервиса: {}", r.status));
    if let Some((a, b)) = ai::limits(&r) {
        say(Say::Limit(a, b));
    }
    let v = ai::parse(&r)?;
    let t = strip_junk(v["text"].as_str().unwrap_or("").trim());
    Ok(if invented(&t, hint) { String::new() } else { t })
}

// «титры» из роликов, которые Whisper дописывает на тишине
const JUNK: [&str; 13] = [
    "продолжениеследует",
    "субтитр",
    "дубровск",
    "dimatorzok",
    "диматорзок",
    "редакторсубтитров",
    "спасибозапросмотр",
    "подписывайтесь",
    "ставьтелайк",
    "amaraorg",
    "thanksforwatching",
    "subtitles",
    "pleasesubscribe",
];

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn junk(n: &str) -> bool {
    JUNK.iter().any(|j| n.contains(j))
}

/// Whisper повторил подсказку или написал титры — это была тишина.
fn invented(t: &str, hint: &str) -> bool {
    let (n, h) = (norm(t), norm(hint));
    let len = n.chars().count();
    // короткое «привет» — это сказал человек, а не подсказка
    len == 0 || (len >= 15 && h.contains(&n)) || n.contains(&h) || (len < 60 && junk(&n))
}

/// Убрать предложения-«титры», оставив сказанное.
fn strip_junk(t: &str) -> String {
    let mut parts: Vec<String> = vec![String::new()];
    let mut end = false;
    for c in t.chars() {
        if end && c.is_whitespace() {
            parts.push(String::new());
            end = false;
            continue;
        }
        end = matches!(c, '.' | '!' | '?' | '…');
        if let Some(p) = parts.last_mut() {
            p.push(c);
        }
    }
    parts.retain(|p| !p.trim().is_empty() && !junk(&norm(p)));
    parts.join(" ").trim().into()
}

/// Начало текста для плашки.
pub fn preview(t: &str) -> String {
    let s: String = t.chars().take(PREVIEW).collect();
    if s.len() < t.len() { s + "…" } else { s }
}

// ---------- волна в плашке ----------

const BARS: usize = 44;
/// новый столбик раз в столько секунд
const STEP: f32 = 0.11;
/// тише этого фон комнаты не считаем, дБ
const QUIET: f32 = -60.0;
/// насколько громкие слоги выше обычных
const CURVE: f32 = 1.9;

/// Столбики громкости: чем громче, тем выше; плывут справа налево.
pub struct Wave {
    lv: [f32; BARS],
    pending: f32,
    acc: f32,
    grow: f32,
    /// громкость без подстройки под говорящего: шёпот и крик различимы
    loud: f32,
    top: f32,
    floor: Option<f32>,
}

impl Default for Wave {
    fn default() -> Self {
        Self {
            lv: [0.0; BARS],
            pending: 0.0,
            acc: 0.0,
            grow: 0.0,
            loud: 0.0,
            top: -36.0,
            floor: None,
        }
    }
}

impl Wave {
    pub fn step(&mut self, level: f32, dt: f32) {
        self.pending = self.pending.max(level);
        self.acc += dt.min(0.5);
        while self.acc >= STEP {
            self.acc -= STEP;
            self.lv.copy_within(1.., 0);
            // громкость — в децибелах. Фон комнаты ползёт вверх медленно, вниз падает сразу. Ноль до первого звука —
            // микрофон ещё не проснулся, фон по нему не меряем; ноль после — это шумодав, то есть тишина
            let db = 20.0 * self.pending.max(1e-5).log10();
            self.floor = match self.floor {
                None if self.pending <= 0.0 => None,
                // могли заговорить сразу, поэтому первый звук — фон не громче этого
                None => Some(db.min(-52.0)),
                Some(f) if db >= f => Some(f + if db - f < 16.0 { 0.35 } else { 0.03 }),
                _ => Some(db),
            }
            .map(|f| f.max(QUIET));
            let floor = self.floor.unwrap_or(QUIET);
            // пики над фоном комнаты: шёпот — 10–15 дБ, речь — около 36, крик — за 50; шумодав делает фон нулевым, отсюда предел
            let over = (db - floor.max(-52.0) - 8.0) / 44.0;
            self.loud += (over.clamp(0.0, 1.0) - self.loud) * 0.6;
            // верх шкалы — самое громкое за последнее время; спадает медленно, иначе и тихий слог упрётся в потолок
            self.top = if db > self.top { db } else { self.top - 0.15 };
            let bottom = floor + 4.0;
            self.top = self.top.max(bottom + 17.0);
            let v = ((db - bottom) / (self.top + 1.0 - bottom)).clamp(0.0, 1.0).powf(CURVE);
            self.lv[BARS - 1] = self.lv[BARS - 2] * 0.2 + v * 0.8;
            self.pending = 0.0;
        }
        self.grow += (self.lv[BARS - 1] - self.grow) * (1.0 - (-13.0 * dt).exp());
    }

    /// Насколько громко говорят сейчас: 0 — тишина, около 0,6 — обычная речь, 1 — крик.
    pub fn now(&self) -> f32 {
        self.loud
    }

    /// Столбики в рамке `w`×`h`: (x, ширина, высота, непрозрачность).
    pub fn bars(&self, w: f32, h: f32) -> impl Iterator<Item = (f32, f32, f32, f32)> + '_ {
        let slot = w / (BARS - 1) as f32;
        let bar = (slot * 0.34).max(1.5);
        (0..BARS).filter_map(move |i| {
            let x = (i as f32 - self.acc / STEP) * slot;
            let lv = if i == BARS - 1 { self.grow } else { self.lv[i] };
            // слева столбики плавно гаснут
            (x >= 0.0).then(|| (x, bar, (lv * h * 0.96).max(bar), ((x + bar) / (w * 0.18)).clamp(0.0, 1.0)))
        })
    }
}

/// Общая для острова и плашки волна.
pub type SharedWave = Arc<Mutex<Wave>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn тишина_обрезается() {
        assert!(trim(&vec![20i16; RATE]).is_none());
        let mut p = vec![0i16; RATE * 3];
        p[RATE..RATE * 2]
            .iter_mut()
            .enumerate()
            .for_each(|(i, v)| *v = if i % 2 == 0 { 9000 } else { -9000 });
        let t = trim(&p).unwrap();
        assert_eq!(t.len(), RATE + 35 * 320);
    }

    #[test]
    fn выдумки_whisper() {
        let hint = "Привет! Как дела? У меня всё хорошо, спасибо.";
        assert!(invented("Субтитры сделал DimaTorzok", hint));
        assert!(invented("Как дела? У меня всё хорошо", hint));
        assert!(!invented("Привет", hint));
        assert_eq!(strip_junk("Купи хлеб. Спасибо за просмотр!"), "Купи хлеб.");
        assert_eq!(strip_junk("Раз. Два? Три"), "Раз. Два? Три");
    }

    #[test]
    fn заголовок_wav() {
        let w = wav(&[1, -1]);
        assert_eq!(w.len(), 48);
        assert_eq!(&w[36..44], b"data\x04\0\0\0");
    }

    /// Говорить `secs` секунд с паузами; вернуть высоты столбиков: в словах и в конце пауз.
    fn talk(w: &mut Wave, fps: usize, secs: usize, gain: f32, room: f32) -> (Vec<f32>, Vec<f32>) {
        let (mut words, mut pauses) = (Vec::new(), Vec::new());
        for i in 0..secs * fps {
            let t = i as f32 / fps as f32;
            // слоги по 0,22 с, слова 1,8 с, пауза 0,7 с
            let (at, syllable) = (t % 2.5, [1.0, 0.25, 0.6, 0.12][(t / 0.22) as usize % 4]);
            w.step(if at < 1.8 { (gain * syllable).max(room) } else { room }, 1.0 / fps as f32);
            match at {
                0.3..1.8 => words.push(w.lv[BARS - 1]),
                2.2..2.5 => pauses.push(w.lv[BARS - 1]),
                _ => {}
            }
        }
        words.sort_by(f32::total_cmp);
        (words, pauses)
    }

    /// Полоски живые: тихие слоги заметно ниже громких, в потолок упирается меньшинство, паузы у пола.
    fn alive(name: &str, (words, pauses): (Vec<f32>, Vec<f32>)) {
        let at = |p: usize| words[words.len() * p / 100];
        let full = words.iter().filter(|v| **v > 0.95).count() * 100 / words.len();
        let pause = pauses.iter().fold(0.0f32, |a, b| a.max(*b));
        assert!(at(95) > 0.6, "{name}: громкие слоги низкие, {}", at(95));
        assert!(at(95) - at(10) > 0.3, "{name}: слоги одной высоты, {}..{}", at(10), at(95));
        assert!(full < 50, "{name}: в потолке {full} %");
        assert!(pause < 0.2, "{name}: пауза высотой {pause}");
    }

    #[test]
    fn волна_живая_у_любого_микрофона() {
        for (gain, room) in [(0.9, 0.0), (0.9, 0.0015), (0.9, 0.008), (0.2, 0.0), (0.2, 0.0015), (0.05, 0.0), (0.05, 0.001)] {
            let mut w = Wave::default();
            // микрофон просыпается, потом секунда тишины
            (0..12).for_each(|_| w.step(0.0, 1.0 / 60.0));
            (0..60).for_each(|_| w.step(room, 1.0 / 60.0));
            alive(&format!("голос {gain}, комната {room}"), talk(&mut w, 60, 15, gain, room));
        }
    }

    #[test]
    fn волна_живая_если_заговорить_сразу() {
        for wake in [0, 12] {
            let mut w = Wave::default();
            (0..wake).for_each(|_| w.step(0.0, 1.0 / 60.0));
            alive(&format!("спали {wake} кадров"), talk(&mut w, 60, 5, 0.3, 0.0015));
        }
    }

    #[test]
    fn волна_не_зависит_от_частоты_монитора() {
        let mean = |fps| {
            let (words, pauses) = talk(&mut Wave::default(), fps, 15, 0.3, 0.0015);
            let m = words.iter().sum::<f32>() / words.len() as f32;
            alive(&format!("{fps} кадров"), (words, pauses));
            m
        };
        let base = mean(60);
        for fps in [30, 144, 240] {
            assert!((mean(fps) - base).abs() < 0.08, "{fps}: {} против {base}", mean(fps));
        }
    }

    #[test]
    fn волна_живая_до_конца_долгой_диктовки() {
        let mut w = Wave::default();
        talk(&mut w, 60, 300, 0.3, 0.002);
        alive("шестая минута", talk(&mut w, 60, 15, 0.3, 0.002));
    }

    #[test]
    fn волна_приходит_в_себя_после_кашля() {
        let mut w = Wave::default();
        talk(&mut w, 60, 5, 0.1, 0.0015);
        (0..15).for_each(|_| w.step(1.0, 1.0 / 60.0));
        talk(&mut w, 60, 5, 0.1, 0.0015);
        alive("после кашля", talk(&mut w, 60, 10, 0.1, 0.0015));
    }

    #[test]
    fn в_тишине_волна_лежит() {
        for room in [0.0, 0.0005, 0.002, 0.006] {
            let mut w = Wave::default();
            // первые секунды волна привыкает к комнате
            (0..300).for_each(|_| w.step(room, 1.0 / 60.0));
            let top = (0..300).fold(0.0f32, |a, i| {
                w.step(room * if i % 7 < 3 { 1.0 } else { 0.8 }, 1.0 / 60.0);
                a.max(w.lv[BARS - 1])
            });
            assert!(top < 0.1 && w.now() < 0.05, "комната {room}: {top} {}", w.now());
        }
    }

    #[test]
    fn волна_растёт_от_голоса() {
        // громкость: шёпот, речь и крик различимы, в том числе после шумодава с нулевым фоном
        for room in [0.0, 0.002] {
            let mut w = Wave::default();
            let mut hear = |level: f32| {
                (0..60).for_each(|_| w.step(level, 0.016));
                w.now()
            };
            let (hush, low, talk, shout) = (hear(room), hear(0.01), hear(0.15), hear(0.95));
            assert!(hush < 0.05 && low < 0.3 && low < talk, "{hush} {low} {talk}");
            assert!((0.45..0.75).contains(&talk) && shout > 0.9, "{talk} {shout}");
        }
        // микрофон отдаёт звук не сразу, шумодав в паузах даёт ноль: слоги всё равно разной высоты, пауза — у пола
        for (gain, room) in [(0.9, 0.0), (0.2, 0.0015), (0.03, 0.0015), (0.2, 0.008)] {
            let mut w = Wave::default();
            (0..20).for_each(|_| w.step(0.0, 0.016));
            let mut seen = Vec::new();
            for i in 0..600 {
                let word = i % 150 < 110;
                let syllable = [1.0, 0.25, 0.6, 0.12][i / 14 % 4];
                w.step(if word { gain * syllable } else { room }, 0.016);
                if i > 150 {
                    seen.push(w.lv[BARS - 1]);
                }
            }
            seen.sort_by(f32::total_cmp);
            let at = |p: usize| seen[seen.len() * p / 100];
            assert!(at(10) < 0.1 && at(50) < 0.85 && at(97) > 0.6, "{gain} {room}: {} {} {}", at(10), at(50), at(97));
        }
        let mut w = Wave::default();
        (0..60).for_each(|_| w.step(0.001, 0.016));
        let quiet = w.grow;
        (0..60).for_each(|_| w.step(0.4, 0.016));
        assert!(quiet < 0.2 && w.grow > 0.6);
        assert!(w.bars(300.0, 34.0).all(|b| b.0 >= 0.0 && b.2 <= 34.0));
    }
}
