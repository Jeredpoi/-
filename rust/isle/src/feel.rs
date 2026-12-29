//! Реакции Клоди на то, что происходит с компьютером и за окном: поймал загрузку, дёрнулся от зарядки, спрятался от грома.
//! Короткая сценка поверх любого занятия: поза, взгляд, глаза и вещи вокруг. Когда какую играть, решает `pill.rs`.

use std::f32::consts::{PI, TAU};

use crate::character::{LIGHT, Pose, STILL, hop, lerp, out, smooth, wave};
use crate::ink::{self, Ink};
use crate::wardrobe;

const SWEAT: u32 = 0x7DD3FC;
const BOLT: u32 = 0xFFD84D;
const RED: u32 = 0xF87171;
const GREEN: u32 = 0x4ADE80;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Feel {
    /// загрузка готова, пришёл файл: ловит посылку
    Gift,
    /// подключили зарядку
    Zap,
    /// батарея садится
    Weak,
    Cold,
    Hot,
    Thunder,
    /// громкость почти на полную
    Loud,
    /// звук выключили
    Hush,
    /// пропал интернет
    Lost,
    /// интернет вернулся
    Online,
    /// человек вернулся к компьютеру
    Hello,
    /// вернулся утром
    Morning,
}

/// Какие сейчас глаза.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eyes {
    Plain,
    /// ^ ^
    Happy,
    /// круглые от испуга
    Wide,
    /// зажмурился
    Shut,
    /// полуприкрыты
    Low,
}

/// Посылка у ручек с этой секунды.
const CAUGHT: f32 = 0.7;

/// Одинокая дуга 0..1..0 длиной `len` с момента `from`.
fn arc(a: f32, from: f32, len: f32) -> f32 {
    (((a - from) / len).clamp(0.0, 1.0) * PI).sin()
}

