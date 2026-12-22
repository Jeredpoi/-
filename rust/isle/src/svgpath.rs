//! Разбор SVG-путей (`d`) в геометрию Direct2D. Иконки C#-версии заданы такими путями в сетке 24×24,
//! поэтому переносятся строка в строку. Поддержаны M L H V C S Q T A Z (абсолютные и относительные).

use crate::gfx::pt;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::core::Result;

/// Команда пути в абсолютных координатах.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Quad(f32, f32, f32, f32),
    Arc {
        rx: f32,
        ry: f32,
        rot: f32,
        large: bool,
        sweep: bool,
        x: f32,
        y: f32,
    },
    Close,
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }
    fn cmd(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }
    fn has_num(&mut self) -> bool {
        self.skip();
        matches!(self.s.get(self.i), Some(c) if c.is_ascii_digit() || *c == b'-' || *c == b'+' || *c == b'.')
    }
    fn num(&mut self) -> Option<f32> {
        self.skip();
        let start = self.i;
        let mut dot = false;
        let mut exp = false;
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while let Some(&c) = self.s.get(self.i) {
            if c.is_ascii_digit() {
                self.i += 1;
            } else if c == b'.' && !dot && !exp {
                dot = true;
                self.i += 1;
            } else if (c == b'e' || c == b'E') && !exp {
                exp = true;
                self.i += 1;
                if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }
    /// Флаг дуги — одна цифра, может стоять вплотную к следующему числу («01»).
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }
}

