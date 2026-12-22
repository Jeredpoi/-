//! Маленькие движения значков: звонок качается, галочка рисуется, шестерёнка проворачивается.
//! Каждое проигрывается один раз и заканчивается в покое — дальше кадры не нужны.

use crate::gfx::{self, Gfx};
use crate::motion::{self, placed};
use crate::theme::Rgba;
use crate::ui::Kit;
use windows::Win32::Graphics::Direct2D::{D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, ID2D1PathGeometry};

/// Сколько секунд длится самое долгое.
pub const TIME: f32 = 0.9;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Live {
    /// стоит на месте
    Still,
    /// колокольчик: качнулся на верхнем ушке и затих
    Bell,
    /// галочка рисуется слева направо
    Draw,
    /// падает сверху и подпрыгивает
    Drop,
    /// подпрыгивает
    Hop,
    /// мелко дрожит, как телефон или будильник
    Buzz,
    /// покачивается вокруг середины
    Rock,
    /// проворачивается на четверть оборота: у шестерёнки зубцы совпадают
    Spin,
    /// молния: две вспышки
    Flash,
}

/// Поворот (рад), сдвиг вниз (доля размера) и яркость через `t` секунд.
pub fn pose(l: Live, t: f32) -> (f32, f32, f32) {
    if !(0.0..TIME).contains(&t) {
        return (0.0, 0.0, 1.0);
    }
    // к концу всё затихает до нуля, без рывка
    let fade = (-t * 4.5).exp() * (1.0 - motion::span(t, TIME - 0.25, 0.25));
    let swing = |hz: f32| (t * hz * std::f32::consts::TAU).sin() * fade;
    match l {
        Live::Still | Live::Draw => (0.0, 0.0, 1.0),
        Live::Bell => (0.5 * swing(3.6), 0.0, 1.0),
        Live::Rock => (0.34 * swing(2.6), 0.0, 1.0),
        Live::Buzz => (0.3 * swing(9.0), 0.0, 1.0),
        Live::Hop => (0.0, -0.42 * swing(1.9).abs(), 1.0),
        Live::Drop => {
            let p = motion::span(t, 0.0, 0.22);
            let bounce = if t > 0.22 {
                0.28 * ((t - 0.22) * 14.0).sin().abs() * (-(t - 0.22) * 7.0).exp()
            } else {
                0.0
            };
            let bounce = bounce * (1.0 - motion::span(t, TIME - 0.25, 0.25));
            (0.0, -0.5 * (1.0 - p * p) - bounce, 1.0)
        }
        Live::Spin => (std::f32::consts::FRAC_PI_2 * (motion::out(motion::span(t, 0.0, 0.7)) - 1.0), 0.0, 1.0),
        Live::Flash => (0.0, 0.0, if (0.12..0.2).contains(&t) || (0.3..0.36).contains(&t) { 0.25 } else { 1.0 }),
    }
}

/// Значок `size`×`size` с левым верхним углом в (x, y) через `t` секунд после начала движения.
#[allow(clippy::too_many_arguments)]
pub fn icon(k: &Kit, g: &Gfx, geo: &ID2D1PathGeometry, l: Live, t: f32, x: f32, y: f32, size: f32, width: f32, c: Rgba, alpha: f32) {
    if l == Live::Draw && t < 0.5 {
        let p = motion::both(motion::span(t, 0.1, 0.34));
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(x, y, x + size * p, y + size), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
        };
        k.icon(g, geo, x, y, size, width, c, alpha);
        unsafe { g.ctx.PopAxisAlignedClip() };
        return;
    }
    let (ang, dy, bright) = pose(l, t);
    let pivot = if l == Live::Bell { 0.14 } else { 0.5 };
    placed(g, 1.0, ang, (x + size / 2.0, y + size * pivot), (0.0, dy * size), || {
        k.icon(g, geo, x, y, size, width, c, alpha * bright)
    });
}

/// Удары звонка в такт звуку (`alarm::beep`), секунды, и длина его круга.
const STRIKES: [f32; 4] = [0.0, 0.18, 0.46, 0.64];
const ROUND: f32 = 1.48;

/// Звенящий колокольчик через `t` секунд от начала звука: поворот купола (рад), сдвиг язычка −1…1, сила волн по бокам.
pub fn ringing(t: f32) -> (f32, f32, f32) {
    let p = t.max(0.0) % ROUND;
    let still = if p < 0.78 { 1.0 } else { (-(p - 0.78) * 6.5).exp() };
    let env = (p / 0.05).min(1.0) * still * (1.0 - motion::span(p, ROUND - 0.2, 0.2));
    let phase = p * 5.5 * std::f32::consts::TAU;
    let since = STRIKES.iter().rev().find(|&&s| p >= s).map_or(p, |s| p - s);
    (0.4 * phase.sin() * env, (phase - 1.1).sin() * env, (-since * 8.0).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn всё_кончается_в_покое() {
        use Live::*;
        for l in [Still, Bell, Draw, Drop, Hop, Buzz, Rock, Spin, Flash] {
            let (a, dy, b) = pose(l, TIME - 0.001);
            assert!(a.abs() < 0.01 && dy.abs() < 0.01 && b == 1.0, "{l:?}: {a} {dy} {b}");
        }
    }

    #[test]
    fn звон_без_рывка_на_стыке() {
        let (a, b, _) = ringing(ROUND - 0.001);
        assert!(a.abs() < 0.01 && b.abs() < 0.02);
        assert!(ringing(0.0).0.abs() < 0.01);
        assert!((0..100).any(|i| ringing(i as f32 / 100.0).0 > 0.3));
        assert!((0..100).any(|i| ringing(i as f32 / 100.0).0 < -0.3));
    }
}
