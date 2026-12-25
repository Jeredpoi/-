//! Новый год на острове: снег из-под нижнего края и гирлянда по контуру.
//! Настройки — те же, что у C#-версии: `WinterSnow` (по датам, всегда, никогда), `SnowEnabled`, `SnowAmount`,
//! `GarlandMode`, даты `SnowFrom*` и `SnowTo*`.

use crate::character::Rng;
use crate::edge::Rim;
use crate::gfx::{self, Gfx};
use crate::media::Cover;
use crate::settings::Settings;
use crate::spectrum::Heard;
use crate::{ai, home, motion};
use std::cell::RefCell;
use std::f64::consts::{PI, TAU};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::core::Result;
use windows_numerics::Vector2;

/// Сколько точек снежинка пролетает в среднем, пока не растает.
const FALL: f64 = 190.0;
/// Провод идёт чуть внутри края острова.
const INSET: f64 = 2.4;
/// Провод начинается чуть ниже верха экрана.
const TOP: f64 = 1.5;
/// Расстояния между креплениями и между лампочками.
const SPAN: f64 = 30.0;
const STEP: f64 = 12.0;
/// Сторона картинки лампочки вместе со свечением.
const GLOW: f64 = 22.0;
/// Точек картинки на точку экрана: с запасом на 4K.
const FINE: f64 = 5.0;
const COLORS: [[f64; 3]; 5] = [
    [255.0, 59.0, 59.0],
    [255.0, 194.0, 74.0],
    [61.0, 220.0, 110.0],
    [63.0, 155.0, 255.0],
    [255.0, 95.0, 184.0],
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lights {
    Off,
    Blink,
    Wave,
    Music,
}

/// Нижний край острова: левый край, ширина, низ и радиус углов.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Edge {
    pub x: f64,
    pub w: f64,
    pub h: f64,
    pub r: f64,
}

#[derive(Default)]
struct Flake {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    /// край, с которого сорвалась, и сколько ей лететь
    y0: f64,
    fall: f64,
    /// скорость падения без порывов
    term: f64,
    r: f64,
    alpha: f64,
    kick: f64,
    sway: f64,
    phase: f64,
    phase_w: f64,
    rot: f64,
    rot_w: f64,
    tilt: f64,
    tilt_w: f64,
    /// как сильно и как быстро её подхватывает ветер
    wind: f64,
    tau: f64,
    /// сколько «набухает» на кромке и сколько уже провисела
    hang: f64,
    hung: f64,
    star: bool,
}

struct Bulb {
    x: f64,
    y: f64,
    /// путь вдоль провода от начала
    s: f64,
    phase: f64,
    pace: f64,
    color: usize,
}

/// Гирлянда, разложенная под размер острова (координаты — от его левого верхнего угла).
struct Wire {
    edge: Edge,
    line: Vec<(f64, f64)>,
    hooks: Vec<(f64, f64)>,
    bulbs: Vec<Bulb>,
}

struct Art {
    flake: ID2D1Bitmap1,
    shade: ID2D1Bitmap1,
    star: ID2D1Bitmap1,
    /// погасшая и горящая лампочка каждого цвета
    bulbs: Vec<(ID2D1Bitmap1, ID2D1Bitmap1)>,
    white: f32,
}

pub struct Winter {
    mode: String,
    want_snow: bool,
    lights: Lights,
    amount: f64,
    /// начало и конец сезона: месяц × 100 + день
    season: (u32, u32),
    snowing: bool,
    lit: bool,
    /// осадки за окном, мм/ч; 0 — снег по датам
    power: f64,
    flakes: Vec<Flake>,
    rng: Rng,
    t: f64,
    acc: f64,
    next: f64,
    ramp: f64,
    spread: f64,
    corner: f64,
    gust: f64,
    gust_t: f64,
    gust_hold: f64,
    gust_in: f64,
    gust_side: f64,
    /// через сколько стряхнуть горсть снега и сколько в ней
    burst: Option<(f64, usize)>,
    since_burst: f64,
    level: f64,
    beats: u32,
    beat_was: f64,
    quiet: f64,
    wire: RefCell<Option<Wire>>,
    art: RefCell<Option<Art>>,
}

/// Идёт ли сезон: границы входят, конец может быть уже в следующем году.
fn in_season((from, to): (u32, u32), day: u32) -> bool {
    if from <= to { (from..=to).contains(&day) } else { day >= from || day <= to }
}

