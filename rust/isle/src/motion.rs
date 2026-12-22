//! Кривые движения и сдвиг/масштаб содержимого — общие для плашек, вкладок и раскрытия острова.

use crate::gfx::Gfx;
use windows_numerics::Matrix3x2;

/// Доля пути: прошло `t` с, начало через `delay`, длится `dur`.
pub fn span(t: f32, delay: f32, dur: f32) -> f32 {
    ((t - delay) / dur).clamp(0.0, 1.0)
}

/// Быстрое начало, мягкая остановка.
pub fn out(p: f32) -> f32 {
    1.0 - (1.0 - p).powi(3)
}

/// Как `out`, но с лёгким перелётом в конце.
pub fn back(p: f32) -> f32 {
    let q = p - 1.0;
    1.0 + 2.2 * q.powi(3) + 1.2 * q.powi(2)
}

/// Плавные начало и конец.
pub fn both(p: f32) -> f32 {
    p * p * (3.0 - 2.0 * p)
}

/// Шаг к цели, не зависящий от частоты кадров; `speed` — 1/с.
pub fn toward(x: &mut f32, to: f32, speed: f32, dt: f32) -> bool {
    if (*x - to).abs() < 0.004 {
        let moved = *x != to;
        *x = to;
        return moved;
    }
    *x += (to - *x) * (1.0 - (-speed * dt).exp());
    true
}

/// Нарисовать содержимое, увеличенное в `s` раз вокруг (cx, cy), повёрнутое на `ang` и сдвинутое на (dx, dy).
pub fn placed(g: &Gfx, s: f32, ang: f32, (cx, cy): (f32, f32), (dx, dy): (f32, f32), draw: impl FnOnce()) {
    if s == 1.0 && ang == 0.0 && dx == 0.0 && dy == 0.0 {
        return draw();
    }
    let (sin, cos) = ang.sin_cos();
    let (a, b) = (cos * s, sin * s);
    let m = Matrix3x2 {
        m11: a,
        m12: b,
        m21: -b,
        m22: a,
        m31: cx - cx * a + cy * b + dx,
        m32: cy - cx * b - cy * a + dy,
    };
    let mut old = Matrix3x2::default();
    unsafe {
        g.ctx.GetTransform(&mut old);
        g.ctx.SetTransform(&(m * old));
    }
    draw();
    unsafe { g.ctx.SetTransform(&old) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn кривые_начинаются_и_кончаются_где_надо() {
        for f in [out, back, both] {
            assert!(f(0.0).abs() < 1e-5 && (f(1.0) - 1.0).abs() < 1e-5);
        }
        assert!((0..100).map(|i| back(i as f32 / 100.0)).fold(0.0, f32::max) > 1.01);
        let (mut a, mut b) = (0.0, 0.0);
        (0..60).for_each(|_| _ = toward(&mut a, 1.0, 5.0, 1.0 / 240.0));
        (0..15).for_each(|_| _ = toward(&mut b, 1.0, 5.0, 1.0 / 60.0));
        assert!((a - b).abs() < 0.01);
    }
}
