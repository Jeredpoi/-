//! Живой нижний край чёлки: пляшет под музыку (басы слева, высокие справа), колышется после посадки
//! и щетинится, пока звенит будильник. Настройка — `EdgeDance`, как у C#-версии (`LiquidEdge`).

use crate::character::Rng;
use crate::gfx;
use crate::spectrum::BANDS;
use std::f64::consts::{PI, TAU};
use windows::Win32::Graphics::Direct2D::Common::D2D1_BEZIER_SEGMENT;

/// Точек по прямому участку края.
const N: usize = 72;
/// пружинки волны: жёсткость, затухание, связь с соседями
const WOB_K: f64 = 700.0;
const WOB_C: f64 = 8.0;
const WOB_LINK: f64 = 260.0;
/// Остров выше этого — ещё не чёлка, края не видно.
const LOW: f64 = 60.0;

pub struct Rim {
    /// край пляшет под музыку (`EdgeDance`)
    pub dance: bool,
    /// громкость полос: сырая и ещё раз сглаженная — край течёт, а не дёргается
    fast: [f64; BANDS],
    spec: [f64; BANDS],
    /// яркость кончиков, без мигания на каждый удар
    lit: f64,
    depth: [f64; N],
    /// край сейчас вытянут хоть где-то
    moving: bool,
    bristle: f64,
    t: f64,
    wob: [f64; N],
    wob_v: [f64; N],
    /// край качается вокруг небольшого провисания, а не обрезается в ноль
    env: f64,
    kick: f64,
    waves: Vec<(f64, f64, f64)>,
    was: Option<(f64, f64)>,
    rng: Rng,
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Доля пути за `dt`, если за 1/30 с проходится `k`.
fn part(k: f64, dt: f64) -> f64 {
    1.0 - (1.0 - k).powf(dt * 30.0)
}

impl Rim {
    pub fn new() -> Self {
        Self {
            dance: true,
            fast: [0.0; BANDS],
            spec: [0.0; BANDS],
            lit: 0.0,
            depth: [0.0; N],
            moving: false,
            bristle: 0.0,
            t: 0.0,
            wob: [0.0; N],
            wob_v: [0.0; N],
            env: 0.0,
            kick: 0.0,
            waves: Vec::new(),
            was: None,
            rng: Rng::new(77),
        }
    }

    /// Высота острова в этом кадре: рывок у самой чёлки раскачивает край.
    pub fn height(&mut self, h: f64, dt: f64) {
        if dt <= 0.0 {
            return;
        }
        let (h0, v0) = self.was.unwrap_or((h, 0.0));
        let v = (h - h0) / dt;
        self.was = Some((h, v));
        if h > LOW {
            return;
        }
        let imp = (-(v - v0) * 0.72).clamp(-220.0, 220.0) * 0.1;
        if imp.abs() > 0.05 {
            self.kick += imp;
        }
        // панель «села» в чёлку — всплеск в самый момент посадки
        if h0 > LOW {
            self.kick += (v.abs() * 0.08).min(260.0);
        }
    }

    fn wobble(&mut self, dt: f64) {
        if self.kick != 0.0 {
            if self.env == 0.0 {
                let r = &mut self.rng;
                self.waves = vec![
                    (0.8 + r.f() * 0.9, r.f(), 0.7),
                    (1.8 + r.f() * 2.4, r.f(), 0.3 + r.f() * 0.3),
                    (1.8 + r.f() * 2.4, r.f(), 0.3 * r.f()),
                ];
            }
            for i in 0..N {
                let t = i as f64 / (N - 1) as f64;
                let w: f64 = self.waves.iter().map(|(f, p, a)| a * (TAU * (f * t + p)).sin()).sum();
                self.wob_v[i] += self.kick * (0.45 + w);
            }
            self.kick = 0.0;
            self.env = self.env.max(0.001);
        }
        if self.env == 0.0 {
            return;
        }
        let n = (dt * 120.0).ceil().max(1.0);
        let h = dt / n;
        for _ in 0..n as usize {
            for i in 0..N {
                let (l, r) = (self.wob[i.saturating_sub(1)], self.wob[(i + 1).min(N - 1)]);
                let a = -WOB_K * self.wob[i] - WOB_C * self.wob_v[i] + WOB_LINK * (l + r - 2.0 * self.wob[i]);
                self.wob_v[i] += a * h;
                self.wob[i] += self.wob_v[i] * h;
            }
        }
        let amp = self.wob.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let speed = self.wob_v.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        self.env += (amp - self.env) * (1.0 - (-dt * if amp > self.env { 40.0 } else { 6.0 }).exp());
        if amp + speed * 0.02 < 0.03 && self.env < 0.05 {
            (self.wob, self.wob_v, self.env) = ([0.0; N], [0.0; N], 0.0);
        }
    }