fn ease(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

impl Winter {
    pub fn new() -> Self {
        Self {
            mode: "auto".into(),
            want_snow: true,
            lights: Lights::Blink,
            amount: 1.0,
            season: (1215, 115),
            snowing: false,
            lit: false,
            power: 0.0,
            flakes: Vec::new(),
            rng: Rng::new(2027),
            t: 0.0,
            acc: 0.0,
            next: 0.3,
            ramp: 0.0,
            spread: 0.5,
            corner: 1.0,
            gust: 0.0,
            gust_t: -1.0,
            gust_hold: 0.0,
            gust_in: 8.0,
            gust_side: 1.0,
            burst: None,
            since_burst: 99.0,
            level: 0.0,
            beats: 0,
            beat_was: 0.0,
            quiet: 99.0,
            wire: RefCell::new(None),
            art: RefCell::new(None),
        }
    }

    pub fn apply(&mut self, s: &Settings) {
        let num = |k: &str, def: f64| s.rest.get(k).and_then(|v| v.as_f64()).unwrap_or(def);
        self.mode = ai::text(s, "WinterSnow", "auto");
        self.want_snow = ai::flag(s, "SnowEnabled", true);
        self.amount = num("SnowAmount", 100.0).clamp(100.0, 300.0) / 100.0;
        self.lights = match ai::text(s, "GarlandMode", "blink").as_str() {
            "off" => Lights::Off,
            "wave" => Lights::Wave,
            "music" => Lights::Music,
            _ => Lights::Blink,
        };
        let day = |m: &str, d: &str, def: (f64, f64)| (num(m, def.0).clamp(1.0, 12.0) * 100.0 + num(d, def.1).clamp(1.0, 31.0)) as u32;
        self.season = (day("SnowFromMonth", "SnowFromDay", (12.0, 15.0)), day("SnowToMonth", "SnowToDay", (1.0, 15.0)));
    }

    /// Пора ли снегу и гирлянде. `outside` — сколько снега идёт за окном (мм/ч), `calm` — в Windows выключены анимации.
    /// `true` — что-то включилось или погасло.
    pub fn check(&mut self, month: u16, day: u16, outside: Option<f64>, calm: bool) -> bool {
        let season = in_season(self.season, month as u32 * 100 + day as u32);
        let on = self.mode == "on";
        let auto = self.mode == "auto";
        let snowing = self.want_snow && (on || auto && !calm && (season || outside.is_some()));
        let lit = self.lights != Lights::Off && (on || auto && season);
        self.power = outside.unwrap_or(0.0).clamp(0.15, 4.0);
        let changed = (snowing, lit) != (self.snowing, self.lit);
        (self.snowing, self.lit) = (snowing, lit);
        if !snowing {
            self.ramp = 0.0;
        }
        changed
    }

    /// Для журнала.
    pub fn state(&self) -> String {
        let yes = |b| if b { "да" } else { "нет" };
        format!("снег: {}, гирлянда: {}", yes(self.snowing), yes(self.lit))
    }

    /// Остров раскрылся или свернулся: чуть погодя с нового края стряхнётся горсть снега.
    pub fn shake(&mut self, big: bool) {
        if self.snowing && self.since_burst > 1.5 {
            self.burst = Some((0.3, if big { 20 + (8.0 * self.power) as usize } else { 7 }));
        }
    }

    /// Есть ещё летящие снежинки.
    pub fn falling(&self) -> bool {
        !self.flakes.is_empty()
    }

    /// Где сейчас снежинки (DIP окна) — с запасом на покачивание и тень.
    pub fn spot(&self) -> Option<D2D_RECT_F> {
        let of = |f: &Flake| {
            let m = f.sway + f.r * STAR_K + 3.0;
            gfx::rect((f.x - m) as f32, (f.y - m) as f32, (f.x + m) as f32, (f.y + m) as f32)
        };
        self.flakes
            .iter()
            .map(of)
            .reduce(|a, b| gfx::rect(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom)))
    }

    /// Сколько кадров в секунду нужно.
    pub fn wait(&self) -> Option<f64> {
        if self.snowing || !self.flakes.is_empty() {
            Some(60.0)
        } else if self.lit {
            Some(if self.lights == Lights::Music && self.quiet < 6.0 { 30.0 } else { 20.0 })
        } else {
            None
        }
    }

    /// Медленные волны влево и вправо и редкие порывы.
    fn wind(&mut self, dt: f64) -> f64 {
        let mut gust = 0.0;
        if self.gust_t < 0.0 {
            self.gust_in -= dt;
            if self.gust_in <= 0.0 {
                self.gust_t = 0.0;
                self.gust_hold = 0.5 + self.rng.f();
                self.gust_side = -self.gust_side; // по очереди, иначе один край пустеет
                self.gust = self.gust_side * (12.0 + self.rng.f() * 18.0) * (0.6 + self.power / 4.0);
            }
        } else {
            self.gust_t += dt;
            let past = self.gust_t - 0.7 - self.gust_hold;
            gust = self.gust * if past < 0.0 { ease(0.0, 0.7, self.gust_t) } else { (-past / 0.9).exp() };
            if past > 2.5 {
                self.gust_t = -1.0;
                self.gust_in = -(1.0 - self.rng.f()).ln() * if self.power > 2.0 { 7.0 } else { 11.0 };
            }
        }
        5.0 * (0.9 * self.t).sin() + 2.5 * (2.1 * self.t + 1.3).sin() + gust * 0.35
    }

    pub fn step(&mut self, dt: f64, e: Edge, heard: &Heard) {
        if dt > 1.0 {
            self.flakes.clear(); // чёлку прятали: старым снежинкам висеть в воздухе незачем
        }
        let dt = dt.min(0.1);
        self.t += dt;
        self.since_burst += dt;
        if self.lit && self.lights == Lights::Music {
            self.hear(dt, heard);
        }
        if !self.snowing && self.flakes.is_empty() {
            return;
        }
        let wind = self.wind(dt);
        let max = 200.0 * self.amount;
        // край спрятан за верхом экрана — сыпаться неоткуда
        let seen = e.h > 20.0;
        if self.snowing && seen {
            self.ramp = (self.ramp + dt / 2.0).min(1.0);
            // под потолком количества поток плавно редеет
            let free = ((max - self.flakes.len() as f64) / (0.2 * max)).clamp(0.0, 1.0);
            let wide = (e.w / 220.0).clamp(1.0, 4.5).powf(0.6);
            self.acc += (2.5 + 6.0 * self.power.sqrt()) * wide * self.ramp * self.amount * free * dt;
            while self.acc >= self.next {
                self.acc -= self.next;
                self.next = (-(1.0 - self.rng.f()).ln()).max(0.02);
                self.spawn(e, wind, false);
            }
        }
        if let Some((left, n)) = self.burst {
            self.burst = if left > dt {
                Some((left - dt, n))
            } else {
                (0..if seen { n } else { 0 }).for_each(|_| self.spawn(e, wind, true));
                self.since_burst = 0.0;
                None
            };
        }
        for f in &mut self.flakes {
            // остров закрывается: снежинка срывается с кромки, а не едет за ней вверх
            if f.hung < f.hang && e.h + 0.5 < f.y0 {
                f.hung = f.hang;
            }
            if f.hung < f.hang {
                // набухает на кромке и едет вместе с ней
                f.hung += dt;
                (f.y, f.y0) = (e.h - 1.0, e.h);
                continue;
            }
            f.kick *= (-dt / 1.5).exp();
            f.vx += (wind * f.wind + f.kick - f.vx) * (1.0 - (-dt / f.tau).exp());
            f.vy += (f.term * (1.0 + 0.12 * (2.0 * f.phase + 1.3).sin()) - f.vy) * (1.0 - (-dt / 0.35).exp());
            f.x += f.vx * dt;
            f.y += f.vy * dt;
            f.phase += f.phase_w * dt;
            f.rot += f.rot_w * dt;
            f.tilt += f.tilt_w * dt;
        }
        self.flakes.retain(|f| f.y - f.y0 <= f.fall);
    }

    fn spawn(&mut self, e: Edge, wind: f64, burst: bool) {
        let r = &mut self.rng;
        // глубина 0…1: дальних, мелких и медленных больше
        let mut z = r.f().powf(if self.power > 2.0 { 1.4 } else { 1.6 });
        if burst {
            z = z.max(mix(0.3, 0.7, r.f()));
        }
        let star = z > 0.8 && r.f() < 0.3 && self.flakes.iter().filter(|f| f.star).count() < 12;
        let half = (e.w / 2.0 - e.r).max(4.0);
        // место на кромке — обход с шагом золотого сечения: чистый случай сбивает снег в кучки
        let off = if r.f() < 0.1 {
            self.corner = -self.corner;
            self.corner * (half + r.f() * e.r * 0.7)
        } else {
            self.spread = (self.spread + 0.618_033_988_749_894_9).fract();
            (self.spread * 2.0 - 1.0) * half
        };
        self.flakes.push(Flake {
            x: e.x + e.w / 2.0 + off,
            y: e.h - 2.0,
            y0: e.h,
            vx: wind * 1.2 * z,
            vy: if burst { r.f() * 10.0 } else { 0.0 },
            fall: FALL * mix(0.55 + 0.35 * z, 0.8 + 0.45 * z, r.f()),
            term: (18.0 + z * 52.0) * mix(0.9, 1.1, r.f()) * if self.power > 2.0 { 1.15 } else { 1.0 },
            r: if star { mix(3.5, 5.5, r.f()) } else { 0.8 + z * 2.4 },
            alpha: ((0.35 + z * 0.6) * mix(0.92, 1.0, r.f())).min(1.0),
            kick: off / half * if burst { mix(8.0, 25.0, r.f()) } else { 6.0 },
            sway: 5.0 + z * 16.0,
            phase: r.f() * TAU,
            phase_w: mix(0.5, 1.3, r.f()),
            rot: 0.0,
            rot_w: mix(15.0, 45.0, r.f()) * if r.f() < 0.5 { -1.0 } else { 1.0 },
            tilt: 0.0,
            tilt_w: mix(0.8, 1.6, r.f()),
            wind: 1.2 * z,
            tau: mix(0.9, 0.5, z),
            hang: if !burst && z > 0.3 && r.f() < 0.3 { mix(0.25, 0.6, r.f()) } else { 0.0 },
            hung: 0.0,
            star,
        });
    }

    /// Громкость басов для режима «под музыку»: быстро вверх, мягко вниз.
    fn hear(&mut self, dt: f64, heard: &Heard) {
        let bass = &heard.bands[..heard.bands.len().min(3)];
        let to = bass.iter().sum::<f32>() as f64 / bass.len().max(1) as f64;
        self.quiet = if to > 0.02 { 0.0 } else { self.quiet + dt };
        self.level += (to - self.level) * (1.0 - (-dt / if to > self.level { 0.025 } else { 0.16 }).exp());
        let since = heard.since_beat();
        // время удара приходит с дрожанием в сотые доли секунды: новый удар — только заметный скачок назад
        if since + 0.12 < self.beat_was {
            self.beats = self.beats.wrapping_add(1);
        }
        self.beat_was = since;
    }

    /// Яркость лампочки, 0…1.
    fn bright(&self, i: usize, b: &Bulb) -> f64 {
        let t = self.t;
        let v = 0.5 + 0.5 * (t * b.pace + b.phase).sin();
        let blink = 0.3 + 0.7 * v * v * v;
        match self.lights {
            Lights::Wave => {
                let v = 0.5 + 0.5 * (t * 4.2 - i as f64 * 0.55).sin();
                0.25 + 0.75 * v * v
            }
            Lights::Music if self.quiet > 0.3 => {
                // музыка стихла: сначала тлеет, потом мигает как обычно
                let glow = 0.16 + 0.1 * (t * 1.3 + b.s * 0.03).sin();
                mix(glow, blink, ((self.quiet - 2.0) / 4.0).clamp(0.0, 1.0))
            }
            // рисунок лампочек меняется с каждым ударом
            Lights::Music => 0.22 + 0.78 * (self.level * (0.7 + 0.3 * (i as f64 * 1.3 + self.beats as f64 * 2.1).sin())).clamp(0.0, 1.0),
            _ => blink,
        }
    }

    /// Снег — позади острова. `floor` — низ окна: к нему снежинки гаснут, а не обрезаются.
    pub fn draw_snow(&self, g: &Gfx, floor: f64) {
        if self.flakes.is_empty() || !self.ready(g) {
            return;
        }
        let art = self.art.borrow();
        let Some(art) = art.as_ref() else { return };
        for f in &self.flakes {
            let life = 1.0 - ease(0.65, 1.0, (f.y - f.y0) / f.fall.max(1.0));
            let hanging = f.hung < f.hang;
            let grow = if hanging { mix(0.3, 1.0, f.hung / f.hang) } else { 1.0 };
            let come = if f.hang > 0.0 { grow } else { ((f.y - f.y0 + 2.0) / 6.0).clamp(0.0, 1.0) };
            let a = (f.alpha * life * come * ease(0.0, 60.0, floor - f.y)) as f32;
            if a < 0.03 {
                continue;
            }
            let r = f.r * (0.55 + 0.45 * life) * grow;
            let x = f.x + f.sway * f.phase.sin() + if hanging { 0.5 * (f.hung * 40.0).sin() } else { 0.0 };
            if f.star {
                let half = (r * STAR_K) as f32;
                let (cx, cy) = (x as f32, f.y as f32);
                motion::placed(g, 1.0, f.rot.to_radians() as f32, (cx, cy), (0.0, 0.0), || {
                    let wide = half * (0.88 + 0.12 * f.tilt.cos()) as f32;
                    put(g, &art.star, gfx::rect(cx - wide, cy - half, cx + wide, cy + half), a);
                });
            } else {
                // тень держит снежинку видимой и на белом окне
                let s = r + 1.5;
                put(g, &art.shade, square(x, f.y + 0.25 * r, s), a);
                put(g, &art.flake, square(x, f.y, r), a);
            }
        }
    }

    /// Гирлянда поверх острова.
    pub fn draw_lights(&self, g: &Gfx, brush: &ID2D1SolidColorBrush, e: Edge, rim: &Rim) {
        if !self.lit || e.w < 40.0 || e.h < 10.0 || !self.ready(g) {
            return;
        }
        let mut wire = self.wire.borrow_mut();
        if wire.as_ref().is_none_or(|w| w.edge.w != e.w || w.edge.h != e.h || w.edge.r != e.r) {
            *wire = Some(layout(e));
        }
        let art = self.art.borrow();
        let (Some(w), Some(art)) = (wire.as_ref(), art.as_ref()) else { return };
        // край вытянулся под музыку — провод и лампочки едут вместе с ним
        let low = |p: (f64, f64)| {
            let d = if p.1 > e.h / 2.0 {
                rim.at((p.0 - e.r) / (e.w - 2.0 * e.r).max(1.0))
            } else {
                0.0
            };
            (p.0, p.1 + d)
        };
        let at = |p: (f64, f64)| gfx::pt((e.x + p.0) as f32, low(p).1 as f32);
        unsafe {
            brush.SetColor(&g.srgb(0.43, 0.61, 0.49, 0.41));
            let _ = line(g, w, at).map(|path| g.ctx.DrawGeometry(&path, brush, 1.2, None));
            brush.SetColor(&g.srgb(0.49, 0.66, 0.54, 0.59));
            for &h in &w.hooks {
                let r = if h.1 < TOP + 0.5 { 2.0 } else { 1.3 };
                let dot = D2D1_ELLIPSE {
                    point: at(h),
                    radiusX: r,
                    radiusY: r,
                };
                g.ctx.FillEllipse(&dot, brush);
            }
        }
        for (i, b) in w.bulbs.iter().enumerate() {
            let mut v = self.bright(i, b);
            // изредка отдельная лампочка вспыхивает
            let s = (self.t * 0.37 + b.phase * 5.1).sin();
            let calm = self.lights != Lights::Music || self.quiet > 6.0;
            let spark = if calm { ((s - 0.965) / 0.035).max(0.0) } else { 0.0 };
            v = (v + spark * 0.5).min(1.0);
            let r = square(e.x + b.x, low((b.x, b.y)).1, GLOW / 2.0);
            let (dim, lit) = &art.bulbs[b.color];
            put(g, dim, r, 1.0);
            // кадр смешивается в линейном свете: без квадрата тусклые лампочки горели бы почти как яркие
            put(g, lit, r, (v * v) as f32);
            if spark > 0.0 {
                let l = 2.5 + 3.5 * spark;
                unsafe {
                    brush.SetColor(&g.srgb(1.0, 1.0, 1.0, spark.min(1.0) as f32 * 0.92));
                    g.ctx.DrawLine(at((b.x - l, b.y)), at((b.x + l, b.y)), brush, 0.8, None);
                    g.ctx.DrawLine(at((b.x, b.y - l)), at((b.x, b.y + l)), brush, 0.8, None);
                }
            }
        }
    }

    /// Картинки готовы. Сменилась яркость белого (HDR) — рисуем заново.
    fn ready(&self, g: &Gfx) -> bool {
        let mut art = self.art.borrow_mut();
        if art.as_ref().is_none_or(|a| a.white != g.white) {
            *art = Art::new(g).ok();
        }
        art.is_some()
    }
}

