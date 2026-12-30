//! Кривые движения и сдвиг/масштаб содержимого — общие для плашек, вкладок и раскрытия острова.

use crate::gfx::Gfx;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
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

/// Ключ строки или плитки: по нему её узнают на следующем кадре.
pub fn key(what: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    what.hash(&mut h);
    h.finish()
}

#[cfg(test)]
thread_local! {
    /// Снимки берут всё уже на местах; съёмка движения включает его здесь.
    pub static LIVE: Cell<bool> = const { Cell::new(false) };
}

fn live() -> bool {
    #[cfg(test)]
    return LIVE.get();
    #[cfg(not(test))]
    true
}

/// Быстрее, чем кажется: строка доезжает примерно за четверть секунды.
const GLIDE: f32 = 17.0;
const APPEAR: f32 = 12.0;

struct Spot {
    now: [f32; 3],
    to: [f32; 3],
    frame: u32,
}

/// Места строк и плиток всех списков. Рисующий говорит, где вещи пора быть, и получает, где она сейчас:
/// соседи раздвигаются, новое проявляется, а список, которого только что не было на экране, стоит сразу на месте.
#[derive(Default)]
pub struct Flow {
    spots: RefCell<HashMap<(u64, u64), Spot>>,
    /// список → с какого кадра он на экране и на каком его видели
    lists: RefCell<HashMap<u64, (u32, u32)>>,
    frame: Cell<u32>,
    moving: Cell<bool>,
}

impl Flow {
    /// Начался новый кадр.
    pub fn frame(&self) {
        let f = self.frame.get();
        self.spots.borrow_mut().retain(|_, s| s.frame == f);
        self.lists.borrow_mut().retain(|_, l| l.1 == f);
        self.frame.set(f + 1);
    }

    /// Панель закрывали: всё снова встанет сразу на свои места.
    pub fn forget(&self) {
        self.spots.borrow_mut().clear();
        self.lists.borrow_mut().clear();
        self.moving.set(false);
    }

    pub fn moving(&self) -> bool {
        self.moving.get()
    }

    /// Где сейчас вещь `id` списка `list` и насколько она видна. Дальше `far` не едет — проявляется на новом месте.
    pub fn at(&self, list: u64, id: u64, (x, y): (f32, f32), far: f32) -> (f32, f32, f32) {
        let f = self.frame.get();
        let fresh = {
            let mut lists = self.lists.borrow_mut();
            let l = lists.entry(list).or_insert((f, f));
            l.1 = f;
            l.0 == f
        };
        let to = [x, y, 1.0];
        let mut spots = self.spots.borrow_mut();
        let new = Spot {
            now: [x, y, if fresh { 1.0 } else { 0.0 }],
            to,
            frame: f,
        };
        let s = match spots.entry((list, id)) {
            std::collections::hash_map::Entry::Vacant(v) => v.insert(new),
            std::collections::hash_map::Entry::Occupied(o) => {
                let s = o.into_mut();
                // две одинаковые вещи в одном списке: вторая просто стоит на месте
                if s.frame == f {
                    return (x, y, 1.0);
                }
                if (s.now[0] - x).abs().max((s.now[1] - y).abs()) > far {
                    s.now = [x, y, 0.0];
                }
                (s.to, s.frame) = (to, f);
                s
            }
        };
        if !live() {
            s.now = to;
        }
        if s.now != to {
            self.moving.set(true);
        }
        (s.now[0], s.now[1], s.now[2])
    }

    /// Значение, которое плавно догоняет `to`: включено — выключено.
    pub fn ease(&self, id: impl Hash, to: f32) -> f32 {
        let id = key(id);
        self.at(id, id, (to, 0.0), f32::MAX).0
    }

    pub fn step(&self, dt: f32) {
        if !self.moving.get() {
            return;
        }
        let mut moving = false;
        for s in self.spots.borrow_mut().values_mut() {
            for (i, speed) in [GLIDE, GLIDE, APPEAR].into_iter().enumerate() {
                toward(&mut s.now[i], s.to[i], speed, dt);
            }
            moving |= s.now != s.to;
        }
        self.moving.set(moving);
    }
}

/// Доля, которая приходит рывками (загрузка меряется раз в 0,5–2 с), а на экране растёт ровно: до новой цифры едет
/// столько же, сколько её ждали.
#[derive(Clone, Copy)]
pub struct Glide {
    pub at: f32,
    to: f32,
    since: f32,
    every: f32,
    speed: f32,
}

