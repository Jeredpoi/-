//! Свёрнутый остров — чёлка: Клоди, часы, батарея и погода в покое; обложка, название или строка песни
//! и полоски спектра под музыку; таймер. Очередь, ширины и настроения — как в C#-версии.
//!
//! Клоди один на все состояния: при смене содержимого он не гаснет, а переезжает на своё место.
//! Кадры чёлка просит сама (`wait`): в покое их мало, без движения — ни одного.

use crate::badge::Badges;
use crate::character::{self, Character, Input, Mood, Outfit};
use crate::downloads::Down;
use crate::feel::Feel;
use crate::gfx::{self, Gfx};
use crate::ink::{Form, Ink, Shape};
use crate::lyrics::Lines;
use crate::media::{Cover, Info};
use crate::motion::{both, out, toward};
use crate::settings::Settings;
use crate::spectrum::{BANDS, Heard, Spectrum};
use crate::sysctl;
use crate::theme::{self, Rgba};
use crate::timer::{self, Timer};
use crate::ui::{self, Kit};
use crate::weather;
use crate::weather_view::{WeatherView, linear};
use std::cell::{Cell, OnceCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::core::Result;
use windows_numerics::Matrix3x2;

/// высота обычной чёлки
pub const H: f64 = 34.0;
const PAD: f32 = 16.0;
/// место Клоди в ряду
const BUDDY: f32 = 36.0;
/// клетка спрайта, DIP
const CELL: f32 = 2.4;
/// от середины чёлки до пола под ногами
const FLOOR: f32 = 13.5;
/// таймер: место под время
const TIME_W: f32 = 66.0;
/// секундомер в ряду таймера, его центр в сетке 24×24
const WATCH: &str = "M12 7.5a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M10 3.5h4M12 3.5v4M18.5 7l1-1";
const WATCH_SIZE: f32 = 18.0;
/// за столько секунд стрелка перескакивает на следующее деление
const TOCK: f32 = 0.24;
const BARS_W: f32 = 28.0;

const SOFT: Rgba = theme::hex(0xB9B9C3, 1.0);
const DARK: Rgba = theme::hex(0x1C1C20, 1.0);
const TRACK: Rgba = theme::hex(0x2A2A30, 1.0);
const HOVER: Rgba = theme::hex(0x24242A, 1.0);
const WARN: Rgba = theme::hex(0xFF8A8A, 1.0);
const DANGER: Rgba = theme::hex(0xF87171, 1.0);
const DANGER_BG: Rgba = theme::hex(0x3A1214, 1.0);
const CHARGE: Rgba = theme::hex(0x4ADE80, 1.0);
const BLACK: Rgba = theme::hex(0x000000, 1.0);

const PREV: &str = "M17.5 6v12L8.5 12zM6.5 6v12";
const NEXT: &str = "M6.5 6v12L15.5 12zM17.5 6v12";
pub const FOLDER: &str = "M3.5 7A1.5 1.5 0 0 1 5 5.5h4l2 2h8A1.5 1.5 0 0 1 20.5 9v9a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18z";
const CPU: &str = "M8 6h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2zM10 10h4v4h-4zM9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3";
const RAM: &str = "M3 6.5h18v9H3zM7 10v2.5M11 10v2.5M15 10v2.5M6 15.5v3M10 15.5v3M14 15.5v3M18 15.5v3";
const GPU: &str = "M2.5 7h19v9.5h-19zM9.5 9.8a2.7 2.7 0 1 0 0 5.4a2.7 2.7 0 1 0 0-5.4M16.5 10v3.5M5 19.5h14";
const PLAY: &str = "M8.5 6v12l9.5-6z";
const PAUSE: &str = "M9 6v12M15 6v12";
const BOLT: &str = "M13 3L6 13.5h5L10 21l7-10.5h-5z";

/// Кнопки чёлки.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PillHit {
    /// отменить таймер
    Cancel,
    /// остальная чёлка таймера
    Timer,
    Clawd,
    Prev,
    Play,
    Next,
    /// своя запись экрана: звук компьютера, микрофон, пауза, продолжить, стоп
    RecSys,
    RecMic,
    RecPause,
    RecResume,
    RecStop,
    /// папка готовой загрузки
    Folder,
}

/// Плашка записи экрана в чёлке.
#[derive(Clone, Default, PartialEq)]
pub struct RecChip {
    /// пишет сам Isle — с кнопками; иначе это OBS
    pub own: bool,
    /// время, «REC», «LIVE»
    pub text: String,
    pub paused: bool,
    pub sys: bool,
    pub mic: bool,
    pub saving: bool,
}

/// кнопка своей записи
const REC_BTN: f32 = 26.0;
/// лампочка и время
const REC_TIME: f32 = 58.0;
/// лампочка записи: вспышка раз в столько секунд
const LAMP: f32 = 1.2;

impl RecChip {
    fn w(&self) -> f32 {
        match (self.own, self.saving) {
            (false, _) => 25.0 + self.text.chars().map(|c| if matches!(c, ' ' | '·' | 'I') { 3.4 } else { 7.6 }).sum::<f32>(),
            (_, true) => 82.0,
            _ => 4.0 + REC_BTN * 4.0 + REC_TIME,
        }
    }

    /// Кнопки: какая и её левый край внутри плашки.
    fn buttons(&self) -> Vec<(PillHit, f32)> {
        if !self.own || self.saving {
            return Vec::new();
        }
        let x = 2.0 + REC_BTN * 2.0 + REC_TIME;
        let hold = if self.paused { PillHit::RecResume } else { PillHit::RecPause };
        vec![
            (PillHit::RecSys, 2.0),
            (PillHit::RecMic, 2.0 + REC_BTN),
            (hold, x),
            (PillHit::RecStop, x + REC_BTN),
        ]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Idle,
    Music,
    Timer,
    /// загрузка
    Load,
    /// игра: нагрузка компьютера
    Game,
}

/// Персонаж из настроек: `Character`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Buddy {
    Pixel,
    Eyes,
    None,
}

/// Вид под музыку: `MusicPill`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Look {
    Bars,
    Title,
    Mini,
    Lyrics,
}

/// Таймер, каким его видно в чёлке.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
struct Clockwork {
    secs: u64,
    left: f32,
    active: bool,
    running: bool,
    paused: bool,
    done: bool,
}

impl Clockwork {
    fn shown(&self) -> bool {
        self.active || self.done
    }

    /// Последние 10 секунд — красным, мигает.
    fn warn(&self) -> bool {
        self.running && (1..=10).contains(&self.secs)
    }
}

type Laid = (IDWriteTextLayout, f32);

/// Строка в середине: название или строка песни. Сменяется сдвигом вверх.
#[derive(Default)]
struct Slot {
    text: String,
    /// номер строки песни; None — название
    line: Option<usize>,
    at: f64,
    end: f64,
    /// время букв строки
    times: crate::lyrics::Times,
    scroll: f32,
    laid: OnceCell<Option<Laid>>,
}

impl Slot {
    fn same(&self, o: &Slot) -> bool {
        self.line == o.line && self.text == o.text
    }

    /// Сколько строки уже спето. Время слов LRC не знает: считаем по длине строки, но не дольше самой строки.
    fn sung(&self, pos: f64) -> f32 {
        if self.line.is_none() {
            return 1.0;
        }
        crate::lyrics::sung(&self.times, pos) / self.times.len().max(1) as f32
    }

    /// Докуда спето, от начала строки.
    fn reach(&self, lay: &IDWriteTextLayout, w: f32, pos: f64) -> f32 {
        let n = self.sung(pos) * self.times.len() as f32;
        match n {
            _ if self.line.is_none() || n >= self.times.len() as f32 - 0.01 => w,
            n if n <= 0.0 => 0.0,
            n => crate::lyrics::edge(lay, n).map_or(w, |e| e.0),
        }
    }
}

struct Fonts {
    clock: IDWriteTextFormat,
    small: IDWriteTextFormat,
    label: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    time: IDWriteTextFormat,
    rec: IDWriteTextFormat,
    speed: IDWriteTextFormat,
    percent: IDWriteTextFormat,
}

struct Icons {
    cross: ID2D1PathGeometry,
    watch: ID2D1PathGeometry,
    prev: ID2D1PathGeometry,
    next: ID2D1PathGeometry,
    play: ID2D1PathGeometry,
    /// с заливкой: контурную `FillGeometry` не закрашивает
    play_solid: ID2D1PathGeometry,
    pause: ID2D1PathGeometry,
    bolt: ID2D1PathGeometry,
    /// звук и микрофон: включён, выключен
    rec: [ID2D1PathGeometry; 4],
    folder: ID2D1PathGeometry,
    check: ID2D1PathGeometry,
    down: ID2D1PathGeometry,
    /// процессор, видеокарта, память
    load: [ID2D1PathGeometry; 3],
}

pub struct Pill {
    dwrite: IDWriteFactory,
    f: Fonts,
    ic: Icons,
    badges: Badges,

    pub clawd: Character,
    buddy: Buddy,
    look: Look,
    /// наряд из настроек; None — по погоде
    outfit: Option<Outfit>,
    sunset: bool,
    show_clock: bool,
    seconds: bool,
    h24: bool,
    media_on: bool,
    lyrics_on: bool,
    /// секунд на букву в этой песне
    pace: f64,
    pub max_fps: f64,
    /// частота монитора
    pub hz: f64,

    clock: (String, f32),
    /// заряд в процентах и заряжается ли
    battery: Option<(u8, bool, f32)>,
    weather: Option<Arc<weather::Data>>,
    weather_text: (String, f32),
    info: Info,
    cover: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    lines: Option<Lines>,
    timer: Clockwork,
    done_until: Option<Instant>,

    /// идёт запись экрана
    pub rec: Option<RecChip>,
    /// что качается; `load_seen` — последнее показанное: им дорисовывается уходящий ряд
    load: Option<Down>,
    load_seen: Down,
    load_art: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    load_speed_w: f32,
    /// кольцо плавно идёт за настоящей долей; без размера — крутится
    load_p: crate::motion::Glide,
    /// сколько прошло с конца загрузки, 0…1
    load_done: f32,
    game: Option<sysctl::Load>,
    game_seen: sysctl::Load,
    pub ai_busy: bool,
    /// идёт диктовка и как громко говорят
    pub listening: bool,
    pub voice: f32,