    /// `bands` — что слышно (нет — край успокаивается), `ringing` — звенит будильник.
    pub fn step(&mut self, dt: f64, bands: Option<&[f32; BANDS]>, ringing: bool) {
        let dt = dt.clamp(0.0, 0.1);
        self.t += dt;
        self.wobble(dt);
        let bands = bands.filter(|_| self.dance);
        for (i, (f, s)) in self.fast.iter_mut().zip(&mut self.spec).enumerate() {
            let to = bands.map_or(0.0, |b| b[i] as f64);
            // всплеск — быстрее, спад — мягче
            *f += (to - *f) * part(if to > *f { 0.36 } else { 0.14 }, dt);
            *s += (*f - *s) * part(0.34, dt);
        }
        let loud = self.spec.iter().fold(0.0f64, |m, v| m.max(*v));
        self.lit += (loud - self.lit) * part(0.1, dt);
        self.bristle += (ringing as u8 as f64 - self.bristle) * part(if ringing { 0.12 } else { 0.08 }, dt);
        if self.bristle < 0.002 {
            self.bristle = 0.0;
        }
        // громкость по точкам, сглаженная: край — волна, а не зубцы
        let mut music: [f64; N] = std::array::from_fn(|i| {
            let at = i as f64 / (N - 1) as f64 * (BANDS - 1) as f64;
            let b = at as usize;
            let k = (1.0 - ((at - b as f64) * PI).cos()) / 2.0;
            let band = self.spec[b] * (1.0 - k) + self.spec[(b + 1).min(BANDS - 1)] * k;
            band.max(0.0).powf(1.35) * 17.0
        });
        for _ in 0..5 {
            let m = music;
            music = std::array::from_fn(|i| (m[i.saturating_sub(1)] + 2.0 * m[i] + m[(i + 1).min(N - 1)]) / 4.0);
        }
        self.moving = false;
        for (i, music) in music.into_iter().enumerate() {
            let t = i as f64 / (N - 1) as f64;
            // к углам — ноль, так же плавно, как само скругление
            let s0 = (PI * t).sin();
            let taper = s0 * s0 * (3.0 - 2.0 * s0);
            let spike = if self.bristle > 0.0 {
                // острия растут от середины к краям и дрожат
                let reach = (self.bristle * 1.6 - (t - 0.5).abs() * 1.2).clamp(0.0, 1.0);
                let shake = 0.6 + 0.4 * (self.t * 19.0 + i as f64 * 1.7).sin() * (self.t * 7.3 + i as f64 * 0.9).sin();
                reach * if i % 2 == 1 { 10.0 * shake } else { 1.2 }
            } else {
                0.0
            };
            self.depth[i] = (music + spike) * taper + (self.env * 0.85 + self.wob[i]).max(0.0) * smooth(s0 * 3.0);
            self.moving |= self.depth[i] > 0.05;
        }
        self.moving |= self.env > 0.0 || self.bristle > 0.0;
    }

    pub fn moving(&self) -> bool {
        self.moving
    }

    /// Глубина по точкам края слева направо; край ровный — пусто.
    pub fn dip(&self) -> &[f64] {
        if self.moving { &self.depth } else { &[] }
    }

    /// Насколько ярко светятся кончики, 0…1, и красные ли они (будильник).
    pub fn tips(&self) -> (f64, bool) {
        let loud = self.lit;
        ((loud.max(self.bristle) * 1.4).min(1.0), self.bristle > loud)
    }

    pub fn deepest(&self) -> f64 {
        self.dip().iter().fold(0.0, |m, v| m.max(*v))
    }

    /// Глубина на доле `t` прямого участка: по ней гнётся гирлянда.
    pub fn at(&self, t: f64) -> f64 {
        if !self.moving || !(0.0..=1.0).contains(&t) {
            return 0.0;
        }
        let f = t * (N - 1) as f64;
        let i = (f as usize).min(N - 2);
        let k = f - i as f64;
        self.depth[i] * (1.0 - k) + self.depth[i + 1] * k
    }
}

/// Гладкая кривая края от `x0` до `x1` на высоте `y` (Катмулл — Ром). `x1 < x0` — идём справа налево.
pub fn curve(dip: &[f64], x0: f32, x1: f32, y: f32) -> Vec<D2D1_BEZIER_SEGMENT> {
    let n = dip.len();
    if n < 2 {
        return Vec::new();
    }
    let p = |i: usize| {
        let i = i.min(n - 1);
        let d = dip[if x1 < x0 { n - 1 - i } else { i }];
        (x0 + (x1 - x0) * i as f32 / (n - 1) as f32, y + d as f32)
    };
    (0..n - 1)
        .map(|i| {
            let (a, b, c, d) = (p(i.saturating_sub(1)), p(i), p(i + 1), p(i + 2));
            D2D1_BEZIER_SEGMENT {
                point1: gfx::pt(b.0 + (c.0 - a.0) / 6.0, b.1 + (c.1 - a.1) / 6.0),
                point2: gfx::pt(c.0 - (d.0 - b.0) / 6.0, c.1 - (d.1 - b.1) / 6.0),
                point3: gfx::pt(c.0, c.1),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn край_пляшет_и_успокаивается() {
        let mut r = Rim::new();
        let mut bands = [0.0; BANDS];
        bands[8] = 0.9;
        (0..30).for_each(|_| r.step(1.0 / 60.0, Some(&bands), false));
        assert!(r.deepest() > 6.0 && r.at(0.3) > r.at(0.8) + 4.0, "{}", r.deepest());
        assert_eq!((r.dip()[0], r.at(1.5)), (0.0, 0.0));
        (0..240).for_each(|_| r.step(1.0 / 60.0, None, false));
        assert!(!r.moving() && r.dip().is_empty());
        // выключено в настройках — музыка края не трогает
        r.dance = false;
        (0..30).for_each(|_| r.step(1.0 / 60.0, Some(&bands), false));
        assert!(!r.moving());
    }

    #[test]
    fn посадка_качает_край() {
        let mut r = Rim::new();
        for h in [200.0, 120.0, 50.0, 36.0, 34.0, 34.0] {
            r.height(h, 1.0 / 60.0);
            r.step(1.0 / 60.0, None, false);
        }
        assert!(r.moving() && r.deepest() < 30.0, "{}", r.deepest());
        for _ in 0..600 {
            r.height(34.0, 1.0 / 60.0);
            r.step(1.0 / 60.0, None, false);
        }
        assert!(!r.moving());
    }
}