impl Feel {
    #[cfg(test)]
    pub const ALL: [(&'static str, Feel); 12] = [
        ("поймал загрузку", Feel::Gift),
        ("зарядка", Feel::Zap),
        ("батарея садится", Feel::Weak),
        ("мороз", Feel::Cold),
        ("жара", Feel::Hot),
        ("гроза", Feel::Thunder),
        ("слишком громко", Feel::Loud),
        ("звук выключен", Feel::Hush),
        ("нет интернета", Feel::Lost),
        ("интернет вернулся", Feel::Online),
        ("с возвращением", Feel::Hello),
        ("доброе утро", Feel::Morning),
    ];

    /// Сколько секунд длится.
    pub fn len(self) -> f32 {
        match self {
            Self::Gift => 3.4,
            Self::Zap | Self::Loud | Self::Online => 2.6,
            Self::Weak => 4.2,
            Self::Cold | Self::Lost => 3.6,
            Self::Hot | Self::Morning => 4.0,
            Self::Thunder => 3.0,
            Self::Hush | Self::Hello => 2.6,
        }
    }

    /// Насколько сценка сейчас перекрывает обычную позу.
    pub fn weight(self, a: f32) -> f32 {
        smooth(a / 0.22) * smooth((self.len() - a) / 0.4)
    }

    pub fn pose(self, a: f32) -> Pose {
        let mut p = STILL;
        match self {
            Self::Gift => {
                let got = smooth((a - CAUGHT + 0.08) / 0.16);
                // тянется вверх, ловит, приседает под тяжестью и подпрыгивает от радости
                p.squash = -0.2 * (1.0 - got) + 0.8 * arc(a, CAUGHT, 0.35);
                let joy = smooth((a - 1.2) / 0.2) * smooth((2.9 - a) / 0.3);
                p.dy = 0.2 + 1.0 * arc(a, CAUGHT, 0.4) - 1.7 * joy * hop((a - 1.2) * 1.8);
                p.both(lerp(0.4, -1.2, got), lerp(-2.8, 1.0, got));
            }
            Self::Zap => {
                let jolt = smooth((0.75 - a) / 0.15);
                let joy = smooth((a - 0.85) / 0.2);
                p.dx = (a * 48.0).sin() * 0.45 * jolt;
                p.squash = -0.35 * jolt;
                p.dy = -0.9 * jolt - 1.8 * joy * hop((a - 0.85) * 1.9) * smooth((2.4 - a) / 0.5);
                p.both(0.7, lerp(-1.4, -2.7, joy) + 0.3 * (a * 40.0).sin() * jolt);
                p.apart(0.6 * jolt);
            }
            Self::Weak => {
                p.dy = 1.25 + 0.2 * (a * 1.8).sin();
                p.squash = 0.35;
                p.tilt = (a * 1.7).sin() * 5.0;
                p.both(-0.2, 1.1);
            }
            Self::Cold => {
                p.dx = (a * 44.0).sin() * 0.24;
                p.dy = 0.7;
                p.squash = 0.15;
                p.both(-3.0, 0.4); // обнял себя
            }
            Self::Hot => {
                p.dy = 0.7 + 0.2 * (a * 2.4).sin();
                p.squash = 0.2;
                p.tilt = -4.0;
                p.arm[0] = (0.0, 0.8);
                p.arm[1] = (0.3 + 0.7 * (a * 11.0).sin(), -2.3); // обмахивается
            }
            Self::Thunder => {
                let hide = smooth((a - 0.55) / 0.2);
                p.dy = -2.8 * arc(a, 0.12, 0.45) + 1.4 * hide;
                p.squash = 0.25 * hide - 0.3 * arc(a, 0.12, 0.4);
                p.dx = (a * 40.0).sin() * 0.2 * hide * smooth((2.4 - a) / 0.6);
                p.both(lerp(0.7, -3.0, hide), lerp(-2.4, -1.8, hide)); // закрыл глаза ручками
            }
            Self::Loud => {
                p.dx = (a * 30.0).sin() * 0.28;
                p.dy = 0.5;
                p.tilt = wave(a * 1.4) * 4.0;
                p.both(-2.2, -2.0);
            }
            Self::Hush => {
                p.arm[1] = (-4.3, 0.2); // палец у рта
                p.tilt = 4.0;
                p.dx = 0.4;
                p.dy = 0.35 + 0.12 * (a * 3.0).sin();
            }
            Self::Lost => {
                p.tilt = wave(a * 0.45) * 5.0;
                p.dx = wave(a * 0.45) * 0.7;
                p.both(0.7, -1.0 - 0.5 * arc(a, 0.8, 1.6)); // разводит ручками
            }
            Self::Online => {
                p.dy = -2.0 * hop(a * 1.7) * smooth((2.3 - a) / 0.6);
                p.both(0.6, -2.7);
            }
            Self::Hello => {
                p.dy = 0.2 - 1.9 * arc(a, 0.1, 0.5);
                p.arm[1] = (0.7 + 0.5 * (a * 11.0).sin(), -2.6);
                p.arm[0] = (0.2, -0.4);
                p.tilt = 4.0 * (a * 5.5).sin() * smooth((a - 0.6) / 0.3);
            }
            Self::Morning => {
                // сладко тянется, потом бодро подпрыгивает
                let up = smooth(a / 0.7) * smooth((2.3 - a) / 0.4);
                p.squash = -0.45 * up;
                p.dy = 0.4 * (1.0 - up) - 1.6 * arc(a, 2.7, 0.5);
                p.tilt = 5.0 * (a * 2.2).sin() * up;
                p.both(0.5, -3.0 * up - 1.6 * arc(a, 2.6, 0.9));
            }
        }
        p
    }

    /// Куда смотрит: −1..1 по обеим осям.
    pub fn look(self, a: f32) -> (f32, f32) {
        match self {
            Self::Gift if a < CAUGHT => (0.0, -1.0),
            Self::Gift => (0.0, 0.8),
            Self::Zap => (0.8, 0.0),
            Self::Weak => (0.5, 0.8),
            Self::Cold | Self::Loud | Self::Hush | Self::Hello => (0.0, 0.2),
            Self::Hot => (0.7, -0.6),
            Self::Thunder => (0.6, -1.0),
            Self::Lost => (wave(a * 0.45), -0.5),
            Self::Online => (0.8, -0.8),
            Self::Morning => (0.9, -0.7),
        }
    }

    pub fn eyes(self, a: f32) -> Eyes {
        match self {
            Self::Gift if a > CAUGHT + 0.25 => Eyes::Happy,
            Self::Zap if a < 0.8 => Eyes::Wide,
            Self::Zap | Self::Online | Self::Hello => Eyes::Happy,
            Self::Weak | Self::Hot => Eyes::Low,
            Self::Cold if a % 1.2 < 0.75 => Eyes::Shut,
            Self::Thunder if a < 0.6 => Eyes::Wide,
            Self::Thunder if a < 2.2 => Eyes::Shut,
            Self::Loud => Eyes::Shut,
            Self::Morning if a < 2.2 => Eyes::Shut,
            Self::Morning => Eyes::Happy,
            _ => Eyes::Plain,
        }
    }

    /// Рот: ширина и высота; ноль — его не видно.
    pub fn mouth(self, a: f32) -> (f32, f32) {
        match self {
            Self::Morning => (1.0 + 0.7 * arc(a, 0.3, 1.7), 1.9 * arc(a, 0.3, 1.7)),
            Self::Hot => (1.0, 0.7 + 0.25 * (a * 9.0).sin()),
            Self::Thunder if a < 0.7 => (0.9, 1.1),
            Self::Cold => (1.5, 0.35 + 0.2 * (a * 50.0).sin()),
            Self::Loud => (1.1, 0.5),
            Self::Weak | Self::Lost => (1.0, 0.28),
            _ => (0.0, 0.0),
        }
    }

    /// Вещи вокруг: не наклоняются вместе с телом. `w` — видимость сценки.
    pub fn signs(self, ink: &mut Ink, a: f32, w: f32) {
        ink.dim(w, |ink| match self {
            Self::Gift => {
                // падает с разгоном, у ручек пружинит
                let y = if a < CAUGHT {
                    lerp(-9.0, 6.3, (a / CAUGHT).powi(2))
                } else {
                    6.3 + 0.7 * arc(a, CAUGHT, 0.4)
                };
                parcel(ink, 6.5, y);
                if a > CAUGHT {
                    sparks(ink, out((a - CAUGHT) / 0.9), smooth((2.2 - a) / 0.8));
                }
            }
            Self::Zap => {
                let s = 0.9 + 0.12 * (a * 14.0).sin();
                ink.with(ink::scale(s, s, 14.8, 1.6), |ink| bolt(ink, 14.8, 1.6, BOLT));
                let k = smooth((0.8 - a) / 0.2);
                for i in 0..4 {
                    let t = a * 9.0 + i as f32 * 1.7;
                    let (x, y) = ([0.2, 12.4, 1.0, 11.6][i], [0.8, 5.8, 6.2, -0.6][i]);
                    ink.dim(k * (0.5 + 0.5 * t.sin()), |ink| wardrobe::star(ink, BOLT, x, y, 0.8));
                }
            }
            Self::Weak => {
                // пустая батарейка мигает
                let on = 0.45 + 0.55 * smooth(wave(a * 0.9) * 1.5 + 0.5);
                ink.dim(on, |ink| {
                    ink.rect(LIGHT, 12.7, -1.0, 4.0, 0.45);
                    ink.rect(LIGHT, 12.7, 1.15, 4.0, 0.45);
                    ink.rect(LIGHT, 12.7, -1.0, 0.45, 2.6);
                    ink.rect(LIGHT, 16.25, -1.0, 0.45, 2.6);
                    ink.rect(LIGHT, 16.7, -0.2, 0.5, 1.0);
                    ink.rect(RED, 13.45, -0.3, 0.7, 1.2);
                });
                drop(ink, 1.2, 0.6, a * 0.45);
            }
            Self::Cold => {
                // пар изо рта
                for i in 0..3 {
                    let ph = (a * 0.7 + i as f32 / 3.0).fract();
                    ink.dim(0.55 * (ph * PI).sin(), |ink| {
                        ink.dot(0xE2E8F0, 11.6 + ph * 3.6, 4.4 - ph * 2.2, 0.5 + 0.7 * ph);
                    });
                }
                for (x, y, d) in [(-0.6, 0.2, 0.0), (14.6, -0.8, 0.4)] {
                    ink.dim(0.5 + 0.5 * wave(a * 0.6 + d).abs(), |ink| flake(ink, x, y, 1.0, a * 30.0));
                }
            }
            Self::Hot => {
                for (x, y, d) in [(0.4, 1.0, 0.0), (12.4, 3.0, 0.5), (1.4, 3.4, 0.75)] {
                    drop(ink, x, y, a * 0.7 + d);
                }
                // марево над головой
                for i in 0..3 {
                    let ph = (a * 0.5 + i as f32 / 3.0).fract();
                    let x = 4.0 + i as f32 * 2.4 + 0.3 * wave(ph * 2.0);
                    ink.dim(0.6 * (ph * PI).sin(), |ink| {
                        ink.line(0xFDBA74, (x, -0.8 - ph * 1.6), (x + 0.4, -1.8 - ph * 1.6), 0.35)
                    });
                }
            }
            Self::Thunder => {
                // вспышка дважды, как настоящая
                let f = smooth((0.34 - a) / 0.1).max(smooth((0.1 - (a - 0.5).abs()) / 0.06));
                ink.dim(f, |ink| ink.with(ink::scale(1.25, 1.25, 14.6, 1.0), |ink| bolt(ink, 14.6, 1.0, 0xFFF3B0)));
            }
            Self::Loud => {
                for side in [-1.0f32, 1.0] {
                    for i in 0..3 {
                        let ph = (a * 1.7 + i as f32 / 3.0).fract();
                        let x = 6.5 + side * (10.6 - ph * 2.6);
                        ink.dim(0.9 * (ph * PI).sin(), |ink| {
                            ink.rect(LIGHT, x - 0.3, 3.6 - 1.7 * (1.0 - ph * 0.5), 0.6, 3.4 * (1.0 - ph * 0.5))
                        });
                    }
                }
            }
            Self::Hush => {
                ink.dim(0.8, |ink| wardrobe::note(ink, 13.4, 1.8, 1.0, false));
                let k = out((a - 0.25) / 0.3);
                if k > 0.0 {
                    ink.line(RED, (12.2, 2.6), (lerp(12.2, 16.0, k), lerp(2.6, -1.2, k)), 0.5);
                }
            }
            Self::Lost => {
                waves(ink, 3.0, 0x9CA3AF, 0.55);
                let k = out((a - 0.4) / 0.3);
                if k > 0.0 {
                    ink.line(RED, (12.4, -1.8), (lerp(12.4, 16.8, k), lerp(-1.8, 2.4, k)), 0.5);
                }
                let y = -2.9 - 0.3 * (a * 3.0).sin();
                ink.sprite(LIGHT, &["xxx", "..x", ".xx", "...", ".x."], 5.6, y, 0.52);
            }
            Self::Online => waves(ink, a * 3.6, GREEN, 1.0),
            Self::Hello => sparks(ink, out((a - 0.2) / 0.9), smooth((1.7 - a) / 0.7) * smooth(a / 0.3)),
            Self::Morning => {
                // солнце встаёт справа
                let y = lerp(5.0, 0.6, out(a / 1.4));
                ink.dim(smooth(a / 0.6), |ink| {
                    for i in 0..8 {
                        let r = i as f32 * TAU / 8.0 + a * 0.6;
                        let (c, s) = (r.cos(), r.sin());
                        ink.line(BOLT, (15.0 + c * 1.6, y + s * 1.6), (15.0 + c * 2.3, y + s * 2.3), 0.35);
                    }
                    ink.dot(BOLT, 15.0, y, 1.15);
                });
            }
        });
    }
}

fn parcel(ink: &mut Ink, x: f32, y: f32) {
    ink.round(0xC98B4B, x - 2.2, y - 1.6, 4.4, 3.4, 0.25);
    ink.rect(0xE0A868, x - 2.2, y - 1.6, 4.4, 0.8);
    ink.rect(0xFFE08A, x - 0.4, y - 1.6, 0.8, 3.4);
    for side in [-1.0, 1.0] {
        ink.quad(
            0xFFE08A,
            [(x, y - 1.6), (x + side * 1.3, y - 2.7), (x + side * 1.5, y - 1.8), (x + side * 0.4, y - 1.5)],
        );
    }
}

fn bolt(ink: &mut Ink, x: f32, y: f32, c: u32) {
    ink.quad(c, [(x + 0.5, y - 2.4), (x + 1.3, y - 2.4), (x + 0.1, y + 0.4), (x - 1.2, y + 0.4)]);
    ink.quad(c, [(x + 1.2, y - 0.4), (x - 0.1, y - 0.4), (x - 1.0, y + 2.6), (x - 0.7, y + 2.6)]);
}

/// Капля стекает и тает.
fn drop(ink: &mut Ink, x: f32, y: f32, ph: f32) {
    let ph = ph.fract();
    ink.dim(smooth(ph * 6.0) * smooth((1.0 - ph) * 3.0), |ink| {
        let y = y + ph * 3.0;
        ink.oval(SWEAT, x, y, 0.45, 0.55);
        ink.quad(SWEAT, [(x - 0.4, y - 0.15), (x, y - 1.1), (x + 0.4, y - 0.15), (x, y + 0.2)]);
    });
}

fn flake(ink: &mut Ink, x: f32, y: f32, r: f32, deg: f32) {
    for i in 0..3 {
        let (s, c) = (deg + i as f32 * 60.0).to_radians().sin_cos();
        ink.line(0xBAE6FD, (x - c * r, y - s * r), (x + c * r, y + s * r), 0.28);
    }
}

/// Дуги Wi-Fi; `n` — сколько уже загорелось.
fn waves(ink: &mut Ink, n: f32, c: u32, a: f32) {
    let (x, y) = (14.6, 2.4);
    ink.dim(a * smooth(n * 3.0), |ink| ink.dot(c, x, y, 0.5));
    for i in 0..3 {
        let k = smooth(n - i as f32);
        let r = 1.4 + i as f32 * 1.15;
        ink.dim(a * k, |ink| {
            let at = |j: i32| {
                let g = (-90.0 + j as f32 * 15.0f32).to_radians();
                (x + g.cos() * r, y + g.sin() * r)
            };
            (-3..3).for_each(|j| ink.line(c, at(j), at(j + 1), 0.5));
        });
    }
}

/// Звёздочки разлетаются от Клоди.
fn sparks(ink: &mut Ink, k: f32, a: f32) {
    for i in 0..6 {
        let g = i as f32 * TAU / 6.0 + 0.4;
        let r = 5.6 + 3.0 * k;
        let c = [LIGHT, 0xFFD166, 0xFF9EBB][i % 3];
        ink.dim(a, |ink| wardrobe::star(ink, c, 6.5 + g.cos() * r, 3.5 + g.sin() * r * 0.6, 0.7));
    }
}
