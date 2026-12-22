//! Пометки прямо на месте снимка — как `CaptureOverlay.Markup` в C#: мозаика, рамка, стрелка, карандаш, маркер, текст,
//! пять цветов, отмена, точки по краям для растягивания области. Всё в пикселях экрана от угла слоя, поэтому при смене
//! области пометки остаются на своих местах. Рисование не знает, куда рисует: на экран или в итоговую картинку.

use std::time::Instant;

use crate::capture::R;
use crate::gfx::pt;
use crate::motion;
use crate::shots::Shot;
use crate::svgpath;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};
use windows_numerics::Matrix3x2;

pub type P = (f32, f32);

pub fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

pub fn rgb(v: u32, a: f32) -> D2D1_COLOR_F {
    let c = crate::theme::hex(v, a);
    color(c.0, c.1, c.2, c.3)
}

/// Чем и куда рисовать: экран слоя или картинка в памяти.
pub struct Canvas {
    pub factory: ID2D1Factory1,
    pub rt: ID2D1RenderTarget,
    pub brush: ID2D1SolidColorBrush,
    pub dw: IDWriteFactory,
    pub scale: f32,
    pub fmt: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    ink: IDWriteTextFormat,
    round: ID2D1StrokeStyle1,
    flat: ID2D1StrokeStyle1,
}

impl Canvas {
    pub fn new(factory: &ID2D1Factory1, rt: ID2D1RenderTarget, scale: f32) -> Result<Self> {
        unsafe {
            rt.SetDpi(96.0, 96.0);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tf = |size: f32| {
                dw.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!("ru-ru"),
                )
            };
            let (fmt, small, ink) = (tf(13.0)?, tf(12.0)?, tf(18.0)?);
            let style = |cap| {
                factory.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: cap,
                        endCap: cap,
                        dashCap: cap,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 10.0,
                        ..Default::default()
                    },
                    None,
                )
            };
            Ok(Self {
                brush: rt.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 1.0), None)?,
                round: style(D2D1_CAP_STYLE_ROUND)?,
                flat: style(D2D1_CAP_STYLE_FLAT)?,
                factory: factory.clone(),
                rt,
                dw,
                scale,
                fmt,
                small,
                ink,
            })
        }
    }

    pub fn bitmap(&self, w: u32, h: u32, bgra: &[u8]) -> Result<ID2D1Bitmap> {
        let bp = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe { self.rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr().cast()), w * 4, &bp) }
    }

    pub fn ink(&self, c: D2D1_COLOR_F) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c) };
        &self.brush
    }

    pub fn fill(&self, r: D2D_RECT_F, c: D2D1_COLOR_F) {
        unsafe { self.rt.FillRectangle(&r, self.ink(c)) };
    }

    /// Рамка внутрь прямоугольника.
    pub fn frame(&self, r: D2D_RECT_F, c: D2D1_COLOR_F, width: f32) {
        unsafe { self.rt.DrawRectangle(&grow(r, -width / 2.0), self.ink(c), width, None) };
    }

    pub fn round(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        unsafe { self.rt.FillRoundedRectangle(&rounded(r, radius), self.ink(c)) };
    }

    fn round_frame(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F, width: f32) {
        unsafe { self.rt.DrawRoundedRectangle(&rounded(r, radius), self.ink(c), width, None) };
    }

    fn circle(&self, x: f32, y: f32, r: f32, c: D2D1_COLOR_F, width: Option<f32>) {
        let e = D2D1_ELLIPSE {
            point: pt(x, y),
            radiusX: r,
            radiusY: r,
        };
        unsafe {
            match width {
                Some(w) => self.rt.DrawEllipse(&e, self.ink(c), w, None),
                None => self.rt.FillEllipse(&e, self.ink(c)),
            }
        }
    }

    /// Разложенная надпись и её размер.
    pub fn measure(&self, s: &str, fmt: &IDWriteTextFormat) -> Option<(IDWriteTextLayout, f32, f32)> {
        let s: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let lay = self.dw.CreateTextLayout(&s, fmt, 8000.0, 400.0).ok()?;
            let mut m = DWRITE_TEXT_METRICS::default();
            lay.GetMetrics(&mut m).ok()?;
            Some((lay, m.widthIncludingTrailingWhitespace, m.height))
        }
    }

    pub fn layout(&self, x: f32, y: f32, l: &IDWriteTextLayout, c: D2D1_COLOR_F) {
        unsafe { self.rt.DrawTextLayout(pt(x, y), l, self.ink(c), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) };
    }

    /// Плашка с текстом; (x, y) — левый верхний угол, вернёт размер плашки.
    pub fn pill(&self, text: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, bg: D2D1_COLOR_F) -> (f32, f32) {
        let s = self.scale;
        let Some((lay, tw, th)) = self.measure(text, fmt) else {
            return (0.0, 0.0);
        };
        let (pw, ph) = (tw + 20.0 * s, th + 10.0 * s);
        self.round(rect(x, y, pw, ph), ph / 2.0, bg);
        self.layout(x + 10.0 * s, y + 5.0 * s, &lay, color(1.0, 1.0, 1.0, bg.a.max(0.0)));
        (pw, ph)
    }

    fn transform(&self) -> Matrix3x2 {
        let mut m = Matrix3x2::default();
        unsafe { self.rt.GetTransform(&mut m) };
        m
    }

    /// Рисовать со сдвигом и масштабом поверх текущего.
    fn with(&self, m: Matrix3x2, draw: impl FnOnce()) {
        let old = self.transform();
        unsafe { self.rt.SetTransform(&(m * old)) };
        draw();
        unsafe { self.rt.SetTransform(&old) };
    }

    fn icon(&self, geo: &ID2D1PathGeometry, (cx, cy): P, size: f32, c: D2D1_COLOR_F) {
        let k = size / 24.0;
        let m = Matrix3x2 {
            m11: k,
            m12: 0.0,
            m21: 0.0,
            m22: k,
            m31: cx - size / 2.0,
            m32: cy - size / 2.0,
        };
        self.with(m, || unsafe {
            self.rt.DrawGeometry(geo, self.ink(c), 1.75 * self.scale / k, &self.round);
        });
    }

    fn line(&self, geo: &ID2D1PathGeometry1, c: D2D1_COLOR_F, width: f32, flat: bool) {
        unsafe { self.rt.DrawGeometry(geo, self.ink(c), width, if flat { &self.flat } else { &self.round }) };
    }
}

