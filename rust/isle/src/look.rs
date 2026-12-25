//! Внешний вид контура острова: тень под ним, тонкая обводка по бокам и низу,
//! подкраска чёлки цветом обложки трека и цветное свечение всплывашки статуса.
//! Всё плавное считается только в `step` и только пока что-то меняется — в покое кадров нет.

use crate::gfx::{self, Gfx};
use crate::media::Cover;
use crate::theme::{self, Rgba};
use std::cell::RefCell;
use std::sync::Arc;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

/// насколько сильно цвет обложки подмешивается к низу чёлки
const TINT_MIX: f32 = 0.30;
/// появление и угасание подкраски, смена цвета между треками, с
const TINT_FADE: f32 = 0.45;
/// опорных точек градиента подкраски: по плавной кривой, иначе на чёрном видна «ступенька»
const TINT_STOPS: usize = 8;
/// тень: размытие (стандартное отклонение, DIP), сдвиг вниз, плотность
const SHADOW_BLUR: f32 = 9.0;
const SHADOW_DY: f32 = 6.0;
const SHADOW_A: f32 = 0.35;
/// во сколько раз кадр тени меньше острова
const SHADOW_LESS: u32 = 4;

/// Геометрия острова для отрисовки: прямоугольник, радиус нижних углов, высота «плеч» у верха.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub s: f32,
    /// насколько край вытянут вниз по прямому участку слева направо; пусто — ровный
    pub dip: &'a [f64],
}

/// Плавная часть свечения статуса — отдельно от кистей, чтобы проверялась тестом.
#[derive(Default)]
struct Glow {
    on: bool,
    t: f32, // время с начала вспышки или угасания, с
    from: f32,
    a: f32,
}

impl Glow {
    fn start(&mut self, on: bool) {
        if !on && !self.on && self.a <= 0.0 {
            return;
        }
        self.on = on;
        self.from = self.a;
        self.t = 0.0;
    }

    fn done(&self) -> bool {
        if self.on { self.t >= 1.4 } else { self.a <= 0.0 }
    }

    fn step(&mut self, dt: f32) {
        if self.done() {
            return;
        }
        self.t += dt;
        let t = self.t;
        self.a = if self.on {
            // за 0,18 с — до полной силы, к 1,4 с — спокойно гаснет до 0,45 и так остаётся
            if t < 0.18 {
                let k = 1.0 - (1.0 - t / 0.18).powi(3);
                self.from + (1.0 - self.from) * k
            } else {
                let k = ((t - 0.18) / 1.22).min(1.0);
                let k = 0.5 - 0.5 * (std::f32::consts::PI * k).cos();
                1.0 - 0.55 * k
            }
        } else if t >= 0.26 {
            0.0
        } else {
            self.from * (1.0 - (t / 0.26 * std::f32::consts::FRAC_PI_2).sin())
        };
    }
}

pub struct Look {
    /// включена ли подкраска в настройках (`CoverTint`)
    pub tint_on: bool,
    /// играет музыка с обложкой — есть чем подкрашивать
    media: bool,
    cover: Option<Arc<Cover>>,
    tint: f32, // сила подкраски 0..1
    col_from: Rgba,
    col_to: Rgba,
    col_t: f32, // ход смены цвета 0..1
    has_col: bool,

    glow: Glow,
    glow_col: Rgba,

    solid: ID2D1SolidColorBrush,
    shadow: ID2D1Effect,
    shade: RefCell<Option<Shade>>,
    /// кисти-градиенты пересоздаются только при смене цвета или белого SDR
    tint_brush: RefCell<Option<(Key, ID2D1LinearGradientBrush)>>,
    glow_brushes: RefCell<Option<(Key, ID2D1LinearGradientBrush, ID2D1LinearGradientBrush)>>,
}

/// Готовая тень в маленьком кадре.
struct Shade {
    bmp: ID2D1Bitmap1,
    size: D2D_SIZE_U,
    dpi: f32,
    /// для какого острова посчитана; `None` — край двигался
    still: Option<[f32; 3]>,
}

type Key = [u32; 4];

fn key(c: Rgba, white: f32) -> Key {
    [c.0.to_bits(), c.1.to_bits(), c.2.to_bits(), white.to_bits()]
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: Rgba, b: Rgba, k: f32) -> Rgba {
    (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k, 1.0)
}

