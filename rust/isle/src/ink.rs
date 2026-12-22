//! Список фигур: персонаж рисует сюда, а показывает их кто угодно — Direct2D в острове или SVG на листе для проверки.
//! Только std: рисунок можно смотреть на любой системе.

/// Матрица 3×2: x' = a·x + c·y + e, y' = b·x + d·y + f.
pub type M = [f32; 6];
#[cfg(test)]
pub const UNIT: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Сначала `b`, потом `a`.
pub fn mul(a: M, b: M) -> M {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

pub fn shift(x: f32, y: f32) -> M {
    [1.0, 0.0, 0.0, 1.0, x, y]
}

/// Масштаб вокруг точки.
pub fn scale(sx: f32, sy: f32, cx: f32, cy: f32) -> M {
    [sx, 0.0, 0.0, sy, cx - cx * sx, cy - cy * sy]
}

/// Поворот в градусах вокруг точки, по часовой.
pub fn turn(deg: f32, cx: f32, cy: f32) -> M {
    let (s, c) = deg.to_radians().sin_cos();
    [c, s, -s, c, cx - cx * c + cy * s, cy - cx * s - cy * c]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// x, y, ширина, высота, скругление
    Rect(f32, f32, f32, f32, f32),
    /// центр и полуоси
    Ellipse(f32, f32, f32, f32),
    /// окружность линией: центр, радиус, толщина
    Ring(f32, f32, f32, f32),
    /// отрезок и толщина
    Line(f32, f32, f32, f32, f32),
    Quad([(f32, f32); 4]),
}

#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub m: M,
    pub form: Form,
    /// 0xRRGGBB
    pub rgb: u32,
    pub a: f32,
}

pub struct Ink {
    pub shapes: Vec<Shape>,
    m: M,
    a: f32,
}

impl Ink {
    pub fn new(m: M) -> Self {
        Self {
            shapes: Vec::with_capacity(160),
            m,
            a: 1.0,
        }
    }

    pub fn put(&mut self, rgb: u32, a: f32, form: Form) {
        let a = self.a * a.clamp(0.0, 1.0);
        if a > 0.004 {
            self.shapes.push(Shape { m: self.m, form, rgb, a });
        }
    }

    pub fn rect(&mut self, c: u32, x: f32, y: f32, w: f32, h: f32) {
        if w > 0.0 && h > 0.0 {
            self.put(c, 1.0, Form::Rect(x, y, w, h, 0.0));
        }
    }

    pub fn round(&mut self, c: u32, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.put(c, 1.0, Form::Rect(x, y, w, h, r));
    }

    pub fn oval(&mut self, c: u32, x: f32, y: f32, rx: f32, ry: f32) {
        self.put(c, 1.0, Form::Ellipse(x, y, rx, ry));
    }

    pub fn dot(&mut self, c: u32, x: f32, y: f32, r: f32) {
        self.oval(c, x, y, r, r);
    }

    pub fn ring(&mut self, c: u32, x: f32, y: f32, r: f32, w: f32) {
        self.put(c, 1.0, Form::Ring(x, y, r, w));
    }

    pub fn line(&mut self, c: u32, from: (f32, f32), to: (f32, f32), w: f32) {
        self.put(c, 1.0, Form::Line(from.0, from.1, to.0, to.1, w));
    }

    pub fn quad(&mut self, c: u32, p: [(f32, f32); 4]) {
        self.put(c, 1.0, Form::Quad(p));
    }

    /// Рисовать `f` прозрачнее.
    pub fn dim(&mut self, a: f32, f: impl FnOnce(&mut Self)) {
        let old = self.a;
        self.a *= a.clamp(0.0, 1.0);
        if self.a > 0.004 {
            f(self);
        }
        self.a = old;
    }

    /// Рисовать `f` через матрицу `m`.
    pub fn with(&mut self, m: M, f: impl FnOnce(&mut Self)) {
        let old = self.m;
        self.m = mul(old, m);
        f(self);
        self.m = old;
    }

    /// Пиксельный узор: любой знак, кроме точки, — клетка `s`×`s`. Соседние клетки ряда сливаются, чтобы не было швов.
    pub fn sprite(&mut self, c: u32, rows: &[&str], x: f32, y: f32, s: f32) {
        for (j, row) in rows.iter().enumerate() {
            let mut from = None;
            for (i, ch) in row.bytes().chain(*b".").enumerate() {
                match (from, ch != b'.') {
                    (None, true) => from = Some(i),
                    (Some(i0), false) => {
                        self.rect(c, x + i0 as f32 * s, y + j as f32 * s, (i - i0) as f32 * s, s * 1.02);
                        from = None;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn матрицы() {
        let at = |m: M, x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let close = |a: (f32, f32), b: (f32, f32)| assert!((a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4, "{a:?} {b:?}");
        close(at(turn(90.0, 1.0, 1.0), 2.0, 1.0), (1.0, 2.0)); // по часовой: справа — вниз
        close(at(scale(2.0, 3.0, 1.0, 1.0), 2.0, 2.0), (3.0, 4.0));
        close(at(mul(shift(5.0, 0.0), scale(2.0, 2.0, 0.0, 0.0)), 1.0, 1.0), (7.0, 2.0));
    }

    #[test]
    fn узор_сливает_клетки_ряда() {
        let mut i = Ink::new(UNIT);
        i.sprite(0, &["xx.x", "...."], 0.0, 0.0, 1.0);
        assert_eq!(i.shapes.len(), 2);
    }
}
