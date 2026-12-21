//! Вкладка «Главная»: карточка плеера — обложка со свечением, название, прогресс, кнопки.
//! Раскладка — как в `HomeView.xaml` C#-версии (колонка плеера 556 DIP, поля карточки 14).

use std::mem::ManuallyDrop;
use std::sync::Arc;

use crate::gfx::{self, Gfx};
use crate::hdr;
use crate::media::{Cover, Info, Repeat};
use crate::theme;
use crate::ui::{self, Kit};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

const PREV: &str = "M18 6v12l-8.5-6zM6 6v12";
const NEXT: &str = "M6 6v12l8.5-6zM18 6v12";
const PLAY: &str = "M8 5.5v13l10-6.5z";
const PAUSE: &str = "M8.5 5.5v13M15.5 5.5v13";
const SHUFFLE: &str =
    "M17 3l3 3-3 3M3 6h3.5c1.3 0 2.5.6 3.2 1.7l4.6 8.6c.7 1.1 1.9 1.7 3.2 1.7H20M17 15l3 3-3 3M3 18h3.5c1 0 1.9-.4 2.6-1M20 6h-3.5c-1 0-1.9.4-2.6 1";
const REPEAT: &str = "M17 2l3 3-3 3M4 11V9a4 4 0 0 1 4-4h12M7 22l-3-3 3-3M20 13v2a4 4 0 0 1-4 4H4";
const WAVE: &str = "M4 10v4M8 7v10M12 4.5v15M16 8v8M20 10.5v3";

/// Кнопки и зоны карточки плеера.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Shuffle,
    Prev,
    Play,
    Next,
    Repeat,
    /// Полоса прогресса; доля — где именно щёлкнули.
    Progress(u16),
}

// раскладка, DIP от левого верхнего угла содержимого вкладки
const CARD_W: f32 = 556.0;
const CARD_H: f32 = 276.0;
const PAD: f32 = 14.0;
const CX: f32 = PAD + (CARD_W - 2.0 * PAD) / 2.0; // ось карточки
const COVER: f32 = 84.0;
const COVER_T: f32 = 15.0;
const TRACK_L: f32 = PAD;
const TRACK_R: f32 = CARD_W - PAD;
const TRACK_Y: f32 = 185.0;
const BTN_Y: f32 = 239.0; // центр ряда кнопок

/// (центр x, полуширина) кнопок ряда управления.
fn button(h: Hit) -> (f32, f32) {
    match h {
        Hit::Shuffle => (CX - 97.0, 20.0),
        Hit::Prev => (CX - 53.0, 20.0),
        Hit::Play => (CX, 23.0),
        Hit::Next => (CX + 53.0, 20.0),
        Hit::Repeat => (CX + 97.0, 20.0),
        Hit::Progress(_) => (0.0, 0.0),
    }
}

pub struct Home {
    pub info: Info,
    icons: [ID2D1PathGeometry; 7],
    title_fmt: IDWriteTextFormat,
    artist_fmt: IDWriteTextFormat,
    source_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    blur: ID2D1Effect,
    glow_mask: ID2D1RadialGradientBrush,
    cover_src: Option<Arc<Cover>>,
    cover: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
}

