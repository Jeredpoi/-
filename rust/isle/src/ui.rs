//! Общие кисти и приёмы рисования: скруглённые плашки, иконки-контуры, текст.

use crate::gfx::{self, Gfx};
use crate::svgpath;
use crate::theme::{self, Rgba};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::ManuallyDrop;
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{Interface, Result};
use windows_numerics::Matrix3x2;

/// Окошко прокручиваемого списка: строки не вылезают за него, а у края, за которым есть ещё, мягко растворяются.
/// Закрывается, когда значение уходит из области видимости.
pub struct View {
    ctx: ID2D1DeviceContext,
    soft: bool,
}

/// Высота растворения и с какой прокрутки оно видно полностью.
const MELT: f32 = 16.0;

/// `at` из `max` — прокрутка. Список на месте целиком — обычная обрезка: слой видеокарте не бесплатен.
pub fn view(g: &Gfx, r: D2D_RECT_F, at: f32, max: f32) -> View {
    let (up, down) = ((at / MELT).clamp(0.0, 1.0), ((max - at) / MELT).clamp(0.0, 1.0));
    let mut v = View {
        ctx: g.ctx.clone(),
        soft: max > 0.5 && r.bottom - r.top > MELT * 3.0 && up + down > 0.01,
    };
    if v.soft {
        let m = MELT / (r.bottom - r.top);
        let ink = theme::hex(0, 1.0);
        let stops = [(0.0, ink, 1.0 - up), (m, ink, 1.0), (1.0 - m, ink, 1.0), (1.0, ink, 1.0 - down)];
        match crate::weather_view::linear(g, &stops, (0.0, r.top), (0.0, r.bottom)) {
            Ok(b) => unsafe {
                let p = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: r,
                    geometricMask: ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_ALIASED,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(b.cast().ok()),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                v.ctx.PushLayer(&p, None);
                drop(ManuallyDrop::into_inner(p.opacityBrush));
            },
            Err(_) => v.soft = false,
        }
    }
    if !v.soft {
        unsafe { v.ctx.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }
    v
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            if self.soft {
                self.ctx.PopLayer();
            } else {
                self.ctx.PopAxisAlignedClip();
            }
        }
    }
}

pub struct Kit {
    pub brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle1,
    /// градиент акцента: концы, белый SDR и кисть
    accent: RefCell<Option<(Ends, ID2D1LinearGradientBrush)>>,
    hot: RefCell<Vec<Hot>>,
    tapped: Cell<Option<Instant>>,
    cools: Cell<bool>,
    time: Cell<(f64, Instant)>,
    /// плавные места строк и переключатели
    pub flow: crate::motion::Flow,
    /// готовые раскладки подписей
    laid: RefCell<Laid>,
}

/// Подписи на экране почти всегда те же, что кадром раньше, — раскладка букв запоминается.
#[derive(Default)]
struct Laid {
    /// счётчик обращений: по нему видно, что давно не рисовали
    now: u32,
    map: HashMap<u64, Line>,
}

struct Line {
    text: String,
    /// держим сам формат: пока он жив, его адрес не достанется другому
    fmt: IDWriteTextFormat,
    size: [u32; 2],
    lay: IDWriteTextLayout,
    used: u32,
}

/// Больше стольких подписей не запоминаем: давно не нужные выбрасываются.
const LAID_MAX: usize = 400;

/// Подсвеченная плашка: разгорается под курсором и остывает, когда он ушёл.
struct Hot {
    at: [f32; 4],
    /// с чего и когда начала разгораться
    from: f32,
    since: f64,
    /// когда курсор был над ней в последний раз и какой яркости она достигла
    lit: f64,
    level: f32,
}

const WARM: f32 = 0.13;
const COOL: f32 = 0.2;
/// Столько после последнего кадра с курсором плашка ещё считается под ним: между кадрами проходит время.
const HOLD: f32 = 0.03;
/// Вспышка нажатия.
const TAP: f32 = 0.24;
/// Сколько держать кадры после того, как курсор перешёл на другой элемент.
pub const HOVER_MS: u128 = 260;

impl Hot {
    fn new(at: [f32; 4], now: f64) -> Self {
        Self {
            at,
            from: 0.0,
            since: now,
            lit: now,
            level: 0.0,
        }
    }

    /// Место то же: строка могла чуть сдвинуться, но размер у неё прежний.
    fn same(&self, at: [f32; 4]) -> bool {
        self.at[2..] == at[2..] && (self.at[0] - at[0]).abs() < 14.0 && (self.at[1] - at[1]).abs() < 14.0
    }