    spectrum: Spectrum,
    heard: Heard,
    bars: [f32; 6],
    /// скорость падения полосок
    bar_v: [f32; 6],

    row: Row,
    old: Row,
    row_t: f32,
    /// сколько прошло с последнего тика таймера, с
    tock: f32,
    /// 0 — Клоди стоит в середине с часами, 1 — у левого края
    side: f32,
    idle_w: f32,
    slot: Slot,
    old_slot: Slot,
    slot_t: f32,
    pub hover: Option<PillHit>,
    /// когда курсор пришёл на кнопку и показана ли её подсказка
    hover_at: Instant,
    tip_on: bool,
    tip_fmt: IDWriteTextFormat,

    idle_secs: f64,
    hour: u16,
    date: (u16, u16),
    polled: Option<Instant>,
    working_left: f64,
    next_work: f64,
    claude_check: f64,
    attention: f64,
    /// реакция, которая ждёт, пока чёлка освободится
    feels: Option<(Feel, Instant)>,
    /// до следующей погодной сценки
    next_sky: f64,
    loudness: Option<f32>,
    /// есть ли сеть, когда смотрели и сколько раз подряд ответ был другим
    net: Option<bool>,
    net_at: Option<Instant>,
    net_odd: u8,
    blink_at: f64,
    t: f64,
    rnd: character::Rng,
    cursor: Option<(f32, f32)>,
    screen: (f32, f32),
    /// где нарисован Клоди: середина и клетка, в точках окна
    place: Cell<(f32, f32)>,
}

/// Докуда должно дойти кольцо загрузки.
fn load_part(d: &Down) -> f32 {
    if d.done { 1.0 } else { d.progress.unwrap_or(0.0) as f32 }
}

/// Реакция на погоду за окном.
fn sky(code: i32, temp: f64) -> Option<Feel> {
    match code {
        95.. => Some(Feel::Thunder),
        _ if temp <= -10.0 => Some(Feel::Cold),
        _ if temp >= 30.0 => Some(Feel::Hot),
        _ => None,
    }
}

/// Батарея была и стала: процент и идёт ли зарядка.
fn power_news(was: (u8, bool), now: (u8, bool)) -> Option<Feel> {
    let low = |v: u8| [20, 10, 5].iter().filter(|l| v <= **l).count();
    if now.1 {
        (!was.1).then_some(Feel::Zap)
    } else {
        (low(now.0) > low(was.0)).then_some(Feel::Weak)
    }
}

/// Человек вернулся: сколько секунд его не было и сколько прошло сейчас.
fn welcome_back(was: f64, now: f64, hour: u16) -> Option<Feel> {
    if now > 2.0 || was < 600.0 {
        None
    } else if (5..11).contains(&hour) && was > 3.0 * 3600.0 {
        Some(Feel::Morning)
    } else {
        Some(Feel::Hello)
    }
}

/// Есть ли дорога в интернет — по таблице маршрутов, без единого запроса наружу.
fn online() -> bool {
    use windows::Win32::NetworkManagement::IpHelper::GetBestInterface;
    let mut i = 0;
    cfg!(test) || unsafe { GetBestInterface(u32::from_ne_bytes([8, 8, 8, 8]), &mut i) } == 0
}

/// Запущен ли Claude — тогда Клоди чаще садится за ноутбук.
static CLAUDE: AtomicBool = AtomicBool::new(false);

/// Цвет цифры нагрузки: до 60 % обычный, к 75 % — оранжевый, с 92 % — красный.
fn heat(v: u32) -> Rgba {
    const HOT: Rgba = theme::hex(0xFFB547, 1.0);
    const MAX: Rgba = theme::hex(0xFF4D4D, 1.0);
    let mix = |a: Rgba, b: Rgba, k: f32| (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k, 1.0);
    match v as f32 {
        v if v <= 60.0 => theme::FG,
        v if v <= 75.0 => mix(theme::FG, HOT, (v - 60.0) / 15.0),
        v => mix(HOT, MAX, ((v - 75.0) / 17.0).min(1.0)),
    }
}

/// Значок под заливку: у обычного (`ui::geo`) фигуры только контурные.
fn solid(g: &Gfx, d: &str) -> Result<ID2D1PathGeometry> {
    crate::svgpath::geometry(&g.factory, &crate::svgpath::parse(d), 1.0, 0.0, 0.0, true)
}

/// Повернуть рисунок вокруг точки; вернёт прежнее преобразование.
fn turn(g: &Gfx, deg: f32, cx: f32, cy: f32) -> Matrix3x2 {
    let mut old = Matrix3x2::default();
    let (s, c) = deg.to_radians().sin_cos();
    let m = Matrix3x2 {
        m11: c,
        m12: s,
        m21: -s,
        m22: c,
        m31: cx - cx * c + cy * s,
        m32: cy - cx * s - cy * c,
    };
    unsafe {
        g.ctx.GetTransform(&mut old);
        g.ctx.SetTransform(&(m * old));
    }
    old
}

fn look_for_claude() {
    let _ = std::thread::Builder::new()
        .name("claude-check".into())
        .spawn(|| CLAUDE.store(crate::running::process(&["claude.exe"]), Ordering::Relaxed));
}

fn text_of<'a>(s: &'a Settings, key: &str, or: &'a str) -> &'a str {
    s.rest.get(key).and_then(|v| v.as_str()).unwrap_or(or)
}

fn flag(s: &Settings, key: &str, or: bool) -> bool {
    s.rest.get(key).and_then(|v| v.as_bool()).unwrap_or(or)
}

fn clock_text(h: u16, m: u16, s: Option<u16>, h24: bool) -> String {
    let base = if h24 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{}:{m:02}", if h.is_multiple_of(12) { 12 } else { h % 12 })
    };
    match s {
        Some(s) => format!("{base}:{s:02}"),
        None => base,
    }
}

/// Шесть полосок = шесть частей спектра, от басов к высоким. Среднее всё сглаживало: берём и самый громкий
/// звук части, а отличие от соседей усиливаем — полоски не ходят одной стенкой.
fn six(b: &[f32; BANDS]) -> [f32; 6] {
    let v: [f32; 6] = std::array::from_fn(|i| {
        let part = &b[i * BANDS / 6..(i + 1) * BANDS / 6];
        let top = part.iter().copied().fold(0.0, f32::max);
        0.55 * top + 0.45 * part.iter().sum::<f32>() / part.len() as f32
    });
    let mid = v.iter().sum::<f32>() / 6.0;
    v.map(|x| if x <= 0.0 { 0.0 } else { (x + (x - mid) * 0.55).clamp(0.0, 1.0) })
}