fn square(x: f64, y: f64, half: f64) -> D2D_RECT_F {
    gfx::rect((x - half) as f32, (y - half) as f32, (x + half) as f32, (y + half) as f32)
}

fn put(g: &Gfx, b: &ID2D1Bitmap1, r: D2D_RECT_F, a: f32) {
    unsafe {
        g.ctx.DrawBitmap(b, Some(&r), a, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
    }
}

fn line(g: &Gfx, w: &Wire, at: impl Fn((f64, f64)) -> Vector2) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let path = g.factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let pts: Vec<_> = w.line.iter().map(|&p| at(p)).collect();
        if let Some(&first) = pts.first() {
            sink.BeginFigure(first, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(path)
    }
}

/// Точка контура на участке `part` (правый бок, низ с углами, левый бок) и куда провисает провод.
fn along(part: usize, s: f64, e: Edge) -> (f64, f64, f64, f64) {
    let (w, h, r) = (e.w, e.h, e.r);
    let rin = (r - INSET).max(0.0);
    let arc = rin * PI / 2.0;
    let flat = (w - 2.0 * r).max(0.0);
    let turn = |cx: f64, a: f64| (cx + rin * a.cos(), h - r + rin * a.sin(), a.cos() * 0.55, a.sin());
    match part {
        0 => (w - INSET, TOP + s, 0.55, 0.0),
        1 if s < arc => turn(w - r, s / rin.max(0.01)),
        1 if s < arc + flat => (w - r - (s - arc), h - INSET, 0.0, 1.0),
        1 => turn(r, PI / 2.0 + (s - arc - flat) / rin.max(0.01)),
        _ => (INSET, h - r - s, -0.55, 0.0),
    }
}

/// Провисание между креплениями: 0 по краям, 1 посередине.
fn sag(u: f64) -> f64 {
    let a: f64 = 1.7;
    (a.cosh() - (a * (2.0 * u - 1.0)).cosh()) / (a.cosh() - 1.0)
}

fn layout(e: Edge) -> Wire {
    let mut w = Wire {
        edge: e,
        line: Vec::new(),
        hooks: Vec::new(),
        bulbs: Vec::new(),
    };
    let side = (e.h - e.r - TOP).max(0.0);
    let bottom = (e.r - INSET).max(0.0) * PI + (e.w - 2.0 * e.r).max(0.0);
    let mut gone = 0.0;
    for (part, len) in [side, bottom, side].into_iter().enumerate() {
        if len < 1.0 {
            continue;
        }
        let spans = (len / SPAN).round().max(1.0);
        let span = len / spans;
        let deep = (span * 0.13).clamp(1.4, 4.0);
        let hang = |s: f64| {
            let (x, y, dx, dy) = along(part, s, e);
            let k = (s / span).floor().min(spans - 1.0);
            let d = deep * sag(s / span - k);
            (x + dx * d, y + dy * d)
        };
        let n = (len / 2.0).ceil().max(4.0) as usize;
        w.line.extend((0..=n).map(|i| hang(len * i as f64 / n as f64)));
        w.hooks.extend((0..=spans as usize).map(|k| {
            let p = along(part, k as f64 * span, e);
            (p.0, p.1)
        }));
        let count = (len / STEP).round().max(1.0) as usize;
        for j in 0..count {
            let s = (j as f64 + 0.5) * len / count as f64;
            let (x, y) = hang(s);
            let i = w.bulbs.len();
            let own = ((i as f64 * 12.9898).sin() * 43_758.545_3).rem_euclid(1.0);
            w.bulbs.push(Bulb {
                x: x.clamp(3.6, (e.w - 3.6).max(3.6)),
                y: (y + 2.4).min(e.h - 3.4),
                s: gone + s,
                phase: (i as f64 * 0.618_033_988_7).fract() * TAU,
                pace: 1.1 + own * 1.8,
                color: i % COLORS.len(),
            });
        }
        gone += len;
    }
    w
}

// ---------- картинки ----------

/// Полсетки звёздочки к её радиусу: место под тень.
const STAR_K: f64 = 1.36;

/// Картинка со стороной `n`: `at` — цвет (0…255) и прозрачность в точке от −1 до 1.
fn paint(g: &Gfx, n: u32, make: fn(&Gfx, &Cover) -> Result<ID2D1Bitmap1>, at: impl Fn(f64, f64) -> ([f64; 3], f64)) -> Result<ID2D1Bitmap1> {
    let mut bgra = Vec::with_capacity((n * n * 4) as usize);
    let c = |i: u32| (i as f64 + 0.5) / n as f64 * 2.0 - 1.0;
    for y in 0..n {
        for x in 0..n {
            let (rgb, a) = at(c(x), c(y));
            let a = a.clamp(0.0, 1.0);
            bgra.extend([rgb[2] * a, rgb[1] * a, rgb[0] * a, 255.0 * a].map(|v| v.round() as u8));
        }
    }
    make(g, &Cover { w: n, h: n, bgra })
}

/// Верхний слой (цвет, прозрачность) на нижний.
fn over(top: ([f64; 3], f64), under: ([f64; 3], f64)) -> ([f64; 3], f64) {
    let a = top.1 + under.1 * (1.0 - top.1);
    if a <= 0.0 {
        return ([0.0; 3], 0.0);
    }
    let ch = |i: usize| (top.0[i] * top.1 + under.0[i] * under.1 * (1.0 - top.1)) / a;
    ([ch(0), ch(1), ch(2)], a)
}

/// Заполнение овала с мягким краем в одну точку картинки. Размеры — в точках экрана.
fn oval(x: f64, y: f64, rx: f64, ry: f64) -> f64 {
    let d = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
    ((1.0 - d) * rx.min(ry) * FINE + 0.5).clamp(0.0, 1.0)
}

/// Расстояние до отрезка из начала координат в точку `b`, сдвинутого на `a`.
fn near(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (px, py, bx, by) = (p.0 - a.0, p.1 - a.1, b.0 - a.0, b.1 - a.1);
    let t = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
    (px - bx * t).hypot(py - by * t)
}

/// Расстояние до лучей снежинки радиуса 1.
fn rays(x: f64, y: f64) -> f64 {
    (0..6)
        .map(|i| {
            let a = i as f64 * PI / 3.0;
            let dir = |a: f64, l: f64| (l * a.cos(), l * a.sin());
            let mid = dir(a, 0.55);
            let twig = |o: f64| {
                let d = dir(a + o, 0.3);
                near((x, y), mid, (mid.0 + d.0, mid.1 + d.1))
            };
            near((x, y), (0.0, 0.0), dir(a, 1.0)).min(twig(PI / 3.0)).min(twig(-PI / 3.0))
        })
        .fold(f64::MAX, f64::min)
}

impl Art {
    fn new(g: &Gfx) -> Result<Self> {
        let white = [255.0; 3];
        let flake = paint(g, 40, home::cover_bitmap, |x, y| {
            let d = x.hypot(y);
            (white, if d < 0.55 { mix(1.0, 0.92, d / 0.55) } else { 0.92 * (1.0 - d) / 0.45 })
        })?;
        let shade = paint(g, 40, home::cover_bitmap, |x, y| ([0.0; 3], 0.22 * (1.0 - x.hypot(y))))?;
        let star = paint(g, 96, home::cover_bitmap, |x, y| {
            let (x, y) = (x * STAR_K, y * STAR_K);
            let line = |d: f64, half: f64, soft: f64| ((half - d) / soft + 0.5).clamp(0.0, 1.0);
            let top = line(rays(x, y), 0.11, 0.05).max(line(x.hypot(y), 0.18, 0.05));
            over((white, top), ([0.0; 3], 0.18 * line(rays(x, y - 0.13), 0.27, 0.12)))
        })?;
        let n = (GLOW * FINE) as u32;
        let half = GLOW / 2.0;
        let mut bulbs = Vec::new();
        for c in COLORS {
            let dim = paint(g, n, home::glow_bitmap, |x, y| {
                let (x, y) = (x * half, y * half);
                let cap = if (-3.9..=-1.8).contains(&y) && x.abs() <= 1.25 { 1.0 } else { 0.0 };
                let glass = (c.map(|v| v * 0.3), oval(x, y, 1.9, 2.5));
                over(glass, (c.map(|v| 37.0 + v * 0.08), cap))
            })?;
            let lit = paint(g, n, home::glow_bitmap, |x, y| {
                let d = x.hypot(y);
                let glow = [(0.0, 0.843), (0.26, 0.412), (0.58, 0.133), (1.0, 0.0)];
                let a = glow
                    .windows(2)
                    .find(|w| d <= w[1].0)
                    .map_or(0.0, |w| mix(w[0].1, w[1].1, (d - w[0].0) / (w[1].0 - w[0].0)));
                let (x, y) = (x * half, y * half);
                let glass = (c.map(|v| v + (255.0 - v) * 0.4), oval(x, y, 1.9, 2.5));
                let shine = (white, 0.82 * oval(x + 0.5, y + 0.8, 0.55, 0.8));
                over(shine, over(glass, (c, a)))
            })?;
            bulbs.push((dim, lit));
        }
        Ok(Self {
            flake,
            shade,
            star,
            bulbs,
            white: g.white,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PILL: Edge = Edge {
        x: 400.0,
        w: 210.0,
        h: 34.0,
        r: 17.0,
    };

    #[test]
    fn сезон_через_новый_год() {
        let s = (1215, 115);
        assert!(in_season(s, 1215) && in_season(s, 1231) && in_season(s, 101) && in_season(s, 115));
        assert!(!in_season(s, 1214) && !in_season(s, 116) && !in_season(s, 701));
        assert!(in_season((301, 305), 303) && !in_season((301, 305), 1231));
    }

    #[test]
    fn когда_идёт_снег_и_горит_гирлянда() {
        let mut w = Winter::new();
        assert!(w.check(12, 22, None, false));
        assert!(w.snowing && w.lit && !w.check(12, 22, None, false));
        // летом — только если снег за окном, и без гирлянды
        assert!(w.check(4, 3, None, false) && !w.snowing && !w.lit);
        assert!(w.check(4, 3, Some(1.2), false) && w.snowing && !w.lit);
        // анимации Windows выключены — сам снег не начинается
        w.check(12, 22, None, true);
        assert!(!w.snowing && w.lit);
        w.mode = "off".into();
        w.check(12, 22, Some(2.0), false);
        assert!(!w.snowing && !w.lit && w.wait().is_none());
    }

    #[test]
    fn снег_сыплется_ровно_и_тает() {
        let mut w = Winter::new();
        w.check(12, 22, None, false);
        for _ in 0..60 * 20 {
            w.step(1.0 / 60.0, PILL, &Heard::SILENCE);
        }
        let n = w.flakes.len();
        assert!((10..=200).contains(&n), "{n}");
        let left = w.flakes.iter().filter(|f| f.x < 505.0).count();
        assert!(left * 4 > n && left * 4 < n * 3, "слева {left} из {n}");
        assert!(w.flakes.iter().all(|f| f.y < 34.0 + FALL * 1.3 && f.x > 300.0 && f.x < 710.0));
        w.want_snow = false;
        w.check(12, 22, None, false);
        for _ in 0..60 * 20 {
            w.step(1.0 / 60.0, PILL, &Heard::SILENCE);
        }
        assert!(w.flakes.is_empty());
        assert_eq!(w.wait(), Some(20.0), "осталась гирлянда");
    }

    #[test]
    fn снег_не_едет_вверх_за_островом() {
        let mut w = Winter::new();
        w.check(12, 22, None, false);
        let open = Edge { h: 470.0, w: 900.0, ..PILL };
        (0..600).for_each(|_| w.step(1.0 / 60.0, open, &Heard::SILENCE));
        w.snowing = false;
        let was: Vec<f64> = w.flakes.iter().map(|f| f.y).collect();
        assert!(w.flakes.iter().any(|f| f.hung < f.hang), "на кромке никого");
        w.step(1.0 / 60.0, PILL, &Heard::SILENCE);
        assert!(w.flakes.iter().all(|f| f.y >= was.iter().copied().fold(f64::MAX, f64::min)));
    }

    #[test]
    fn спрятанная_чёлка_снега_не_тащит_и_не_сыплет() {
        let mut w = Winter::new();
        w.check(12, 31, None, false);
        (0..600).for_each(|_| w.step(1.0 / 60.0, PILL, &Heard::SILENCE));
        let n = w.flakes.len();
        let gone = Edge { h: PILL.h - 90.0, ..PILL };
        let low = w.flakes.iter().fold(0.0f64, |m, f| m.max(f.y));
        w.step(1.0 / 60.0, gone, &Heard::SILENCE);
        assert!(w.flakes.len() <= n && w.flakes.iter().all(|f| f.y > 0.0) && low > PILL.h);
        (0..1500).for_each(|_| w.step(1.0 / 60.0, gone, &Heard::SILENCE));
        assert!(!w.falling());
    }

    #[test]
    fn дрожание_времени_удара_не_считается_ударом() {
        let mut w = Winter::new();
        let mut h = Heard::SILENCE;
        let beat = std::time::Instant::now() - std::time::Duration::from_millis(400);
        for i in 0..100u64 {
            h.beat_at = Some(beat + std::time::Duration::from_millis(i % 3 * 20));
            w.hear(1.0 / 240.0, &h);
        }
        assert!(w.beats <= 1, "{}", w.beats);
        h.beat_at = Some(std::time::Instant::now());
        w.hear(1.0 / 240.0, &h);
        assert!(w.beats >= 1);
    }

    #[test]
    fn гирлянда_не_вылезает_за_остров() {
        let panel = Edge {
            x: 55.0,
            w: 900.0,
            h: 470.0,
            r: 40.0,
        };
        for e in [PILL, panel] {
            let w = layout(e);
            assert!(w.bulbs.len() > 15 && w.line.len() > 50);
            assert!(w.bulbs.iter().all(|b| b.x >= 3.6 && b.x <= e.w - 3.6 && b.y > 0.0 && b.y <= e.h - 3.4));
            // провод без разрывов
            assert!(w.line.windows(2).all(|p| (p[0].0 - p[1].0).hypot(p[0].1 - p[1].1) < 6.0));
        }
    }
}