impl Default for Glide {
    fn default() -> Self {
        Self {
            at: 0.0,
            to: 0.0,
            since: 0.0,
            every: 0.6,
            speed: 0.0,
        }
    }
}

impl Glide {
    pub fn step(&mut self, to: f32, dt: f32) {
        self.since += dt;
        if to != self.to {
            self.every += (self.since.clamp(0.1, 3.0) - self.every) * 0.5;
            (self.to, self.since) = (to, 0.0);
            // чуть с запасом: новая цифра застанет в пути, а не на месте
            self.speed = (to - self.at).abs() / (self.every * 1.15);
            if to >= 1.0 {
                self.speed = self.speed.max((to - self.at) / 0.3); // готово — не тянем
            }
        }
        let left = self.to - self.at;
        self.at += left.clamp(-self.speed * dt, self.speed * dt);
        if left.abs() < 1e-4 {
            self.at = self.to;
        }
    }

    pub fn moving(&self, to: f32) -> bool {
        self.at != to
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn кольцо_растёт_ровно() {
        for every in [0.5f32, 1.0, 2.0] {
            let (mut g, mut t, mut steps) = (super::Glide::default(), 0.0f32, Vec::new());
            while t < 20.0 * every {
                let was = g.at;
                // цифра меняется рывком, на 2 % за раз
                g.step((t / every).floor() * 0.02, 1.0 / 60.0);
                if t > 6.0 * every {
                    steps.push(g.at - was);
                }
                t += 1.0 / 60.0;
            }
            let mean = steps.iter().sum::<f32>() / steps.len() as f32;
            let still = steps.iter().filter(|s| **s < mean * 0.3).count();
            let worst = steps.iter().fold(0.0f32, |a, b| a.max(*b));
            assert_eq!(still, 0, "раз в {every} с: кольцо замирает");
            assert!(worst < mean * 1.6, "раз в {every} с: рывок {worst} при среднем {mean}");
        }
        let mut g = super::Glide::default();
        (0..30).for_each(|_| g.step(1.0, 1.0 / 60.0));
        assert!(!g.moving(1.0), "готовая загрузка не замкнула кольцо");
    }

    use super::*;

    #[test]
    fn строки_съезжаются_а_новые_проявляются() {
        LIVE.set(true);
        let f = Flow::default();
        let draw = |ids: &[u64]| -> Vec<(f32, f32, f32)> {
            f.frame();
            ids.iter().enumerate().map(|(i, id)| f.at(1, *id, (0.0, i as f32 * 50.0), 130.0)).collect()
        };
        // первый показ — сразу на местах, кадры подряд не нужны
        assert!(draw(&[1, 2, 3, 4, 5]).iter().enumerate().all(|(i, s)| *s == (0.0, i as f32 * 50.0, 1.0)));
        assert!(!f.moving());
        // первую убрали: вторая ещё на старом месте и едет вверх
        assert_eq!(draw(&[2, 3, 4, 5])[0], (0.0, 50.0, 1.0));
        assert!(f.moving());
        f.step(0.05);
        let y = draw(&[2, 3, 4, 5])[0].1;
        assert!(y > 0.0 && y < 50.0);
        (0..60).for_each(|_| f.step(1.0 / 60.0));
        assert!(!f.moving() && draw(&[2, 3, 4, 5])[0] == (0.0, 0.0, 1.0));
        // новая и прыгнувшая издалека не летят через список
        let s = draw(&[9, 5, 2, 3, 4]);
        assert!(s[0] == (0.0, 0.0, 0.0) && s[1] == (0.0, 50.0, 0.0) || s[1].1 == 150.0);
        // двойники не толкают друг друга
        (0..60).for_each(|_| f.step(1.0 / 60.0));
        draw(&[7, 7]);
        (0..60).for_each(|_| f.step(1.0 / 60.0));
        assert_eq!(draw(&[7, 7])[1], (0.0, 50.0, 1.0));
        assert!(!f.moving());
        // список пропал с экрана и вернулся — снова сразу на местах
        draw(&[]);
        assert!(draw(&[1, 2]).iter().all(|s| s.2 == 1.0) && !f.moving());
        LIVE.set(false);
    }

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