pub fn rect(l: f32, t: f32, w: f32, h: f32) -> D2D_RECT_F {
    crate::gfx::rect(l, t, l + w, t + h)
}

fn grow(r: D2D_RECT_F, d: f32) -> D2D_RECT_F {
    crate::gfx::rect(r.left - d, r.top - d, r.right + d, r.bottom + d)
}

fn rounded(rect: D2D_RECT_F, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect, radiusX: r, radiusY: r }
}

fn inside(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Mosaic,
    Rect,
    Arrow,
    Pen,
    Marker,
    Text,
}

/// Инструменты по порядку кнопок: подсказка и значок — как в C#.
const TOOLS: [(Mark, &str, &str); 6] = [
    (
        Mark::Mosaic,
        "Мозаика — скрыть текст",
        "M4 4h16v16H4zM4 9.33h16M4 14.67h16M9.33 4v16M14.67 4v16",
    ),
    (
        Mark::Rect,
        "Рамка",
        "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v10a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 17V7A1.5 1.5 0 0 1 5 5.5z",
    ),
    (Mark::Arrow, "Стрелка", "M5 19L19 5M10 5h9v9"),
    (Mark::Pen, "Карандаш", "M4 20l4.5-1 10-10a2.1 2.1 0 0 0-3-3l-10 10zM14 7l3 3"),
    (Mark::Marker, "Маркер", "M15 4.5l4.5 4.5-9 9H6v-4.5zM4 20.5h16"),
    (Mark::Text, "Текст", "M5 6.5V5h14v1.5M12 5v14M9.5 19h5"),
];
const UNDO: &str = "M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11";
const CROSS: &str = "M6 6l12 12M18 6L6 18";
const COLORS: [u32; 5] = [0xFF4D4D, 0xFFE04D, 0x4ADE80, 0x5AA9FF, 0xECECF1];
const FG: u32 = 0xECECF1;

/// Толщина линий и маркера, DIP.
const INK: f32 = 3.0;
const MARKER: f32 = 14.0;
/// Меньше этого область не сжать, пикселей.
const MIN_AREA: i32 = 16;
/// Точки по краям: 0 ↖, 1 ↑, 2 ↗, 3 →, 4 ↘, 5 ↓, 6 ↙, 7 ← (доли ширины и высоты в половинах).
const HANDLES: [(i32, i32); 8] = [(0, 0), (1, 0), (2, 0), (2, 1), (2, 2), (1, 2), (0, 2), (0, 1)];

/// Мозаика: по одному цвету на квадрат, квадраты растягиваются без сглаживания.
#[derive(Clone)]
pub struct Tiles {
    r: R,
    /// угол первого квадрата и сторона
    x: i32,
    y: i32,
    block: i32,
    w: u32,
    h: u32,
    bgra: Vec<u8>,
}

/// Сторона квадрата по размеру рамки: ступеньками, чтобы сетка не дрожала, пока рамку тянут.
fn block_for(w: i32, h: i32) -> i32 {
    let want = (w.min(h) as f32 / 10.0).round() as i32;
    [24, 20, 16, 12, 8].into_iter().find(|b| *b <= want).unwrap_or(6)
}

