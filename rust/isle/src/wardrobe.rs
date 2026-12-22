//! Вещи Клоди: одежда, шапки, очки, наушники, предметы занятий, кровать и ноутбук.
//! Координаты — клетки спрайта: голова x 2..11, верх y = 0; рисуется половинками клеток — видно швы, камни, звёзды.

use crate::character::{Act, Holiday, LIGHT, Outfit, Scene, smooth};
use crate::ink::{self, Ink};
use std::f32::consts::{PI, TAU};

const WHITE: u32 = 0xECECF1;
const PAPER: u32 = 0xF4F1E8;
const RED: u32 = 0xF87171;
const GOLD: u32 = 0xFACC15;
const GOLD_DARK: u32 = 0xCA8A04;
const SKY: u32 = 0x3B82F6;
const GREEN: u32 = 0x4ADE80;
const LEAF: u32 = 0x22C55E;
const BLUE: u32 = 0x60A5FA;
const STAR: u32 = 0xFDE047;
const BONE: u32 = 0xF4F1E8;
const GREY: u32 = 0xB8B8C2;
const METAL: u32 = 0x6B7280;
const STEEL: u32 = 0x9CA3AF;
const STEEL_DARK: u32 = 0x4B5563;
const LEATHER: u32 = 0x8A552B;
const LEATHER_DARK: u32 = 0x5C371A;
const DARK: u32 = 0x27272A;
const BLACK: u32 = 0x0A0A0C;

fn wave(x: f32) -> f32 {
    (x.rem_euclid(1.0) * TAU).sin()
}

fn hop(x: f32) -> f32 {
    (x.rem_euclid(1.0) * PI).sin()
}