impl Look {
    pub fn new(g: &Gfx) -> Result<Self> {
        unsafe {
            let solid = g.ctx.CreateSolidColorBrush(&g.srgb(0.0, 0.0, 0.0, 1.0), None)?;
            let shadow = g.ctx.CreateEffect(&CLSID_D2D1Shadow)?;
            shadow.SetValue(
                D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &SHADOW_BLUR.to_le_bytes(),
            )?;
            // цвет тени: чёрный с плотностью — в линейном виде тот же
            let mut c = Vec::with_capacity(16);
            for v in [0.0f32, 0.0, 0.0, SHADOW_A] {
                c.extend_from_slice(&v.to_le_bytes());
            }
            shadow.SetValue(D2D1_SHADOW_PROP_COLOR.0 as u32, D2D1_PROPERTY_TYPE_VECTOR4, &c)?;
            Ok(Self {
                tint_on: true,
                media: false,
                cover: None,
                tint: 0.0,
                col_from: theme::OUTLINE,
                col_to: theme::OUTLINE,
                col_t: 1.0,
                has_col: false,
                glow: Glow::default(),
                glow_col: theme::OUTLINE,
                solid,
                shadow,
                shade: RefCell::new(None),
                tint_brush: RefCell::new(None),
                glow_brushes: RefCell::new(None),
            })
        }
    }

    /// Новое состояние плеера: играет ли и какая обложка. Цвет считается один раз на обложку.
    pub fn set_media(&mut self, playing: bool, cover: Option<&Arc<Cover>>) {
        let same = match (&self.cover, cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.cover = cover.cloned();
            if let Some(c) = cover.and_then(|c| dominant(c)) {
                // новый трек — цвет перетекает из старого, первый — сразу
                self.col_from = if self.has_col { self.cur_col() } else { c };
                self.col_to = c;
                self.col_t = if self.has_col { 0.0 } else { 1.0 };
                self.has_col = true;
            }
        }
        self.media = playing && self.cover.is_some();
    }

    /// Свечение всплывашки статуса: `Some(цвет)` — вспыхнуть и остаться едва заметным, `None` — погасить.
    pub fn glow(&mut self, c: Option<Rgba>) {
        if let Some(c) = c {
            self.glow_col = c;
        }
        self.glow.start(c.is_some());
    }

    fn want_tint(&self, collapsed: bool) -> bool {
        self.tint_on && self.media && self.has_col && collapsed
    }

    fn cur_col(&self) -> Rgba {
        mix(self.col_from, self.col_to, smooth(self.col_t))
    }

    /// Есть ли что доигрывать: тогда главный цикл продолжает кадры, иначе спит.
    pub fn animating(&self, collapsed: bool) -> bool {
        let target = if self.want_tint(collapsed) { 1.0 } else { 0.0 };
        self.tint != target || (self.tint > 0.0 && self.col_t < 1.0) || !self.glow.done()
    }

    pub fn step(&mut self, dt: f64, collapsed: bool) {
        let dt = dt as f32;
        let target = if self.want_tint(collapsed) { 1.0 } else { 0.0 };
        let d = dt / TINT_FADE;
        self.tint = if self.tint < target {
            (self.tint + d).min(target)
        } else {
            (self.tint - d).max(target)
        };
        self.col_t = (self.col_t + d).min(1.0);
        if self.tint <= 0.0 {
            self.col_t = 1.0; // подкраски не видно — менять цвет плавно незачем
        }
        self.glow.step(dt);
    }