impl Pill {
    pub fn new(g: &Gfx) -> Result<Self> {
        let line = |size, w, a| ui::one_line(g, size, w, a);
        let (semi, lead, trail) = (DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING);
        let mut p = Self {
            dwrite: g.dwrite.clone(),
            f: Fonts {
                clock: line(13.0, semi, lead)?,
                small: line(13.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
                label: line(12.0, semi, lead)?,
                sub: line(11.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
                time: line(14.0, semi, trail)?,
                rec: line(10.0, DWRITE_FONT_WEIGHT_BOLD, lead)?,
                speed: line(11.0, semi, lead)?,
                percent: line(18.0, DWRITE_FONT_WEIGHT_LIGHT, trail)?,
            },
            ic: Icons {
                cross: ui::geo(g, crate::notesview::CLOSE)?,
                watch: ui::geo(g, WATCH)?,
                prev: ui::geo(g, PREV)?,
                next: ui::geo(g, NEXT)?,
                play: ui::geo(g, PLAY)?,
                play_solid: solid(g, PLAY)?,
                pause: ui::geo(g, PAUSE)?,
                rec: [
                    ui::geo(g, crate::recpick::SPEAKER)?,
                    ui::geo(g, crate::recpick::SPEAKER_OFF)?,
                    ui::geo(g, crate::recpick::MIC)?,
                    ui::geo(g, crate::recpick::MIC_OFF)?,
                ],
                bolt: solid(g, BOLT)?,
                folder: ui::geo(g, FOLDER)?,
                check: ui::geo(g, "M3 12.5l6 6L21 6.5")?,
                down: ui::geo(g, crate::DOWNLOAD)?,
                load: [ui::geo(g, CPU)?, ui::geo(g, GPU)?, ui::geo(g, RAM)?],
            },
            badges: Badges::new(g)?,
            clawd: Character::new(if cfg!(test) { 5 } else { unsafe { GetTickCount() as u64 } }),
            buddy: Buddy::Pixel,
            look: Look::Title,
            outfit: None,
            sunset: false,
            show_clock: true,
            seconds: false,
            h24: true,
            media_on: true,
            lyrics_on: true,
            pace: 0.11,
            max_fps: 60.0,
            hz: 60.0,
            clock: (String::new(), 0.0),
            battery: None,
            weather: None,
            weather_text: (String::new(), 0.0),
            info: Info::default(),
            cover: None,
            lines: None,
            timer: Clockwork::default(),
            done_until: None,
            rec: None,
            load: None,
            load_seen: Down::default(),
            load_art: None,
            load_speed_w: 0.0,
            load_p: Default::default(),
            load_done: 0.0,
            game: None,
            game_seen: Default::default(),
            ai_busy: false,
            listening: false,
            voice: 0.0,
            spectrum: Spectrum::new(),
            heard: Heard::SILENCE,
            bars: [3.0; 6],
            bar_v: [0.0; 6],
            row: Row::Idle,
            old: Row::Idle,
            row_t: 1.0,
            tock: TOCK,
            side: 0.0,
            idle_w: 0.0,
            slot: Slot::default(),
            old_slot: Slot::default(),
            slot_t: 1.0,
            hover: None,
            hover_at: Instant::now(),
            tip_on: false,
            tip_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            idle_secs: 0.0,
            hour: 12,
            date: (6, 1),
            polled: None,
            working_left: 0.0,
            next_work: 40.0,
            claude_check: 0.0,
            attention: 0.0,
            feels: None,
            next_sky: 45.0,
            loudness: None,
            net: None,
            net_at: None,
            net_odd: 0,
            blink_at: 4.0,
            t: 0.0,
            rnd: character::Rng::new(unsafe { GetTickCount() as u64 }),
            cursor: None,
            screen: (1920.0, 1080.0),
            place: Cell::new((0.0, 0.0)),
        };
        p.set_clock();
        p.idle_w = p.idle_content();
        Ok(p)
    }

    /// Настройки: те же поля `settings.json`, что у C#-версии.
    pub fn apply(&mut self, s: &Settings) {
        self.buddy = match text_of(s, "Character", "pixel") {
            "eyes" => Buddy::Eyes,
            "none" => Buddy::None,
            _ => Buddy::Pixel,
        };
        self.look = match text_of(s, "MusicPill", "title") {
            "bars" => Look::Bars,
            "mini" => Look::Mini,
            "lyrics" => Look::Lyrics,
            _ => Look::Title,
        };
        self.outfit = Outfit::parse(text_of(s, "BuddyOutfit", "auto"));
        self.sunset = text_of(s, "Theme", "dark") == "sunset";
        self.show_clock = flag(s, "ShowClock", true);
        self.seconds = flag(s, "ClockSeconds", false);
        self.h24 = flag(s, "Use24h", true);
        self.media_on = flag(s, "MediaEnabled", true);
        self.lyrics_on = flag(s, "LyricsEnabled", true);
        if !self.lyrics_on {
            self.lines = None;
        }
        self.max_fps = match s.rest.get("MaxFps").and_then(|v| v.as_f64()).unwrap_or(60.0) {
            v if v <= 0.0 => 240.0,
            v => v.clamp(20.0, 240.0),
        };
        self.set_clock();
    }

    pub fn set_media(&mut self, g: &Gfx, info: Info) {
        let same = match (&self.info.cover, &info.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        self.info = info;
        // музыка кончилась — обложка гаснет вместе с рядом, а не пропадает раньше
        if !same && (self.info.cover.is_some() || self.info.playing) {
            self.rebuild(g);
        }
    }

    /// Обложку — под текущую яркость белого (HDR).
    pub fn rebuild(&mut self, g: &Gfx) {
        self.cover = self.info.cover.as_ref().and_then(|c| brush_of(g, c).ok());
    }

    /// Снег за окном: сколько осадков, мм/ч.
    pub fn snow_outside(&self) -> Option<f64> {
        let d = self.weather.as_ref()?;
        matches!(d.code, 71..=77 | 85 | 86).then_some(d.precip)
    }

    pub fn set_weather(&mut self, d: Option<Arc<weather::Data>>) {
        let text = d.as_ref().map_or(String::new(), |d| format!("{}°", weather::deg(d.temp)));
        self.weather_text = (text.clone(), self.measure(&text, &self.f.small));
        self.weather = d;
    }

    /// Строки песни; ищет и помнит их «Главная».
    pub fn set_lines(&mut self, lines: Option<Lines>) {
        let lines = lines.filter(|l| self.lyrics_on && !l.is_empty());
        if let Some(l) = lines.as_ref().filter(|l| self.lines.as_ref().is_none_or(|o| !std::sync::Arc::ptr_eq(o, l))) {
            self.pace = crate::lyrics::pace(l);
        }
        self.lines = lines;
    }

    pub fn wants_lines(&self) -> bool {
        self.lyrics_on && self.look == Look::Lyrics && self.music()
    }

    /// Пришло уведомление: как плашка уйдёт, Клоди ещё немного потрясётся.
    pub fn noticed(&mut self) {
        self.attention = 1.6;
    }

    /// Случилось что-то заметное: Клоди отзовётся, как только чёлка будет на виду.
    pub fn feel(&mut self, f: Feel) {
        if self.buddy == Buddy::Pixel {
            self.feels = Some((f, Instant::now()));
        }
    }

    /// Громкость поменяли: у краёв шкалы Клоди отзывается, посередине молчит.
    pub fn volume(&mut self, v: f32) {
        let was = self.loudness.replace(v);
        match was {
            _ if v < 0.005 && was.is_none_or(|w| w >= 0.005) => self.feel(Feel::Hush),
            _ if v >= 0.9 && was.is_none_or(|w| w < 0.9) => self.feel(Feel::Loud),
            // передумали, пока плашка ещё висела
            _ if (0.005..0.9).contains(&v) => self.feels = self.feels.filter(|f| !matches!(f.0, Feel::Hush | Feel::Loud)),
            _ => {}
        }
    }

    /// Дождалась ли реакция своего часа. Занятого, спящего и встревоженного Клоди не отвлекаем.
    fn react(&mut self, dt: f64) {
        self.feels = self.feels.filter(|(_, at)| at.elapsed().as_secs() < 15);
        let mood = self.mood();
        if matches!(mood, Mood::Thinking | Mood::Listening | Mood::Attention | Mood::Sleep) || self.timer.warn() || self.done_until.is_some() {
            return;
        }
        if let Some((f, _)) = self.feels.take() {
            self.clawd.feel(f);
            return;
        }
        // погода за окном напоминает о себе раз в пару минут
        if mood == Mood::Idle && self.row == Row::Idle {
            self.next_sky -= dt;
            if self.next_sky <= 0.0 {
                self.next_sky = 90.0 + self.rnd.f() * 120.0;
                if let Some(f) = self.weather.as_ref().and_then(|w| sky(w.code, w.temp)) {
                    self.clawd.feel(f);
                }
            }
        }
    }

    /// Раз в пару секунд: есть ли сеть. Одиночный провал не считается.
    fn check_net(&mut self) {
        if self.net_at.is_some_and(|t| t.elapsed().as_secs() < 2) {
            return;
        }
        self.net_at = Some(Instant::now());
        let on = online();
        let Some(was) = self.net else {
            self.net = Some(on);
            return;
        };
        self.net_odd = if on == was { 0 } else { self.net_odd + 1 };
        if self.net_odd >= 2 {
            (self.net, self.net_odd) = (Some(on), 0);
            self.feel(if on { Feel::Online } else { Feel::Lost });
        }
    }

    /// Снимок готов, файл лёг на полку.
    pub fn cheer(&mut self) {
        self.clawd.cheer();
    }

    fn measure(&self, s: &str, f: &IDWriteTextFormat) -> f32 {
        lay(&self.dwrite, s, f).map_or(0.0, |l| l.1)
    }

    fn set_clock(&mut self) -> bool {
        let t = unsafe { GetLocalTime() };
        (self.hour, self.date) = (t.wHour, (t.wMonth, t.wDay));
        let s = clock_text(t.wHour, t.wMinute, self.seconds.then_some(t.wSecond), self.h24);
        self.put_clock(s)
    }

    fn put_clock(&mut self, s: String) -> bool {
        if s == self.clock.0 {
            return false;
        }
        let w = self.measure(&s, &self.f.clock);
        self.clock = (s, w);
        true
    }

    /// Такт из главного цикла: часы, батарея, простой человека. `true` — содержимое сменилось.
    pub fn poll(&mut self, cursor: (f32, f32), screen: (f32, f32)) -> bool {
        (self.cursor, self.screen) = (Some(cursor), screen);
        if self.polled.is_some_and(|t| t.elapsed().as_millis() < 250) {
            return false;
        }
        self.polled = Some(Instant::now());
        let mut news = self.set_clock();
        unsafe {
            let mut l = LASTINPUTINFO {
                cbSize: size_of::<LASTINPUTINFO>() as u32,
                ..Default::default()
            };
            if GetLastInputInfo(&mut l).as_bool() {
                let was = std::mem::replace(&mut self.idle_secs, GetTickCount().wrapping_sub(l.dwTime) as f64 / 1000.0);
                if let Some(f) = welcome_back(was, self.idle_secs, self.hour) {
                    self.feel(f);
                }
            }
            let mut p = SYSTEM_POWER_STATUS::default();
            let ok = GetSystemPowerStatus(&mut p).is_ok();
            // 128 — батареи нет, 255 — неизвестно
            let has = ok && p.BatteryFlag & 128 == 0 && p.BatteryLifePercent <= 100;
            let now = has.then_some((p.BatteryLifePercent, p.ACLineStatus == 1));
            let old = self.battery.map(|b| (b.0, b.1));
            if now != old {
                if let Some(f) = old.zip(now).and_then(|(a, b)| power_news(a, b)) {
                    self.feel(f);
                }
                self.battery = now.map(|(v, c)| (v, c, self.measure(&battery_text(v), &self.f.small)));
                news = true;
            }
        }
        self.check_net();
        news
    }

    // ---------- что показывать ----------

    fn music(&self) -> bool {
        self.media_on && self.info.has_session && self.info.playing && !self.info.title.is_empty()
    }

    /// Своя запись важнее музыки, музыка — таймера, остальное время — часы.
    fn want_row(&self) -> Row {
        if self.rec.as_ref().is_some_and(|r| r.own) {
            Row::Idle
        } else if self.music() {
            Row::Music
        } else if self.timer.shown() {
            Row::Timer
        } else if self.load.is_some() {
            Row::Load
        } else if self.game.is_some() {
            Row::Game
        } else {
            Row::Idle
        }
    }

    /// Чёлка свободна: загрузку можно показать в ней.
    pub fn has_room(&self) -> bool {
        !matches!(self.want_row(), Row::Music | Row::Timer) && !self.rec.as_ref().is_some_and(|r| r.own)
    }

    /// Заряд и идёт ли зарядка; None — батареи нет.
    pub fn power(&self) -> Option<(u8, bool)> {
        self.battery.map(|b| (b.0, b.1))
    }

    pub fn load(&self) -> Option<&Down> {
        self.load.as_ref()
    }

    pub fn set_load(&mut self, g: &Gfx, d: Option<Down>) {
        if let Some(d) = &d {
            let (was, had) = (&self.load_seen, self.load.is_some());
            if !had || was.name != d.name || was.done && !d.done {
                self.load_p = Default::default();
            }
            if !d.done || !was.done || !had {
                self.load_done = 0.0;
            }
            let same = match (&was.art, &d.art) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same || self.load_art.is_none() {
                self.load_art = d.art.as_ref().and_then(|c| brush_of(g, c).ok());
            }
            self.load_speed_w = self.measure(&d.speed, &self.f.speed);
            self.load_seen = d.clone();
        }
        self.load = d;
    }

    /// Нагрузка, пока впереди игра. `true` — цифры сменились.
    pub fn set_game(&mut self, l: Option<sysctl::Load>) -> bool {
        // первый замер ещё не готов — не показываем нули
        let l = l.filter(|l| l.seq > 0);
        let news = l.map(|l| l.seq) != self.game.map(|l| l.seq);
        self.game_seen = l.unwrap_or(self.game_seen);
        self.game = l;
        news
    }

    pub fn timer_finished(&mut self) {
        self.done_until = Some(Instant::now() + Duration::from_millis(2500));
        self.clawd.cheer();
    }

    /// Сверить таймер. `true` — цифры сменились или мигают, нужен кадр.
    pub fn set_timer(&mut self, t: &Timer) -> bool {
        self.done_until = self.done_until.filter(|&d| Instant::now() < d);
        let now = Clockwork {
            secs: if t.active() { t.secs_up() } else { 0 },
            left: 0.0,
            active: t.active(),
            running: t.running(),
            paused: t.paused(),
            done: self.done_until.is_some(),
        };
        let was = std::mem::replace(
            &mut self.timer,
            Clockwork {
                left: t.left().as_secs_f32(),
                ..now
            },
        );
        if now.running && was.running && was.secs != now.secs {
            self.tock = 0.0;
        }
        Clockwork { left: 0.0, ..was } != now || now.warn()
    }

    /// Размер чёлки под содержимое (без «вытягивания» под курсором).
    pub fn size(&self) -> (f64, f64) {
        let buddy = if self.buddy == Buddy::Pixel { 42.0 } else { 0.0 };
        match self.want_row() {
            Row::Timer => (240.0 + buddy, H),
            // скорость, остаток времени и размер — в одну строку целиком
            Row::Load if !self.load_seen.done => (430.0 + buddy, 54.0),
            Row::Load => (360.0 + buddy, 54.0),
            Row::Game => {
                let rec = if self.rec.is_some() { 18.0 } else { 0.0 };
                let gpu = if self.game_seen.gpu.is_some() { 54.0 } else { 0.0 };
                (212.0 + buddy + gpu + rec, H)
            }
            Row::Music => {
                let (w, h) = match self.look {
                    Look::Bars => (170.0, H),
                    Look::Title => (340.0, 42.0),
                    Look::Mini => (440.0, 64.0),
                    Look::Lyrics => (if self.lines.is_some() { 440.0 } else { 340.0 }, 42.0),
                };
                let timer = if self.timer.shown() { 60.0 } else { 0.0 };
                let load = if self.load.is_some() { 54.0 } else { 0.0 };
                (w + buddy + timer + load, h)
            }
            Row::Idle => {
                let mut w = if self.weather.is_some() { 216.0 } else { 176.0 };
                w += if self.battery.is_some() { 52.0 } else { 0.0 };
                w += self.rec.as_ref().map_or(0.0, |r| r.w() as f64 + if r.own { 20.0 } else { 8.0 });
                w += match (self.show_clock, self.seconds) {
                    (false, _) => -50.0,
                    (true, true) => 24.0,
                    _ => 0.0,
                };
                // свои кнопки крупнее — чёлка чуть выше
                (w, if self.rec.as_ref().is_some_and(|r| r.own) { 38.0 } else { H })
            }
        }
    }

    /// Ширина ряда покоя.
    fn idle_content(&self) -> f32 {
        let mut w = match self.buddy {
            Buddy::Pixel => BUDDY + 4.0,
            Buddy::Eyes => 19.0,
            Buddy::None => -16.0,
        };
        if self.show_clock {
            w += 16.0 + self.clock.1;
        }
        if let Some((_, charging, tw)) = self.battery {
            w += 8.0 + tw + if charging { 12.0 } else { 0.0 };
        }
        if let Some(r) = &self.rec {
            w += 8.0 + r.w();
        }
        if self.weather.is_some() {
            w += 10.0 + 17.0 + 3.0 + self.weather_text.1;
        }
        w.max(0.0)
    }

    /// Левый край плашки записи в ряду покоя.
    fn rec_x(&self, x: f32, w: f32) -> f32 {
        let after = self.weather.as_ref().map_or(0.0, |_| 30.0 + self.weather_text.1);
        let own = self.rec.as_ref().map_or(0.0, |r| r.w());
        x + (w - self.idle_w) / 2.0 + self.idle_content() - after - own
    }

    fn mood(&self) -> Mood {
        let night = self.night();
        if self.ai_busy {
            Mood::Thinking
        } else if self.listening {
            Mood::Listening
        } else if self.attention > 0.0 {
            Mood::Attention
        } else if self.info.has_session && self.info.playing && self.media_on {
            Mood::Music
        } else if self.idle_secs > if night { 60.0 } else { 300.0 } {
            Mood::Sleep
        } else if self.working_left > 0.0 {
            Mood::Working
        } else if night {
            Mood::Drowsy
        } else {
            Mood::Idle
        }
    }

    /// Погода, время и наряд — для Клоди в чате.
    pub fn world(&self) -> Input {
        let code = self.weather.as_ref().map_or(0, |w| w.code);
        Input {
            outfit: self.wear(),
            holiday: character::holiday(self.date.0, self.date.1),
            night: self.night(),
            snowing: matches!(code, 71..=77 | 85 | 86),
            screen: self.screen,
            hour: self.hour,
            ..Default::default()
        }
    }

    /// Клоди в настройках включён.
    pub fn has_clawd(&self) -> bool {
        self.buddy == Buddy::Pixel
    }

    fn night(&self) -> bool {
        !(6..23).contains(&self.hour)
    }

    fn wear(&self) -> Outfit {
        let o = match (self.outfit, &self.weather) {
            (Some(o), _) => return o,
            (None, Some(d)) => Outfit::for_weather(d.code, d.temp),
            (None, None) => Outfit::None,
        };
        if self.sunset && matches!(o, Outfit::None | Outfit::Sunny | Outfit::Summer) {
            Outfit::Tropic
        } else {
            o
        }
    }

    // ---------- движение ----------

    /// Спектр нужен, пока чёлка на виду и играет музыка.
    pub fn listen(&mut self, seen: bool) {
        let on = seen && self.music() && !cfg!(test);
        self.spectrum.want(on);
    }

    pub fn step(&mut self, dt: f64) {
        let dt = dt.clamp(0.0, 0.5);
        self.t += dt;
        let d = dt as f32;
        self.heard = self.listened();

        let row = self.want_row();
        if row != self.row {
            (self.old, self.row, self.row_t) = (self.row, row, 0.0);
        }
        self.row_t = (self.row_t + d / 0.32).min(1.0);
        self.tock = (self.tock + d).min(TOCK);
        let side = (row != Row::Idle) as u8 as f32;
        toward(&mut self.side, side, 11.0, d);
        let w = self.idle_content();
        toward(&mut self.idle_w, w, 12.0, d);

        // Клоди за работой: раз в несколько минут достаёт ноутбук; чаще — когда запущен Claude
        self.attention = (self.attention - dt).max(0.0);
        self.working_left = (self.working_left - dt).max(0.0);
        if self.row == Row::Idle && self.buddy == Buddy::Pixel && self.idle_secs < 240.0 {
            self.claude_check -= dt;
            if self.claude_check <= 0.0 && !cfg!(test) {
                self.claude_check = 15.0;
                look_for_claude();
            }
            self.next_work -= dt;
            if self.next_work <= 0.0 {
                let busy = CLAUDE.load(Ordering::Relaxed);
                self.working_left = if busy { 45.0 } else { 25.0 };
                let pause = if busy { 30.0 + self.rnd.f() * 60.0 } else { 120.0 + self.rnd.f() * 180.0 };
                self.next_work = self.working_left + pause;
            }
        }
        if self.t > self.blink_at + 0.18 {
            self.blink_at = self.t + 3.0 + self.rnd.f() * 5.0;
        }

        let code = self.weather.as_ref().map_or(0, |w| w.code);
        let (cx, cy) = self.place.get();
        let since = self.heard.since_beat();
        let input = Input {
            mood: self.mood(),
            outfit: self.wear(),
            holiday: character::holiday(self.date.0, self.date.1),
            night: self.night(),
            snowing: matches!(code, 71..=77 | 85 | 86),
            beat: ((-since * 7.0).exp() * 0.5).max(self.heard.energy * 0.6) as f32,
            bpm: self.heard.bpm,
            energy: self.heard.energy,
            since_beat: since,
            voice: self.voice,
            cursor: self.cursor.map(|(x, y)| (x - cx, y - cy)),
            screen: self.screen,
            hour: self.hour,
            clock: self.timer.running.then_some(self.timer.left),
            signs: None,
        };
        self.react(dt);
        self.clawd.step(dt, &input);
        self.words(d);
    }

    #[cfg(not(test))]
    fn listened(&self) -> Heard {
        self.spectrum.heard()
    }

    /// В тестах звука нет — остаётся то, что подставили через `pretend`.
    #[cfg(test)]
    fn listened(&self) -> Heard {
        if self.heard.bpm > 0.0 { self.heard } else { self.spectrum.heard() }
    }

    #[cfg(test)]
    pub fn pretend(&mut self, h: Heard) {
        self.heard = h;
    }

    /// Что слышно сейчас — для фона плеера, пока чёлка раскрыта.
    pub fn ear(&self) -> Heard {
        self.listened()
    }

    /// Полоски и строка песни идут к своим местам.
    fn words(&mut self, d: f32) {
        let level = if self.music() { six(&self.heard.bands) } else { [0.0; 6] };
        for ((b, v), l) in self.bars.iter_mut().zip(&mut self.bar_v).zip(level) {
            let to = 3.0 + l * 15.0;
            if to >= *b {
                *v = 0.0;
                *b += (to - *b) * (1.0 - 0.35f32.powf(d * 30.0));
            } else {
                // вниз падает с разгоном, как настоящий индикатор: верхушка успевает задержаться
                *v = (*v + 150.0 * d).min(70.0);
                *b = (*b - *v * d).max(to);
            }
        }
        if let Some(l) = &self.load {
            self.load_p.step(load_part(l), d);
            if l.done {
                self.load_done = (self.load_done + d / 0.65).min(1.0);
            }
        }
        if !self.music() {
            return; // строка гаснет вместе с рядом такой, какой была
        }
        let new = self.now_text();
        if !new.same(&self.slot) {
            let first = self.slot.text.is_empty() && self.slot.line.is_none();
            self.old_slot = std::mem::replace(&mut self.slot, new);
            self.slot_t = if first { 1.0 } else { 0.0 };
        }
        self.slot_t = (self.slot_t + d / 0.34).min(1.0);
        // строка длиннее места — едет за поющимся словом
        let view = self.view_w();
        let pos = self.info.sung_pos();
        if let Some(Some((lay, w))) = self.slot.laid.get()
            && self.slot.line.is_some()
        {
            let to = (self.slot.reach(lay, *w, pos) + 28.0 - view).clamp(0.0, (w - view).max(0.0));
            toward(&mut self.slot.scroll, to, 5.0, d);
        }
    }

    /// Ширина середины: между обложкой и правым краем.
    fn view_w(&self) -> f32 {
        let (l, r) = self.middle(0.0, self.size().0 as f32);
        (r - l).max(0.0)
    }

    fn now_text(&self) -> Slot {
        let i = &self.info;
        if self.look == Look::Lyrics
            && let Some(lines) = &self.lines
        {
            let pos = i.sung_pos();
            if let Some(n) = lines.iter().rposition(|l| l.at <= pos) {
                return Slot {
                    text: lines[n].text.trim().to_string(),
                    line: Some(n),
                    at: lines[n].at,
                    end: lines.get(n + 1).map_or(i.dur, |l| l.at),
                    times: lines[n].times(lines.get(n + 1).map(|l| l.at), self.pace),
                    ..Default::default()
                };
            }
        }
        let text = if i.artist.is_empty() || self.look == Look::Mini {
            i.title.clone()
        } else {
            format!("{} — {}", i.title, i.artist)
        };
        Slot { text, ..Default::default() }
    }

    /// Через сколько секунд после прошлого кадра нужен следующий; None — всё стоит.
    pub fn wait(&self) -> Option<f64> {
        let max = self.max_fps;
        let mut fps: f64 = 0.0;
        if self.row_t < 1.0 || self.slot_t < 1.0 || (self.row != Row::Idle) as u8 as f32 != self.side || self.idle_w != self.idle_content() {
            fps = max;
        }
        if self.buddy == Buddy::Pixel {
            let mut c = self.clawd.fps(max);
            if self.idle_secs > 900.0 && !self.music() {
                c = c.min(8.0); // давно никого нет
            }
            fps = fps.max(c);
            if self.clawd.falling() && self.row == Row::Idle {
                fps = fps.max(20.0);
            }
        }
        // мигает лампочка записи
        if matches!(self.row, Row::Idle | Row::Game) && self.rec.as_ref().is_some_and(|r| !r.paused) {
            fps = fps.max(max.min(20.0));
        }
        // между тиками стрелка стоит — кадры не нужны
        if self.row == Row::Timer && self.tock < TOCK {
            fps = max;
        }
        if self.row == Row::Music {
            let alive = self.bars.iter().any(|&b| b > 3.05) || self.heard.bands.iter().any(|&b| b > 0.01);
            fps = fps.max(if alive || self.slot.line.is_some() { max } else { 4.0 });
        }
        if let (Row::Load, Some(l)) = (self.row, &self.load) {
            let moves = l.progress.is_none() || self.load_p.moving(load_part(l)) || l.done && self.load_done < 1.0;
            fps = fps.max(if moves {
                max
            } else if l.done {
                0.0
            } else {
                max.min(60.0) // «дышит» стрелка
            });
        }
        if self.buddy == Buddy::Eyes && self.row == Row::Idle && self.t >= self.blink_at {
            fps = max;
        }
        if fps > 0.0 {
            return Some(self.even(fps));
        }
        (self.buddy == Buddy::Eyes && self.row == Row::Idle).then(|| (self.blink_at - self.t).max(0.05))
    }

    /// Секунд между кадрами при `fps` кадрах в секунду, но не чаще настройки. Кадр держится целое число
    /// обновлений экрана — движение ровное и на 144 Гц.
    pub fn even(&self, fps: f64) -> f64 {
        let n = (self.hz / fps.min(self.max_fps).max(1.0)).round().max(1.0);
        n / self.hz
    }

    // ---------- место ----------

    /// Левый край места Клоди, если остров стоит в (x, …, w).
    fn buddy_x(&self, x: f32, w: f32) -> f32 {
        let idle = x + (w - self.idle_w) / 2.0;
        idle + (x + PAD - 4.0 - idle) * self.side
    }

    fn cover_side(&self) -> f32 {
        if self.look == Look::Mini { 44.0 } else { 22.0 }
    }

    /// Где середина чёлки под музыку: слева обложка, справа полоски и кнопки.
    fn middle(&self, x: f32, w: f32) -> (f32, f32) {
        let l = self.cover_x(x) + self.cover_side() + 10.0;
        (l, self.buttons_r(x, w) - if self.look == Look::Mini { 96.0 } else { 0.0 } - 10.0)
    }

    fn cover_x(&self, x: f32) -> f32 {
        if self.buddy == Buddy::Pixel { x + PAD - 4.0 + BUDDY + 6.0 } else { x + PAD }
    }

    /// Правый край кнопок мини-плеера: дальше — таймер, загрузка и полоски.
    fn buttons_r(&self, x: f32, w: f32) -> f32 {
        let mut r = x + w - PAD - BARS_W;
        if self.timer.shown() {
            r -= 60.0;
        }
        if self.load.is_some() {
            r -= 54.0;
        }
        r - if self.look == Look::Mini { 10.0 } else { 0.0 }
    }

    /// Середины кнопок мини-плеера.
    fn buttons(&self, x: f32, w: f32) -> [(PillHit, f32); 3] {
        let r = self.buttons_r(x, w);
        [(PillHit::Prev, r - 81.0), (PillHit::Play, r - 48.0), (PillHit::Next, r - 15.0)]
    }

    /// Что под курсором: `(px, py)` и остров `(x, y, w, h)` — в точках окна.
    pub fn hit(&self, px: f32, py: f32, x: f32, y: f32, w: f32, h: f32) -> Option<PillHit> {
        let cy = y + h / 2.0;
        if self.row == Row::Music && self.look == Look::Mini {
            for (b, cx) in self.buttons(x, w) {
                if (px - cx).abs() <= 16.0 && (py - cy).abs() <= 18.0 {
                    return Some(b);
                }
            }
        }
        if let (Row::Idle, Some(r)) = (self.row, &self.rec) {
            let l = px - self.rec_x(x, w);
            if let Some(b) = r.buttons().iter().find(|b| (b.1..b.1 + REC_BTN).contains(&l)) {
                return Some(b.0);
            }
        }
        if self.row == Row::Load
            && self.load.as_ref().is_some_and(|d| d.done && d.folder.is_some())
            && (px - (x + w - PAD - 16.0)).abs() <= 18.0
            && (py - cy).abs() <= 18.0
        {
            return Some(PillHit::Folder);
        }
        if self.row == Row::Timer && self.timer.active {
            let l = x + w - PAD - self.time_w() - 6.0 - 24.0;
            if (l..l + 24.0).contains(&px) {
                return Some(PillHit::Cancel);
            }
        }
        if self.buddy == Buddy::Pixel {
            let bx = self.buddy_x(x, w);
            if (bx..bx + BUDDY).contains(&px) && (py - cy).abs() <= 17.0 {
                return Some(PillHit::Clawd);
            }
        }
        (self.row == Row::Timer).then_some(PillHit::Timer)
    }

    pub fn set_hover(&mut self, h: Option<PillHit>) {
        (self.hover, self.hover_at, self.tip_on) = (h, Instant::now(), false);
    }

    /// Пора ли показать подсказку. `true` — перерисовать.
    pub fn tip_tick(&mut self) -> bool {
        let show = !self.tip_on && self.tip().is_some() && self.hover_at.elapsed().as_millis() >= 500;
        self.tip_on |= show;
        show
    }

    fn tip(&self) -> Option<&'static str> {
        let r = self.rec.as_ref();
        Some(match self.hover? {
            PillHit::Cancel => "Отменить таймер",
            PillHit::Timer => "Правый клик — отменить · средний — пауза или продолжить",
            PillHit::Prev => "Предыдущий",
            PillHit::Play => "Пауза / играть",
            PillHit::Next => "Следующий",
            PillHit::RecSys if r?.sys => "Не писать звук компьютера",
            PillHit::RecSys => "Писать звук компьютера",
            PillHit::RecMic if r?.mic => "Не писать микрофон",
            PillHit::RecMic => "Писать микрофон",
            PillHit::RecPause => "Пауза",
            PillHit::RecResume => "Продолжить запись",
            PillHit::RecStop => "Закончить запись и сохранить",
            PillHit::Folder => "Открыть папку",
            PillHit::Clawd => return None,
        })
    }

    /// Подсказка под чёлкой: `cx` — её середина, `b` — нижний край.
    pub fn tip_shown(&self) -> bool {
        self.tip_on && self.tip().is_some()
    }

    pub fn draw_tip(&self, g: &Gfx, k: &Kit, cx: f32, b: f32, alpha: f32) {
        let Some(s) = self.tip().filter(|_| self.tip_on) else { return };
        let w = self.measure(s, &self.tip_fmt).ceil() + 22.0;
        let (l, t) = ((cx - w / 2.0).round(), b + 8.0);
        k.fill_round(g, l, t, w, 30.0, 10.0, theme::CHIP_BG, alpha);
        k.stroke_round(g, l, t, w, 30.0, 10.0, theme::CARD_BORDER, alpha);
        k.text(g, s, &self.tip_fmt, crate::gfx::rect(l + 11.0, t, l + w - 9.0, t + 30.0), theme::FG, alpha);
    }

    // ---------- рисунок ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, wv: &WeatherView, x: f32, y: f32, w: f32, h: f32, alpha: f32) {
        if alpha <= 0.01 {
            return;
        }
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(x, y, x + w, y + h), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let t = both(self.row_t);
        let new = if self.row_t < 1.0 { both(((self.row_t - 0.4) / 0.6).max(0.0)) } else { 1.0 };
        if self.row_t < 1.0 {
            // прежний ряд гаснет целиком, и только потом проступает новый: тексты не накладываются
            let a = 1.0 - both((self.row_t / 0.45).min(1.0));
            self.draw_row(g, k, wv, self.old, x, y - 5.0 * t, w, h, alpha * a);
        }
        self.draw_row(g, k, wv, self.row, x, y + 6.0 * (1.0 - t), w, h, alpha * new);
        if self.buddy == Buddy::Pixel {
            self.draw_clawd(g, k, self.buddy_x(x, w), y + h / 2.0 + FLOOR, alpha);
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    fn draw_row(&self, g: &Gfx, k: &Kit, wv: &WeatherView, row: Row, x: f32, y: f32, w: f32, h: f32, a: f32) {
        if a <= 0.01 {
            return;
        }
        match row {
            Row::Idle => self.draw_idle(g, k, wv, x, y, w, h, a),
            Row::Music => self.draw_music(g, k, x, y, w, h, a),
            Row::Timer => self.draw_timer(g, k, x, y, w, h, a),
            Row::Load => self.draw_load(g, k, x, y, w, h, a),
            Row::Game => self.draw_game(g, k, x, y, w, h, a),
        }
    }

    fn draw_idle(&self, g: &Gfx, k: &Kit, wv: &WeatherView, x: f32, y: f32, w: f32, h: f32, a: f32) {
        let mut l = x + (w - self.idle_w) / 2.0;
        let cy = y + h / 2.0;
        let put = |s: &str, f: &IDWriteTextFormat, l: f32, w: f32, c: Rgba| k.text(g, s, f, gfx::rect(l, y, l + w + 4.0, y + h), c, a);
        match self.buddy {
            Buddy::Pixel => l += BUDDY + 4.0,
            Buddy::Eyes => {
                // моргают: 14 → 2 → 14 за 0,18 с
                let b = ((self.t - self.blink_at) / 0.09).clamp(0.0, 2.0) as f32;
                let eh = 14.0 - 12.0 * (1.0 - (b - 1.0).abs());
                for ex in [0.0, 12.0] {
                    k.fill_round(g, l + ex, cy - eh / 2.0, 7.0, eh, 3.5f32.min(eh / 2.0), theme::FG, a);
                }
                l += 19.0;
            }
            Buddy::None => l -= 16.0,
        }
        if self.show_clock {
            put(&self.clock.0, &self.f.clock, l + 16.0, self.clock.1, theme::FG);
            l += 16.0 + self.clock.1;
        }
        if let Some((v, charging, tw)) = self.battery {
            l += 8.0;
            if charging {
                unsafe {
                    let m = Matrix3x2 {
                        m11: 0.55,
                        m12: 0.0,
                        m21: 0.0,
                        m22: 0.55,
                        m31: l - 2.5,
                        m32: cy - 6.6,
                    };
                    let mut old = Matrix3x2::default();
                    g.ctx.GetTransform(&mut old);
                    g.ctx.SetTransform(&(m * old));
                    g.ctx.FillGeometry(&self.ic.bolt, k.color(g, CHARGE, a), None);
                    g.ctx.SetTransform(&old);
                }
                l += 12.0;
            }
            put(&battery_text(v), &self.f.small, l, tw, if v <= 20 && !charging { WARN } else { SOFT });
            l += tw;
        }
        if let Some(r) = &self.rec {
            l += 8.0;
            self.draw_rec(g, k, r, l, y, h, a);
            l += r.w();
        }
        if let Some(d) = &self.weather {
            l += 10.0;
            wv.glyph(g, k, weather::kind_for(d.code, d.is_day, d.temp, d.wind), l, cy - 8.5, 17.0, a);
            put(&self.weather_text.0, &self.f.small, l + 20.0, self.weather_text.1, SOFT);
        }
    }

    /// Лампочка записи мигает раз в секунду с небольшим; на паузе горит ровно.
    fn lamp(&self) -> f32 {
        if self.rec.as_ref().is_some_and(|r| r.paused) {
            return 1.0;
        }
        let p = (1.0 + (self.t as f32 * std::f32::consts::TAU / LAMP).cos()) / 2.0;
        0.12 + 0.88 * p * p * (3.0 - 2.0 * p)
    }

    fn draw_rec(&self, g: &Gfx, k: &Kit, r: &RecChip, l: f32, y: f32, h: f32, a: f32) {
        let cy = y + h / 2.0;
        let put = |x: f32, w: f32, c| k.text(g, &r.text, &self.f.rec, gfx::rect(x, y, x + w, y + h), c, a);
        if !r.own || r.saving {
            let (half, c) = if r.own { (15.0, SOFT) } else { (9.0, DANGER) };
            k.fill_round(
                g,
                l,
                cy - half,
                r.w(),
                half * 2.0,
                half.min(12.0),
                if r.own { theme::CHIP_BG } else { DANGER_BG },
                a,
            );
            k.circle(g, l + 10.0, cy, 3.0, c, a * self.lamp());
            put(l + 17.0, r.w() - 15.0, c);
            return;
        }
        k.fill_round(g, l, cy - 15.0, r.w(), 30.0, 15.0, if r.paused { theme::CHIP_BG } else { DANGER_BG }, a);
        let (tx, c) = (l + 2.0 + REC_BTN * 2.0, if r.paused { WARN } else { DANGER });
        k.circle(g, tx + 8.0, cy, 3.5, c, a * self.lamp());
        put(tx + 16.0, 42.0, c);
        for (b, x) in r.buttons() {
            let (cx, on) = (l + x + REC_BTN / 2.0, if b == PillHit::RecSys { r.sys } else { r.mic });
            match b {
                PillHit::RecSys | PillHit::RecMic => {
                    let i = if b == PillHit::RecSys { 0 } else { 2 } + !on as usize;
                    // как на панели записи: зелёный — пишется, красный — выключен
                    k.icon(g, &self.ic.rec[i], cx - 7.5, cy - 7.5, 15.0, 1.9, if on { CHARGE } else { DANGER }, a);
                }
                PillHit::RecResume => unsafe {
                    let m = Matrix3x2 {
                        m11: 0.62,
                        m12: 0.0,
                        m21: 0.0,
                        m22: 0.62,
                        m31: cx - 7.7,
                        m32: cy - 7.44,
                    };
                    let mut old = Matrix3x2::default();
                    g.ctx.GetTransform(&mut old);
                    g.ctx.SetTransform(&(m * old));
                    g.ctx.FillGeometry(&self.ic.play_solid, k.color(g, CHARGE, a), None);
                    g.ctx.SetTransform(&old);
                },
                PillHit::RecPause => {
                    for dx in [-4.5, 1.5] {
                        k.fill_round(g, cx + dx, cy - 5.0, 3.0, 10.0, 1.2, SOFT, a);
                    }
                }
                _ => k.fill_round(g, cx - 5.0, cy - 5.0, 10.0, 10.0, 2.5, DANGER, a),
            }
        }
    }

    fn draw_load(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, h: f32, a: f32) {
        let d = &self.load_seen;
        let cy = y + h / 2.0;
        let l = if self.buddy == Buddy::Pixel { self.cover_x(x) } else { x + PAD - 6.0 };
        let cx = l + 19.0;
        let done = both(self.load_done);
        // кольцо: доля, а без размера — бегущая дуга; в конце зеленеет
        let mix = |a: f32, b: f32| a + (b - a) * done;
        let c = (mix(theme::FG.0, CHARGE.0), mix(theme::FG.1, CHARGE.1), mix(theme::FG.2, CHARGE.2), 1.0);
        let old = turn(g, if d.progress.is_none() { self.t as f32 * 300.0 % 360.0 } else { 0.0 }, cx, cy);
        let part = if d.done || d.progress.is_some() { self.load_p.at.max(0.01) } else { 0.28 };
        k.ring(g, cx, cy, 17.75, 2.5, part, theme::CHIP_BG, c, a);
        unsafe { g.ctx.SetTransform(&old) };
        k.circle(g, cx, cy, 14.5, DARK, a);
        if let Some((b, br)) = &self.load_art {
            unsafe {
                let s = b.GetSize();
                let z = 29.0 / s.width.min(s.height).max(1.0);
                br.SetTransform(&Matrix3x2 {
                    m11: z,
                    m12: 0.0,
                    m21: 0.0,
                    m22: z,
                    m31: cx - s.width * z / 2.0,
                    m32: cy - s.height * z / 2.0,
                });
                br.SetOpacity(a);
                let e = D2D1_ELLIPSE {
                    point: gfx::pt(cx, cy),
                    radiusX: 14.5,
                    radiusY: 14.5,
                };
                g.ctx.FillEllipse(&e, br);
            }
        } else if d.steam() || !d.name.contains('.') {
            k.icon(g, &self.ic.down, cx - 7.5, cy - 7.5, 15.0, 1.8, theme::FG, a);
        } else {
            self.badges.draw(g, k, &d.name, cx - 10.0, cy - 10.0, 20.0, a);
        }

        let right = x + w - PAD;
        let l = l + 48.0;
        let text_r = right - if d.done { 72.0 } else { 54.0 };
        k.text(g, &d.name, &self.f.clock, gfx::rect(l, cy - 18.0, text_r, cy), theme::FG, a);
        let mut sx = l;
        if !d.speed.is_empty() && !d.done {
            // стрелка «дышит», пока качается
            let breath = 0.675 + 0.325 * (self.t as f32 * 3.9).cos();
            k.icon(g, &self.ic.down, sx, cy + 3.0, 11.0, 1.6, theme::FG, a * breath);
            sx += 15.0;
            k.text(
                g,
                &d.speed,
                &self.f.speed,
                gfx::rect(sx, cy, sx + self.load_speed_w + 4.0, cy + 17.0),
                theme::FG,
                a,
            );
            sx += self.load_speed_w + 4.0;
        }
        k.text(g, &d.sub(), &self.f.sub, gfx::rect(sx, cy, text_r, cy + 17.0), theme::MUTED, a);

        if !d.done {
            if let Some(p) = d.progress {
                let s = format!("{}\u{a0}%", (p * 100.0) as u32);
                k.text(g, &s, &self.f.percent, gfx::rect(right - 54.0, y, right, y + h), theme::FG, a);
            }
            return;
        }
        let slide = 16.0 * (1.0 - done);
        let cx = if d.folder.is_some() { right - 32.0 - 6.0 - 10.0 } else { right - 10.0 };
        k.icon(g, &self.ic.check, cx - 10.0, cy - 10.0, 20.0, 2.4, CHARGE, a * done);
        if d.folder.is_some() {
            let cx = right - 16.0 + slide;
            k.circle(g, cx, cy, 16.0, theme::FG, a * done);
            k.icon(g, &self.ic.folder, cx - 8.0, cy - 8.0, 16.0, 1.8, theme::BG, a * done);
        }
    }

    /// Игра впереди: «процессор 32% · видеокарта 18% · память 61% · ↓ 2,6М».
    fn draw_game(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, h: f32, a: f32) {
        let s = &self.game_seen;
        let cy = y + h / 2.0;
        let mut l = if self.buddy == Buddy::Pixel { self.cover_x(x) + 4.0 } else { x + PAD + 2.0 };
        if self.rec.is_some() {
            let c = if self.rec.as_ref().is_some_and(|r| r.paused) { WARN } else { DANGER };
            k.circle(g, l + 4.0, cy, 4.0, c, a * self.lamp());
            l += 18.0;
        }
        // без пробела: место под цифру узкое
        let pc = |v: u32| (format!("{v}%"), heat(v));
        let mut cells = vec![(&self.ic.load[0], pc(s.cpu))];
        cells.extend(s.gpu.map(|v| (&self.ic.load[1], pc(v))));
        cells.push((&self.ic.load[2], pc(s.ram)));
        cells.push((&self.ic.down, (sysctl::speed_short(s.down), theme::FG)));
        // место под каждую цифру постоянное: чёлка не дрожит
        let step = (x + w - PAD - l + 8.0) / cells.len() as f32;
        for (i, (icon, (t, c))) in cells.iter().enumerate() {
            let l = l + i as f32 * step;
            k.icon(g, icon, l - 1.0, cy - 7.5, 15.0, 1.2, SOFT, a);
            k.text(g, t, &self.f.label, gfx::rect(l + 17.0, y, l + step + 4.0, y + h), *c, a);
        }
    }

    fn draw_timer(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, h: f32, a: f32) {
        let t = &self.timer;
        let l = if self.buddy == Buddy::Pixel { self.cover_x(x) + 2.0 } else { x + PAD };
        let c = if t.warn() { WARN } else { theme::MUTED };
        self.draw_watch(g, k, l - 1.0, y + (h - WATCH_SIZE) / 2.0 - 1.0, c, a);
        let l = l + WATCH_SIZE + 5.0;
        k.text(g, "Таймер", &self.f.label, gfx::rect(l, y, x + w * 0.62, y + h), theme::MUTED, a);
        let right = x + w - PAD;
        let (text, color) = if t.done {
            ("Готово".to_string(), theme::accent())
        } else if t.paused {
            (format!("❚❚ {}", timer::format(t.secs)), theme::MUTED)
        } else {
            (timer::format(t.secs), if t.warn() { WARN } else { theme::accent() })
        };
        k.text(
            g,
            &text,
            &self.f.time,
            gfx::rect(right - TIME_W, y, right, y + h),
            color,
            a * self.timer_blink(),
        );
        if t.active {
            let l = right - self.time_w() - 6.0 - 24.0;
            if self.hover == Some(PillHit::Cancel) {
                k.fill_round(g, l, y + h / 2.0 - 12.0, 24.0, 24.0, 8.0, HOVER, a);
            }
            k.icon(g, &self.ic.cross, l + 6.5, y + (h - 11.0) / 2.0, 11.0, 1.75, theme::MUTED, a);
        }
    }

    /// Место под цифры: крестик стоит рядом с ними, а не поодаль.
    fn time_w(&self) -> f32 {
        if self.timer.secs < 3600 && !self.timer.paused { 46.0 } else { TIME_W }
    }

    /// Секундомер: стрелка перескакивает раз в секунду с отскоком, в последние десять он ещё и вздрагивает.
    fn draw_watch(&self, g: &Gfx, k: &Kit, x: f32, y: f32, c: Rgba, a: f32) {
        let t = &self.timer;
        let p = (self.tock / TOCK).min(1.0);
        let turn = std::f32::consts::TAU / 12.0;
        // время убывает — стрелка идёт вперёд
        let hand = -turn * (t.secs % 12) as f32 - turn * (1.0 - crate::motion::back(p));
        let shake = if t.warn() || t.done {
            0.24 * (p * std::f32::consts::TAU * 2.0).sin() * (1.0 - p)
        } else {
            0.0
        };
        let s = WATCH_SIZE / 24.0;
        let (cx, cy) = (x + 12.0 * s, y + 14.0 * s);
        crate::motion::placed(g, 1.0, shake, (cx, cy), (0.0, 0.0), || {
            k.icon(g, &self.ic.watch, x, y, WATCH_SIZE, 1.5, c, a);
            let to = (cx + 3.0 * hand.sin(), cy - 3.0 * hand.cos());
            k.line(g, (cx, cy), to, 1.5, c, a);
        });
    }

    /// В последние секунды время мягко мигает.
    fn timer_blink(&self) -> f32 {
        if self.timer.warn() {
            0.75 + 0.25 * (self.timer.left * std::f32::consts::TAU).cos()
        } else {
            1.0
        }
    }

    fn draw_music(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, h: f32, a: f32) {
        let cy = y + h / 2.0;
        let (side, r) = (self.cover_side(), if self.look == Look::Mini { 10.0 } else { 6.0 });
        let cx = self.cover_x(x);
        k.fill_round(g, cx, cy - side / 2.0, side, side, r, DARK, a);
        if let Some((b, br)) = &self.cover {
            unsafe {
                let s = b.GetSize();
                let z = side / s.width.min(s.height).max(1.0);
                br.SetTransform(&Matrix3x2 {
                    m11: z,
                    m12: 0.0,
                    m21: 0.0,
                    m22: z,
                    m31: cx + (side - s.width * z) / 2.0,
                    m32: cy - s.height * z / 2.0,
                });
                br.SetOpacity(a);
                let rr = D2D1_ROUNDED_RECT {
                    rect: gfx::rect(cx, cy - side / 2.0, cx + side, cy + side / 2.0),
                    radiusX: r,
                    radiusY: r,
                };
                g.ctx.FillRoundedRectangle(&rr, br);
            }
        }

        // полоски спектра: стоят на одной линии
        let bl = x + w - PAD - BARS_W;
        for (i, &b) in self.bars.iter().enumerate() {
            k.fill_round(g, bl + i as f32 * 5.0, cy + 9.0 - b, 3.0, b, 1.5, theme::accent(), a);
        }
        let mut right = bl;
        if let Some(d) = &self.load {
            right -= 54.0;
            let s = match d.progress {
                _ if d.done => "✓".into(),
                Some(p) => format!("↓ {}%", (p * 100.0) as u32),
                None => "↓ …".to_string(),
            };
            k.text(g, &s, &self.f.label, gfx::rect(right, y, right + 50.0, y + h), theme::accent(), a);
        }
        if self.timer.shown() {
            right -= 60.0;
            let t = &self.timer;
            let (s, c) = match t {
                _ if t.done => ("Готово".to_string(), theme::accent()),
                _ if t.paused => (timer::format(t.secs), theme::MUTED),
                _ => (timer::format(t.secs), if t.warn() { WARN } else { theme::accent() }),
            };
            k.text(g, &s, &self.f.label, gfx::rect(right + 8.0, y, right + 58.0, y + h), c, a * self.timer_blink());
        }
        if self.look == Look::Bars {
            return;
        }
        let (l, r) = self.middle(x, w);
        if r - l < 12.0 {
            return;
        }
        let bar = |ty: f32| {
            k.fill_round(g, l, ty, r - l, 3.0, 1.5, TRACK, a);
            if self.info.dur > 0.0 {
                let f = (self.info.live_pos() / self.info.dur).clamp(0.0, 1.0) as f32;
                k.fill_round(g, l, ty, ((r - l) * f).max(3.0), 3.0, 1.5, theme::accent(), a);
            }
        };
        match self.look {
            Look::Mini => {
                self.draw_slots(g, k, l, r, cy - 21.0, a);
                k.text(g, &self.info.artist, &self.f.sub, gfx::rect(l, cy - 4.0, r, cy + 11.0), theme::MUTED, a);
                bar(cy + 16.0);
                for (b, bx) in self.buttons(x, w) {
                    let hot = self.hover == Some(b);
                    if b == PillHit::Play {
                        k.circle(g, bx, cy, if hot { 15.0 } else { 14.0 }, theme::FG, a);
                        let ic = if self.info.playing { &self.ic.pause } else { &self.ic.play };
                        k.icon(g, ic, bx - 6.0, cy - 6.0, 12.0, 2.4, BLACK, a);
                    } else {
                        if hot {
                            k.fill_round(g, bx - 15.0, cy - 15.0, 30.0, 30.0, 10.0, HOVER, a);
                        }
                        let ic = if b == PillHit::Prev { &self.ic.prev } else { &self.ic.next };
                        k.icon(g, ic, bx - 6.5, cy - 6.5, 13.0, 1.75, theme::FG, a);
                    }
                }
            }
            Look::Title => {
                self.draw_slots(g, k, l, r, cy - 12.0, a);
                bar(cy + 9.0);
            }
            _ => self.draw_slots(g, k, l, r, cy - 8.0, a),
        }
    }

    /// Строка в середине и та, что уходит вверх. `top` — верх строки высотой 16.
    fn draw_slots(&self, g: &Gfx, k: &Kit, l: f32, r: f32, top: f32, a: f32) {
        let e = out(self.slot_t);
        if self.slot_t < 1.0 {
            let eo = (self.slot_t * 1.8).min(1.0);
            self.draw_slot(g, k, &self.old_slot, l, r, top - 8.0 * eo, a * (1.0 - eo), true);
        }
        self.draw_slot(g, k, &self.slot, l, r, top + 9.0 * (1.0 - e), a * e, false);
    }

    fn draw_slot(&self, g: &Gfx, k: &Kit, s: &Slot, l: f32, r: f32, top: f32, a: f32, gone: bool) {
        if a <= 0.01 {
            return;
        }
        if s.text.is_empty() {
            // проигрыш: три точки загораются по очереди к началу следующей строки
            let f = ((self.info.sung_pos() - s.at) / (s.end - s.at).max(0.1)).clamp(0.0, 1.0) as f32;
            for i in 0..3 {
                let on = if gone { 1.0 } else { both((f * 3.0 - i as f32).clamp(0.0, 1.0)) };
                let puff = 1.0 + 0.12 * (self.t as f32 * 3.0 - i as f32 * 0.7).sin();
                k.circle(g, l + 4.0 + i as f32 * 9.0, top + 8.0, 2.5 * puff, theme::FG, a * (0.3 + 0.7 * on));
            }
            return;
        }
        let Some((lay, w)) = s.laid.get_or_init(|| lay(&g.dwrite, &s.text, &self.f.label)) else {
            return;
        };
        let view = r - l;
        let sung = if gone { 1.0 } else { s.sung(self.info.sung_pos()) };
        let edge = l - s.scroll + if gone { *w } else { s.reach(lay, *w, self.info.sung_pos()) };
        // одна кисть на всё: спетое — белое, впереди — серое, у обрезанных краёв текст тает
        let at = |px: f32| ((px - l) / view).clamp(0.0, 1.0);
        let over = *w > view + 0.5;
        let (lo, hi) = (theme::FG, Rgba::from((theme::FG.0, theme::FG.1, theme::FG.2, 0.42)));
        let fade = |p: f32| {
            let left = if over && s.scroll > 1.0 { (p / 0.06).min(1.0) } else { 1.0 };
            let right = if over && s.scroll + view < *w - 1.0 {
                ((1.0 - p) / 0.1).min(1.0)
            } else {
                1.0
            };
            left * right
        };
        let (e0, e1) = (at(edge - 6.0), at(edge + 9.0));
        let mut stops: Vec<(f32, Rgba, f32)> = [0.0, 0.06, 0.9, 1.0, e0, e1]
            .into_iter()
            .map(|p| {
                let k = if e1 <= e0 {
                    (p < e0 || e0 >= 1.0) as u8 as f32
                } else {
                    ((e1 - p) / (e1 - e0)).clamp(0.0, 1.0)
                };
                let c = if sung >= 1.0 { 1.0 } else { k };
                (p, (lo.0, lo.1, lo.2, hi.3 + (lo.3 - hi.3) * c), fade(p) * a)
            })
            .collect();
        stops.sort_by(|x, y| x.0.total_cmp(&y.0));
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(l, top - 6.0, r, top + 24.0), D2D1_ANTIALIAS_MODE_ALIASED);
            if let Ok(b) = linear(g, &stops, (l, 0.0), (r, 0.0)) {
                g.ctx
                    .DrawTextLayout(gfx::pt(l - s.scroll, top), lay, &b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            g.ctx.PopAxisAlignedClip();
        }
    }

    /// Клоди: место шириной `BUDDY` от `l`, пол — на `floor`.
    fn draw_clawd(&self, g: &Gfx, k: &Kit, l: f32, floor: f32, alpha: f32) {
        // клетка спрайта — целое число точек экрана, тогда края пиксельного тела резкие
        let (mut dx, mut dy) = (96.0, 96.0);
        unsafe { g.ctx.GetDpi(&mut dx, &mut dy) };
        let s = dx / 96.0;
        let snap = (CELL * s).round() / s;
        let cell = if (snap - CELL).abs() <= 0.2 { snap } else { CELL };
        let on = |v: f32| (v * s).round() / s;
        let (x, y) = (l + (BUDDY - 13.0 * cell) / 2.0, on(floor - 9.0 * cell));
        let moving = self.side > 0.0 && self.side < 1.0 || self.idle_w != self.idle_content();
        let x = if moving { x } else { on(x) };
        self.place.set((x + 6.5 * cell, y + 4.5 * cell));
        let mut ink = Ink::new([cell, 0.0, 0.0, cell, x, y]);
        self.clawd.draw(&mut ink);
        if self.row == Row::Idle && self.clawd.falling() {
            let mut sky = Ink::new([cell, 0.0, 0.0, cell, x - cell, y - 4.0 * cell]);
            self.clawd.weather(&mut sky, 15.0, 13.0);
            ink.shapes.append(&mut sky.shapes);
        }
        paint(g, k, &ink.shapes, alpha);
    }

    /// Состояния для снимков без Windows-данных.
    #[cfg(test)]
    pub fn pose(&mut self, clock: &str, hour: u16, idle_secs: f64, battery: Option<(u8, bool)>) {
        self.put_clock(clock.into());
        (self.hour, self.idle_secs, self.date) = (hour, idle_secs, (6, 1));
        self.battery = battery.map(|(v, c)| (v, c, self.measure(&battery_text(v), &self.f.small)));
    }
}

/// Нарисовать фигуры Клоди. Кромки сглаживает Direct2D.
pub fn paint(g: &Gfx, k: &Kit, shapes: &[Shape], alpha: f32) {
    unsafe {
        let mut old = Matrix3x2::default();
        g.ctx.GetTransform(&mut old);
        for s in shapes {
            let a = s.a * alpha;
            if a <= 0.01 {
                continue;
            }
            let m = s.m;
            let m = Matrix3x2 {
                m11: m[0],
                m12: m[1],
                m21: m[2],
                m22: m[3],
                m31: m[4],
                m32: m[5],
            };
            g.ctx.SetTransform(&(m * old));
            let c = theme::hex(s.rgb, 1.0);
            match s.form {
                Form::Rect(x, y, w, h, r) if r > 0.0 => k.fill_round(g, x, y, w, h, r.min(w / 2.0).min(h / 2.0), c, a),
                Form::Rect(x, y, w, h, _) => g.ctx.FillRectangle(&gfx::rect(x, y, x + w, y + h), k.color(g, c, a)),
                Form::Ellipse(x, y, rx, ry) => {
                    let e = D2D1_ELLIPSE {
                        point: gfx::pt(x, y),
                        radiusX: rx,
                        radiusY: ry,
                    };
                    g.ctx.FillEllipse(&e, k.color(g, c, a));
                }
                Form::Ring(x, y, r, w) => {
                    let e = D2D1_ELLIPSE {
                        point: gfx::pt(x, y),
                        radiusX: r,
                        radiusY: r,
                    };
                    g.ctx.DrawEllipse(&e, k.color(g, c, a), w, None);
                }
                Form::Line(x1, y1, x2, y2, w) => k.line(g, (x1, y1), (x2, y2), w, c, a),
                Form::Quad(p) => {
                    if let Ok(path) = quad(g, p) {
                        g.ctx.FillGeometry(&path, k.color(g, c, a), None);
                    }
                }
            }
        }
        g.ctx.SetTransform(&old);
    }
}

fn quad(g: &Gfx, p: [(f32, f32); 4]) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let path = g.factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(gfx::pt(p[0].0, p[0].1), D2D1_FIGURE_BEGIN_FILLED);
        for q in &p[1..] {
            sink.AddLine(gfx::pt(q.0, q.1));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(path)
    }
}

fn battery_text(v: u8) -> String {
    format!("{v}\u{a0}%")
}

fn lay(dw: &IDWriteFactory, s: &str, f: &IDWriteTextFormat) -> Option<Laid> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let l = dw.CreateTextLayout(&wide, f, 4000.0, 16.0).ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        l.GetMetrics(&mut m).ok()?;
        Some((l, m.widthIncludingTrailingWhitespace))
    }
}

