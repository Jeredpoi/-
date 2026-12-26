//! Живой фон плеера: обложка крупными пятнами, которые медленно перетекают друг в друга и «дышат» в такт музыке.
//! Алгоритм Kawarp (better-lyrics/kawarp, MIT) — размытая обложка, искажённая шумом симплекса, как фон в Spicy Lyrics.
//! Кадр считается маленьким (доли миллисекунды), а видеокарта плавно растягивает его на всю карточку.

use std::cell::{Cell, RefCell};

use crate::gfx::Gfx;
use crate::hdr;
use crate::home::half;
use crate::media::Cover;
use crate::spectrum::Heard;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::core::Result;

const W: usize = 96;
const H: usize = 48;
/// клеток в сетке шума
const NX: usize = 24;
const NY: usize = 16;
/// сторона образца обложки
const S: usize = 24;
/// сначала остаётся столько крупных пятен
const N: usize = 8;

type Rgb = [f32; 3];
type Sample = Vec<Rgb>;

pub struct Aurora {
    src: Sample,
    old: Sample,
    fade: f32,
    t: f64,
    level: f64,
    energy: f64,
    beat: f64,
    since: f64,
    px: Vec<Rgb>,
    /// насколько точка далека от середины, 0…1
    far: Vec<f64>,
    fresh: Cell<bool>,
    bmp: RefCell<Option<ID2D1Bitmap1>>,
}

impl Aurora {
    pub fn new() -> Self {
        let mut a = Self {
            src: sample(None),
            old: Vec::new(),
            fade: 1.0,
            t: 0.0,
            level: 0.0,
            energy: 0.0,
            beat: 0.0,
            since: 0.0,
            px: vec![[0.0; 3]; W * H],
            far: (0..W * H)
                .map(|i| {
                    let (u, v) = (((i % W) as f64 + 0.5) / W as f64, ((i / W) as f64 + 0.5) / H as f64);
                    smooth((u - 0.5).hypot(v - 0.5) / 0.7)
                })
                .collect(),
            fresh: Cell::new(true),
            bmp: RefCell::new(None),
        };
        a.render(1.0);
        a
    }

    /// Новая обложка: фон примерно за секунду перетекает в её цвета.
    pub fn set_cover(&mut self, c: Option<&Cover>) {
        self.old = self.now();
        self.src = sample(c);
        self.fade = 0.0;
    }

    /// Поменялась яркость белого.
    pub fn rebuild(&self) {
        self.fresh.set(true);
    }

    pub fn fading(&self) -> bool {
        self.fade < 1.0
    }

    pub fn step(&mut self, dt: f64, h: &Heard) {
        let dt = dt.min(0.1);
        let lvl = (h.bands.iter().take(4).sum::<f32>() / 4.0).clamp(0.0, 1.0) as f64;
        let ease = |tau: f64| 1.0 - (-dt / tau).exp();
        // мягко в обе стороны: резкий скачок на ударе выглядел как рывок кадров
        self.level += (lvl - self.level) * ease(if lvl > self.level { 0.2 } else { 0.5 });
        let hit = (-h.since_beat() * 3.5).exp();
        self.beat += (hit - self.beat) * ease(if hit > self.beat { 0.09 } else { 0.25 });
        self.energy += (h.energy - self.energy) * ease(2.5);
        self.t += dt * (1.0 + 1.2 * self.energy + 0.6 * self.level);
        self.fade = (self.fade + dt as f32 / 1.1).min(1.0);
        self.since += dt;
        if self.since >= 1.0 / 61.0 {
            self.since = 0.0;
            // на ударе фон чуть «вздыхает»
            self.render(1.0 + 0.15 * self.level + 0.12 * self.beat);
        }
    }