    /// Готовит тень под островом; `shape` — его контур. Меняет цель рисования — вызывать до обрезки.
    /// `still` — размер и место стоящего острова: пока они те же, тень не пересчитывается.
    pub fn cast(&self, g: &Gfx, shape: &ID2D1PathGeometry, still: Option<[f32; 3]>) -> Result<()> {
        let less = SHADOW_LESS;
        let mut slot = self.shade.borrow_mut();
        unsafe {
            let (mut dpi, mut dpi_y) = (96.0, 96.0);
            g.ctx.GetDpi(&mut dpi, &mut dpi_y);
            let size = D2D_SIZE_U {
                width: g.width.div_ceil(less),
                height: g.height.div_ceil(less),
            };
            let low = dpi / less as f32;
            if slot
                .as_ref()
                .is_none_or(|s| (s.size.width, s.size.height, s.dpi) != (size.width, size.height, dpi))
            {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: low,
                    dpiY: low,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                    ..Default::default()
                };
                *slot = Some(Shade {
                    bmp: g.ctx.CreateBitmap(size, None, 0, &props)?,
                    size,
                    dpi,
                    still: None,
                });
            }
            let Some(s) = slot.as_mut() else { return Ok(()) };
            if still.is_none() || s.still != still {
                s.still = None;
                // размытие во весь размер съедало половину кадра раскрытия, а мелкому размытому рисунку чёткость не нужна
                let old = g.ctx.GetTarget()?;
                g.ctx.SetDpi(low, low);
                let done = self.blurred(g, shape, &s.bmp);
                g.ctx.SetTarget(&old);
                g.ctx.SetDpi(dpi, dpi_y);
                done?;
                s.still = still;
            }
        }
        Ok(())
    }

    /// Готовая тень — до заливки самого острова. `parts` — где её видно: под непрозрачным островом она не нужна.
    pub fn shadow(&self, g: &Gfx, parts: &[D2D_RECT_F]) {
        let slot = self.shade.borrow();
        let Some(s) = slot.as_ref() else { return };
        unsafe {
            let mut place = Matrix3x2::default();
            g.ctx.GetTransform(&mut place);
            g.ctx.SetTransform(&Matrix3x2::identity());
            for p in parts {
                g.ctx.PushAxisAlignedClip(p, D2D1_ANTIALIAS_MODE_ALIASED);
                g.ctx.DrawBitmap(&s.bmp, None, 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
                g.ctx.PopAxisAlignedClip();
            }
            g.ctx.SetTransform(&place);
        }
    }

    /// Размытый контур — в маленький кадр `to`.
    unsafe fn blurred(&self, g: &Gfx, shape: &ID2D1PathGeometry, to: &ID2D1Bitmap1) -> Result<()> {
        unsafe {
            // форма записывается в список команд, эффект «Тень» размывает её на видеокарте
            let list = g.ctx.CreateCommandList()?;
            g.ctx.SetTarget(&list);
            self.solid.SetColor(&g.srgb(0.0, 0.0, 0.0, 1.0));
            g.ctx.FillGeometry(shape, &self.solid, None);
            g.ctx.SetTarget(to);
            list.Close()?;
            g.ctx.Clear(Some(&gfx::clear()));
            self.shadow.SetInput(0, &list, true);
            let img = self.shadow.GetOutput()?;
            let off = Vector2 { x: 0.0, y: SHADOW_DY };
            g.ctx
                .DrawImage(&img, Some(&off), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            self.shadow.SetInput(0, None::<&ID2D1Image>, false);
        }
        Ok(())
    }

    /// Подкраска обложкой и заливка свечения — поверх чёрной заливки, под содержимым.
    pub fn under(&self, g: &Gfx, shape: &ID2D1PathGeometry, f: Frame) -> Result<()> {
        let (top, bottom) = (gfx::pt(f.x, f.y), gfx::pt(f.x, f.y + f.h));
        unsafe {
            let s = smooth(self.tint);
            if s > 0.002 {
                let c = self.cur_col();
                let k = key(c, g.white);
                let mut slot = self.tint_brush.borrow_mut();
                if slot.as_ref().is_none_or(|(old, _)| *old != k) {
                    // сверху чисто, к низу — цвет обложки; ровно по всей высоте, без чёрной полосы и резкой границы
                    let stops: Vec<_> = (0..TINT_STOPS)
                        .map(|i| {
                            let u = i as f32 / (TINT_STOPS - 1) as f32;
                            let a = 0.45 * u + 0.55 * smooth(u);
                            (u, (c.0, c.1, c.2, a))
                        })
                        .collect();
                    *slot = Some((k, gradient(g, &stops)?));
                }
                if let Some((_, b)) = slot.as_ref() {
                    b.SetStartPoint(top);
                    b.SetEndPoint(bottom);
                    b.SetOpacity(TINT_MIX * s);
                    g.ctx.FillGeometry(shape, b, None);
                }
            }
            if self.glow.a > 0.002 {
                let (fill, _) = self.glow_pair(g)?;
                fill.SetStartPoint(top);
                fill.SetEndPoint(bottom);
                fill.SetOpacity(self.glow.a);
                g.ctx.FillGeometry(shape, &fill, None);
            }
        }
        Ok(())
    }

    /// Кончики вытянутого края светятся цветом обложки, у будильника — красным. `a` — яркость.
    pub fn tips(&self, g: &Gfx, shape: &ID2D1PathGeometry, bottom: f32, deep: f32, a: f32, red: bool) -> Result<()> {
        if a < 0.03 || deep < 0.5 {
            return Ok(());
        }
        let c = if red {
            theme::hex(0xFF5A5A, 1.0)
        } else if self.has_col {
            self.cur_col()
        } else {
            theme::accent()
        };
        let b = gradient(g, &[(0.0, (c.0, c.1, c.2, 0.0)), (0.5, (c.0, c.1, c.2, 0.07)), (1.0, (c.0, c.1, c.2, 0.26))])?;
        unsafe {
            b.SetStartPoint(gfx::pt(0.0, bottom * 0.45));
            b.SetEndPoint(gfx::pt(0.0, bottom + deep.max(8.0)));
            b.SetOpacity(a);
            g.ctx.FillGeometry(shape, &b, None);
        }
        Ok(())
    }

    /// Обводка по бокам и низу (и рамка свечения) — поверх всего содержимого.
    pub fn over(&self, g: &Gfx, f: Frame) -> Result<()> {
        unsafe {
            // обводка тянется к оттенку обложки — иначе на стыке с подкраской была бы ступенька цвета
            let m = TINT_MIX * smooth(self.tint);
            let c = if m > 0.0 { mix(theme::OUTLINE, self.cur_col(), m) } else { theme::OUTLINE };
            self.solid.SetColor(&g.srgb(c.0, c.1, c.2, 1.0));
            g.ctx.DrawGeometry(&edge(g, f, 0.5)?, &self.solid, 1.0, None);
            if self.glow.a > 0.002 {
                let (_, line) = self.glow_pair(g)?;
                line.SetStartPoint(gfx::pt(f.x, f.y));
                line.SetEndPoint(gfx::pt(f.x, f.y + f.h));
                line.SetOpacity(self.glow.a);
                g.ctx.DrawGeometry(&edge(g, f, 0.75)?, &line, 1.5, None);
            }
        }
        Ok(())
    }

    /// Кисти свечения: заливка (к низу гуще) и рамка (бока у верха гаснут).
    fn glow_pair(&self, g: &Gfx) -> Result<(ID2D1LinearGradientBrush, ID2D1LinearGradientBrush)> {
        let c = self.glow_col;
        let k = key(c, g.white);
        let mut slot = self.glow_brushes.borrow_mut();
        if let Some((old, fill, line)) = slot.as_ref()
            && *old == k
        {
            return Ok((fill.clone(), line.clone()));
        }
        let a = |v: u8| (c.0, c.1, c.2, v as f32 / 255.0);
        let fill = gradient(g, &[(0.0, a(0)), (0.55, a(0x14)), (1.0, a(0x3C))])?;
        let line = gradient(g, &[(0.0, a(0)), (0.6, a(0xB0)), (1.0, a(0xB0))])?;
        *slot = Some((k, fill.clone(), line.clone()));
        Ok((fill, line))
    }
}

/// Вертикальный градиент из опорных точек (положение, цвет sRGB с прозрачностью) в линейном scRGB.
fn gradient(g: &Gfx, stops: &[(f32, Rgba)]) -> Result<ID2D1LinearGradientBrush> {
    let stops: Vec<D2D1_GRADIENT_STOP> = stops
        .iter()
        .map(|&(position, c)| D2D1_GRADIENT_STOP {
            position,
            color: g.srgb(c.0, c.1, c.2, c.3),
        })
        .collect();
    unsafe {
        let coll = g.ctx.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SCRGB,
            D2D1_COLOR_SPACE_SCRGB,
            D2D1_BUFFER_PRECISION_16BPC_FLOAT,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: gfx::pt(0.0, 0.0),
            endPoint: gfx::pt(0.0, 1.0),
        };
        g.ctx.CreateLinearGradientBrush(&props, None, &coll)
    }
}