fn brush_of(g: &Gfx, c: &Cover) -> Result<(ID2D1Bitmap1, ID2D1BitmapBrush1)> {
    let b = crate::home::cover_bitmap(g, c)?;
    let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
        extendModeX: D2D1_EXTEND_MODE_CLAMP,
        extendModeY: D2D1_EXTEND_MODE_CLAMP,
        interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    };
    let br = unsafe { g.ctx.CreateBitmapBrush(&b, Some(&props), None)? };
    Ok((b, br))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn часы_по_настройкам() {
        assert_eq!(clock_text(9, 5, None, true), "09:05");
        assert_eq!(clock_text(0, 5, None, false), "12:05");
        assert_eq!(clock_text(21, 5, Some(7), false), "9:05:07");
    }

    #[test]
    fn на_что_отзывается_клоди() {
        assert_eq!(power_news((50, false), (50, true)), Some(Feel::Zap));
        assert_eq!(power_news((21, false), (20, false)), Some(Feel::Weak));
        assert_eq!(power_news((20, false), (19, false)), None);
        assert_eq!(power_news((11, false), (10, false)), Some(Feel::Weak));
        assert_eq!(power_news((9, true), (10, true)), None);
        assert_eq!(welcome_back(700.0, 0.1, 14), Some(Feel::Hello));
        assert_eq!(welcome_back(30_000.0, 0.1, 8), Some(Feel::Morning));
        assert_eq!(welcome_back(300.0, 0.1, 8), None);
        assert_eq!(welcome_back(700.0, 700.2, 8), None);
        assert_eq!(
            [sky(96, 20.0), sky(0, -15.0), sky(0, 31.0), sky(3, 10.0)],
            [Some(Feel::Thunder), Some(Feel::Cold), Some(Feel::Hot), None]
        );
    }

    #[test]
    fn шесть_полосок_из_спектра() {
        let mut b = [0.0; BANDS];
        b[0] = 1.0;
        b[BANDS - 1] = 1.0;
        let s = six(&b);
        assert!(s[0] > 0.0 && s[5] > 0.0 && s[1..5].iter().all(|&v| v == 0.0));
        // ровный шум — ровные полоски, выделяющаяся часть видна сильнее, чем в среднем
        assert!(six(&[0.5; BANDS]).iter().all(|v| (v - 0.5).abs() < 1e-5));
        let mut b = [0.4; BANDS];
        b[..BANDS / 6].fill(0.8);
        let s = six(&b);
        assert!(s[0] > 0.9 && s[3] < 0.4);
    }

    #[test]
    fn строка_допевается_до_следующей() {
        let l = crate::lyrics::Line {
            at: 10.0,
            text: "Очень длинная строка песни, которую поют быстро".into(),
            ..Default::default()
        };
        let s = Slot {
            times: l.times(Some(12.0), 0.05),
            text: l.text,
            line: Some(0),
            at: 10.0,
            end: 12.0,
            ..Default::default()
        };
        assert_eq!(s.sung(9.0), 0.0);
        assert!(s.sung(11.0) > 0.4 && s.sung(11.0) < 0.6);
        assert_eq!(s.sung(12.0), 1.0);
    }
}