/// Разобрать путь. Ошибка в середине — возвращается то, что успели разобрать.
pub fn parse(d: &str) -> Vec<Seg> {
    let mut lx = Lexer { s: d.as_bytes(), i: 0 };
    let mut out = Vec::new();
    let (mut cx, mut cy) = (0f32, 0f32); // текущая точка
    let (mut sx, mut sy) = (0f32, 0f32); // начало фигуры
    let mut last_ctrl: Option<(f32, f32, u8)> = None; // для S/T: последняя управляющая точка
    let mut cmd = 0u8;
    loop {
        if let Some(c) = lx.cmd() {
            cmd = c;
        } else if !lx.has_num() || cmd == 0 {
            break;
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
        let up = cmd.to_ascii_uppercase();
        let ok = (|| -> Option<()> {
            match up {
                b'M' => {
                    let (x, y) = (lx.num()? + ox, lx.num()? + oy);
                    out.push(Seg::Move(x, y));
                    (cx, cy, sx, sy) = (x, y, x, y);
                    // числа после M — неявные L
                    cmd = if rel { b'l' } else { b'L' };
                    last_ctrl = None;
                }
                b'L' => {
                    let (x, y) = (lx.num()? + ox, lx.num()? + oy);
                    out.push(Seg::Line(x, y));
                    (cx, cy) = (x, y);
                    last_ctrl = None;
                }
                b'H' => {
                    let x = lx.num()? + ox;
                    out.push(Seg::Line(x, cy));
                    cx = x;
                    last_ctrl = None;
                }
                b'V' => {
                    let y = lx.num()? + oy;
                    out.push(Seg::Line(cx, y));
                    cy = y;
                    last_ctrl = None;
                }
                b'C' | b'S' => {
                    let (x1, y1) = if up == b'C' {
                        (lx.num()? + ox, lx.num()? + oy)
                    } else {
                        match last_ctrl {
                            Some((px, py, b'C')) => (2.0 * cx - px, 2.0 * cy - py),
                            _ => (cx, cy),
                        }
                    };
                    let (x2, y2, x, y) = (lx.num()? + ox, lx.num()? + oy, lx.num()? + ox, lx.num()? + oy);
                    out.push(Seg::Cubic(x1, y1, x2, y2, x, y));
                    last_ctrl = Some((x2, y2, b'C'));
                    (cx, cy) = (x, y);
                }
                b'Q' | b'T' => {
                    let (x1, y1) = if up == b'Q' {
                        (lx.num()? + ox, lx.num()? + oy)
                    } else {
                        match last_ctrl {
                            Some((px, py, b'Q')) => (2.0 * cx - px, 2.0 * cy - py),
                            _ => (cx, cy),
                        }
                    };
                    let (x, y) = (lx.num()? + ox, lx.num()? + oy);
                    out.push(Seg::Quad(x1, y1, x, y));
                    last_ctrl = Some((x1, y1, b'Q'));
                    (cx, cy) = (x, y);
                }
                b'A' => {
                    let (rx, ry, rot) = (lx.num()?, lx.num()?, lx.num()?);
                    let (large, sweep) = (lx.flag()?, lx.flag()?);
                    let (x, y) = (lx.num()? + ox, lx.num()? + oy);
                    out.push(Seg::Arc {
                        rx: rx.abs(),
                        ry: ry.abs(),
                        rot,
                        large,
                        sweep,
                        x,
                        y,
                    });
                    (cx, cy) = (x, y);
                    last_ctrl = None;
                }
                b'Z' => {
                    out.push(Seg::Close);
                    (cx, cy) = (sx, sy);
                    last_ctrl = None;
                    // после Z числа без команды не допускаются
                    cmd = 0;
                }
                _ => return None,
            }
            Some(())
        })();
        if ok.is_none() {
            break;
        }
    }
    out
}

/// Геометрия Direct2D из пути. `scale` — множитель (24 → нужный размер), `(dx, dy)` — сдвиг.
/// `filled` — фигуры заливаются (для обводки иконок — нет).
pub fn geometry(factory: &ID2D1Factory1, segs: &[Seg], scale: f32, dx: f32, dy: f32, filled: bool) -> Result<ID2D1PathGeometry> {
    let p = |x: f32, y: f32| pt(x * scale + dx, y * scale + dy);
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let begin = if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
        let mut open = false;
        let mut cur = (0f32, 0f32);
        for s in segs {
            // путь без M или продолжение после Z — фигура начинается с текущей точки
            if !open && !matches!(s, Seg::Move(..) | Seg::Close) {
                sink.BeginFigure(p(cur.0, cur.1), begin);
                open = true;
            }
            match *s {
                Seg::Move(x, y) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(p(x, y), begin);
                    open = true;
                    cur = (x, y);
                }
                Seg::Line(x, y) => {
                    sink.AddLine(p(x, y));
                    cur = (x, y);
                }
                Seg::Cubic(x1, y1, x2, y2, x, y) => {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: p(x1, y1),
                        point2: p(x2, y2),
                        point3: p(x, y),
                    });
                    cur = (x, y);
                }
                Seg::Quad(x1, y1, x, y) => {
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: p(x1, y1),
                        point2: p(x, y),
                    });
                    cur = (x, y);
                }
                Seg::Arc {
                    rx,
                    ry,
                    rot,
                    large,
                    sweep,
                    x,
                    y,
                } => {
                    // параметры дуги у SVG и Direct2D совпадают: конец, радиусы, поворот, «большая», направление
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: p(x, y),
                        size: D2D_SIZE_F {
                            width: rx * scale,
                            height: ry * scale,
                        },
                        rotationAngle: rot,
                        sweepDirection: if sweep {
                            D2D1_SWEEP_DIRECTION_CLOCKWISE
                        } else {
                            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                        },
                        arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    });
                    cur = (x, y);
                }
                Seg::Close => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    open = false;
                }
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(path.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn домик() {
        let s = parse("M4 10.5L12 4l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z");
        assert_eq!(s[0], Seg::Move(4.0, 10.5));
        assert_eq!(s[1], Seg::Line(12.0, 4.0));
        assert_eq!(s[2], Seg::Line(20.0, 10.5)); // относительная l от (12,4)
        assert_eq!(s[3], Seg::Line(20.0, 19.0));
        assert_eq!(
            s[4],
            Seg::Arc {
                rx: 1.0,
                ry: 1.0,
                rot: 0.0,
                large: false,
                sweep: true,
                x: 19.0,
                y: 20.0
            }
        );
        assert_eq!(*s.last().unwrap(), Seg::Close);
    }

    #[test]
    fn слитные_числа_и_точки() {
        // «.5.5» — два числа, «1-1» — два числа, «h.01» — короткая черта-точка
        let s = parse("M8.5 11.2h.01M1 1l.5.5 1-1");
        assert_eq!(s[1], Seg::Line(8.51, 11.2));
        assert_eq!(s[3], Seg::Line(1.5, 1.5));
        assert_eq!(s[4], Seg::Line(2.5, 0.5));
    }

    #[test]
    fn сжатые_флаги_дуги() {
        let s = parse("M0 0a2 2 0 01 2 2");
        assert_eq!(
            s[1],
            Seg::Arc {
                rx: 2.0,
                ry: 2.0,
                rot: 0.0,
                large: false,
                sweep: true,
                x: 2.0,
                y: 2.0
            }
        );
    }
}