    /// Яркость без курсора.
    fn cool(&self, now: f64) -> f32 {
        let t = (now - self.lit) as f32 - HOLD;
        self.level * (1.0 - crate::motion::both((t / COOL).clamp(0.0, 1.0)))
    }

    /// Яркость под курсором.
    fn warm(&mut self, at: [f32; 4], now: f64) -> f32 {
        if (now - self.lit) as f32 > HOLD {
            // вернулись, пока остывала, — продолжаем с той же яркости
            (self.from, self.since) = (self.cool(now), now);
        }
        let p = crate::motion::out(((now - self.since) as f32 / WARM).min(1.0));
        self.level = self.from + (1.0 - self.from) * p;
        (self.at, self.lit) = (at, now);
        self.level
    }
}

type Ends = (u32, u32, u32);

/// Иконка из SVG-пути в сетке 24×24 (как `Icons` в C#-версии).
pub fn geo(g: &Gfx, d: &str) -> Result<ID2D1PathGeometry> {
    svgpath::geometry(&g.factory, &svgpath::parse(d), 1.0, 0.0, 0.0, false)
}

impl Kit {
    pub fn new(g: &Gfx) -> Result<Self> {
        let props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            ..Default::default()
        };
        let stroke = unsafe { g.factory.CreateStrokeStyle(&props, None)? };
        let brush = unsafe { g.ctx.CreateSolidColorBrush(&g.srgb(1.0, 1.0, 1.0, 1.0), None)? };
        Ok(Self {
            brush,
            stroke,
            accent: RefCell::new(None),
            hot: RefCell::default(),
            tapped: Cell::new(None),
            cools: Cell::new(false),
            flow: Default::default(),
            time: Cell::new((0.0, Instant::now())),
            laid: RefCell::default(),
        })
    }

    pub fn color(&self, g: &Gfx, c: Rgba, alpha: f32) -> &ID2D1SolidColorBrush {
        let c = theme::glass(c);
        unsafe { self.brush.SetColor(&g.srgb(c.0, c.1, c.2, c.3 * alpha)) };
        &self.brush
    }

    /// Часы подсветки, с. Пока окно не перерисовывают, они стоят: иначе строка, над которой курсор давно замер, мигала бы на каждом кадре.
    fn clock(&self) -> f64 {
        let (mut t, last) = self.time.get();
        let now = Instant::now();
        t += now.duration_since(last).as_secs_f64().min(0.02);
        self.time.set((t, now));
        t
    }

    /// Подсветка ещё и плавно гаснет. Только для окон, которые рисуют кадры и после ухода курсора.
    pub fn cooling(&self) {
        self.cools.set(true);
    }

    /// Яркость подсветки 0…1 для места `at`: разгорается, пока `on`, и мягко гаснет после.
    pub fn glow(&self, at: [f32; 4], on: bool) -> f32 {
        if cfg!(test) {
            return on as u8 as f32;
        }
        let now = self.clock();
        let mut hot = self.hot.borrow_mut();
        if !on && (hot.is_empty() || !self.cools.get()) {
            return 0.0;
        }
        hot.retain(|h| now - h.lit < (HOLD + COOL) as f64);
        match hot.iter_mut().find(|h| h.same(at)) {
            Some(h) if on => h.warm(at, now),
            Some(h) => h.cool(now),
            None if on => {
                hot.push(Hot::new(at, now));
                0.0
            }
            None => 0.0,
        }
    }

    /// Нажали: плашка под курсором коротко вспыхнет.
    pub fn tap(&self) {
        self.tapped.set(Some(Instant::now()));
    }

    /// Ещё вспыхивает.
    pub fn tapping(&self) -> bool {
        self.tapped.get().is_some_and(|t| t.elapsed().as_secs_f32() < TAP)
    }

    /// Обычный цвет плашки и цвет под курсором переходят друг в друга.
    fn warm(&self, at: [f32; 4], c: Rgba) -> Rgba {
        let (from, to, on) = match c {
            theme::CARD_HOVER => (theme::CARD, c, true),
            theme::CHIP_HOVER => (theme::CHIP_BG, c, true),
            theme::CARD => (c, theme::CARD_HOVER, false),
            theme::CHIP_BG => (c, theme::CHIP_HOVER, false),
            _ => return c,
        };
        if cfg!(test) {
            return c;
        }
        let p = self.glow(at, on);
        if p <= 0.0 {
            return from;
        }
        let tap = self
            .tapped
            .get()
            .filter(|_| on)
            .map_or(0.0, |t| 1.0 - (t.elapsed().as_secs_f32() / TAP).min(1.0));
        let mix = |a: f32, b: f32| (a + (b - a) * p + 0.07 * tap * tap).min(1.0);
        (mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2), 1.0)
    }

    /// Градиент акцента вдоль длинной стороны прямоугольника. Акцент одноцветный — `None`.
    fn blend(&self, g: &Gfx, (l, t, w, h): (f32, f32, f32, f32), alpha: f32) -> Option<ID2D1LinearGradientBrush> {
        let (a, b) = theme::gradient()?;
        let key = (a, b, g.white.to_bits());
        let mut slot = self.accent.borrow_mut();
        if slot.as_ref().is_none_or(|s| s.0 != key) {
            let list = [(0.0, theme::hex(a, 1.0), 1.0), (1.0, theme::hex(b, 1.0), 1.0)];
            *slot = Some((key, crate::weather_view::linear(g, &list, (0.0, 0.0), (1.0, 0.0)).ok()?));
        }
        let brush = slot.as_ref()?.1.clone();
        // узкие полоски переливаются снизу вверх, остальное — слева направо
        let (from, to) = if h > w * 1.5 { ((l, t + h), (l, t)) } else { ((l, t), (l + w, t)) };
        unsafe {
            brush.SetStartPoint(gfx::pt(from.0, from.1));
            brush.SetEndPoint(gfx::pt(to.0, to.1));
            brush.SetOpacity(alpha);
        }
        Some(brush)
    }

    pub fn fill_round(&self, g: &Gfx, l: f32, t: f32, w: f32, h: f32, r: f32, c: Rgba, alpha: f32) {
        let rr = D2D1_ROUNDED_RECT {
            rect: gfx::rect(l, t, l + w, t + h),
            radiusX: r,
            radiusY: r,
        };
        let c = self.warm([l, t, w, h], c);
        if c == theme::accent()
            && let Some(b) = self.blend(g, (l, t, w, h), alpha)
        {
            return unsafe { g.ctx.FillRoundedRectangle(&rr, &b) };
        }
        unsafe { g.ctx.FillRoundedRectangle(&rr, self.color(g, c, alpha)) };
    }

    pub fn stroke_round(&self, g: &Gfx, l: f32, t: f32, w: f32, h: f32, r: f32, c: Rgba, alpha: f32) {
        let rr = D2D1_ROUNDED_RECT {
            rect: gfx::rect(l + 0.5, t + 0.5, l + w - 0.5, t + h - 0.5),
            radiusX: r,
            radiusY: r,
        };
        unsafe { g.ctx.DrawRoundedRectangle(&rr, self.color(g, c, alpha), 1.0, None) };
    }

    pub fn circle(&self, g: &Gfx, cx: f32, cy: f32, r: f32, c: Rgba, alpha: f32) {
        let e = D2D1_ELLIPSE {
            point: gfx::pt(cx, cy),
            radiusX: r,
            radiusY: r,
        };
        unsafe { g.ctx.FillEllipse(&e, self.color(g, c, alpha)) };
    }

    /// Кольцо прогресса: дорожка и дуга от верха по часовой. `f` — доля 0..1.
    pub fn ring(&self, g: &Gfx, cx: f32, cy: f32, r: f32, width: f32, f: f32, track: Rgba, c: Rgba, alpha: f32) {
        let e = D2D1_ELLIPSE {
            point: gfx::pt(cx, cy),
            radiusX: r,
            radiusY: r,
        };
        unsafe {
            g.ctx.DrawEllipse(&e, self.color(g, track, alpha), width, None);
            if f >= 0.9999 {
                g.ctx.DrawEllipse(&e, self.color(g, c, alpha), width, None);
            } else if f > 0.0001 {
                let arc = || -> Result<ID2D1PathGeometry1> {
                    let path = g.factory.CreatePathGeometry()?;
                    let sink = path.Open()?;
                    let a = f * std::f32::consts::TAU;
                    sink.BeginFigure(gfx::pt(cx, cy - r), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: gfx::pt(cx + r * a.sin(), cy - r * a.cos()),
                        size: D2D_SIZE_F { width: r, height: r },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: if f > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    sink.Close()?;
                    Ok(path)
                };
                if let Ok(path) = arc() {
                    g.ctx.DrawGeometry(&path, self.color(g, c, alpha), width, &self.stroke);
                }
            }
        }
    }

    /// Иконка `size`×`size` с левым верхним углом в (x, y). Толщина линии — в DIP, не масштабируется.
    pub fn icon(&self, g: &Gfx, geo: &ID2D1PathGeometry, x: f32, y: f32, size: f32, width: f32, c: Rgba, alpha: f32) {
        let s = size / 24.0;
        unsafe {
            let mut old = Matrix3x2::default();
            g.ctx.GetTransform(&mut old);
            let m = Matrix3x2 {
                m11: s,
                m12: 0.0,
                m21: 0.0,
                m22: s,
                m31: x,
                m32: y,
            } * old;
            g.ctx.SetTransform(&m);
            // в сетке 24×24 линия тоньше в s раз — компенсируем, чтобы на экране была ровно `width`
            g.ctx.DrawGeometry(geo, self.color(g, c, alpha), width / s, &self.stroke);
            g.ctx.SetTransform(&old);
        }
    }

    /// Отрезок с круглыми концами.
    pub fn line(&self, g: &Gfx, a: (f32, f32), b: (f32, f32), width: f32, c: Rgba, alpha: f32) {
        unsafe {
            g.ctx
                .DrawLine(gfx::pt(a.0, a.1), gfx::pt(b.0, b.1), self.color(g, c, alpha), width, &self.stroke);
        }
    }

    /// Раскладка подписи в месте `w`×`h`: готовая или новая.
    fn lay(&self, g: &Gfx, s: &str, fmt: &IDWriteTextFormat, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        // сотые доли точки в ширине — шум вычислений, а не новое место
        let size = [w, h].map(|v| (v * 64.0).round() / 64.0);
        let bits = size.map(f32::to_bits);
        let mut hash = DefaultHasher::new();
        (s, fmt.as_raw() as usize, bits).hash(&mut hash);
        let key = hash.finish();
        let mut laid = self.laid.borrow_mut();
        laid.now = laid.now.wrapping_add(1);
        let now = laid.now;
        if let Some(l) = laid.map.get_mut(&key).filter(|l| l.text == s && l.fmt == *fmt && l.size == bits) {
            l.used = now;
            return Some(l.lay.clone());
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        let lay = unsafe { g.dwrite.CreateTextLayout(&wide, fmt, size[0], size[1]) }.ok()?;
        if laid.map.len() >= LAID_MAX {
            let mut ages: Vec<u32> = laid.map.values().map(|l| now.wrapping_sub(l.used)).collect();
            let mid = ages.len() / 2;
            let old = *ages.select_nth_unstable(mid).1;
            laid.map.retain(|_, l| now.wrapping_sub(l.used) < old);
        }
        let line = Line {
            text: s.into(),
            fmt: fmt.clone(),
            size: bits,
            lay: lay.clone(),
            used: now,
        };
        laid.map.insert(key, line);
        Some(lay)
    }

    pub fn text(&self, g: &Gfx, s: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F, c: Rgba, alpha: f32) {
        if s.is_empty() || alpha <= 0.0 {
            return;
        }
        if let Some(lay) = self.lay(g, s, fmt, r.right - r.left, r.bottom - r.top) {
            let at = gfx::pt(r.left, r.top);
            return unsafe {
                g.ctx
                    .DrawTextLayout(at, &lay, self.color(g, c, alpha), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT)
            };
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            g.ctx.DrawText(
                &wide,
                fmt,
                &r,
                self.color(g, c, alpha),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

/// Текстовый формат в одну строку с многоточием на конце.
pub fn one_line(g: &Gfx, size: f32, weight: DWRITE_FONT_WEIGHT, align: DWRITE_TEXT_ALIGNMENT) -> Result<IDWriteTextFormat> {
    let f = g.text_format(size, weight)?;
    unsafe {
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let sign = g.dwrite.CreateEllipsisTrimmingSign(&f)?;
        let t = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        f.SetTrimming(&t, &sign)?;
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn подсветка_гаснет_плавно_и_разгорается_с_того_же_места() {
        let at = [0.0, 0.0, 100.0, 30.0];
        let ms = |n: u64| 5.0 + n as f64 / 1000.0;
        let mut h = Hot::new(at, ms(0));
        let up: Vec<f32> = (0..=20).map(|i| h.warm(at, ms(i * 8))).collect();
        assert!(up.windows(2).all(|w| w[1] >= w[0]) && up[20] == 1.0, "{up:?}");
        // первый кадр без курсора ещё яркий, дальше только темнее
        let down: Vec<f32> = (1..=30).map(|i| h.cool(ms(160 + i * 8))).collect();
        assert!(down[0] == 1.0 && down.windows(2).all(|w| w[1] <= w[0]) && down[29] == 0.0, "{down:?}");
        let half = h.cool(ms(290));
        assert!(half > 0.1 && half < 0.9);
        assert!((h.warm(at, ms(290)) - half).abs() < 0.01);
        assert!(h.same([5.0, 9.0, 100.0, 30.0]) && !h.same([0.0, 32.0, 100.0, 30.0]));
    }
}