/// Квадраты для рамки `r`; сетка привязана к точке (ax, ay), где начали тянуть.
fn tiles(shot: &Shot, r: R, (ax, ay): (i32, i32)) -> Tiles {
    let b = block_for(r.w(), r.h());
    let first = |v: i32, a: i32| a + (v - a).div_euclid(b) * b;
    let (x, y) = (first(r.l, ax), first(r.t, ay));
    let count = |to: i32, from: i32| ((to - from + b - 1) / b).max(1);
    let (w, h) = (count(r.r, x), count(r.b, y));
    // крупные квадраты усредняем по каждой второй точке — на глаз то же, а вчетверо быстрее
    let step = if b >= 12 { 2 } else { 1 };
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for cy in 0..h {
        for cx in 0..w {
            let (x0, y0) = ((x + cx * b).max(r.l), (y + cy * b).max(r.t));
            let (x1, y1) = ((x + (cx + 1) * b).min(r.r), (y + (cy + 1) * b).min(r.b));
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for py in (y0..y1).step_by(step) {
                for px in (x0..x1).step_by(step) {
                    let i = ((py as u32 * shot.w + px as u32) * 4) as usize;
                    for (s, v) in sum.iter_mut().zip(&shot.bgra[i..i + 3]) {
                        *s += *v as u32;
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            bgra.extend([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
        }
    }
    Tiles {
        r,
        x,
        y,
        block: b,
        w: w as u32,
        h: h as u32,
        bgra,
    }
}

enum Item {
    Mosaic(Tiles),
    Rect(P, P, u32),
    Arrow(P, P, u32),
    /// карандаш или маркер; у законченной линии контур уже собран
    Line {
        pts: Vec<P>,
        color: u32,
        marker: bool,
        geo: Option<ID2D1PathGeometry1>,
    },
    Text(P, String, u32),
}

/// Плавная линия через точки: серединами отрезков, без изломов.
fn curve(f: &ID2D1Factory1, pts: &[P]) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let path = f.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(pt(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
        for p in pts.windows(2).skip(1) {
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: pt(p[0].0, p[0].1),
                point2: pt((p[0].0 + p[1].0) / 2.0, (p[0].1 + p[1].1) / 2.0),
            });
        }
        if let Some(l) = pts.last() {
            sink.AddLine(pt(l.0, l.1));
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(path)
    }
}

impl Item {
    fn draw(&self, c: &Canvas) {
        let ink = INK * c.scale;
        match self {
            Item::Mosaic(t) => unsafe {
                let Ok(b) = c.bitmap(t.w, t.h, &t.bgra) else {
                    // скрытое нельзя показать, даже если картинка не создалась
                    return c.fill(t.r.f(), rgb(0x202026, 1.0));
                };
                let dst = rect(t.x as f32, t.y as f32, t.w as f32 * t.block as f32, t.h as f32 * t.block as f32);
                c.rt.PushAxisAlignedClip(&t.r.f(), D2D1_ANTIALIAS_MODE_ALIASED);
                c.rt.DrawBitmap(&b, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
                c.rt.PopAxisAlignedClip();
            },
            Item::Rect(a, b, col) => {
                let r = crate::gfx::rect(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
                c.round_frame(r, 4.0 * c.scale, rgb(*col, 1.0), ink);
            }
            Item::Arrow(a, b, col) => {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = dx.hypot(dy);
                if len < 1.0 {
                    return;
                }
                let (dx, dy) = (dx / len, dy / len);
                let head = (ink * 4.5).min(len);
                let base = (b.0 - dx * head, b.1 - dy * head);
                let wing = head * 0.55;
                let geo = || -> Result<ID2D1PathGeometry1> {
                    unsafe {
                        let path = c.factory.CreatePathGeometry()?;
                        let s = path.Open()?;
                        s.BeginFigure(pt(b.0, b.1), D2D1_FIGURE_BEGIN_FILLED);
                        s.AddLine(pt(base.0 - dy * wing, base.1 + dx * wing));
                        s.AddLine(pt(base.0 + dy * wing, base.1 - dx * wing));
                        s.EndFigure(D2D1_FIGURE_END_CLOSED);
                        s.Close()?;
                        Ok(path)
                    }
                };
                unsafe { c.rt.DrawLine(pt(a.0, a.1), pt(base.0, base.1), c.ink(rgb(*col, 1.0)), ink, &c.round) };
                if let Ok(g) = geo() {
                    unsafe { c.rt.FillGeometry(&g, c.ink(rgb(*col, 1.0)), None) };
                    c.line(&g, rgb(*col, 1.0), ink * 0.6, false);
                }
            }
            Item::Line { pts, color, marker, geo } => {
                if pts.len() < 2 {
                    return;
                }
                let Some(g) = geo.clone().or_else(|| curve(&c.factory, pts).ok()) else {
                    return;
                };
                let (a, w) = if *marker { (150.0 / 255.0, MARKER * c.scale) } else { (1.0, ink) };
                c.line(&g, rgb(*color, a), w, *marker);
            }
            Item::Text(at, s, col) => {
                if let Some((lay, tw, th)) = c.measure(s, &c.ink) {
                    let s = c.scale;
                    // тёмная подложка: читается на любом фоне
                    c.round(rect(at.0, at.1, tw + 10.0 * s, th + 3.0 * s), 4.0 * s, color(0.0, 0.0, 0.0, 140.0 / 255.0));
                    c.layout(at.0 + 5.0 * s, at.1 + s, &lay, rgb(*col, 1.0));
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Btn {
    Tool(usize),
    Color(usize),
    Undo,
    /// записать область на видео
    Video,
    Cancel,
    Save,
}

/// Что слою делать после события.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Do {
    Nothing,
    /// тянем: захватить мышь
    Grab,
    Cancel,
    Save,
    /// вместо снимка — запись этой области
    Video,
}

/// Что сейчас тянут мышью.
enum Drag {
    None,
    /// рисуют `live`
    Ink,
    /// растягивают область: точка, где взяли, прежняя область
    Handle(usize, (i32, i32), R),
    /// нажали кнопку панели
    Press(Btn),
}

pub struct Markup {
    pub area: R,
    /// готовая картинка, а не экран: записывать видео нечего
    pub still: bool,
    full: R,
    /// монитор, на котором область: панель не уходит на соседний
    mon: R,
    tool: usize,
    color: usize,
    items: Vec<Item>,
    live: Option<Item>,
    from: P,
    drag: Drag,
    /// набираемая надпись
    text: Option<(P, Vec<u16>)>,
    hover: Option<Btn>,
    hover_at: Instant,
    since: Instant,
    icons: Vec<ID2D1PathGeometry>,
    scale: f32,
    save_w: f32,
}

impl Markup {
    pub fn new(c: &Canvas, area: R, full: R, mon: R) -> Result<Self> {
        let icons = TOOLS
            .iter()
            .map(|t| t.2)
            .chain([UNDO, CROSS, crate::homeacts::RECORD])
            .map(|d| svgpath::geometry(&c.factory, &svgpath::parse(d), 1.0, 0.0, 0.0, false))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            area,
            still: false,
            full,
            mon,
            tool: 0,
            color: 0,
            items: Vec::new(),
            live: None,
            from: (0.0, 0.0),
            drag: Drag::None,
            text: None,
            hover: None,
            hover_at: Instant::now(),
            since: Instant::now(),
            icons,
            scale: c.scale,
            save_w: c.measure("Сохранить", &c.fmt).map_or(70.0 * c.scale, |m| m.1) + 32.0 * c.scale,
        })
    }

    /// Панель и её кнопки. Место — под областью, не влезает — над ней, иначе внутри у нижнего края.
    fn bar(&self) -> (D2D_RECT_F, Vec<(Btn, D2D_RECT_F)>) {
        let s = self.scale;
        let mut out = Vec::new();
        let mut x = 8.0 * s;
        let mut put = |b, w: f32, h: f32, gap: f32| {
            out.push((b, rect(x + gap * s, 6.0 * s + (34.0 - h) / 2.0 * s, w, h * s)));
            x += w + gap * 2.0 * s;
        };
        for i in 0..TOOLS.len() {
            put(Btn::Tool(i), 36.0 * s, 34.0, 1.0);
        }
        // между группами — просвет под чёрточку
        let gap = 13.0 * s;
        let mut shift = vec![0.0; TOOLS.len()];
        for i in 0..COLORS.len() {
            put(Btn::Color(i), 24.0 * s, 24.0, 2.0);
            shift.push(gap);
        }
        for b in [Btn::Undo, Btn::Video, Btn::Cancel] {
            if b == Btn::Video && self.still {
                continue;
            }
            put(b, 36.0 * s, 34.0, 1.0);
            shift.push(gap * 2.0);
        }
        put(Btn::Save, self.save_w, 34.0, 3.0);
        shift.push(gap * 2.0);
        let (w, h) = (x + gap * 2.0 + 3.0 * s, 46.0 * s);
        let (a, m) = (self.area.f(), self.mon.f());
        let mut top = a.bottom + 14.0 * s;
        if top + h > m.bottom - 8.0 * s {
            top = a.top - 14.0 * s - h;
        }
        if top < m.top + 8.0 * s {
            top = a.bottom.min(m.bottom) - h - 12.0 * s;
        }
        let lo = m.left + 8.0 * s;
        let left = ((a.left + a.right - w) / 2.0).clamp(lo, (m.right - w - 8.0 * s).max(lo));
        let (left, top) = (left.round(), top.round());
        for ((_, r), d) in out.iter_mut().zip(shift) {
            *r = crate::gfx::rect(r.left + left + d, r.top + top, r.right + left + d, r.bottom + top);
        }
        (rect(left, top, w, h), out)
    }

    fn handle_at(&self, i: usize) -> P {
        let (fx, fy) = HANDLES[i];
        let mid = |a: i32, b: i32, f: i32| a as f32 + (b - a) as f32 * f as f32 / 2.0;
        (mid(self.area.l, self.area.r, fx), mid(self.area.t, self.area.b, fy))
    }

    fn handle(&self, x: f32, y: f32) -> Option<usize> {
        let d = 9.0 * self.scale;
        // углы важнее середин сторон: у маленькой области точки близко
        [0, 2, 4, 6, 1, 3, 5, 7].into_iter().find(|&i| {
            let h = self.handle_at(i);
            (h.0 - x).abs() <= d && (h.1 - y).abs() <= d
        })
    }

    /// Курсор мыши над этим местом.
    pub fn cursor(&self, (x, y): (i32, i32)) -> PCWSTR {
        const SIZE: [PCWSTR; 4] = [IDC_SIZENWSE, IDC_SIZENS, IDC_SIZENESW, IDC_SIZEWE];
        if let Drag::Handle(i, ..) = self.drag {
            return SIZE[i % 4];
        }
        if matches!(self.drag, Drag::Ink) {
            return IDC_CROSS;
        }
        let (bar, btns) = self.bar();
        let (fx, fy) = (x as f32, y as f32);
        if inside(&bar, fx, fy) {
            return if btns.iter().any(|b| inside(&b.1, fx, fy)) { IDC_HAND } else { IDC_ARROW };
        }
        if let Some(i) = self.handle(fx, fy) {
            return SIZE[i % 4];
        }
        match self.area.contains(x, y) {
            true if TOOLS[self.tool].0 == Mark::Text => IDC_IBEAM,
            true => IDC_CROSS,
            false => IDC_ARROW,
        }
    }

    pub fn down(&mut self, shot: &Shot, (x, y): (i32, i32)) -> Do {
        let (fx, fy) = (x as f32, y as f32);
        let (bar, btns) = self.bar();
        if inside(&bar, fx, fy) {
            let Some((b, _)) = btns.iter().find(|b| inside(&b.1, fx, fy)) else {
                return Do::Nothing;
            };
            self.drag = Drag::Press(*b);
            return Do::Grab;
        }
        // клик мимо надписи её заканчивает
        if self.text.is_some() {
            self.commit_text();
            return Do::Nothing;
        }
        if let Some(i) = self.handle(fx, fy) {
            self.drag = Drag::Handle(i, (x, y), self.area);
            return Do::Grab;
        }
        if !self.area.contains(x, y) {
            return Do::Nothing;
        }
        let p = (fx, fy);
        let col = COLORS[self.color];
        self.from = p;
        self.live = match TOOLS[self.tool].0 {
            Mark::Text => {
                let at = (fx.min(self.area.r as f32 - 60.0 * self.scale), fy - 14.0 * self.scale);
                self.text = Some(((at.0.max(self.area.l as f32), at.1.max(self.area.t as f32)), Vec::new()));
                return Do::Nothing;
            }
            Mark::Mosaic => Some(Item::Mosaic(tiles(shot, R::span((x, y), (x, y)), (x, y)))),
            Mark::Rect => Some(Item::Rect(p, p, col)),
            Mark::Arrow => Some(Item::Arrow(p, p, col)),
            m => Some(Item::Line {
                pts: vec![p],
                color: col,
                marker: m == Mark::Marker,
                geo: None,
            }),
        };
        self.drag = Drag::Ink;
        Do::Grab
    }

    pub fn moved(&mut self, shot: &Shot, (x, y): (i32, i32)) {
        match self.drag {
            Drag::Handle(i, from, was) => self.area = stretch(was, HANDLES[i], (x - from.0, y - from.1), &self.full),
            Drag::Ink => {
                let (x, y) = (x.clamp(self.area.l, self.area.r - 1), y.clamp(self.area.t, self.area.b - 1));
                let (p, from) = ((x as f32, y as f32), (self.from.0 as i32, self.from.1 as i32));
                match &mut self.live {
                    Some(Item::Mosaic(t)) => *t = tiles(shot, R::span(from, (x, y)), from),
                    Some(Item::Rect(_, b, _) | Item::Arrow(_, b, _)) => *b = p,
                    Some(Item::Line { pts, .. }) if pts.last().is_none_or(|l| (l.0 - p.0).hypot(l.1 - p.1) >= 1.5) => pts.push(p),
                    _ => {}
                }
            }
            _ => {
                let (_, btns) = self.bar();
                let h = btns.iter().find(|b| inside(&b.1, x as f32, y as f32)).map(|b| b.0);
                if h != self.hover {
                    self.hover = h;
                    self.hover_at = Instant::now();
                }
            }
        }
    }

    /// Мышь отпустили (или захват отобрали — тогда кнопка не срабатывает).
    pub fn up(&mut self, c: &Canvas, (x, y): (i32, i32), lost: bool) -> Do {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Press(b) if !lost => {
                let (_, btns) = self.bar();
                if btns.iter().any(|(k, r)| *k == b && inside(r, x as f32, y as f32)) {
                    return self.press(b);
                }
            }
            Drag::Ink => {
                let Some(mut item) = self.live.take() else { return Do::Nothing };
                let far = |a: &P, b: &P| (a.0 - b.0).abs() >= 4.0 || (a.1 - b.1).abs() >= 4.0;
                let keep = match &mut item {
                    Item::Mosaic(t) => t.r.w() >= 3 && t.r.h() >= 3,
                    Item::Rect(a, b, _) | Item::Arrow(a, b, _) => far(a, b),
                    Item::Line { pts, geo, .. } => {
                        *geo = (pts.len() > 1).then(|| curve(&c.factory, pts).ok()).flatten();
                        pts.len() > 1
                    }
                    Item::Text(..) => true,
                };
                if keep {
                    self.items.push(item);
                }
            }
            _ => {}
        }
        Do::Nothing
    }

    fn press(&mut self, b: Btn) -> Do {
        match b {
            Btn::Tool(i) => {
                self.commit_text();
                self.tool = i;
            }
            Btn::Color(i) => self.color = i,
            Btn::Undo => self.undo(),
            Btn::Video => return Do::Video,
            Btn::Cancel => return Do::Cancel,
            Btn::Save => return Do::Save,
        }
        Do::Nothing
    }

    /// Инструмент и цвет без мыши — для снимков CI.
    #[cfg(test)]
    pub fn choose(&mut self, tool: usize, color: usize) {
        self.press(Btn::Tool(tool));
        self.press(Btn::Color(color));
    }

    pub fn undo(&mut self) {
        if self.text.take().is_none() {
            self.items.pop();
        }
    }

    fn commit_text(&mut self) {
        if let Some((at, s)) = self.text.take() {
            let s = String::from_utf16_lossy(&s);
            if !s.trim().is_empty() {
                self.items.push(Item::Text(at, s, COLORS[self.color]));
            }
        }
    }

    /// Закончить начатое перед сохранением: недотянутая мозаика и недописанный текст не теряются.
    pub fn finish(&mut self, c: &Canvas) {
        self.up(c, (0, 0), true);
        self.commit_text();
    }

    pub fn typing(&self) -> bool {
        self.text.is_some()
    }

    pub fn enter(&mut self) -> Do {
        if self.typing() {
            self.commit_text();
            return Do::Nothing;
        }
        Do::Save
    }

    /// Esc: сначала бросает надпись, потом — весь снимок.
    pub fn escape(&mut self) -> Do {
        if self.text.take().is_some() { Do::Nothing } else { Do::Cancel }
    }

    /// Набранная единица UTF-16.
    pub fn char(&mut self, u: u16) {
        let Some((_, s)) = &mut self.text else { return };
        match u {
            8 => {
                // знак вне основной плоскости занимает две единицы
                if s.pop().is_some_and(|l| (0xDC00..0xE000).contains(&l)) {
                    s.pop();
                }
            }
            0..32 | 127 => {}
            _ => s.push(u),
        }
    }

    pub fn insert(&mut self, t: &str) {
        t.lines().next().unwrap_or_default().encode_utf16().for_each(|u| self.char(u));
    }

    /// Нужны кадры без движения мыши: панель выезжает, ждём подсказку.
    pub fn animating(&self) -> bool {
        self.since.elapsed().as_secs_f32() < 0.34 || (self.hover.is_some() && self.hover_at.elapsed().as_secs_f32() < 0.6)
    }

    /// Пометки в пределах области: мозаика всегда под остальным.
    pub fn draw_items(&self, c: &Canvas) {
        unsafe { c.rt.PushAxisAlignedClip(&self.area.f(), D2D1_ANTIALIAS_MODE_ALIASED) };
        let all = || self.items.iter().chain(&self.live);
        all().filter(|i| matches!(i, Item::Mosaic(_))).for_each(|i| i.draw(c));
        all().filter(|i| !matches!(i, Item::Mosaic(_))).for_each(|i| i.draw(c));
        if let Some(Item::Mosaic(t)) = &self.live {
            c.frame(t.r.f(), color(0.0, 0.0, 0.0, 0.8), 2.0);
            c.frame(t.r.f(), color(1.0, 1.0, 1.0, 0.9), 1.0);
        }
        unsafe { c.rt.PopAxisAlignedClip() };
    }

    /// Всё, что поверх снимка, но в картинку не попадает: рамка, точки, набираемый текст, панель.
    pub fn draw_ui(&self, c: &Canvas) {
        let s = c.scale;
        c.frame(grow(self.area.f(), 1.5 * s), color(1.0, 1.0, 1.0, 1.0), 1.5 * s);
        for i in 0..8 {
            let (x, y) = self.handle_at(i);
            let r = grow(rect(x, y, 0.0, 0.0), 5.5 * s);
            c.round(r, 3.0 * s, color(0.0, 0.0, 0.0, 0.78));
            c.round(grow(r, -s), 2.0 * s, color(1.0, 1.0, 1.0, 1.0));
        }
        if let Some((at, t)) = &self.text {
            let t = String::from_utf16_lossy(t);
            // высота строки — и у пустого поля
            let th = c.measure("Аy", &c.ink).map_or(24.0 * s, |m| m.2);
            let lay = c.measure(&t, &c.ink);
            let tw = lay.as_ref().map_or(0.0, |l| l.1);
            let r = rect(at.0, at.1, (tw + 12.0 * s).max(40.0 * s), th + 3.0 * s);
            c.round(r, 4.0 * s, color(0.0, 0.0, 0.0, 0.5));
            c.round_frame(r, 4.0 * s, color(1.0, 1.0, 1.0, 0.63), s);
            if let Some((l, ..)) = lay {
                c.layout(at.0 + 5.0 * s, at.1 + s, &l, rgb(COLORS[self.color], 1.0));
            }
            c.fill(rect(at.0 + 6.0 * s + tw, at.1 + 4.0 * s, 1.5 * s, th - 6.0 * s), color(1.0, 1.0, 1.0, 1.0));
        }
        self.draw_bar(c);
    }

    fn draw_bar(&self, c: &Canvas) {
        let s = c.scale;
        let (bar, btns) = self.bar();
        let t = self.since.elapsed().as_secs_f32();
        // панель выезжает с лёгкой пружиной; пока тянут — не мешает
        let a = motion::out(motion::span(t, 0.0, 0.18)) * if matches!(self.drag, Drag::Ink | Drag::Handle(..)) { 0.35 } else { 1.0 };
        let k = 0.9 + 0.1 * motion::back(motion::span(t, 0.0, 0.32));
        let (cx, cy) = ((bar.left + bar.right) / 2.0, bar.top);
        let m = Matrix3x2 {
            m11: k,
            m12: 0.0,
            m21: 0.0,
            m22: k,
            m31: cx * (1.0 - k),
            m32: cy * (1.0 - k),
        };
        c.with(m, || {
            c.round(grow(bar, s), 19.0 * s, rgb(0x3A3A44, a));
            c.round(bar, 18.0 * s, rgb(0x0E0E10, a));
            for (b, r) in &btns {
                let (mx, my) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                let hov = self.hover == Some(*b);
                let on = *b == Btn::Tool(self.tool);
                match b {
                    Btn::Tool(_) | Btn::Undo | Btn::Video | Btn::Cancel => {
                        if on || hov {
                            c.round(*r, 11.0 * s, rgb(if on { 0x2A2A31 } else { 0x1C1C21 }, a));
                        }
                        let (i, size) = match b {
                            Btn::Tool(i) => (*i, 18.0),
                            Btn::Undo => (TOOLS.len(), 17.0),
                            Btn::Video => (TOOLS.len() + 2, 18.0),
                            _ => (TOOLS.len() + 1, 16.0),
                        };
                        let dead = *b == Btn::Undo && self.items.is_empty() && self.text.is_none();
                        let tint = if *b == Btn::Video { 0xF87171 } else { FG };
                        c.icon(&self.icons[i], (mx, my), size * s, rgb(tint, if dead { 0.35 * a } else { a }));
                    }
                    Btn::Color(i) => {
                        c.circle(mx, my, if hov { 8.0 } else { 7.0 } * s, rgb(COLORS[*i], a), None);
                        if *i == self.color {
                            c.circle(mx, my, 11.0 * s, rgb(FG, a), Some(2.0 * s));
                        }
                    }
                    Btn::Save => {
                        c.round(*r, 17.0 * s, rgb(if hov { 0xFFFFFF } else { FG }, a));
                        if let Some((l, tw, th)) = c.measure("Сохранить", &c.fmt) {
                            c.layout(mx - tw / 2.0, my - th / 2.0, &l, color(0.0, 0.0, 0.0, a));
                        }
                    }
                }
                // чёрточки между группами
                if matches!(b, Btn::Color(0) | Btn::Undo) {
                    let x = r.left - if *b == Btn::Undo { 7.5 } else { 8.5 } * s;
                    c.fill(rect(x, my - 10.0 * s, s.max(1.0), 20.0 * s), rgb(0x2A2A31, a));
                }
            }
        });
        self.draw_tip(c, bar, &btns);
    }

    /// Подсказка к кнопке — с той стороны панели, где нет снимка.
    fn draw_tip(&self, c: &Canvas, bar: D2D_RECT_F, btns: &[(Btn, D2D_RECT_F)]) {
        let Some(h) = self.hover else { return };
        if !matches!(self.drag, Drag::None) || self.hover_at.elapsed().as_secs_f32() < 0.45 {
            return;
        }
        let text = match h {
            Btn::Tool(i) => TOOLS[i].1,
            Btn::Color(_) => return,
            Btn::Undo => "Отменить (Ctrl+Z)",
            Btn::Video => "Записать эту область на видео",
            Btn::Cancel => "Отмена (Esc)",
            Btn::Save => "Сохранить и скопировать (Enter)",
        };
        let (Some((_, r)), Some((_, tw, th))) = (btns.iter().find(|b| b.0 == h), c.measure(text, &c.small)) else {
            return;
        };
        let s = c.scale;
        let (w, ph) = (tw + 20.0 * s, th + 10.0 * s);
        let m = self.mon.f();
        let x = ((r.left + r.right - w) / 2.0).clamp(m.left + 4.0 * s, (m.right - w - 4.0 * s).max(m.left + 4.0 * s));
        let below = bar.bottom + 8.0 * s;
        let y = if below + ph > m.bottom { bar.top - ph - 8.0 * s } else { below };
        c.pill(text, &c.small, x, y, rgb(0x0E0E10, 0.96));
    }
}

/// Область после того, как точку (fx, fy) сдвинули на (dx, dy).
fn stretch(r: R, (fx, fy): (i32, i32), (dx, dy): (i32, i32), full: &R) -> R {
    let side = |lo: i32, hi: i32, f: i32, d: i32, min: i32, max: i32| match f {
        0 => ((lo + d).clamp(min, (hi - MIN_AREA).max(min)), hi),
        2 => (lo, (hi + d).clamp((lo + MIN_AREA).min(max), max)),
        _ => (lo, hi),
    };
    let (l, right) = side(r.l, r.r, fx, dx, full.l, full.r);
    let (t, b) = side(r.t, r.b, fy, dy, full.t, full.b);
    R { l, t, r: right, b }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: R = R { l: 0, t: 0, r: 200, b: 100 };

    #[test]
    fn растягивание_области() {
        let r = R { l: 50, t: 20, r: 120, b: 80 };
        assert_eq!(stretch(r, (0, 0), (-10, 5), &FULL), R { l: 40, t: 25, r: 120, b: 80 });
        // за край экрана и «наизнанку» нельзя
        assert_eq!(stretch(r, (2, 2), (500, 500), &FULL), R { l: 50, t: 20, r: 200, b: 100 });
        assert_eq!(stretch(r, (2, 1), (-500, 9), &FULL), R { l: 50, t: 20, r: 66, b: 80 });
        // маленькая область у самого края не роняет программу
        let tiny = R { l: 195, t: 0, r: 200, b: 5 };
        assert!(stretch(tiny, (2, 2), (-3, -3), &FULL).r <= 200);
        assert!(stretch(R { l: 0, t: 0, r: 5, b: 5 }, (0, 0), (9, 9), &FULL).l >= 0);
    }

    #[test]
    fn квадраты_мозаики() {
        assert_eq!((block_for(20, 500), block_for(130, 200), block_for(900, 900)), (6, 12, 24));
        // левая половина чёрная, правая белая
        let bgra = (0..100).flat_map(|_| (0..200).flat_map(|x| [if x < 100 { 0u8 } else { 255 }; 4])).collect();
        let shot = Shot { w: 200, h: 100, bgra };
        let t = tiles(&shot, R { l: 10, t: 10, r: 190, b: 70 }, (190, 70));
        assert_eq!(t.bgra.len(), (t.w * t.h * 4) as usize);
        assert_eq!((t.bgra[0], t.bgra[t.bgra.len() - 4]), (0, 255));
        // квадраты накрывают всю рамку
        assert!(t.x <= 10 && t.y <= 10 && t.x + t.w as i32 * t.block >= 190 && t.y + t.h as i32 * t.block >= 70);
    }
}