    fn now(&self) -> Sample {
        if self.fade >= 1.0 || self.old.is_empty() {
            return self.src.clone();
        }
        let k = self.fade * self.fade * (3.0 - 2.0 * self.fade);
        let mix = |(a, b): (&Rgb, &Rgb)| std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k);
        self.old.iter().zip(&self.src).map(mix).collect()
    }

    fn render(&mut self, warp: f64) {
        let src = self.now();
        let t = self.t * 0.05;
        // крупные медленные пятна и детали помельче
        let shift = |u: f64, v: f64| {
            let a = noise(u * 0.35 + t, v * 0.35 + t * 0.7) * 0.65 + noise(u * 0.9 + t * 1.2 + 100.0, v * 0.9 - t) * 0.35;
            let b = noise(u * 0.35 - t * 0.8 + 50.0, v * 0.35 + t * 0.5 + 50.0) * 0.65 + noise(u * 0.9 - t, v * 0.9 + t * 1.1 + 100.0) * 0.35;
            (a, b)
        };
        // шум меняется плавно: считаем его в узлах редкой сетки, между ними — прямые. Раз в десять дешевле, на глаз то же
        let net: Vec<(f64, f64)> = (0..(NX + 1) * (NY + 1))
            .map(|i| shift((i % (NX + 1)) as f64 / NX as f64, (i / (NX + 1)) as f64 / NY as f64))
            .collect();
        for (i, p) in self.px.iter_mut().enumerate() {
            let (u, v) = (((i % W) as f64 + 0.5) / W as f64, ((i / W) as f64 + 0.5) / H as f64);
            // к середине искажение сильнее
            let k = (1.0 - self.far[i]) * warp;
            let (a, b) = between(&net, u, v);
            let c = pick(&src, (u + a * k).clamp(0.0, 1.0), (v + b * k).clamp(0.0, 1.0));
            // насыщеннее и чуть темнее — под белый текст
            let l = luma(c);
            *p = c.map(|x| ((l + (x - l) * 1.5) * 0.88).clamp(0.0, 1.0));
        }
        self.fresh.set(true);
    }

    /// Готовый кадр на видеокарте.
    /// `dim` — во сколько раз темнее самих цветов: под белым текстом. У одного фона всегда одинаковое.
    pub fn bitmap(&self, g: &Gfx, dim: f32) -> Result<ID2D1Bitmap1> {
        let mut slot = self.bmp.borrow_mut();
        if let Some(b) = slot.as_ref().filter(|_| !self.fresh.get()) {
            return Ok(b.clone());
        }
        let one = half(1.0);
        let px: Vec<[u16; 4]> = self
            .px
            .iter()
            .map(|p| {
                let [r, gr, b] = p.map(|x| half(hdr::linear(x) * g.white * dim));
                [r, gr, b, one]
            })
            .collect();
        let pitch = (W * 8) as u32;
        let b = match slot.take() {
            Some(b) => {
                unsafe { b.CopyFromMemory(None, px.as_ptr().cast(), pitch)? };
                b
            }
            None => {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let size = D2D_SIZE_U {
                    width: W as u32,
                    height: H as u32,
                };
                unsafe { g.ctx.CreateBitmap(size, Some(px.as_ptr().cast()), pitch, &props)? }
            }
        };
        self.fresh.set(false);
        *slot = Some(b.clone());
        Ok(b)
    }
}

/// Сдвиг в точке между узлами сетки.
fn between(net: &[(f64, f64)], u: f64, v: f64) -> (f64, f64) {
    let (x, y) = (u * NX as f64, v * NY as f64);
    let (i, j) = ((x as usize).min(NX - 1), (y as usize).min(NY - 1));
    let (fx, fy) = (x - i as f64, y - j as f64);
    let at = |i: usize, j: usize| net[j * (NX + 1) + i];
    let mix = |a: (f64, f64), b: (f64, f64), k: f64| (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
    mix(mix(at(i, j), at(i + 1, j), fx), mix(at(i, j + 1), at(i + 1, j + 1), fx), fy)
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn luma(c: Rgb) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// Обложка → крупные цветовые пятна без резких границ. Нет обложки — розовое, синее и оранжевое пятно.
/// Ярче этого бледные цвета обложки почти не становятся.
const LIGHT: f32 = 0.5;

fn sample(c: Option<&Cover>) -> Sample {
    let Some(c) = c.filter(|c| c.w as usize >= N && c.h as usize >= N) else {
        let spots = [
            (0.25, 0.3, 6.0, [0.91, 0.33, 0.74]),
            (0.75, 0.7, 6.0, [0.36, 0.48, 1.0]),
            (0.8, 0.2, 8.0, [1.0, 0.61, 0.37]),
        ];
        let at = |i: usize| {
            let (u, v) = ((i % S) as f32 / S as f32, (i / S) as f32 / S as f32);
            let w = spots.map(|s: (f32, f32, f32, Rgb)| (-((u - s.0).powi(2) + (v - s.1).powi(2)) * s.2).exp());
            let sum = w.iter().sum::<f32>() + 0.05;
            std::array::from_fn(|c| spots.iter().zip(w).map(|(s, w)| s.3[c] * w).sum::<f32>() / sum)
        };
        return (0..S * S).map(at).collect();
    };
    let (w, h) = (c.w as usize, c.h as usize);
    let mut small = [[[0f32; 3]; N]; N];
    for (y, row) in small.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            let (y0, y1, x0, x1) = (y * h / N, (y + 1) * h / N, x * w / N, (x + 1) * w / N);
            let mut sum = [0u32; 3];
            for line in y0..y1 {
                for p in c.bgra[(line * w + x0) * 4..(line * w + x1) * 4].as_chunks::<4>().0 {
                    (sum[0], sum[1], sum[2]) = (sum[0] + p[2] as u32, sum[1] + p[1] as u32, sum[2] + p[0] as u32);
                }
            }
            *cell = sum.map(|s| s as f32 / ((y1 - y0) * (x1 - x0)) as f32 / 255.0);
        }
    }
    let at = |i: usize| {
        let place = |n: usize| {
            let f = n as f64 / (S - 1) as f64 * (N - 1) as f64;
            let i = (f as usize).min(N - 2);
            (i, smooth(f - i as f64) as f32)
        };
        let ((x, kx), (y, ky)) = (place(i % S), place(i / S));
        let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
        let c: Rgb = std::array::from_fn(|n| {
            let row = |r: &[Rgb; N]| mix(r[x][n], r[x + 1][n], kx);
            mix(row(&small[y]), row(&small[y + 1]), ky)
        });
        // тёмные места чуть подтянуты к сине-серому: без чёрных провалов
        let k = (1.0 - smooth(luma(c) as f64 / 0.5)) as f32 * 0.15;
        let tint = [0.157, 0.157, 0.235];
        // белёсые и светло-серые приглушены: белый текст на них пропадал. Сочные цвета не трогаем
        let l = luma(c).max(0.001);
        let (hi, lo) = (c[0].max(c[1]).max(c[2]).max(0.001), c[0].min(c[1]).min(c[2]));
        let pale = 1.0 - smooth(((hi - lo) / hi / 0.45).min(1.0) as f64) as f32;
        let calm = 1.0 - pale * (l - LIGHT).max(0.0) * 0.75 / l;
        std::array::from_fn(|n| mix(c[n], tint[n], k) * calm)
    };
    (0..S * S).map(at).collect()
}