/// Открытый контур по бокам и низу, на `i` точек внутрь — линия не режется краем и идёт гладко.
/// Сверху линии нет: остров «выезжает» из края экрана.
fn edge(g: &Gfx, f: Frame, i: f32) -> Result<ID2D1PathGeometry> {
    let Frame { x, y, w, h, r, s, dip } = f;
    let ri = (r - i).max(0.0);
    let arc = |p: Vector2| D2D1_ARC_SEGMENT {
        point: p,
        size: D2D_SIZE_F { width: ri, height: ri },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    unsafe {
        let path = g.factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(gfx::pt(x + i, y + s), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(gfx::pt(x + i, y + h - r));
        sink.AddArc(&arc(gfx::pt(x + r, y + h - i)));
        if dip.is_empty() {
            sink.AddLine(gfx::pt(x + w - r, y + h - i));
        } else {
            sink.AddBeziers(&crate::edge::curve(dip, x + r, x + w - r, y + h - i));
        }
        sink.AddArc(&arc(gfx::pt(x + w - i, y + h - r)));
        sink.AddLine(gfx::pt(x + w - i, y + s));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        path.cast()
    }
}

/// Главный цвет обложки: среднее по сетке 24×24, насыщенные и светлые точки весят больше.
/// Слишком тёмный цвет на чёрном не видно — осветляем. Возвращает sRGB 0..1.
fn dominant(c: &Cover) -> Option<Rgba> {
    let (w, h) = (c.w as usize, c.h as usize);
    if w == 0 || h == 0 || c.bgra.len() < w * h * 4 {
        return None;
    }
    let (mut r, mut gs, mut b, mut sum) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for j in 0..24 {
        let yy = (j * 2 + 1) * h / 48;
        for i in 0..24 {
            let xx = (i * 2 + 1) * w / 48;
            let p = &c.bgra[(yy * w + xx) * 4..][..4];
            let (bb, gg, rr) = (p[0] as f64, p[1] as f64, p[2] as f64);
            let max = rr.max(gg).max(bb);
            let min = rr.min(gg).min(bb);
            let sat = if max <= 0.0 { 0.0 } else { (max - min) / max };
            let wgt = sat * sat * (max / 255.0) + 0.05;
            r += rr * wgt;
            gs += gg * wgt;
            b += bb * wgt;
            sum += wgt;
        }
    }
    let (mut r, mut gs, mut b) = (r / sum, gs / sum, b / sum);
    let lum = 0.2126 * r + 0.7152 * gs + 0.0722 * b;
    if lum < 110.0 {
        let k = 110.0 / lum.max(1.0);
        r = (r * k).min(255.0);
        gs = (gs * k).min(255.0);
        b = (b * k).min(255.0);
    }
    Some(((r / 255.0) as f32, (gs / 255.0) as f32, (b / 255.0) as f32, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(px: [u8; 4]) -> Cover {
        Cover {
            w: 4,
            h: 4,
            bgra: px.repeat(16),
        }
    }

    #[test]
    fn цвет_обложки() {
        // ярко-красная обложка — красный и остаётся
        let c = dominant(&cover([0, 0, 255, 255])).unwrap();
        assert!(c.0 > 0.99 && c.1 < 0.01 && c.2 < 0.01);
        // тёмно-синяя — осветляется, но остаётся синей
        let c = dominant(&cover([40, 0, 0, 255])).unwrap();
        assert!(c.2 > 0.99 && c.0 < 0.01);
        assert!(dominant(&Cover { w: 0, h: 0, bgra: vec![] }).is_none());
    }

    #[test]
    fn свечение_вспыхивает_и_гаснет() {
        let mut g = Glow::default();
        g.start(true);
        for _ in 0..100 {
            g.step(1.0 / 60.0);
        }
        assert!((g.a - 0.45).abs() < 0.01);
        assert!(g.done());
        g.start(false);
        for _ in 0..30 {
            g.step(1.0 / 60.0);
        }
        assert_eq!(g.a, 0.0);
        assert!(g.done());
    }
}