fn lerp(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

// ---------- движение предметов: по нему же Клоди водит глазами и ручками

/// Чеканка: 0 — мяч у ноги.
pub fn ball_phase(a: f32) -> f32 {
    (a * 1.35).fract()
}

pub fn ball(a: f32) -> (f32, f32) {
    let p = ball_phase(a);
    let h = 4.0 * p * (1.0 - p);
    (13.4 + (p * PI).sin() * 0.5, 7.7 - h * 6.4)
}

/// Жонглирование: три мяча каскадом, каждый летит дугой из руки в руку.
pub fn juggle(a: f32, i: usize) -> (f32, f32) {
    let u = a * 1.15 + i as f32 * 2.0 / 3.0;
    let (n, p) = (u.floor() as i32, u.fract());
    let x = if n % 2 == 0 { lerp(0.6, 12.4, p) } else { lerp(12.4, 0.6, p) };
    (x, 3.6 - 4.0 * p * (1.0 - p) * 6.2)
}

/// Йо-йо: на сколько клеток катушка опустилась от ручки.
pub fn yoyo(a: f32) -> f32 {
    (a * 2.1).sin().abs().powf(0.7) * 3.6
}

/// Бумажный самолётик: восьмёрка вокруг головы; третье — куда летит (−1..1).
pub fn plane(a: f32) -> (f32, f32, f32) {
    let t = a * 0.95;
    (6.5 + t.sin() * 9.0, 0.6 - (t * 2.0).sin() * 2.2, t.cos())
}

/// Воздушный змей: парит справа-сверху и покачивается на ветру.
pub fn kite(a: f32) -> (f32, f32) {
    (16.6 + (a * 0.9).sin() * 1.1, -1.2 + (a * 1.7).sin() * 0.7)
}

/// Глоток кофе: 0 — чашка внизу, 1 — у рта.
pub fn sip(a: f32) -> f32 {
    smooth(((a * 0.8 - 1.2).sin() - 0.6) * 5.0)
}

/// Кусочек: 0 — жуёт, 1 — у рта.
pub fn bite(a: f32, speed: f32) -> f32 {
    smooth(((a * speed).sin() - 0.45) * 4.0)
}

/// Кубик собран: последние полторы секунды из девяти.
pub fn solved(a: f32) -> bool {
    a % 9.0 > 7.4
}

/// Гантели: 1 — над головой.
pub fn lift(a: f32) -> f32 {
    smooth(0.5 - 0.62 * (a * 2.2).cos())
}

// ---------- мелочи

pub fn star(i: &mut Ink, c: u32, x: f32, y: f32, r: f32) {
    let r = r.max(0.1);
    let k = r * 0.28;
    i.quad(c, [(x, y - r), (x + k, y), (x, y + r), (x - k, y)]);
    i.quad(c, [(x - r, y), (x, y - k), (x + r, y), (x, y + k)]);
}

pub fn note(i: &mut Ink, x: f32, y: f32, s: f32, double: bool) {
    i.oval(LIGHT, x, y, 0.62 * s, 0.46 * s);
    i.rect(LIGHT, x + 0.34 * s, y - 2.0 * s, 0.28 * s, 2.0 * s);
    if double {
        i.oval(LIGHT, x + 1.7 * s, y - 0.3 * s, 0.62 * s, 0.46 * s);
        i.rect(LIGHT, x + 2.04 * s, y - 2.3 * s, 0.28 * s, 2.0 * s);
        i.quad(
            LIGHT,
            [
                (x + 0.34 * s, y - 2.0 * s),
                (x + 2.32 * s, y - 2.35 * s),
                (x + 2.32 * s, y - 1.75 * s),
                (x + 0.34 * s, y - 1.4 * s),
            ],
        );
    } else {
        i.quad(
            LIGHT,
            [
                (x + 0.34 * s, y - 2.0 * s),
                (x + 1.25 * s, y - 1.45 * s),
                (x + 1.2 * s, y - 0.8 * s),
                (x + 0.5 * s, y - 1.4 * s),
            ],
        );
    }
}

/// Полоска по грудке с чередованием цветов (шарф).
fn stripes(i: &mut Ink, a: u32, b: u32, y: f32, h: f32) {
    i.rect(a, 2.0, y, 9.0, h);
    for x in 0..4 {
        i.rect(b, 3.0 + x as f32 * 2.0, y, 1.0, h);
    }
}

// ---------- одежда на теле

pub fn clothes(i: &mut Ink, s: &Scene) {
    let sway = (s.t * 1.7).sin() * 0.18;
    match s.outfit {
        Outfit::Winter => {
            let (c, d) = (0xC0392B, 0x9B2A1F);
            i.rect(c, 2.0, 4.0, 9.0, 1.1);
            i.rect(d, 2.0, 4.8, 9.0, 0.3);
            // конец шарфа качается
            i.quad(c, [(8.8, 4.9), (10.2, 4.9), (10.2 + sway, 7.2), (8.8 + sway, 7.2)]);
            for k in 0..3 {
                i.rect(d, 8.8 + sway + k as f32 * 0.55, 7.2, 0.3, 0.45);
            }
        }
        Outfit::Autumn => {
            stripes(i, 0xE3A52B, 0xB4532A, 4.0, 0.95);
            for k in 0..4 {
                let c = if k % 2 == 0 { 0xB4532A } else { 0xE3A52B };
                i.rect(c, 3.0 + sway * k as f32 * 0.3, 4.9 + k as f32 * 0.6, 1.2, 0.62);
            }
            i.rect(0xB4532A, 3.0 + sway, 7.3, 0.3, 0.4);
            i.rect(0xB4532A, 3.75 + sway, 7.3, 0.3, 0.4);
        }
        Outfit::Storm | Outfit::Rain => {
            i.rect(GOLD, 1.9, 3.9, 9.2, 3.1);
            i.rect(GOLD_DARK, 1.9, 6.75, 9.2, 0.3);
            i.rect(GOLD_DARK, 6.4, 3.9, 0.22, 3.1);
            for y in [4.6, 5.8] {
                i.dot(GOLD_DARK, 5.6, y, 0.3);
            }
            i.rect(0xFDE68A, 2.3, 4.2, 0.4, 2.2);
        }
        Outfit::Cowboy => {
            i.quad(0xDC2626, [(3.2, 4.0), (9.8, 4.0), (7.6, 5.4), (5.4, 5.4)]);
            i.quad(0xDC2626, [(5.4, 5.2), (7.6, 5.2), (6.5, 6.3), (6.5, 6.3)]);
            for (x, y) in [(4.6, 4.35), (6.4, 4.6), (8.2, 4.35), (6.4, 5.4)] {
                i.rect(BONE, x, y, 0.3, 0.3);
            }
        }
        Outfit::Chef => {
            i.rect(0xFAFAF9, 4.0, 4.5, 5.0, 2.5);
            i.rect(0xD6D3D1, 4.0, 4.5, 5.0, 0.3);
            i.quad(0xDC2626, [(5.0, 3.9), (6.5, 4.4), (6.5, 4.6), (5.0, 5.1)]);
            i.quad(0xDC2626, [(8.0, 3.9), (6.5, 4.4), (6.5, 4.6), (8.0, 5.1)]);
        }
        Outfit::Wizard => {
            i.rect(0x5B21B6, 2.0, 5.0, 9.0, 2.0);
            i.rect(STAR, 2.0, 5.0, 9.0, 0.28);
            star(i, STAR, 4.0, 6.1, 0.5);
            star(i, STAR, 8.8, 6.3, 0.38);
        }
        Outfit::Crown => {
            // мантия с горностаем
            i.rect(0xB91C1C, 1.8, 4.4, 1.6, 2.6);
            i.rect(0xB91C1C, 9.6, 4.4, 1.6, 2.6);
            i.rect(PAPER, 2.0, 4.0, 9.0, 0.75);
            for x in [2.8, 4.6, 6.4, 8.2, 10.0] {
                i.rect(DARK, x, 4.25, 0.25, 0.32);
            }
        }
        Outfit::Pirate => {
            for y in [4.4, 5.6] {
                i.rect(0xE5E7EB, 2.0, y, 9.0, 0.6);
            }
            i.rect(LEATHER_DARK, 2.0, 6.4, 9.0, 0.6);
            i.rect(GOLD, 5.9, 6.3, 1.2, 0.8);
        }
        Outfit::Ninja => {
            i.rect(0x1F2937, 2.0, 5.0, 9.0, 2.0);
            i.quad(0x374151, [(4.6, 5.0), (5.6, 5.0), (8.2, 7.0), (7.2, 7.0)]);
            i.rect(0xB91C1C, 2.0, 6.1, 9.0, 0.45);
        }
        Outfit::Viking => {
            i.rect(0x7A4E2A, 2.0, 4.9, 9.0, 0.8);
            for x in 0..6 {
                i.dot(0xD9BE9A, 2.7 + x as f32 * 1.5, 4.9, 0.45);
            }
            i.dot(STEEL, 6.5, 5.4, 0.55);
        }
        Outfit::Detective => {
            i.rect(0x8D6E4C, 2.0, 4.6, 9.0, 2.4);
            i.quad(0x5E4831, [(2.0, 4.4), (5.0, 4.4), (6.5, 6.0), (6.0, 6.4)]);
            i.quad(0x5E4831, [(11.0, 4.4), (8.0, 4.4), (6.5, 6.0), (7.0, 6.4)]);
        }
        Outfit::Graduate => {
            i.rect(0x111827, 2.0, 4.4, 9.0, 2.6);
            i.quad(0x1D4ED8, [(3.4, 4.4), (4.8, 4.4), (6.6, 6.6), (6.1, 7.0)]);
            i.quad(0x1D4ED8, [(9.6, 4.4), (8.2, 4.4), (6.4, 6.6), (6.9, 7.0)]);
        }
        Outfit::Party => {
            i.quad(0x22D3EE, [(4.9, 4.2), (6.5, 4.7), (6.5, 5.0), (4.9, 5.5)]);
            i.quad(0x22D3EE, [(8.1, 4.2), (6.5, 4.7), (6.5, 5.0), (8.1, 5.5)]);
            i.dot(0xEC4899, 6.5, 4.85, 0.45);
        }
        Outfit::Flowers => {
            // бусы-гирлянда
            for k in 0..7 {
                let x = 3.2 + k as f32 * 1.1;
                let y = 4.2 + hop(k as f32 / 6.0) * 0.9;
                i.dot([0xF472B6, 0xFDE047, 0xA78BFA][k % 3], x, y, 0.45);
                i.dot(BONE, x, y, 0.15);
            }
        }
        Outfit::Tropic => {
            i.rect(0x22D3EE, 4.4, 4.0, 4.2, 3.0);
            i.rect(0xF9A8D4, 2.0, 4.0, 2.7, 3.0);
            i.rect(0xF9A8D4, 8.3, 4.0, 2.7, 3.0);
            i.quad(0xDB2777, [(4.2, 4.0), (4.9, 4.0), (5.3, 6.0), (4.5, 6.4)]);
            i.quad(0xDB2777, [(8.8, 4.0), (8.1, 4.0), (7.7, 6.0), (8.5, 6.4)]);
            i.rect(0xDB2777, 2.7, 5.6, 0.9, 0.35);
            i.line(GOLD, (5.2, 4.1), (6.5, 5.1), 0.28);
            i.line(GOLD, (7.8, 4.1), (6.5, 5.1), 0.28);
            i.dot(GOLD, 6.5, 5.3, 0.32);
        }
        Outfit::Astronaut => {
            i.rect(WHITE, 1.9, 4.3, 9.2, 2.8);
            i.rect(GREY, 1.9, 6.7, 9.2, 0.4);
            i.rect(0xF97316, 1.9, 4.9, 1.0, 0.45);
            i.rect(0xF97316, 10.1, 4.9, 1.0, 0.45);
            // пульт на груди: огоньки мигают по очереди
            i.round(STEEL_DARK, 4.6, 5.0, 3.8, 1.5, 0.3);
            for (k, c) in [RED, GREEN, BLUE].into_iter().enumerate() {
                let lit = 0.45 + 0.55 * hop(s.t * 0.8 + k as f32 / 3.0);
                i.dim(lit, |i| i.dot(c, 5.4 + k as f32 * 1.1, 5.75, 0.33));
            }
        }
        Outfit::Hero => {
            // плащ развевается по бокам
            let w = (s.t * 2.3).sin() * 0.45;
            i.quad(0xDC2626, [(2.0, 4.0), (3.0, 4.0), (2.2, 7.4), (0.2 - w, 8.0)]);
            i.quad(0xDC2626, [(11.0, 4.0), (10.0, 4.0), (10.8, 7.4), (12.8 + w, 8.0)]);
            i.rect(0x1D4ED8, 2.6, 4.2, 7.8, 2.8);
            i.rect(0xDC2626, 2.0, 4.0, 9.0, 0.4);
            i.quad(GOLD, [(5.1, 4.7), (7.9, 4.7), (6.5, 6.6), (6.5, 6.6)]);
            i.quad(0xDC2626, [(5.8, 4.95), (7.2, 4.95), (6.5, 6.0), (6.5, 6.0)]);
            i.rect(GOLD, 2.6, 6.65, 7.8, 0.35);
        }
        Outfit::Knight => {
            i.rect(STEEL, 2.0, 4.3, 9.0, 2.7);
            i.rect(0xD1D5DB, 2.5, 4.6, 0.5, 2.0);
            i.rect(STEEL_DARK, 6.35, 4.3, 0.3, 2.7);
            i.rect(STEEL_DARK, 2.0, 6.6, 9.0, 0.4);
            for x in [1.4, 9.8] {
                i.round(0xD1D5DB, x, 3.9, 1.8, 1.0, 0.45);
            }
            // герб
            i.quad(0xB91C1C, [(5.3, 4.7), (7.7, 4.7), (7.4, 5.9), (5.6, 5.9)]);
            i.quad(0xB91C1C, [(5.6, 5.85), (7.4, 5.85), (6.5, 6.5), (6.5, 6.5)]);
            star(i, GOLD, 6.5, 5.35, 0.65);
        }
        Outfit::Dino => {
            i.rect(LEAF, 1.9, 4.2, 9.2, 2.85);
            i.round(0xBBF7D0, 4.2, 4.5, 4.6, 2.5, 0.9);
            for y in [5.1, 5.8, 6.5] {
                i.rect(0x86EFAC, 4.8, y, 3.4, 0.22);
            }
            // хвост виляет
            let w = (s.t * 2.6).sin() * 0.4;
            i.quad(LEAF, [(10.9, 5.6), (10.9, 7.0), (13.6, 6.7 + w), (14.2, 5.7 + w)]);
        }
        Outfit::Bee => {
            // крылышки трепещут за спиной
            let f = 0.55 + 0.45 * hop(s.t * 7.0);
            i.dim(0.65, |i| {
                i.oval(0xBFE0FF, 1.1 - 0.5 * f, 4.2, 1.7 * f, 1.2);
                i.oval(0xBFE0FF, 11.9 + 0.5 * f, 4.2, 1.7 * f, 1.2);
            });
            i.rect(GOLD, 1.95, 4.2, 9.1, 2.8);
            i.rect(DARK, 1.95, 4.8, 9.1, 0.65);
            i.rect(DARK, 1.95, 6.05, 9.1, 0.65);
        }
        Outfit::Bunny => {
            i.round(0xFBCFE8, 4.0, 4.5, 5.0, 2.5, 1.1);
            i.quad(0xF472B6, [(4.9, 3.95), (6.5, 4.4), (6.5, 4.75), (4.9, 5.2)]);
            i.quad(0xF472B6, [(8.1, 3.95), (6.5, 4.4), (6.5, 4.75), (8.1, 5.2)]);
            i.dot(0xDB2777, 6.5, 4.57, 0.35);
            i.dot(WHITE, 11.3, 6.2, 0.75);
        }
        Outfit::Mushroom => {
            // жабо под шляпкой и травка
            for k in 0..6 {
                i.dot(PAPER, 2.7 + k as f32 * 1.52, 4.5, 0.75);
            }
            for (k, x) in [2.4, 3.3, 9.6, 10.5].into_iter().enumerate() {
                let w = (s.t * 1.4 + k as f32).sin() * 0.15;
                i.quad(LEAF, [(x - 0.25, 7.0), (x + 0.25, 7.0), (x + 0.08 + w, 5.7), (x - 0.08 + w, 5.7)]);
            }
        }
        Outfit::Hoodie => {
            let (c, d) = (0x6D28D9, 0x4C1D95);
            i.rect(c, 1.9, 4.2, 9.2, 2.85);
            i.round(d, 4.0, 5.6, 5.0, 1.45, 0.4); // карман
            i.rect(d, 1.9, 6.8, 9.2, 0.25);
            i.line(WHITE, (5.4, 4.3), (5.3 + sway, 5.9), 0.26);
            i.line(WHITE, (7.6, 4.3), (7.7 + sway, 5.9), 0.26);
        }
        Outfit::Gentleman => {
            i.rect(0x18181B, 2.0, 4.1, 9.0, 2.9);
            i.quad(PAPER, [(4.6, 4.1), (8.4, 4.1), (6.8, 7.0), (6.2, 7.0)]);
            i.quad(0x3F3F46, [(4.0, 4.1), (4.7, 4.1), (6.2, 6.6), (5.4, 6.4)]);
            i.quad(0x3F3F46, [(9.0, 4.1), (8.3, 4.1), (6.8, 6.6), (7.6, 6.4)]);
            i.quad(0xB91C1C, [(5.2, 4.1), (6.5, 4.5), (6.5, 4.8), (5.2, 5.2)]);
            i.quad(0xB91C1C, [(7.8, 4.1), (6.5, 4.5), (6.5, 4.8), (7.8, 5.2)]);
            i.dot(GOLD, 6.5, 6.0, 0.2);
            i.dot(0xDC2626, 3.2, 4.9, 0.42); // роза в петлице
        }
        Outfit::Punk => {
            i.rect(DARK, 2.0, 4.2, 9.0, 2.8);
            i.rect(0xE5E7EB, 5.6, 4.2, 1.8, 2.8);
            i.line(0x71717A, (5.5, 4.2), (5.5, 7.0), 0.3);
            i.line(0x71717A, (7.5, 4.2), (7.5, 7.0), 0.3);
            for (x, y) in [(2.7, 4.7), (3.7, 4.7), (9.3, 4.7), (10.3, 4.7)] {
                i.dot(0xD1D5DB, x, y, 0.24);
            }
            star(i, 0xF43F5E, 9.6, 5.9, 0.6);
            i.line(GREY, (2.4, 6.4), (5.0, 6.0), 0.2);
        }
        Outfit::Fire => {
            i.rect(0xB45309, 2.0, 4.2, 9.0, 2.8);
            for y in [4.7, 6.2] {
                i.rect(0xFDE047, 2.0, y, 9.0, 0.55);
                i.rect(0xE5E7EB, 2.0, y + 0.17, 9.0, 0.2);
            }
            i.rect(DARK, 6.35, 4.2, 0.3, 2.8);
        }
        Outfit::Sailor => {
            i.rect(PAPER, 2.0, 4.2, 9.0, 2.8);
            for y in [4.7, 5.5, 6.3] {
                i.rect(SKY, 2.0, y, 9.0, 0.38);
            }
            i.quad(0x1E3A8A, [(2.0, 4.0), (5.2, 4.0), (6.4, 5.4), (2.0, 5.0)]);
            i.quad(0x1E3A8A, [(11.0, 4.0), (7.8, 4.0), (6.6, 5.4), (11.0, 5.0)]);
            i.quad(0xDC2626, [(6.1, 5.2), (6.9, 5.2), (7.3 + sway, 6.8), (5.7 + sway, 6.8)]);
        }
        _ => {}
    }
}

// ---------- шапки

pub fn hats(i: &mut Ink, s: &Scene) {
    let t = s.t;
    if s.nightcap {
        // ночной колпак: кончик свисает набок, на конце помпон
        let (cap, dark) = (0x2E3F9E, 0x24327F);
        let sway = (t * 1.2).sin() * 0.3;
        i.quad(cap, [(2.0, 0.0), (11.0, 0.0), (10.4, -2.4), (4.6, -2.2)]);
        i.quad(cap, [(6.2, -2.2), (10.4, -2.5), (12.4 + sway, -1.2), (11.0, -0.6)]);
        i.quad(dark, [(9.2, 0.0), (11.0, 0.0), (10.4, -2.4), (9.6, -2.2)]);
        i.round(WHITE, 1.8, -0.4, 9.4, 0.9, 0.3);
        i.dot(WHITE, 12.6 + sway, -0.7, 0.72);
        star(i, 0xFFE082, 5.2, -1.2, 0.45);
        star(i, 0xFFE082, 8.0, -1.7, 0.38);
        return;
    }
    let plain = matches!(s.outfit, Outfit::None | Outfit::Winter | Outfit::Summer | Outfit::Sunny);
    match s.holiday {
        Some(Holiday::NewYear) if plain => {
            let (red, dark) = (0xDC2626, 0xB01C1C);
            let sway = (t * 1.6).sin() * 0.25;
            i.quad(red, [(2.4, 0.0), (10.8, 0.0), (10.0, -2.5), (5.4, -2.6)]);
            i.quad(red, [(5.4, -2.6), (10.0, -2.5), (12.2 + sway, -1.3), (10.2, -0.8)]);
            i.quad(dark, [(9.0, 0.0), (10.8, 0.0), (10.2, -1.6), (9.4, -1.4)]);
            i.round(0xFFFFFF, 1.7, -0.5, 9.6, 1.0, 0.45);
            i.dot(0xFFFFFF, 12.5 + sway, -0.9, 0.75);
            return;
        }
        Some(Holiday::Halloween) if plain => {
            let w = 0x4C2A78;
            i.oval(w, 6.5, -0.3, 5.9, 0.6);
            i.quad(w, [(3.6, -0.4), (9.4, -0.4), (8.0, -2.4), (5.2, -2.4)]);
            i.quad(w, [(5.2, -2.3), (8.0, -2.3), (9.4, -3.5), (7.0, -3.4)]);
            i.quad(0xF97316, [(3.7, -0.5), (9.3, -0.5), (8.85, -1.15), (4.15, -1.15)]);
            i.rect(GOLD, 6.0, -1.2, 1.0, 0.75);
            i.rect(w, 6.25, -1.0, 0.5, 0.35);
            return;
        }
        _ => {}
    }
    match s.outfit {
        Outfit::Winter => {
            let (hat, dark) = (0x3B6FD9, 0x2F5AB5);
            i.round(hat, 2.4, -2.3, 8.2, 2.9, 1.1);
            for x in [3.7, 5.4, 7.1, 8.8] {
                i.rect(dark, x, -2.0, 0.3, 1.8);
            }
            i.round(WHITE, 1.8, -0.4, 9.4, 0.95, 0.3);
            i.dot(WHITE, 6.5, -2.7, 0.85);
        }
        Outfit::Sunny => {
            let (c, d) = (RED, 0xDC5050);
            i.round(c, 2.3, -1.9, 8.4, 2.3, 1.1);
            i.rect(c, 2.3, -0.8, 8.4, 0.9);
            i.round(d, 8.2, -0.45, 5.0, 0.6, 0.3); // козырёк набок
            i.rect(d, 6.35, -1.8, 0.28, 1.8);
            i.rect(WHITE, 6.1, -2.15, 0.8, 0.4);
        }
        Outfit::Frost => {
            // ушанка: мех сверху, отворот, уши с завязками, звёздочка
            let (fur, light) = (0x7A4E2A, 0xD9BE9A);
            i.round(fur, 2.0, -2.4, 9.0, 2.8, 0.8);
            i.round(light, 1.4, -0.6, 10.2, 1.1, 0.4);
            for x in 0..6 {
                i.rect(0xC2A27A, 2.1 + x as f32 * 1.6, -0.3, 0.4, 0.4);
            }
            i.round(light, 1.0, 0.2, 1.5, 2.8, 0.5);
            i.round(light, 10.5, 0.2, 1.5, 2.8, 0.5);
            let sw = (t * 1.9).sin() * 0.2;
            i.line(fur, (1.75, 3.0), (1.75 + sw, 4.3), 0.35);
            i.line(fur, (11.25, 3.0), (11.25 + sw, 4.3), 0.35);
            star(i, 0xE11D48, 6.5, -1.4, 0.8);
        }
        Outfit::Autumn => {
            i.oval(0x9F1D35, 7.0, -0.9, 5.0, 1.15);
            i.rect(0x7F1629, 2.6, -0.35, 7.9, 0.5);
            i.oval(0xBE3350, 6.2, -1.3, 2.2, 0.4);
            i.rect(0x7F1629, 7.3, -2.5, 0.4, 0.8);
        }
        Outfit::Storm | Outfit::Rain => {
            i.round(GOLD, 1.5, -1.5, 10.0, 2.0, 1.0);
            i.rect(GOLD, 1.4, -0.4, 0.95, 4.5);
            i.rect(GOLD, 10.65, -0.4, 0.95, 4.5);
            i.rect(GOLD_DARK, 2.3, 0.1, 8.4, 0.28);
            i.rect(0xFDE68A, 3.0, -1.1, 3.0, 0.3);
        }
        Outfit::Heat => {
            i.oval(0xF1DFB4, 6.5, -0.2, 6.1, 0.65);
            i.round(0xF1DFB4, 3.0, -2.2, 7.0, 2.2, 0.9);
            i.rect(0xC8AE77, 3.0, -0.95, 7.0, 0.55);
            i.quad(SKY, [(7.6, -1.1), (8.6, -0.7), (8.6, -0.6), (7.6, -0.2)]);
            i.quad(SKY, [(9.6, -1.1), (8.6, -0.7), (8.6, -0.6), (9.6, -0.2)]);
            for x in 0..5 {
                i.rect(0xDCC68F, 3.7 + x as f32 * 1.3, -1.7, 0.4, 0.25);
            }
            // капелька пота
            let ph = (t / 4.0).fract() * 1.8;
            if ph < 1.0 {
                i.dim(smooth((1.0 - ph) * 4.0), |i| i.oval(BLUE, 10.4, 1.0 + ph * 1.6, 0.3, 0.42));
            }
        }
        Outfit::Cowboy => {
            i.quad(LEATHER, [(3.0, -0.4), (10.0, -0.4), (9.4, -2.9), (3.6, -2.9)]);
            i.quad(LEATHER_DARK, [(5.2, -2.95), (7.8, -2.95), (7.0, -2.2), (6.0, -2.2)]);
            i.rect(LEATHER_DARK, 2.95, -1.1, 7.1, 0.55);
            i.rect(GOLD, 4.2, -1.1, 0.6, 0.55);
            i.round(LEATHER, 0.2, -0.65, 12.6, 0.8, 0.35);
            i.quad(LEATHER, [(-0.5, -1.5), (0.4, -1.4), (1.6, -0.3), (0.3, 0.0)]);
            i.quad(LEATHER, [(13.5, -1.5), (12.6, -1.4), (11.4, -0.3), (12.7, 0.0)]);
        }
        Outfit::Crown => {
            i.rect(GOLD, 2.5, -1.3, 8.0, 1.4);
            i.rect(GOLD_DARK, 2.5, -0.2, 8.0, 0.3);
            for (x, h) in [(3.2, 2.5), (6.5, 3.1), (9.8, 2.5)] {
                i.quad(GOLD, [(x - 1.1, -1.2), (x + 1.1, -1.2), (x + 0.12, -h), (x - 0.12, -h)]);
                i.dot(BONE, x, -h, 0.32);
            }
            i.dot(0xE11D48, 6.5, -0.7, 0.42);
            i.dot(0x2563EB, 4.1, -0.7, 0.32);
            i.dot(0x2563EB, 8.9, -0.7, 0.32);
            let g = (t % 3.2) / 0.5;
            if g < 1.0 {
                star(i, 0xFFFFFF, 4.4, -1.6, 0.9 * hop(g)); // блик
            }
        }
        Outfit::Wizard => {
            let tip = (t * 1.3).sin() * 0.25;
            i.oval(0x5B21B6, 6.5, -0.2, 6.0, 0.6);
            i.quad(0x5B21B6, [(2.9, -0.4), (10.1, -0.4), (8.4, -2.4), (4.7, -2.4)]);
            i.quad(0x7C3AED, [(4.7, -2.35), (8.4, -2.35), (9.6 + tip, -3.4), (7.0, -3.5)]);
            i.quad(STAR, [(2.95, -0.45), (10.05, -0.45), (9.65, -0.95), (3.35, -0.95)]);
            star(i, STAR, 5.4, -1.6, 0.42);
            star(i, STAR, 7.8, -1.8, 0.34);
            star(i, STAR, 7.3, -2.8, 0.3);
        }
        Outfit::Pirate => {
            let c = 0x26262B;
            i.quad(c, [(0.6, -1.9), (12.4, -1.9), (11.0, 0.1), (2.0, 0.1)]);
            i.oval(c, 6.5, -1.8, 4.2, 1.1);
            i.line(GOLD, (0.8, -1.8), (2.1, -0.05), 0.28);
            i.line(GOLD, (12.2, -1.8), (10.9, -0.05), 0.28);
            i.rect(GOLD, 2.0, -0.15, 9.0, 0.28);
            i.round(BONE, 5.8, -2.1, 1.4, 1.0, 0.4);
            i.rect(BONE, 6.1, -1.3, 0.8, 0.45);
            i.dot(c, 6.2, -1.6, 0.17);
            i.dot(c, 6.8, -1.6, 0.17);
            i.line(BONE, (5.2, -1.0), (7.8, -0.5), 0.2);
            i.line(BONE, (7.8, -1.0), (5.2, -0.5), 0.2);
        }
        Outfit::Chef => {
            let puff = 0.06 * (t * 1.8).sin();
            i.dot(0xFAFAF9, 4.2, -1.9, 1.5 + puff);
            i.dot(0xFAFAF9, 6.5, -2.4, 1.6 - puff);
            i.dot(0xFAFAF9, 8.8, -1.9, 1.5 + puff);
            i.rect(0xFAFAF9, 2.9, -1.6, 7.2, 1.7);
            for x in [4.0, 5.5, 7.0, 8.5] {
                i.rect(0xD6D3D1, x, -1.3, 0.24, 1.0);
            }
            i.rect(0xD6D3D1, 2.9, -0.2, 7.2, 0.3);
        }
        Outfit::Party => {
            let c = [0xEC4899, 0x22D3EE];
            for k in 0..4 {
                let (w0, w1) = (3.0 - k as f32 * 0.7, 3.0 - (k + 1) as f32 * 0.7);
                let y = 0.0 - k as f32 * 0.82;
                i.quad(c[k % 2], [(6.5 - w0, y), (6.5 + w0, y), (6.5 + w1, y - 0.84), (6.5 - w1, y - 0.84)]);
            }
            for k in 0..5 {
                let a = k as f32 * TAU / 5.0 + t;
                i.dot([GOLD, 0xFFFFFF][k % 2], 6.5 + a.cos() * 0.4, -3.4 + a.sin() * 0.3, 0.32);
            }
            // конфетти сыплется
            for k in 0..6 {
                let ph = (t * 0.45 + k as f32 / 6.0).fract();
                let x = 1.2 + (k as f32 * 2.9) % 11.0 + 0.4 * wave(ph * 2.0 + k as f32 * 0.3);
                i.dim(smooth((1.0 - ph) * 3.0) * 0.9, |i| {
                    i.with(ink::turn(ph * 500.0, x, -3.4 + ph * 7.0), |i| {
                        i.rect([STAR, 0x22D3EE, 0xEC4899][k % 3], x - 0.2, -3.6 + ph * 7.0, 0.42, 0.3)
                    })
                });
            }
        }
        Outfit::Viking => {
            i.round(STEEL, 2.2, -2.2, 8.6, 2.6, 1.3);
            i.rect(STEEL, 2.2, -0.9, 8.6, 1.0);
            i.rect(STEEL_DARK, 2.0, -0.3, 9.0, 0.55);
            i.rect(STEEL_DARK, 6.1, -2.3, 0.8, 2.2);
            for x in [3.0, 4.7, 8.0, 9.7] {
                i.dot(BONE, x, -0.03, 0.18);
            }
            for k in [-1.0, 1.0] {
                let x = |v: f32| 6.5 + k * v;
                i.quad(0xF5E6C8, [(x(4.2), -1.3), (x(4.2), -0.2), (x(5.9), -0.8), (x(5.6), -1.6)]);
                i.quad(0xF5E6C8, [(x(5.9), -0.8), (x(5.0), -1.4), (x(5.9), -3.3), (x(6.4), -3.0)]);
            }
        }
        Outfit::Detective => {
            let (c, d) = (0x8D6E4C, 0x5E4831);
            i.round(c, 2.9, -2.1, 7.2, 2.2, 1.0);
            for x in [4.0, 5.4, 7.4, 8.8] {
                i.rect(d, x, -2.0, 0.24, 1.9);
            }
            i.rect(d, 2.9, -1.3, 7.2, 0.24);
            i.quad(c, [(2.9, -0.5), (6.0, -0.5), (3.4, 0.4), (0.8, 0.3)]);
            i.quad(c, [(10.1, -0.5), (7.0, -0.5), (9.6, 0.4), (12.2, 0.3)]);
            i.rect(d, 6.1, -2.5, 0.8, 0.5);
        }
        Outfit::Ninja => {
            let f = (t * 6.0).sin() * 0.35;
            i.rect(0xB91C1C, 2.0, 0.55, 9.0, 1.0);
            i.round(STEEL, 5.4, 0.65, 2.2, 0.8, 0.2);
            i.quad(0xB91C1C, [(10.8, 0.6), (10.8, 1.3), (13.0, 1.0 + f), (13.0, 0.5 + f)]);
            i.quad(0x991B1B, [(10.8, 0.9), (10.8, 1.5), (12.6, 2.2 - f), (12.8, 1.7 - f)]);
        }
        Outfit::Flowers => {
            i.round(LEAF, 2.0, -0.35, 9.0, 0.6, 0.3);
            for k in 0..5 {
                let (x, y) = (2.8 + k as f32 * 1.85, -0.35 + (k % 2) as f32 * 0.25);
                let c = [0xF472B6, 0xFDE047, 0xA78BFA][k % 3];
                for p in 0..5 {
                    let a = p as f32 * TAU / 5.0 + 0.2 * (t * 0.9 + k as f32).sin();
                    i.dot(c, x + a.cos() * 0.5, y + a.sin() * 0.5, 0.38);
                }
                i.dot(if k % 3 == 1 { 0xF97316 } else { STAR }, x, y, 0.3);
            }
            // бабочка кружит над венком
            let (x, y) = (6.5 + (t * 0.7).sin() * 5.0, -2.2 + (t * 1.9).sin() * 0.6);
            let w = 0.25 + 0.75 * hop(t * 5.0);
            i.dim(0.95, |i| {
                i.oval(0x93C5FD, x - 0.45 * w, y, 0.45 * w, 0.55);
                i.oval(0x93C5FD, x + 0.45 * w, y, 0.45 * w, 0.55);
                i.rect(DARK, x - 0.08, y - 0.4, 0.16, 0.9);
            });
        }
        Outfit::Graduate => {
            let sw = (t * 1.5).sin() * 0.3;
            i.rect(0x1F2937, 3.0, -1.0, 7.0, 1.2);
            i.quad(0x111827, [(0.4, -1.5), (6.5, -2.6), (12.6, -1.5), (6.5, -0.4)]);
            i.quad(0x374151, [(0.4, -1.5), (6.5, -0.4), (6.5, -0.15), (0.4, -1.25)]);
            i.quad(0x1F2937, [(12.6, -1.5), (6.5, -0.4), (6.5, -0.15), (12.6, -1.25)]);
            i.dot(GOLD, 6.5, -1.5, 0.3);
            i.line(GOLD, (6.5, -1.5), (11.4, -1.2), 0.22);
            i.line(GOLD, (11.4, -1.2), (11.5 + sw, 0.5), 0.22);
            i.quad(GOLD, [(11.2 + sw, 0.4), (11.8 + sw, 0.4), (12.0 + sw * 1.3, 1.5), (11.0 + sw * 1.3, 1.5)]);
        }
        Outfit::Astronaut => {
            // стеклянный шлем: лицо видно, по стеклу ползёт блик
            i.dim(0.2, |i| i.round(0x93C5FD, 1.0, -1.7, 11.0, 6.3, 2.4));
            i.round(WHITE, 1.2, 4.0, 10.6, 0.7, 0.35);
            i.round(WHITE, 0.4, 0.7, 1.2, 2.4, 0.5);
            i.round(WHITE, 11.4, 0.7, 1.2, 2.4, 0.5);
            let g = 0.4 * (t * 0.7).sin();
            i.dim(0.6, |i| {
                i.round(0xFFFFFF, 2.6 + g, -1.1, 3.0, 0.4, 0.2);
                i.round(0xFFFFFF, 6.2 + g, -1.1, 0.8, 0.4, 0.2);
            });
            i.rect(GREY, 11.85, -1.5, 0.25, 2.3);
            i.dim(0.4 + 0.6 * hop(t * 0.9), |i| i.dot(RED, 11.97, -1.7, 0.42));
        }
        Outfit::Hero => {
            // завитой чуб
            let w = (t * 1.6).sin() * 0.2;
            i.round(DARK, 2.0, -1.0, 9.0, 1.4, 0.6);
            i.quad(DARK, [(5.0, -0.9), (8.6, -0.9), (9.4 + w, -2.2), (6.6 + w, -1.9)]);
            i.dot(DARK, 9.0 + w, -1.8, 0.5);
        }
        Outfit::Knight => {
            // поднятое забрало и перо
            let w = (t * 1.7).sin() * 0.35;
            i.quad(0xDC2626, [(6.0, -2.0), (7.0, -2.0), (10.4 + w, -3.4), (8.0 + w, -3.9)]);
            i.quad(0xEF4444, [(8.0 + w, -3.9), (10.4 + w, -3.4), (12.0 + w * 1.5, -2.0), (10.6 + w, -2.4)]);
            i.round(STEEL, 1.8, -2.1, 9.4, 2.7, 1.2);
            i.rect(STEEL, 1.6, -0.2, 1.1, 4.0);
            i.rect(STEEL, 10.3, -0.2, 1.1, 4.0);
            i.round(0xD1D5DB, 1.5, -1.0, 10.0, 1.4, 0.5);
            for x in 0..5 {
                i.rect(STEEL_DARK, 3.6 + x as f32 * 1.35, -0.6, 0.4, 0.65);
            }
            i.dot(STEEL_DARK, 2.1, 0.0, 0.3);
            i.dot(STEEL_DARK, 10.9, 0.0, 0.3);
        }
        Outfit::Dino => {
            // капюшон-мордочка: шипы, глазки, зубки по краю
            for (k, x) in [3.6, 5.5, 7.4, 9.3].into_iter().enumerate() {
                let h = [2.7, 3.4, 3.4, 2.7][k];
                i.quad(0xF97316, [(x - 0.8, -1.4), (x + 0.8, -1.4), (x + 0.1, -h), (x - 0.1, -h)]);
            }
            i.round(LEAF, 1.5, -1.9, 10.0, 2.7, 1.2);
            i.rect(LEAF, 1.5, -0.3, 0.9, 4.6);
            i.rect(LEAF, 10.6, -0.3, 0.9, 4.6);
            for x in [3.4, 9.6] {
                i.dot(WHITE, x, -0.9, 0.62);
                i.dot(BLACK, x + 0.15 * (t * 0.8).sin(), -0.85, 0.3);
            }
            for x in 0..6 {
                let x = 2.9 + x as f32 * 1.3;
                i.quad(WHITE, [(x, 0.7), (x + 0.8, 0.7), (x + 0.42, 1.3), (x + 0.38, 1.3)]);
            }
        }
        Outfit::Bee => {
            i.rect(DARK, 2.0, -0.35, 9.0, 0.55);
            for (k, x) in [4.6, 8.4].into_iter().enumerate() {
                let d = if k == 0 { -1.0 } else { 1.0 };
                let w = (t * 3.0 + k as f32).sin() * 0.25;
                let tip = (x + d * 0.9 + w, -2.5);
                i.line(DARK, (x, -0.2), tip, 0.32);
                i.dot(GOLD, tip.0, tip.1, 0.55);
            }
        }
        Outfit::Bunny => {
            // уши: одно стоит, второе надломлено и покачивается
            let w = (t * 1.5).sin() * 0.25;
            i.round(WHITE, 2.0, -0.5, 9.0, 0.75, 0.35);
            i.round(WHITE, 3.4, -3.9, 1.9, 3.9, 0.9);
            i.round(0xF9A8D4, 3.9, -3.3, 0.9, 2.8, 0.45);
            i.round(WHITE, 7.7, -2.7, 1.9, 2.7, 0.8);
            i.round(0xF9A8D4, 8.2, -2.1, 0.9, 1.7, 0.4);
            i.quad(WHITE, [(7.8, -2.7), (9.5, -2.5), (11.9, -1.7 + w), (11.2, -0.7 + w)]);
        }
        Outfit::Mushroom => {
            let c = 0xDC2626;
            i.oval(c, 6.5, -0.6, 6.7, 1.5);
            i.oval(c, 6.5, -1.4, 5.2, 1.9);
            i.rect(PAPER, 1.4, 0.2, 10.2, 0.4);
            for (x, y, r) in [
                (3.2, -1.0, 0.75),
                (6.2, -2.3, 0.7),
                (7.4, -0.7, 0.6),
                (9.7, -1.4, 0.7),
                (1.3, -0.4, 0.4),
                (11.6, -0.3, 0.42),
            ] {
                i.dot(WHITE, x, y, r);
            }
            // божья коровка ползёт по шляпке
            let x = 6.5 + (t * 0.25).sin() * 3.4;
            let y = -1.4 - 1.9 * (1.0 - ((x - 6.5) / 5.2).powi(2)).max(0.0).sqrt();
            i.dot(BLACK, x + 0.35 * (t * 0.25).cos().signum(), y, 0.26);
            i.oval(GOLD, x, y - 0.1, 0.45, 0.38);
            i.dot(BLACK, x, y - 0.15, 0.13);
        }
        Outfit::Hoodie => {
            let (c, d) = (0x6D28D9, 0x4C1D95);
            i.round(c, 1.3, -1.7, 10.4, 2.6, 1.3);
            i.rect(c, 1.3, -0.4, 1.2, 4.8);
            i.rect(c, 10.5, -0.4, 1.2, 4.8);
            i.round(d, 2.3, 0.35, 8.4, 0.5, 0.25);
            // кошачьи ушки на капюшоне
            i.quad(c, [(2.2, -1.0), (4.6, -1.5), (3.0, -3.2), (2.7, -3.2)]);
            i.quad(c, [(10.8, -1.0), (8.4, -1.5), (10.0, -3.2), (10.3, -3.2)]);
            i.quad(0xC4B5FD, [(2.7, -1.4), (3.8, -1.6), (3.0, -2.5), (2.9, -2.5)]);
            i.quad(0xC4B5FD, [(10.3, -1.4), (9.2, -1.6), (10.0, -2.5), (10.1, -2.5)]);
        }
        Outfit::Gentleman => {
            // цилиндр иногда приподнимается — здоровается
            let ph = (t / 6.0).fract() * 6.0;
            let up = if ph < 0.9 { hop(ph / 0.9) * 0.9 } else { 0.0 };
            i.with(ink::shift(0.0, -up), |i| {
                i.rect(0x27272A, 3.5, -3.7, 6.0, 3.6);
                i.rect(0x3F3F46, 4.1, -3.4, 0.45, 2.2);
                i.rect(0xB91C1C, 3.5, -1.2, 6.0, 0.65);
                i.round(0x27272A, 1.6, -0.5, 9.8, 0.7, 0.35);
            });
        }
        Outfit::Punk => {
            // ирокез: пряди покачиваются
            for k in 0..6 {
                let x = 3.7 + k as f32 * 1.12;
                let h = [1.9, 2.8, 3.5, 3.5, 2.8, 1.9][k];
                let w = (t * 2.2 + k as f32 * 0.6).sin() * 0.2;
                let c = [0xF43F5E, 0xEC4899, 0xD946EF, 0xA855F7, 0x8B5CF6, 0x6366F1][k];
                i.quad(c, [(x - 0.65, 0.15), (x + 0.65, 0.15), (x + 0.15 + w, -h), (x - 0.15 + w, -h)]);
            }
            i.dot(GREY, 2.0, 3.6, 0.3); // серьга
        }
        Outfit::Fire => {
            let c = 0xDC2626;
            i.round(c, 2.6, -2.2, 7.8, 2.5, 1.2);
            i.rect(0x991B1B, 6.1, -2.5, 0.8, 2.2);
            i.round(c, 0.9, -0.5, 11.2, 0.8, 0.4);
            i.quad(GOLD, [(5.2, -1.7), (7.8, -1.7), (7.4, -0.5), (5.6, -0.5)]);
            i.quad(0xF97316, [(6.1, -0.7), (6.9, -0.7), (6.55, -1.5), (6.45, -1.5)]);
            // фонарик на каске
            i.dim(0.5 + 0.5 * hop(t * 0.7), |i| i.dot(STAR, 9.6, -1.0, 0.42));
        }
        Outfit::Sailor => {
            let w = (t * 1.8).sin() * 0.3;
            i.quad(0x1E3A8A, [(9.9, -0.2), (10.7, -0.2), (12.0 + w, 1.7), (11.1 + w, 1.9)]);
            i.quad(0x1E3A8A, [(9.6, -0.2), (10.3, -0.2), (10.9 + w, 2.2), (10.0 + w, 2.3)]);
            i.round(PAPER, 2.0, -2.0, 9.0, 1.5, 0.6);
            i.rect(0x1E3A8A, 2.6, -0.8, 7.8, 0.95);
            i.dot(GOLD, 6.5, -0.35, 0.4);
            i.dot(0xDC2626, 6.5, -2.1, 0.5);
        }
        _ => {}
    }
}

/// Очки: солнечные, авиаторы, повязка пирата, «ботанские» за ноутбуком. `at` — место на повёрнутой голове.
pub fn glasses(i: &mut Ink, s: &Scene, at: &dyn Fn(f32) -> (f32, f32), lap: f32) {
    if s.nightcap {
        return;
    }
    let (l, lc) = at(4.5);
    let (r, rc) = at(8.5);
    let side = |x: f32, c: f32, w: f32| (x - w * c / 2.0, w * c);
    match s.outfit {
        Outfit::Summer if lc > 0.2 || rc > 0.2 => {
            i.rect(BLACK, l.min(r), 2.2, (r - l).abs(), 0.5);
            for (x, c) in [(l, lc), (r, rc)] {
                if c > 0.2 {
                    let (x, w) = side(x, c, 3.2);
                    i.round(BLACK, x, 2.0, w, 1.9, 0.5);
                    // блик пробегает по стеклу
                    let g = (s.t / 5.0).fract() * 4.0;
                    let k = if g < 1.0 { g } else { 0.2 };
                    i.dim(0.7, |i| {
                        i.quad(
                            0xFFFFFF,
                            [
                                (x + w * k * 0.7, 2.2),
                                (x + w * k * 0.7 + 0.6, 2.2),
                                (x + w * k * 0.7 + 0.3, 3.2),
                                (x + w * k * 0.7, 3.2),
                            ],
                        )
                    });
                }
            }
        }
        Outfit::Tropic if lc > 0.2 || rc > 0.2 => {
            i.rect(0xE8C56B, l.min(r) - 1.5, 1.8, (r - l).abs() + 3.0, 0.3);
            for (x, c) in [(l, lc), (r, rc)] {
                if c > 0.2 {
                    let (x, w) = side(x, c, 3.3);
                    i.quad(0x4A1040, [(x, 2.0), (x + w, 2.0), (x + w * 0.8, 3.9), (x + w * 0.2, 3.9)]);
                    i.quad(0xBE185D, [(x + w * 0.1, 3.1), (x + w * 0.9, 3.1), (x + w * 0.78, 3.9), (x + w * 0.22, 3.9)]);
                    i.dim(0.85, |i| i.rect(0xFFFFFF, x + w * 0.18, 2.25, w * 0.24, 0.3));
                }
            }
        }
        // маска супергероя: в прорезях видно глаза
        Outfit::Hero if lc > 0.2 || rc > 0.2 => {
            for (x, c) in [(l, lc), (r, rc)] {
                if c > 0.2 {
                    for (dx, y, w, h) in [(-1.5, 1.4, 3.0, 0.5), (-1.5, 4.1, 3.0, 0.4), (-1.5, 1.4, 0.8, 3.1), (0.7, 1.4, 0.8, 3.1)] {
                        i.rect(0x1D4ED8, x + dx * c, y, w * c, h);
                    }
                }
            }
            i.rect(0x1D4ED8, l.min(r) + 1.0, 2.1, ((r - l).abs() - 2.0).max(0.0), 0.8);
        }
        Outfit::Gentleman if rc > 0.2 => {
            // монокль на цепочке и усы
            i.ring(GOLD, r, 3.0, 1.35, 0.3);
            i.line(GOLD, (r + 1.2 * rc, 3.6), (r + 1.7 * rc, 5.4), 0.16);
            let m = (l + r) / 2.0;
            i.quad(DARK, [(m, 4.0), (m, 4.7), (m - 1.9, 4.6), (m - 2.4, 3.9)]);
            i.quad(DARK, [(m, 4.0), (m, 4.7), (m + 1.9, 4.6), (m + 2.4, 3.9)]);
        }
        Outfit::Pirate if lc > 0.2 => {
            i.line(BLACK, (2.0, 1.2), (11.0, 2.0), 0.35);
            i.round(BLACK, l - 1.15 * lc, 1.9, 2.3 * lc, 2.1, 0.7);
        }
        _ => {}
    }
    if lap > 0.0 && !matches!(s.outfit, Outfit::Summer | Outfit::Tropic) {
        i.with(ink::shift(0.0, (lap - 1.0) * 2.0), |i| {
            i.dim(lap, |i| {
                for (x, c) in [(l, lc), (r, rc)] {
                    if c > 0.2 {
                        i.dim(0.22, |i| i.rect(0xBFE0FF, x - 1.35 * c, 1.8, 2.7 * c, 2.3));
                        for (dx, y, w, h) in [(-1.5, 1.6, 3.0, 0.4), (-1.5, 3.9, 3.0, 0.4), (-1.5, 1.6, 0.4, 2.7), (1.1, 1.6, 0.4, 2.7)] {
                            i.rect(0x1F1F24, x + dx * c, y, w * c.max(0.15), h);
                        }
                    }
                }
                i.rect(0x1F1F24, l + 1.4, 2.5, (r - l - 2.8).max(0.0), 0.35);
            })
        });
    }
}

pub fn headphones(i: &mut Ink, k: f32, hat: bool, beat: f32) {
    let y = -(1.0 - smooth(k)) * 4.0;
    i.dim(k, |i| {
        i.with(ink::shift(0.0, y), |i| {
            let band = 0x34343C;
            if !hat {
                i.round(band, 1.6, -1.1, 9.8, 0.75, 0.37);
            }
            i.rect(band, 1.3, -0.8, 0.7, 2.4);
            i.rect(band, 11.0, -0.8, 0.7, 2.4);
            // подушки чуть «дышат» в бит
            let g = 0.12 * beat;
            for x in [0.7, 10.7] {
                i.round(0x2563EB, x - g, 0.9 - g, 1.6 + 2.0 * g, 2.4 + 2.0 * g, 0.5);
                i.round(BLUE, x + 0.25, 1.15, 1.1, 1.9, 0.4);
            }
        })
    });
}

/// Пляжный зонтик рядом: раскрывается от стойки и чуть покачивается.
pub fn parasol(i: &mut Ink, k: f32, t: f32) {
    let open = smooth(k * 1.6 - 0.6);
    i.dim((k * 3.0).min(1.0), |i| {
        i.with(ink::turn((t * 0.8).sin() * 1.5, 15.6, 9.0), |i| {
            i.rect(WHITE, 15.35, -1.4, 0.5, 10.4);
            i.with(ink::scale(0.15 + 0.85 * open, 1.0, 15.6, 0.0), |i| {
                for n in 0..5 {
                    let c = if n % 2 == 0 { RED } else { WHITE };
                    let (a, b) = (n as f32 / 5.0 * 2.0 - 1.0, (n + 1) as f32 / 5.0 * 2.0 - 1.0);
                    // купол из трёх поясов: книзу шире
                    for (y0, r0, y1, r1) in [(0.6, 3.5, -0.8, 3.1), (-0.78, 3.1, -1.8, 2.2), (-1.78, 2.2, -2.4, 1.0)] {
                        i.quad(c, [(15.6 + a * r0, y0), (15.6 + b * r0, y0), (15.6 + b * r1, y1), (15.6 + a * r1, y1)]);
                    }
                }
                i.dot(WHITE, 15.6, -2.6, 0.35);
            });
        })
    });
}

pub fn bed_back(i: &mut Ink, k: f32) {
    i.dim(k * 1.5, |i| {
        i.with(ink::shift(0.0, (1.0 - smooth(k * 1.3)) * 3.0), |i| {
            i.round(0x5C3A1A, -1.8, -1.0, 16.6, 6.0, 1.2); // изголовье
            i.round(0x8B5A2B, -1.2, -0.4, 15.4, 5.0, 0.9);
            for x in [2.5, 6.4, 10.3] {
                i.rect(0x744A22, x, -0.3, 0.3, 4.6);
            }
            i.round(PAPER, 0.4, 0.6, 12.2, 3.0, 1.0); // подушка
            i.round(0xDAD5C6, 0.4, 3.0, 12.2, 0.7, 0.35);
        })
    });
}

/// Одеяло ползёт от ножек до плеч и дышит вместе с Клоди.
pub fn blanket(i: &mut Ink, k: f32, t: f32) {
    let top = 9.4 - 3.9 * smooth(k) + 0.14 * (t * 1.2).sin();
    let h = 9.1 - top;
    if h < 0.2 {
        return;
    }
    i.round(0x3B5BD9, -0.9, top, 14.8, h, 0.6);
    i.round(0x6D88EE, -0.9, top, 14.8, 0.9, 0.4); // отворот
    for (n, x) in [0.8, 4.2, 7.6, 11.0].into_iter().enumerate() {
        let y = top + 1.8 + (n % 2) as f32 * 1.1;
        if y < 8.6 {
            star(i, 0xFFE082, x + 0.6, y, 0.5);
        }
    }
}

pub fn bed_front(i: &mut Ink, k: f32) {
    i.dim(k * 1.5, |i| {
        i.with(ink::shift(0.0, (1.0 - smooth(k * 1.3)) * 3.0), |i| {
            i.round(0x8B5A2B, -1.8, 8.3, 16.6, 1.1, 0.4);
            i.rect(0xA97240, -1.4, 8.4, 15.8, 0.25);
            i.rect(0x5C3A1A, -1.5, 9.2, 1.1, 0.8);
            i.rect(0x5C3A1A, 13.4, 9.2, 1.1, 0.8);
        })
    });
}

/// Ноутбук: крышкой к нам не интересно — видим экран с бегущим кодом.
pub fn laptop(i: &mut Ink, t: f32) {
    i.round(0x52525C, 2.4, 5.7, 8.2, 2.8, 0.4);
    i.rect(0x15151B, 2.8, 6.0, 7.4, 2.2);
    // строки печатаются одна за другой и уезжают вверх
    let line = t * 1.5;
    for k in 0..4 {
        let n = line.floor() as i32 - 3 + k;
        let y = 6.05 + (k as f32 - line.fract()) * 0.6;
        if !(6.0..7.95).contains(&y) {
            continue;
        }
        let len = 1.6 + (n * 7).rem_euclid(5) as f32 * 0.75;
        let len = if k == 3 { len * line.fract() } else { len };
        let x = 3.1 + (n * 3).rem_euclid(3) as f32 * 0.45;
        i.rect([0x7DB5FF, GREEN, 0xF9A8D4, STAR][n.rem_euclid(4) as usize], x, y, len, 0.3);
    }
    i.round(0x71717A, 1.4, 8.3, 10.2, 0.75, 0.3);
    i.rect(0x52525C, 5.4, 8.3, 2.2, 0.25);
}

// ---------- предметы танцев

pub fn dance_props(i: &mut Ink, n: u8, b: f32, mix: f32, arm: &[(f32, f32); 2]) {
    let beat = hop(b);
    match n {
        // хлопок: над головой вспыхивает искорка
        10 => {
            let k = (1.0 - beat).powi(4);
            i.dim(k * mix, |i| {
                for d in 0..5 {
                    let a = PI + d as f32 * PI / 4.0;
                    let (r0, r1) = (1.2 + 0.6 * (1.0 - k), 2.2 + 0.8 * (1.0 - k));
                    i.line(
                        LIGHT,
                        (6.5 + a.cos() * r0 * 1.4, -1.6 + a.sin() * r0),
                        (6.5 + a.cos() * r1 * 1.4, -1.6 + a.sin() * r1),
                        0.32,
                    );
                }
            });
        }
        // наездник: лассо
        16 => i.dim(mix, |i| {
            let a = b * TAU / 2.0;
            let hand = (12.5 + arm[1].0, 4.4 + arm[1].1);
            let c = (hand.0 + a.cos() * 0.8 - 1.6, hand.1 - 1.6 + a.sin() * 0.3);
            let mut last = None;
            for k in 0..=14 {
                let q = k as f32 / 14.0 * TAU + a;
                let p = (c.0 + q.cos() * 3.0, c.1 + q.sin() * 0.8);
                if let Some(l) = last {
                    i.line(0xE8C16A, l, p, 0.28);
                }
                last = Some(p);
            }
            i.line(0xE8C16A, hand, (c.0 + a.cos() * 3.0, c.1 + a.sin() * 0.8), 0.28);
        }),
        // воздушная гитара: искры соло
        25 => {
            for k in 0..3 {
                let ph = (b * 0.5 + k as f32 / 3.0).fract();
                i.dim(mix * (1.0 - ph), |i| {
                    star(i, [GOLD, 0x22D3EE, 0xEC4899][k], 3.4 - ph * 4.4, 6.0 - ph * (3.0 + k as f32), 0.7)
                });
            }
        }
        // диджей: пульт с двумя пластинками
        26 => i.dim(mix, |i| {
            i.with(ink::shift(0.0, (1.0 - smooth(mix)) * 3.0), |i| {
                i.round(0x3F3F46, 0.6, 5.7, 11.8, 2.2, 0.4);
                for (k, x) in [3.4, 9.6].into_iter().enumerate() {
                    i.oval(BLACK, x, 6.6, 2.0, 0.8);
                    let a = b * TAU / 2.0 * if k == 0 { 1.0 } else { -1.0 };
                    i.oval([RED, BLUE][k], x, 6.6, 0.7, 0.3);
                    i.line(
                        0xA1A1AA,
                        (x + a.cos() * 0.8, 6.6 + a.sin() * 0.32),
                        (x + a.cos() * 1.7, 6.6 + a.sin() * 0.68),
                        0.18,
                    );
                }
                for k in 0..3 {
                    let h = 0.25 + 0.6 * hop(b * 1.0 + k as f32 * 0.31);
                    i.rect([GREEN, GOLD, RED][k], 6.0 + k as f32 * 0.4, 7.2 - h, 0.28, h);
                }
            })
        }),
        // лимбо: полосатая планка на стойках
        34 => {
            let ph = (b / 8.0).fract();
            // тело откинуто назад — планка остаётся ровной
            let lean = 17.0 * smooth((ph - 0.06) * 7.0) * smooth((0.74 - ph) * 7.0);
            i.dim(mix * smooth((0.8 - ph) * 8.0) * smooth(ph * 12.0), |i| {
                i.with(ink::turn(lean, 6.5, 9.0), |i| {
                    for k in 0..8 {
                        i.rect([RED, WHITE][k % 2], -1.5 + k as f32 * 2.0, -2.6, 2.0, 0.5);
                    }
                })
            })
        }
        // хула-хуп: спереди обруч поверх тела, сзади его не видно
        35 => i.dim(mix, |i| {
            let a = b * TAU / 2.0;
            let c = (6.5 + a.cos() * 0.9, 5.9 + a.sin() * 0.25);
            let at = |q: f32| (c.0 + q.cos() * 7.0, c.1 + q.sin() * 1.25);
            for k in 0..28 {
                let q = k as f32 / 28.0 * TAU;
                let (p0, p1) = (at(q), at(q + TAU / 28.0));
                if q.sin() < -0.02 && (2.0..11.0).contains(&p0.0) && (2.0..11.0).contains(&p1.0) {
                    continue;
                }
                i.line([0xEC4899, 0x22D3EE][(k / 4) % 2], p0, p1, 0.5);
            }
        }),
        // светящиеся палочки со следом
        36 => {
            for (k, c) in [0x22D3EE, 0xA3E635].into_iter().enumerate() {
                let d = if k == 0 { -1.0 } else { 1.0 };
                // где была ладошка чуть раньше
                let hand = |b: f32| {
                    let a = b * TAU / 2.0;
                    (6.5 + d * (6.3 + a.cos() * 0.9), 3.4 - d * (a * 2.0).sin() * 1.1)
                };
                let tip = |b: f32| {
                    let (h, a) = (hand(b), b * TAU / 2.0);
                    (h.0 + d * (1.3 + 0.7 * a.cos()), h.1 - 1.9)
                };
                for n in 0..7 {
                    let (q, w) = (b - n as f32 * 0.05, 1.0 - n as f32 / 7.0);
                    i.dim(mix * 0.45 * w, |i| i.line(c, tip(q), tip(q - 0.05), 0.75 * w));
                }
                i.dim(mix, |i| {
                    i.line(c, hand(b), tip(b), 0.6);
                    i.line(0xFFFFFF, hand(b), tip(b), 0.2);
                });
            }
        }
        // маракасы
        37 => i.dim(mix, |i| {
            for (k, c) in [RED, LEAF].into_iter().enumerate() {
                let d = if k == 0 { -1.0 } else { 1.0 };
                let h = (6.5 + d * (6.0 + arm[k].0), 5.0 + arm[k].1);
                let t = (h.0 + d * 0.9, h.1 - 2.2);
                i.line(0xD9A066, h, t, 0.45);
                i.oval(c, t.0, t.1 - 0.5, 1.15, 1.35);
                i.rect(STAR, t.0 - 1.05, t.1 - 0.75, 2.1, 0.42);
                // звук: чёрточки на встряске
                let z = hop(b * 2.0 + k as f32 * 0.5).powi(3);
                i.dim(z, |i| {
                    for q in [-0.5f32, 0.2] {
                        i.line(LIGHT, (t.0 + d * 1.6, t.1 + q - 0.6), (t.0 + d * 2.3, t.1 + q * 1.5 - 0.6), 0.26);
                    }
                });
            }
        }),
        // лента: спираль бежит от палочки к кончику
        38 => i.dim(mix, |i| {
            let h = (12.5 + arm[1].0, 5.0 + arm[1].1);
            let s = (h.0 + 0.9, h.1 - 1.5);
            i.line(0xD9A066, h, s, 0.35);
            let at = |k: f32| {
                let q = b * TAU / 1.0 - k * 0.75;
                (s.0 + k * 0.26 + q.cos() * k * 0.07, s.1 + q.sin() * (0.25 + k * 0.12) + k * 0.1)
            };
            for k in 0..18 {
                let k = k as f32;
                let (p0, p1) = (at(k), at(k + 1.0));
                i.line(if (k as i32 / 3) % 2 == 0 { 0xEC4899 } else { 0xF9A8D4 }, p0, p1, 0.6 - k * 0.015);
            }
        }),
        // скакалка: полкруга спереди под ножками, полкруга сзади над головой
        39 => i.dim(mix, |i| {
            let q = b.rem_euclid(1.0) * TAU;
            let mid = 3.6 - q.cos() * 7.0;
            let (l, r) = ((0.5 - arm[0].0, 5.0 + arm[0].1), (12.5 + arm[1].0, 5.0 + arm[1].1));
            let at = |k: f32| {
                let base = l.1 + (r.1 - l.1) * k;
                (l.0 + (r.0 - l.0) * k, base + (mid - base) * (4.0 * k * (1.0 - k)).sqrt())
            };
            // сзади верёвку закрывает тело
            let behind = q.sin() < 0.0;
            for k in 0..20 {
                let (p0, p1) = (at(k as f32 / 20.0), at((k + 1) as f32 / 20.0));
                let m = ((p0.0 + p1.0) / 2.0, (p0.1 + p1.1) / 2.0);
                if behind && (2.0..11.0).contains(&m.0) && (0.0..7.0).contains(&m.1) {
                    continue;
                }
                i.line(0x60A5FA, p0, p1, 0.36);
            }
        }),
        // чечётка: трость у пола, под носками искры
        40 => i.dim(mix, |i| {
            let h = (12.5 + arm[1].0, 5.0 + arm[1].1);
            let foot = (h.0 + 1.2 + 0.4 * wave(b / 4.0), 9.0);
            i.line(DARK, (h.0 + 0.3, h.1 - 0.7), foot, 0.5);
            i.line(0x52525B, (h.0 + 0.3, h.1 - 0.7), foot, 0.16);
            i.dot(GOLD, h.0 + 0.3, h.1 - 0.9, 0.5);
            let z = (1.0 - hop(b * 2.0)).powi(3);
            let x = if (b * 2.0).round() as i32 % 2 == 0 { 2.0 } else { 11.0 };
            i.dim(z, |i| {
                for d in [-1.0f32, 0.0, 1.0] {
                    i.line(LIGHT, (x + d * 0.7, 8.7), (x + d * 1.3, 7.9 - 0.3 * (1.0 - d.abs())), 0.24);
                }
            });
        }),
        // помпоны: пушистые, встряхиваются в долю
        41 => i.dim(mix, |i| {
            for (k, c) in [(0, [0xF43F5E, 0xFDA4AF]), (1, [0x3B82F6, 0xBFDBFE])] {
                let d = if k == 0 { -1.0 } else { 1.0 };
                let h = (6.5 + d * (6.4 + arm[k].0), 4.8 + arm[k].1);
                let r = 1.25 + 0.3 * (1.0 - beat);
                for n in 0..12 {
                    let a = n as f32 / 12.0 * TAU + 0.35 * wave(b);
                    i.line(c[n % 2], h, (h.0 + a.cos() * r * 1.25, h.1 + a.sin() * r * 1.25), 0.55);
                }
                i.dot(c[0], h.0, h.1, r * 0.6);
            }
        }),
        _ => {}
    }
}

// ---------- предметы занятий в покое

/// `front` — то, что поверх ручек; остальное рисуется раньше них.
pub fn props(i: &mut Ink, s: &Scene, act: Act, front: bool, arm: &[(f32, f32); 2]) {
    let (t, a) = (s.t, s.at);
    let floor = 9.0 - s.crouch;
    // ладошки
    let l = (0.5 - arm[0].0, 5.0 + arm[0].1);
    let r = (12.5 + arm[1].0, 5.0 + arm[1].1);
    match (act, front) {
        (Act::Book, false) => {
            // раскрытая книжка, страница иногда перелистывается
            let (x, y) = (2.9, 4.5);
            i.round(0x3B6FD9, x - 0.4, y, 8.0, 3.0, 0.3);
            i.quad(PAPER, [(x, y + 0.35), (x + 3.5, y + 0.6), (x + 3.5, y + 2.8), (x, y + 2.5)]);
            i.quad(PAPER, [(x + 7.2, y + 0.35), (x + 3.7, y + 0.6), (x + 3.7, y + 2.8), (x + 7.2, y + 2.5)]);
            for k in 0..3 {
                let yy = y + 0.85 + k as f32 * 0.55;
                i.dim(0.5, |i| {
                    i.rect(0x555560, x + 0.5, yy, 2.4, 0.24);
                    i.rect(0x555560, x + 4.3, yy, [2.4, 2.4, 1.4][k], 0.24);
                });
            }
            let f = ((a % 5.0) - 4.2) / 0.8;
            if f > 0.0 {
                // страница встаёт и ложится на другую сторону
                let c = (smooth(f) * PI).cos();
                let up = (smooth(f) * PI).sin() * 1.2;
                let e = x + 3.6 + 3.4 * c;
                i.quad(0xFFFDF5, [(x + 3.6, y + 0.5), (e, y + 0.4 - up), (e, y + 2.5 - up), (x + 3.6, y + 2.7)]);
            }
        }
        (Act::Ball, false) => {
            let (x, y) = ball(a);
            // тень на полу под мячом
            let k = 1.0 - ((7.7 - y) / 6.4).clamp(0.0, 1.0);
            i.dim(0.25 + 0.25 * k, |i| i.oval(GREY, x, floor + 0.05, 0.5 + 0.5 * k, 0.16));
            i.with(ink::turn(a * 260.0, x, y), |i| {
                i.dot(0xF8F8FA, x, y, 1.1);
                i.dot(DARK, x, y, 0.36);
                for k in 0..5 {
                    let q = k as f32 * TAU / 5.0;
                    i.dot(DARK, x + q.cos() * 0.85, y + q.sin() * 0.85, 0.2);
                }
            });
        }
        (Act::Phone, true) => {
            let (x, y) = (r.0 - 0.9, r.1 - 1.9);
            i.round(0x3F3F46, x, y, 2.0, 3.1, 0.35);
            i.rect(0x7CC4FF, x + 0.25, y + 0.35, 1.5, 2.4);
            for k in 0..3 {
                let ph = (a * 0.5 + k as f32 / 3.0).fract();
                let yy = y + 2.4 - ph * 2.0;
                i.dim(smooth(ph * 6.0) * smooth((1.0 - ph) * 6.0), |i| {
                    i.rect(0xFFFFFF, x + 0.4, yy, [1.2, 0.8, 1.0][k], 0.3)
                });
            }
            // лайкнул — сердечко взлетает
            let f = (a % 6.0) / 1.3;
            if f < 1.0 && a > 1.0 {
                let k = 0.32 + 0.1 * hop(f);
                i.dim(smooth((1.0 - f) * 2.0), |i| {
                    i.sprite(0xFF6B9A, &[".x.x.", "xxxxx", ".xxx.", "..x.."], x + 0.6 + 0.4 * wave(f), y - 1.6 - f * 3.0, k)
                });
            }
        }
        (Act::Game, false) => {
            let (x, y) = (2.9, 4.7);
            i.round(0x4F46E5, x, y, 7.2, 2.6, 0.9);
            i.rect(0x15151B, x + 1.9, y + 0.35, 3.4, 1.9);
            // на экране — змейка
            let n = (a * 4.0) as i32;
            for k in 0..4 {
                let p = (n - k).rem_euclid(12);
                let (cx, cy) = if p < 6 { (p, 0) } else { (11 - p, 1) };
                i.rect(GREEN, x + 2.1 + cx as f32 * 0.5, y + 0.6 + cy as f32 * 0.8, 0.45, 0.45);
            }
            i.rect(WHITE, x + 0.5, y + 1.05, 1.0, 0.35);
            i.rect(WHITE, x + 0.83, y + 0.72, 0.35, 1.0);
            i.dot(RED, x + 6.2, y + 0.95, 0.3);
            i.dot(GOLD, x + 5.9, y + 1.65, 0.3);
        }
        (Act::Snack, true) => {
            let (x, y) = (l.0, l.1 - 0.9);
            let left = 1.0 - (a / 6.0).fract() * 0.55; // убывает
            i.dot(0xC88A4A, x, y, 1.35 * left);
            for (dx, dy) in [(-0.5, -0.3), (0.45, 0.25), (0.1, -0.7), (-0.2, 0.6)] {
                i.rect(0x5B341C, x + dx * left - 0.15, y + dy * left - 0.15, 0.36, 0.36);
            }
            for k in 0..3 {
                let ph = (a * 0.9 + k as f32 / 3.0).fract();
                i.dim(1.0 - ph, |i| i.rect(0xC88A4A, 5.4 + k as f32 * 0.9, 5.0 + ph * (floor - 5.2), 0.34, 0.34));
            }
        }
        (Act::Guitar, false) => {
            let wood = 0x9A5628;
            i.with(ink::turn(-10.0, 6.0, 5.8), |i| {
                i.rect(0x5B341C, 5.4, 5.2, 6.8, 0.75); // гриф
                i.round(0x3B2214, 11.8, 4.95, 1.6, 1.25, 0.25);
                i.oval(wood, 3.6, 5.6, 1.9, 1.75);
                i.oval(wood, 5.4, 5.6, 1.4, 1.3);
                i.dot(0x2A1710, 4.5, 5.6, 0.6);
                i.rect(0x5B341C, 2.4, 5.0, 0.35, 1.2);
                let hum = 0.05 * wave(t * 9.0);
                for k in 0..2 {
                    i.line(PAPER, (2.6, 5.35 + k as f32 * 0.45 + hum), (12.4, 5.35 + k as f32 * 0.45 - hum), 0.12);
                }
            });
            for k in 0..3 {
                let ph = (a * 0.42 + k as f32 / 3.0).fract();
                let x = 8.6 + ph * 5.0 + (a * 2.0 + k as f32).sin() * 0.4;
                i.dim(smooth(ph * 6.0) * (1.0 - ph), |i| note(i, x, 0.6 - ph * 3.6, 0.8, k == 1));
            }
        }
        (Act::Bubbles, front) => {
            let (x, y) = (l.0 - 0.4, l.1 - 2.2);
            if front {
                i.line(0xF9A8D4, (l.0, l.1), (x, y + 0.7), 0.35);
                i.ring(0xF9A8D4, x, y, 0.8, 0.32);
            }
            for k in 0..5 {
                let ph = (a * 0.3 + k as f32 / 5.0).fract();
                let rr = (0.55 + (k % 3) as f32 * 0.22) * smooth(ph * 5.0);
                let bx = x + ph * 13.0 + (a * 1.4 + k as f32 * 2.0).sin() * 0.7;
                let by = y + 0.4 - ph * 2.4 + (a * 1.1 + k as f32 * 1.7).sin() * 0.7 - 0.6 * k as f32 * ph * 0.4;
                if front == (k % 2 == 0) {
                    if ph < 0.93 {
                        i.dim(0.8, |i| {
                            i.ring(0xB9E6FF, bx, by, rr, 0.18);
                            i.dim(0.25, |i| i.dot(0xB9E6FF, bx, by, rr));
                            i.dot(0xFFFFFF, bx - rr * 0.35, by - rr * 0.4, rr * 0.2);
                        });
                    } else {
                        // лопнул
                        let q = (ph - 0.93) / 0.07;
                        i.dim(1.0 - q, |i| {
                            for d in 0..5 {
                                let g = d as f32 * TAU / 5.0;
                                let r1 = rr + 0.6 * q;
                                i.dot(0xB9E6FF, bx + g.cos() * r1, by + g.sin() * r1, 0.14);
                            }
                        });
                    }
                }
            }
        }
        (Act::Skate, false) => {
            // доска под ступнями: тело поднято на высоту колёс
            i.round(RED, 0.6, 9.0, 11.8, 0.7, 0.35);
            i.quad(RED, [(0.7, 9.1), (0.2, 8.5), (-0.6, 8.3), (-0.2, 8.9)]);
            i.quad(RED, [(12.3, 9.1), (12.8, 8.5), (13.6, 8.3), (13.2, 8.9)]);
            i.rect(0xFECACA, 1.6, 9.1, 9.8, 0.18);
            for x in [3.0, 10.0] {
                i.dot(WHITE, x, 10.05, 0.6);
                let q = (a * 0.8).sin() * 8.0;
                i.line(
                    METAL,
                    (x - q.cos() * 0.5, 10.05 - q.sin() * 0.5),
                    (x + q.cos() * 0.5, 10.05 + q.sin() * 0.5),
                    0.2,
                );
            }
            // чёрточки скорости позади
            let v = (a * 0.8).cos();
            i.dim((v.abs() - 0.45).max(0.0), |i| {
                for (k, y) in [2.0, 5.0, 8.0].into_iter().enumerate() {
                    let x = if v > 0.0 { -1.4 } else { 14.4 };
                    let w = (1.4 + (k % 2) as f32) * -v.signum();
                    i.line(GREY, (x, y), (x + w, y), 0.28);
                }
            });
        }
        (Act::Paint, front) => {
            // мольберт справа: картина появляется мазок за мазком — холм, солнце, домик
            let (x, y) = (14.0, 0.4);
            if !front {
                i.line(0x8B5A2B, (x + 0.6, y + 4.6), (x - 0.1, floor), 0.42);
                i.line(0x8B5A2B, (x + 3.4, y + 4.6), (x + 4.1, floor), 0.42);
                i.rect(0x8B5A2B, x - 0.2, y + 4.9, 4.4, 0.4);
                i.rect(PAPER, x, y, 4.0, 5.0);
                let k = (a / 14.0).min(1.0) * 5.0;
                let on = |n: f32| smooth(k - n);
                i.rect(0xBFE0FF, x + 0.3, y + 0.3, 3.4 * on(0.0), 2.6);
                i.rect(GREEN, x + 0.3, y + 2.9, 3.4 * on(1.0), 1.8);
                i.dot(GOLD, x + 2.9, y + 1.1, 0.02 + 0.6 * on(2.0));
                if k > 3.0 {
                    i.rect(0xF97316, x + 0.8, y + 2.2 + 1.5 * (1.0 - on(3.0)), 1.4, 1.5 * on(3.0));
                }
                i.dim(on(4.0), |i| {
                    i.quad(0xDC2626, [(x + 0.6, y + 2.25), (x + 2.4, y + 2.25), (x + 1.5, y + 1.3), (x + 1.5, y + 1.3)])
                });
            } else {
                i.line(LEATHER, (r.0 - 0.6, r.1 + 0.4), (r.0 + 0.7, r.1 - 0.7), 0.35);
                let c = [BLUE, GREEN, GOLD, 0xF97316, RED][((a / 2.8) as usize).min(4)];
                i.dot(c, r.0 + 0.9, r.1 - 0.9, 0.42);
            }
        }
        (Act::Juggle, true) => {
            for (k, c) in [RED, GOLD, BLUE].into_iter().enumerate() {
                let (x, y) = juggle(a, k);
                i.dot(c, x, y, 0.95);
                i.dim(0.7, |i| i.dot(0xFFFFFF, x - 0.3, y - 0.3, 0.26));
            }
        }
        (Act::YoYo, true) => {
            let d = yoyo(a);
            let (x, y) = (r.0 + 0.5, r.1 + 0.6);
            let end = (y + d).min(floor - 1.0);
            i.line(WHITE, (x, y), (x, end), 0.16);
            i.with(ink::turn(a * 900.0, x, end + 0.1), |i| {
                i.dot(0xDC2626, x, end + 0.1, 1.0);
                i.dot(RED, x, end + 0.1, 0.6);
                i.rect(WHITE, x - 0.8, end, 1.6, 0.2);
            });
        }
        (Act::Plane, _) => {
            let (x, y, dir) = plane(a);
            // половина пути — за спиной
            if front != ((a * 0.95).sin() * (a * 0.95).cos() < 0.0) {
                return;
            }
            let k = 1.7;
            let w = if dir.abs() < 0.2 { 0.2 * dir.signum() } else { dir };
            for n in 1..4 {
                let (px, py, _) = plane(a - 0.13 * n as f32);
                i.dim(0.3 - 0.08 * n as f32, |i| i.dot(GREY, px, py + 0.1, 0.16));
            }
            i.with(ink::turn(-(a * 1.9).cos() * 16.0 * w.signum(), x, y), |i| {
                i.quad(
                    PAPER,
                    [
                        (x + w * k, y),
                        (x - w * k, y - 0.8 * k),
                        (x - w * 0.55 * k, y + 0.05),
                        (x - w * 0.55 * k, y + 0.05),
                    ],
                );
                i.quad(
                    GREY,
                    [
                        (x + w * k, y),
                        (x - w * 0.55 * k, y + 0.05),
                        (x - w * 0.8 * k, y + 0.6 * k),
                        (x - w * 0.8 * k, y + 0.6 * k),
                    ],
                );
            });
        }
        (Act::Kite, false) => {
            let (x, y) = kite(a);
            // нитка провисает
            let mid = ((x + r.0) / 2.0 + 0.5, (y + r.1) / 2.0 + 1.0);
            i.line(GREY, (r.0, r.1 - 0.4), mid, 0.13);
            i.line(GREY, mid, (x, y + 1.2), 0.13);
            i.with(ink::turn(18.0 + (a * 0.9).cos() * 10.0, x, y), |i| {
                i.quad(RED, [(x, y - 1.7), (x + 1.35, y - 0.2), (x, y - 0.2), (x, y - 0.2)]);
                i.quad(GOLD, [(x, y - 1.7), (x - 1.35, y - 0.2), (x, y - 0.2), (x, y - 0.2)]);
                i.quad(SKY, [(x, y + 1.7), (x + 1.35, y - 0.2), (x, y - 0.2), (x, y - 0.2)]);
                i.quad(LEAF, [(x, y + 1.7), (x - 1.35, y - 0.2), (x, y - 0.2), (x, y - 0.2)]);
            });
            let mut p = (x - 0.4, y + 1.6);
            for k in 0..4 {
                let q = (p.0 - 0.35 + 0.3 * (a * 4.0 + k as f32).sin(), p.1 + 0.75);
                i.line(GREY, p, q, 0.13);
                i.rect(if k % 2 == 0 { GOLD } else { RED }, q.0 - 0.3, q.1 - 0.15, 0.6, 0.35);
                p = q;
            }
        }
        (Act::Balloon, false) => {
            let (x, y) = (r.0 + 0.6 + (a * 1.3).sin() * 0.5, -0.4 + (a * 2.1).sin() * 0.3);
            i.line(GREY, (x, y + 1.9), (r.0, r.1 - 0.4), 0.13);
            i.with(ink::turn((a * 1.3).cos() * 7.0, x, y + 2.0), |i| {
                i.oval(0xEF4444, x, y, 1.6, 1.9);
                i.quad(0xEF4444, [(x - 0.35, y + 2.2), (x + 0.35, y + 2.2), (x, y + 1.7), (x, y + 1.7)]);
                i.dim(0.7, |i| i.oval(0xFFFFFF, x - 0.6, y - 0.7, 0.32, 0.5));
            });
        }
        (Act::Camera, false) => {
            let (x, y) = (3.2, 1.6);
            i.round(DARK, x, y, 6.6, 3.0, 0.4);
            i.rect(0x52525B, x, y + 0.55, 6.6, 0.4);
            i.rect(DARK, x + 0.9, y - 0.5, 1.6, 0.6);
            i.rect(WHITE, x + 4.8, y - 0.45, 1.1, 0.5);
            i.dot(METAL, x + 3.3, y + 1.6, 1.3);
            i.dot(BLACK, x + 3.3, y + 1.6, 0.95);
            i.dot(SKY, x + 3.3, y + 1.6, 0.6);
            i.dim(0.8, |i| i.dot(0xFFFFFF, x + 3.0, y + 1.3, 0.22));
            let f = (a % 2.2 - 0.7) / 0.35;
            if (0.0..1.0).contains(&f) {
                i.dim((1.0 - f) * 0.9, |i| {
                    i.dot(0xFFFFFF, x + 5.35, y - 0.2, 0.6 + f * 2.2);
                    star(i, 0xFFFFFF, x + 5.35, y - 0.2, 2.0 + f * 3.0);
                });
            }
        }
        (Act::Drum, front) => {
            let (x, y) = (2.9, 5.0);
            if !front {
                i.rect(0xDC2626, x, y + 0.3, 7.2, 2.3);
                for k in 0..4 {
                    let xx = x + k as f32 * 1.8;
                    i.line(GOLD, (xx, y + 0.5), (xx + 0.9, y + 2.4), 0.22);
                    i.line(GOLD, (xx + 0.9, y + 2.4), (xx + 1.8, y + 0.5), 0.22);
                }
                i.rect(WHITE, x - 0.2, y + 2.4, 7.6, 0.4);
                i.oval(WHITE, x + 3.6, y + 0.3, 3.8, 0.75);
                i.oval(0xD4D4DC, x + 3.6, y + 0.35, 3.2, 0.5);
            } else {
                for (h, to, d) in [(l, 5.0, 0.0), (r, 8.0, 0.5)] {
                    let k = -wave(a * 1.43 + d); // 1 — палочка вверху
                    let tip = (to, y - 0.1 - 1.1 * (k * 0.5 + 0.5));
                    i.line(0xE8C16A, (h.0, h.1), tip, 0.36);
                    i.dot(0xE8C16A, tip.0, tip.1, 0.36);
                    let boom = smooth((-k - 0.6) * 2.5);
                    i.dim(boom, |i| {
                        i.line(LIGHT, (to - 1.0, y - 0.9), (to - 1.5, y - 1.7), 0.26);
                        i.line(LIGHT, (to + 1.0, y - 0.9), (to + 1.5, y - 1.7), 0.26);
                    });
                }
            }
        }
        (Act::Sweep, front) => {
            let x = 13.4 + (a * 2.4).sin() * 1.3;
            if front {
                i.line(LEATHER, (r.0 - 0.7, r.1 - 2.6), (x, floor - 1.5), 0.42);
                i.quad(0xE8C16A, [(x - 0.6, floor - 1.7), (x + 0.6, floor - 1.7), (x + 1.3, floor), (x - 1.3, floor)]);
                i.rect(0xDC2626, x - 0.75, floor - 1.6, 1.5, 0.3);
            } else {
                for k in 0..5 {
                    let ph = (a * 0.9 + k as f32 * 0.21).fract();
                    let px = x + 1.0 + ph * 2.6 + k as f32 * 0.2;
                    i.dim(0.75 * (1.0 - ph), |i| i.dot(GREY, px, floor - 0.3 - hop(ph * 0.7) * 1.6, 0.22 + 0.25 * ph));
                }
            }
        }
        (Act::Water, front) => {
            // цветок в горшке растёт и распускается
            let g = smooth((a - 0.5) / 7.0).max(0.12);
            let (px, py) = (16.6, floor - 1.9);
            if !front {
                let stem = 3.6 * g;
                let sway = (a * 1.4).sin() * 0.2 * g;
                let top = (px + sway, py - stem);
                i.line(LEAF, (px, py), top, 0.35);
                if g > 0.35 {
                    let k = smooth((g - 0.35) * 3.0);
                    i.oval(LEAF, px + 0.75 * k, py - stem * 0.45, 0.75 * k, 0.32 * k);
                    i.oval(LEAF, px - 0.7 * k, py - stem * 0.3, 0.7 * k, 0.3 * k);
                }
                let b = smooth((g - 0.7) * 3.6);
                if b > 0.0 {
                    for k in 0..6 {
                        let q = k as f32 * TAU / 6.0 + 0.3;
                        i.dot(0xF472B6, top.0 + q.cos() * 0.75 * b, top.1 + q.sin() * 0.75 * b, 0.5 * b);
                    }
                    i.dot(STAR, top.0, top.1, 0.48 * b);
                } else {
                    i.dot(0x86EFAC, top.0, top.1, 0.45);
                }
                i.quad(0xC2410C, [(px - 1.4, py), (px + 1.4, py), (px + 1.0, floor), (px - 1.0, floor)]);
                i.rect(0xEA580C, px - 1.6, py - 0.2, 3.2, 0.6);
            } else {
                let (cx, cy) = (r.0 + 0.4, r.1 - 0.6);
                i.with(ink::turn(14.0, cx, cy), |i| {
                    i.ring(0x2563EB, cx - 0.5, cy + 0.6, 0.9, 0.35);
                    i.round(SKY, cx - 0.4, cy, 2.3, 1.8, 0.3);
                    i.line(SKY, (cx + 1.8, cy + 1.2), (cx + 3.1, cy - 0.1), 0.45);
                    i.line(SKY, (cx + 2.8, cy - 0.5), (cx + 3.5, cy + 0.2), 0.4);
                });
                if a < 7.6 {
                    let (sx, sy) = (cx + 3.1, cy + 0.9);
                    for k in 0..4 {
                        let ph = (a * 1.6 + k as f32 / 4.0).fract();
                        let end = floor - 2.2 - sy;
                        i.dim(0.95, |i| i.oval(0x93C5FD, sx + (k % 2) as f32 * 0.5 + ph * 0.3, sy + ph * ph * end, 0.18, 0.34));
                    }
                }
            }
        }
        (Act::Binoculars, true) => {
            let (x, y) = (2.6, 1.6);
            for d in [1.9, 5.9] {
                i.round(DARK, x + d - 1.7, y, 3.4, 2.7, 0.8);
                i.dot(0x52525B, x + d, y + 1.35, 1.15);
                i.dot(0x1E3A5F, x + d, y + 1.35, 0.85);
                // в стёклах проплывает закат
                let q = ((a * 0.5).sin() * 0.5).clamp(-0.4, 0.4);
                i.dim(0.8, |i| i.dot(0xFDBA74, x + d - q, y + 1.6, 0.35));
                i.dim(0.6, |i| i.dot(0xFFFFFF, x + d - 0.35, y + 0.95, 0.2));
            }
            i.rect(DARK, x + 3.2, y + 0.7, 1.4, 1.0);
        }
        (Act::IceCream, true) => {
            let (x, y) = (l.0, l.1 - 1.2);
            let left = 1.0 - (a / 8.0).min(1.0) * 0.45;
            i.quad(0xD9A05B, [(x - 1.0, y), (x + 1.0, y), (x + 0.12, y + 2.5), (x - 0.12, y + 2.5)]);
            i.line(0xB97F3E, (x - 0.6, y + 0.2), (x + 0.35, y + 1.4), 0.16);
            i.line(0xB97F3E, (x + 0.6, y + 0.2), (x - 0.35, y + 1.4), 0.16);
            i.dot(0x86EFAC, x, y - 1.6 * left, 0.95 * left);
            i.oval(0xF9A8D4, x, y - 0.35, 1.25, 1.0);
            i.dot(0xDC2626, x + 0.1, y - 2.55 * left, 0.34);
            let d = (a * 0.5).fract();
            if d < 0.6 {
                i.dim(1.0 - d, |i| i.oval(0xF9A8D4, x + 0.7, y + 0.5 + d * d * 9.0, 0.2, 0.32));
            }
        }
        (Act::Cube, false) => {
            let done = solved(a);
            let (x, y) = if done { (4.8, 3.9 - 1.2 * hop(((a % 9.0) - 7.4) / 1.6)) } else { (4.8, 4.3) };
            let cs = [0xEF4444, 0x22C55E, 0x3B82F6, 0xFACC15, 0xF97316, 0xFFFFFF];
            let n = (a * 1.6) as usize;
            i.round(0x0A0A0C, x - 0.2, y - 0.2, 3.8, 3.8, 0.35);
            // грань проворачивается: ряд съезжает вбок
            let turn = if done { 0.0 } else { (1.0 - smooth((a * 1.6).fract() * 2.2)) * 1.2 };
            for k in 0..9 {
                let (c, row) = (k % 3, k / 3);
                let col = if done { cs[0] } else { cs[(k * 7 + n * (k % 3 + 1)) % 6] };
                let dx = if row == n % 3 { turn } else { 0.0 };
                let xx = x + c as f32 * 1.16 + dx;
                if xx < x + 3.0 {
                    i.rect(col, xx, y + row as f32 * 1.16, 1.02_f32.min(x + 3.4 - xx), 1.02);
                }
            }
            if done {
                for k in 0..5 {
                    let q = k as f32 * TAU / 5.0 + a * 2.0;
                    star(i, STAR, 6.5 + q.cos() * 4.4, y + 1.6 + q.sin() * 2.9, 0.6);
                }
            }
        }
        (Act::Dumbbell, true) => {
            for h in [l, r] {
                let y = h.1 - 0.4;
                i.rect(STEEL, h.0 - 1.3, y + 0.2, 2.6, 0.45);
                for d in [-1.0, 1.0] {
                    i.round(STEEL_DARK, h.0 + d * 1.5 - 0.45, y - 0.7, 0.9, 2.2, 0.25);
                    i.round(METAL, h.0 + d * 2.1 - 0.25, y - 0.35, 0.5, 1.5, 0.2);
                }
            }
            let ph = (a / 3.0).fract() * 2.0;
            if ph < 1.0 {
                i.dim(1.0 - ph, |i| i.oval(BLUE, 10.2, 0.6 + ph * 2.0, 0.28, 0.42));
            }
        }
        (Act::Coffee, true) => {
            let (x, y) = (r.0 - 0.7, r.1 - 1.8);
            i.ring(WHITE, x + 2.4, y + 1.0, 0.65, 0.35);
            i.round(WHITE, x, y, 2.4, 2.1, 0.35);
            i.rect(0x6B3E26, x + 0.2, y + 0.12, 2.0, 0.4);
            i.sprite(RED, &["x.x", "xxx", ".x."], x + 0.75, y + 0.85, 0.3);
            for k in 0..3 {
                let ph = (a * 0.5 + k as f32 / 3.0).fract();
                let sx = x + 0.5 + k as f32 * 0.7 + (a * 2.0 + ph * 5.0).sin() * 0.3;
                i.dim(0.6 * smooth(ph * 4.0) * (1.0 - ph), |i| i.oval(0xFFFFFF, sx, y - 0.3 - ph * 2.6, 0.24, 0.5));
            }
        }
        _ => {}
    }
}