/// Цвет образца в точке, сглаженный между соседями.
fn pick(s: &[Rgb], u: f64, v: f64) -> Rgb {
    let (x, y) = (u * (S - 1) as f64, v * (S - 1) as f64);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(S - 1), (y0 + 1).min(S - 1));
    let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
    std::array::from_fn(|c| {
        let a = s[y0 * S + x0][c] * (1.0 - fx) + s[y0 * S + x1][c] * fx;
        let b = s[y1 * S + x0][c] * (1.0 - fx) + s[y1 * S + x1][c] * fx;
        a * (1.0 - fy) + b * fy
    })
}

/// Двумерный шум симплекса, −1…1.
fn noise(vx: f64, vy: f64) -> f64 {
    const G: f64 = 0.211324865405187;
    const F: f64 = 0.366025403784439;
    let wrap = |x: f64| x - (x / 289.0).floor() * 289.0;
    let perm = |x: f64| wrap((x * 34.0 + 1.0) * x);
    let s = (vx + vy) * F;
    let (ix, iy) = ((vx + s).floor(), (vy + s).floor());
    let t = (ix + iy) * G;
    let (x0, y0) = (vx - ix + t, vy - iy + t);
    let (i1, j1) = if x0 > y0 { (1.0, 0.0) } else { (0.0, 1.0) };
    let (ix, iy) = (wrap(ix), wrap(iy));
    let corner = |di: f64, dj: f64, x: f64, y: f64| {
        let m = (0.5 - x * x - y * y).max(0.0).powi(4);
        let p = perm(perm(iy + dj) + ix + di) / 41.0;
        let fx = 2.0 * p.fract() - 1.0;
        let (h, a) = (fx.abs() - 0.5, fx - (fx + 0.5).floor());
        m * (1.79284291400159 - 0.85373472095314 * (a * a + h * h)) * (a * x + h * y)
    };
    130.0 * (corner(0.0, 0.0, x0, y0) + corner(i1, j1, x0 + G - i1, y0 + G - j1) + corner(1.0, 1.0, x0 + 2.0 * G - 1.0, y0 + 2.0 * G - 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn шум_в_пределах_и_без_скачков() {
        let mut last = noise(0.0, 0.0);
        for i in 1..5000 {
            let n = noise(i as f64 * 0.01, i as f64 * 0.007);
            assert!(n.abs() <= 1.01 && (n - last).abs() < 0.12, "{i}: {last} → {n}");
            last = n;
        }
    }

    #[test]
    fn фон_берёт_цвета_обложки() {
        let red = Cover {
            w: 16,
            h: 16,
            bgra: [20, 20, 220, 255].repeat(256),
        };
        let mut a = Aurora::new();
        a.set_cover(Some(&red));
        for _ in 0..60 {
            a.step(0.033, &Heard::SILENCE);
        }
        assert!(!a.fading());
        assert!(a.px.iter().all(|p| p[0] > 0.6 && p[1] < 0.1 && p[2] < 0.1));
        // на белой обложке фон серый, белые подписи поверх него читаются
        a.set_cover(Some(&Cover {
            w: 16,
            h: 16,
            bgra: vec![255; 1024],
        }));
        (0..60).for_each(|_| a.step(0.033, &Heard::SILENCE));
        assert!(a.px.iter().all(|p| p[0] > 0.3 && p[0] < 0.58));
    }
}