impl Home {
    pub fn new(g: &Gfx) -> Result<Self> {
        let icons = [PREV, NEXT, PLAY, PAUSE, SHUFFLE, REPEAT, WAVE].map(|d| ui::geo(g, d));
        let icons = {
            let [a, b, c, d, e, f, h] = icons;
            [a?, b?, c?, d?, e?, f?, h?]
        };
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let blur = unsafe { g.ctx.CreateEffect(&CLSID_D2D1GaussianBlur)? };
        unsafe {
            // жёсткий край: размытие не «съедает» картинку к краям прозрачностью
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_BORDER_MODE_HARD.0.to_le_bytes(),
            )?;
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0.to_le_bytes(),
            )?;
        }
        // маска свечения: непрозрачно в центре, к краям сходит на нет
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                },
            },
        ];
        let glow_mask = unsafe {
            let coll = g.ctx.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            )?;
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES::default();
            g.ctx.CreateRadialGradientBrush(&props, None, &coll)?
        };
        Ok(Self {
            info: Info::default(),
            icons,
            title_fmt: ui::one_line(g, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, center)?,
            artist_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, center)?,
            source_fmt: ui::one_line(g, 9.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, center)?,
            time_fmt: ui::one_line(g, 10.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            badge_fmt: ui::one_line(g, 8.0, DWRITE_FONT_WEIGHT_BOLD, center)?,
            blur,
            glow_mask,
            cover_src: None,
            cover: None,
        })
    }

    /// Новое состояние плеера. Обложку пересобираем, только если она другая.
    pub fn set(&mut self, g: &Gfx, info: Info) {
        let same = match (&self.cover_src, &info.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        self.cover_src = info.cover.clone();
        self.info = info;
        if !same {
            self.rebuild(g);
        }
    }

    /// Пересобрать обложку под текущую яркость белого (после смены HDR/яркости SDR).
    pub fn rebuild(&mut self, g: &Gfx) {
        self.cover = None;
        let Some(c) = self.cover_src.clone() else { return };
        match cover_bitmap(g, &c) {
            Ok(b) => {
                unsafe { self.blur.SetInput(0, &b, true) };
                let brush = unsafe {
                    let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    };
                    g.ctx.CreateBitmapBrush(&b, Some(&props), None)
                };
                if let Ok(br) = brush {
                    self.cover = Some((b, br));
                }
            }
            Err(e) => crate::journal::debug("media", &format!("обложка не легла в кадр: {e}")),
        }
    }

    /// Нужна ли перерисовка раз в долю секунды: пока играет, бежит полоса и время.
    pub fn ticking(&self) -> bool {
        self.info.has_session && self.info.playing
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.info.has_session {
            return None;
        }
        if (TRACK_Y - 15.0..TRACK_Y + 15.0).contains(&y) && (TRACK_L - 4.0..TRACK_R + 4.0).contains(&x) && self.info.dur > 0.0 {
            let f = ((x - TRACK_L) / (TRACK_R - TRACK_L)).clamp(0.0, 1.0);
            return Some(Hit::Progress((f * 1000.0) as u16));
        }
        if (BTN_Y - 20.0..BTN_Y + 20.0).contains(&y) {
            for h in [Hit::Shuffle, Hit::Prev, Hit::Play, Hit::Next, Hit::Repeat] {
                let (cx, r) = button(h);
                if (x - cx).abs() < r {
                    return Some(h);
                }
            }
        }
        None
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let i = &self.info;
        let card = D2D1_ROUNDED_RECT {
            rect: gfx::rect(ox, oy, ox + CARD_W, oy + CARD_H),
            radiusX: 16.0,
            radiusY: 16.0,
        };
        unsafe { g.ctx.FillRoundedRectangle(&card, k.color(g, theme::CARD, alpha)) };
        if let Err(e) = self.glow(g, &card, ox, oy, alpha) {
            crate::journal::debug("media", &format!("свечение: {e}"));
        }
        k.stroke_round(g, ox, oy, CARD_W, CARD_H, 16.0, theme::CARD_BORDER, alpha);

        // обложка
        let (cl, ct) = (ox + CX - COVER / 2.0, oy + COVER_T);
        let rr = D2D1_ROUNDED_RECT {
            rect: gfx::rect(cl, ct, cl + COVER, ct + COVER),
            radiusX: 14.0,
            radiusY: 14.0,
        };
        match &self.cover {
            Some((b, br)) => unsafe {
                // как UniformToFill: короткая сторона во всю обложку, лишнее обрезается по центру
                let sz = b.GetSize();
                let s = COVER / sz.width.min(sz.height);
                let m = Matrix3x2 {
                    m11: s,
                    m12: 0.0,
                    m21: 0.0,
                    m22: s,
                    m31: cl + (COVER - sz.width * s) / 2.0,
                    m32: ct + (COVER - sz.height * s) / 2.0,
                };
                br.SetTransform(&m);
                br.SetOpacity(alpha);
                g.ctx.FillRoundedRectangle(&rr, br);
            },
            None => {
                unsafe { g.ctx.FillRoundedRectangle(&rr, k.color(g, theme::PLATE, alpha)) };
                k.icon(
                    g,
                    &self.icons[6],
                    cl + (COVER - 26.0) / 2.0,
                    ct + (COVER - 26.0) / 2.0,
                    26.0,
                    1.75,
                    theme::MUTED,
                    alpha,
                );
            }
        }

        // название, исполнитель, плеер
        let (title, artist) = if i.has_session && !i.title.is_empty() {
            (i.title.as_str(), i.artist.as_str())
        } else {
            ("Включи музыку в любом плеере", "Spotify, браузер, Яндекс Музыка…")
        };
        let (tl, tr) = (ox + CX - 165.0, ox + CX + 165.0);
        k.text(g, title, &self.title_fmt, gfx::rect(tl, oy + 109.0, tr, oy + 129.0), theme::FG, alpha);
        k.text(g, artist, &self.artist_fmt, gfx::rect(tl, oy + 131.0, tr, oy + 147.0), theme::MUTED, alpha);
        if i.has_session && !i.source.is_empty() {
            k.text(
                g,
                &i.source.to_uppercase(),
                &self.source_fmt,
                gfx::rect(tl, oy + 150.0, tr, oy + 162.0),
                theme::MUTED,
                alpha,
            );
        }

        // прогресс
        let pos = i.live_pos();
        let frac = if i.dur > 0.0 { (pos / i.dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let (l, r, y) = (ox + TRACK_L, ox + TRACK_R, oy + TRACK_Y);
        let hov_track = matches!(hover, Some(Hit::Progress(_)));
        let th = if hov_track { 6.0 } else { 4.0 };
        k.fill_round(g, l, y - th / 2.0, r - l, th, th / 2.0, theme::TRACK, alpha);
        if frac > 0.0 {
            k.fill_round(g, l, y - th / 2.0, ((r - l) * frac).max(th), th, th / 2.0, theme::ACCENT, alpha);
        }
        if hov_track {
            k.circle(g, l + (r - l) * frac, y, 6.0, theme::FG, alpha);
        }
        let t = gfx::rect(l, oy + 203.0, r, oy + 216.0);
        k.text(g, &clock(pos), &self.time_fmt, t, theme::TIME, alpha);
        let rest = clock(i.dur);
        let wide: Vec<u16> = rest.encode_utf16().collect();
        unsafe {
            if let Ok(lay) = g.dwrite.CreateTextLayout(&wide, &self.time_fmt, r - l, 13.0) {
                let _ = lay.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                g.ctx
                    .DrawTextLayout(gfx::pt(l, oy + 203.0), &lay, k.color(g, theme::TIME, alpha), D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }

        // кнопки
        let by = oy + BTN_Y;
        for h in [Hit::Shuffle, Hit::Prev, Hit::Next, Hit::Repeat] {
            let (cx, _) = button(h);
            let cx = ox + cx;
            let on = match h {
                Hit::Shuffle => i.shuffle == Some(true),
                Hit::Repeat => matches!(i.repeat, Some(Repeat::All | Repeat::One)),
                _ => false,
            };
            if hover == Some(h) {
                k.fill_round(g, cx - 16.0, by - 16.0, 32.0, 32.0, 10.0, theme::TAB_HOVER, alpha);
            }
            match h {
                Hit::Prev | Hit::Next => {
                    let ic = if h == Hit::Prev { &self.icons[0] } else { &self.icons[1] };
                    k.icon(g, ic, cx - 8.5, by - 8.5, 17.0, 1.75, theme::FG, alpha);
                }
                _ => {
                    // включено — подложка, яркая иконка и точка снизу; выключено — приглушено
                    if on {
                        k.fill_round(g, cx - 15.0, by - 15.0, 30.0, 30.0, 10.0, theme::ACCENT, alpha * 0.14);
                        k.circle(g, cx, by + 13.0, 2.0, theme::ACCENT, alpha);
                    }
                    let (fg, a) = if on { (theme::ACCENT, 1.0) } else { (theme::MUTED, 0.6) };
                    let ic = if h == Hit::Shuffle { &self.icons[4] } else { &self.icons[5] };
                    k.icon(g, ic, cx - 8.0, by - 8.0, 16.0, 2.0, fg, alpha * a);
                    if h == Hit::Repeat && i.repeat == Some(Repeat::One) {
                        // «1» в кружке — повтор одного трека
                        k.circle(g, cx + 9.5, by - 9.5, 5.5, theme::ACCENT, alpha);
                        let r = gfx::rect(cx + 4.0, by - 15.5, cx + 15.0, by - 3.5);
                        k.text(g, "1", &self.badge_fmt, r, theme::BG, alpha);
                    }
                }
            }
        }
        // «играть / пауза» — белый круг
        let pa = if hover == Some(Hit::Play) { 0.88 } else { 1.0 };
        k.circle(g, ox + CX, by, 21.0, theme::FG, alpha * pa);
        let ic = if i.playing { &self.icons[3] } else { &self.icons[2] };
        k.icon(g, ic, ox + CX - 8.0, by - 8.0, 16.0, 2.4, theme::BG, alpha);
    }

    /// Размытая обложка за карточкой: цветное свечение, к краям гаснет.
    fn glow(&self, g: &Gfx, card: &D2D1_ROUNDED_RECT, ox: f32, oy: f32, alpha: f32) -> Result<()> {
        let Some((b, _)) = &self.cover else { return Ok(()) };
        // поле свечения: внутренняя область карточки, раздвинутая на 30 слева, 40 сверху и снизу, 10 справа
        let (gl, gt, gr, gb) = (ox + PAD - 30.0, oy + PAD - 40.0, ox + CARD_W - PAD + 10.0, oy + CARD_H - PAD + 40.0);
        let (gw, gh) = (gr - gl, gb - gt);
        unsafe {
            let sz = b.GetSize();
            let s0 = (gw / sz.width).max(gh / sz.height);
            // радиус 70 в WPF ≈ стандартное отклонение 23; размываем до увеличения — в точках картинки
            self.blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &(23.0 / s0).to_le_bytes(),
            )?;
            self.glow_mask.SetCenter(Vector2 {
                x: gl + gw * 0.5,
                y: gt + gh * 0.45,
            });
            self.glow_mask.SetGradientOriginOffset(Vector2 { x: 0.0, y: 0.0 });
            self.glow_mask.SetRadiusX(gw * 0.55);
            self.glow_mask.SetRadiusY(gh * 0.6);
            let mask = g.factory.CreateRoundedRectangleGeometry(card)?;
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: gfx::rect(-1e6, -1e6, 1e6, 1e6),
                geometricMask: ManuallyDrop::new(Some(mask.cast()?)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 0.55 * alpha,
                opacityBrush: ManuallyDrop::new(Some(self.glow_mask.cast()?)),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            g.ctx.PushLayer(&params, None);
            let mut old = Matrix3x2::default();
            g.ctx.GetTransform(&mut old);
            // настоящие границы результата размытия (в DIP) — по ним и растягиваем на всё поле
            let img = self.blur.GetOutput()?;
            g.ctx.SetTransform(&Matrix3x2::identity());
            let bb = g.ctx.GetImageLocalBounds(&img)?;
            let (bw, bh) = ((bb.right - bb.left).max(1.0), (bb.bottom - bb.top).max(1.0));
            let s = (gw / bw).max(gh / bh);
            let m = Matrix3x2 {
                m11: s,
                m12: 0.0,
                m21: 0.0,
                m22: s,
                m31: gl + (gw - bw * s) / 2.0 - bb.left * s,
                m32: gt + (gh - bh * s) / 2.0 - bb.top * s,
            };
            g.ctx.SetTransform(&(m * old));
            g.ctx
                .DrawImage(&img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            g.ctx.SetTransform(&old);
            g.ctx.PopLayer();
            drop(ManuallyDrop::into_inner(params.geometricMask));
            drop(ManuallyDrop::into_inner(params.opacityBrush));
        }
        Ok(())
    }
}

/// 3:07, 1:02:33.
fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// f32 → половинная точность (для неотрицательных конечных чисел, как здесь).
fn half(v: f32) -> u16 {
    let b = v.to_bits();
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let mant = b & 0x7f_ffff;
    if v <= 0.0 || exp < -10 {
        0
    } else if exp <= 0 {
        ((mant | 0x80_0000) >> (14 - exp)) as u16
    } else if exp >= 31 {
        0x7c00
    } else {
        let h = ((exp as u32) << 10) | (mant >> 13);
        (h + ((mant >> 12) & 1)) as u16
    }
}

/// Обложка в кадр: sRGB → линейный свет × уровень белого SDR, половинная точность (как весь кадр в HDR).
pub fn cover_bitmap(g: &Gfx, c: &Cover) -> Result<ID2D1Bitmap1> {
    let lut: Vec<u16> = (0..256).map(|v| half(hdr::linear(v as f32 / 255.0) * g.white)).collect();
    let mut px = Vec::with_capacity((c.w * c.h * 4) as usize);
    for p in c.bgra.as_chunks::<4>().0 {
        let a = p[3];
        let ch = |v: u8| {
            if a == 255 {
                lut[v as usize]
            } else if a == 0 {
                0
            } else {
                // умноженная альфа: линеаризуем сам цвет, потом умножаем обратно
                let af = a as f32 / 255.0;
                half(hdr::linear((v as f32 / 255.0 / af).min(1.0)) * g.white * af)
            }
        };
        px.extend_from_slice(&[ch(p[2]), ch(p[1]), ch(p[0]), half(a as f32 / 255.0)]);
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    unsafe {
        g.ctx
            .CreateBitmap(D2D_SIZE_U { width: c.w, height: c.h }, Some(px.as_ptr().cast()), c.w * 8, &props)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn половинная_точность() {
        assert_eq!(half(1.0), 0x3c00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(2.0), 0x4000);
        assert_eq!(half(0.0), 0);
        assert_eq!(half(65504.0), 0x7bff);
    }

    #[test]
    fn время() {
        assert_eq!(clock(187.4), "3:07");
        assert_eq!(clock(3753.0), "1:02:33");
        assert_eq!(clock(-1.0), "0:00");
    }
}
