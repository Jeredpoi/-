//! Вкладка «Погода»: слева карточка «сейчас» на цветном фоне по погоде, справа почасовой и недельный прогноз.
//! Раскладка — как в `WeatherView.xaml` C#-версии: карточка 240 DIP, зазор 12, поля 16; значки — рисованные (`WeatherGlyph`).

use std::sync::Arc;

use crate::gfx::{self, Gfx};
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use crate::weather::{self, Data, Snap};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{Interface, Result};
use windows_numerics::Matrix3x2;

/// Кнопки и зоны вкладки.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// «Обновить» в углу карточки.
    Refresh,
    /// Значок с температурой — подробный прогноз в системном приложении «Погода».
    OpenApp,
    /// «Повторить» при ошибке.
    Retry,
    /// «Выбрать город» при ошибке.
    PickCity,
}

// раскладка, DIP от левого верхнего угла содержимого вкладки
const H: f32 = 400.0; // высота содержимого: панель 470 − полоса вкладок − нижнее поле
const HERO_W: f32 = 240.0;
const M: f32 = 16.0; // поля карточки
const IN_W: f32 = HERO_W - 2.0 * M;
const HEAD_H: f32 = 28.0;
const TEMP_Y: f32 = M + HEAD_H + 8.0;
const TEMP_H: f32 = 66.0;
const DESC_Y: f32 = TEMP_Y + TEMP_H;
const ACT_Y: f32 = DESC_Y + 20.0 + 8.0;
const ACT_H: f32 = 30.0;
const RIGHT_X: f32 = HERO_W + 12.0;
const RIGHT_W: f32 = crate::panel::CONTENT_W - RIGHT_X;
const HOURS_H: f32 = 76.0;
const DAYS_Y: f32 = HOURS_H + 10.0;
const ROW_H: f32 = 36.0;
const RETRY_W: f32 = 92.0;
const PICK_W: f32 = 112.0;

const REFRESH: &str = "M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4.5v4.5H15";
const CLOUD: &str = "M 6,17 C 3.6,17 2,15.3 2,13.3 C 2,11.3 3.6,9.8 5.6,9.7 C 6.3,7 8.7,5 11.6,5 C 14.4,5 16.7,6.9 17.3,9.5 C 19.6,9.6 21.5,11.4 21.5,13.6 C 21.5,15.5 20,17 18,17 Z";
const BOLT: &str = "M 12.8,13 L 9.6,18.4 L 12,18.4 L 10.6,23 L 15,16.8 L 12.6,16.8 L 14.2,13 Z";
const SUN_HALF: &str = "M1,12 A6,6 0 0 1 13,12 Z";
const SUN_LINE: &str = "M0,14.5 L14,14.5";
const ARROW_UP: &str = "M7,5 L7,0 M5,2 L7,0 L9,2";
const ARROW_DOWN: &str = "M7,0 L7,5 M5,3 L7,5 L9,3";

const fn rgb(v: u32, a: f32) -> Rgba {
    (
        ((v >> 16) & 0xff) as f32 / 255.0,
        ((v >> 8) & 0xff) as f32 / 255.0,
        (v & 0xff) as f32 / 255.0,
        a,
    )
}
const SUN: Rgba = rgb(0xFFC94A, 1.0);
const MOON: Rgba = rgb(0xF4E7B8, 1.0);
const CLOUD_LIGHT: Rgba = rgb(0xE8EEF5, 1.0);
const CLOUD_DARK: Rgba = rgb(0x9AA3B5, 1.0);
const DROP: Rgba = rgb(0x7CC4FF, 1.0);
const BOLT_C: Rgba = rgb(0xFFE05A, 1.0);
const ICE: Rgba = rgb(0xC8E8FF, 1.0);
const HEAT: Rgba = rgb(0xFF9A4A, 170.0 / 255.0);
const FOG: Rgba = rgb(0xD6DDE5, 200.0 / 255.0);
const WHITE: Rgba = rgb(0xFFFFFF, 1.0);
const HERO_FG: Rgba = rgb(0xF2F2F5, 1.0);
const HERO_SUB: Rgba = rgb(0xE4E4EA, 1.0);
const SUNRISE: Rgba = rgb(0xFFC857, 1.0);
const SUNSET: Rgba = rgb(0xFF8A5C, 1.0);
const DATE: Rgba = rgb(0xA4A4AF, 1.0);
const BAR_FROM: Rgba = rgb(0x55555F, 1.0);
const BAR_TO: Rgba = rgb(0xECECF1, 1.0);
/// Кадр анимации значков, который рисуем (значки пока неподвижны): капли, хлопья и молния — в удачных местах.
const T0: f64 = 0.25;

/// Фон карточки по погоде: (верх, низ) — как `Palette` в C#-версии.
fn palette(code: i32, day: bool) -> (Rgba, Rgba) {
    let (a, b) = match code {
        0 if day => (0x1670B8, 0xF08C5C),
        0 => (0x1C255B, 0x684288),
        71..=77 | 85 | 86 => (0x3576A8, 0x83BDCF),
        c if c >= 95 => (0x3D387D, 0xC25C82),
        51..=67 | 80..=82 => (0x165680, 0x43A0AC),
        45 | 48 => (0x4A6175, 0x88A2A8),
        1..=3 => (0x3B5A91, 0x8078A7),
        _ => (0x2D557E, 0x6294A6),
    };
    (rgb(a, 1.0), rgb(b, 1.0))
}

struct Fmts {
    city: IDWriteTextFormat,
    sun: IDWriteTextFormat,
    temp: IDWriteTextFormat,
    desc: IDWriteTextFormat,
    small_b: IDWriteTextFormat,
    small: IDWriteTextFormat,
    label: IDWriteTextFormat,
    value: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    btn2: IDWriteTextFormat,
    hour_t: IDWriteTextFormat,
    hour_v: IDWriteTextFormat,
    day: IDWriteTextFormat,
    date: IDWriteTextFormat,
    min: IDWriteTextFormat,
    max: IDWriteTextFormat,
    prec: IDWriteTextFormat,
    prob: IDWriteTextFormat,
    foot: IDWriteTextFormat,
}

struct Geos {
    cloud: ID2D1PathGeometry,
    bolt: ID2D1PathGeometry,
    moon_big: ID2D1PathGeometry,
    moon_small: ID2D1PathGeometry,
    refresh: ID2D1PathGeometry,
    sun_half: ID2D1PathGeometry,
    sun_line: ID2D1PathGeometry,
    up: ID2D1PathGeometry,
    down: ID2D1PathGeometry,
}

pub struct WeatherView {
    pub snap: Snap,
    f: Fmts,
    geo: Geos,
    round: ID2D1StrokeStyle1,
    // ширины подписей, посчитанные при смене данных
    sunrise_w: f32,
    sunset_w: f32,
    prob_w: Vec<f32>,
}

/// Луна-серп: круг без смещённого круга (в сетке 24×24).
fn crescent(g: &Gfx, cx: f32, cy: f32, k: f32) -> Result<ID2D1PathGeometry> {
    unsafe {
        let ell = |x: f32, y: f32, r: f32| {
            g.factory.CreateEllipseGeometry(&D2D1_ELLIPSE {
                point: gfx::pt(x, y),
                radiusX: r,
                radiusY: r,
            })
        };
        let a = ell(cx, cy, 6.0 * k)?;
        let b = ell(cx + 3.4 * k, cy - 2.2 * k, 5.2 * k)?;
        let path = g.factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        a.CombineWithGeometry(&b, D2D1_COMBINE_MODE_EXCLUDE, None, 0.05, &sink)?;
        sink.Close()?;
        path.cast()
    }
}

fn fill_geo(g: &Gfx, d: &str) -> Result<ID2D1PathGeometry> {
    crate::svgpath::geometry(&g.factory, &crate::svgpath::parse(d), 1.0, 0.0, 0.0, true)
}

fn measure(g: &Gfx, f: &IDWriteTextFormat, s: &str) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let Ok(layout) = g.dwrite.CreateTextLayout(&wide, f, 1000.0, 100.0) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut m).is_err() {
            return 0.0;
        }
        m.widthIncludingTrailingWhitespace.ceil()
    }
}

impl WeatherView {
    pub fn new(g: &Gfx) -> Result<Self> {
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let trail = DWRITE_TEXT_ALIGNMENT_TRAILING;
        let (n, sb, b) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_WEIGHT_MEDIUM);
        let f = Fmts {
            city: ui::one_line(g, 12.0, n, lead)?,
            sun: ui::one_line(g, 12.0, sb, lead)?,
            temp: ui::one_line(g, 50.0, sb, lead)?,
            desc: ui::one_line(g, 14.0, b, lead)?,
            small_b: ui::one_line(g, 11.0, sb, lead)?,
            small: ui::one_line(g, 11.0, n, lead)?,
            label: ui::one_line(g, 10.0, n, lead)?,
            value: ui::one_line(g, 12.0, sb, lead)?,
            btn: ui::one_line(g, 13.0, sb, center)?,
            btn2: ui::one_line(g, 12.0, n, center)?,
            hour_t: ui::one_line(g, 10.0, n, center)?,
            hour_v: ui::one_line(g, 13.0, sb, center)?,
            day: ui::one_line(g, 12.0, n, lead)?,
            date: ui::one_line(g, 10.0, n, lead)?,
            min: ui::one_line(g, 12.0, n, trail)?,
            max: ui::one_line(g, 12.0, n, lead)?,
            prec: ui::one_line(g, 11.0, n, trail)?,
            prob: ui::one_line(g, 10.0, n, trail)?,
            foot: ui::one_line(g, 9.0, n, trail)?,
        };
        let geo = Geos {
            cloud: fill_geo(g, CLOUD)?,
            bolt: fill_geo(g, BOLT)?,
            moon_big: crescent(g, 12.0, 12.0, 1.0)?,
            moon_small: crescent(g, 15.5, 8.5, 0.7)?,
            refresh: ui::geo(g, REFRESH)?,
            sun_half: fill_geo(g, SUN_HALF)?,
            sun_line: ui::geo(g, SUN_LINE)?,
            up: ui::geo(g, ARROW_UP)?,
            down: ui::geo(g, ARROW_DOWN)?,
        };
        let props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            ..Default::default()
        };
        let round = unsafe { g.factory.CreateStrokeStyle(&props, None)? };
        Ok(Self {
            snap: Snap::default(),
            f,
            geo,
            round,
            sunrise_w: 0.0,
            sunset_w: 0.0,
            prob_w: Vec::new(),
        })
    }

    /// Новые данные от сервиса.
    pub fn set(&mut self, g: &Gfx, snap: Snap) {
        if let Some(d) = &snap.data {
            let same = self.snap.data.as_ref().is_some_and(|o| Arc::ptr_eq(o, d));
            if !same {
                self.sunrise_w = measure(g, &self.f.sun, d.sunrise.as_deref().unwrap_or("—"));
                self.sunset_w = measure(g, &self.f.sun, d.sunset.as_deref().unwrap_or("—"));
                self.prob_w = d.days.iter().map(|day| measure(g, &self.f.prob, &prob_text(day.prob))).collect();
            }
        }
        self.snap = snap;
    }

    fn refresh_rect(&self) -> (f32, f32, f32, f32) {
        (M + IN_W - 28.0, M, 28.0, 28.0)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let inside = |(l, t, w, h): (f32, f32, f32, f32)| x >= l && x < l + w && y >= t && y < t + h;
        if inside(self.refresh_rect()) {
            return Some(Hit::Refresh);
        }
        if self.snap.data.is_some() {
            if inside((M, TEMP_Y, IN_W, TEMP_H)) {
                return Some(Hit::OpenApp);
            }
        } else if self.snap.error {
            if inside((M, ACT_Y, RETRY_W, ACT_H)) {
                return Some(Hit::Retry);
            }
            if inside((M + RETRY_W + 4.0, ACT_Y, PICK_W, ACT_H)) {
                return Some(Hit::PickCity);
            }
        }
        None
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        if let Err(e) = self.draw_hero(g, k, ox, oy, hover, alpha) {
            crate::journal::debug("weather", &format!("карточка: {e}"));
        }
        g.ground.set(gfx::DARK);
        let data = self.snap.data.as_deref();
        self.draw_hours(g, k, ox + RIGHT_X, oy, data, alpha);
        if let Err(e) = self.draw_days(g, k, ox + RIGHT_X, oy + DAYS_Y, data, alpha) {
            crate::journal::debug("weather", &format!("дни: {e}"));
        }
    }

    /// Текст с мягкой тенью (вместо DropShadowEffect): читается на любом фоне, от снега до заката.
    fn shadowed(&self, g: &Gfx, k: &Kit, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, c: Rgba, alpha: f32) {
        let sh = gfx::rect(r.left, r.top + 1.0, r.right, r.bottom + 1.0);
        k.text(g, s, f, sh, (0.0, 0.0, 0.0, 1.0), alpha * 0.45);
        k.text(g, s, f, r, c, alpha);
    }

    fn draw_hero(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) -> Result<()> {
        let data = self.snap.data.as_deref();
        let card = D2D1_ROUNDED_RECT {
            rect: gfx::rect(ox, oy, ox + HERO_W, oy + H),
            radiusX: 16.0,
            radiusY: 16.0,
        };
        // фон: цвет по погоде сверху вниз, поверх — тёмная подложка под текст
        let (top, bottom) = data.map(|d| palette(d.code, d.is_day)).unwrap_or((rgb(0x243246, 1.0), rgb(0x243246, 1.0)));
        let bg = linear(g, &[(0.0, top, alpha), (1.0, bottom, alpha)], (ox, oy), (ox, oy + H))?;
        // дальше рисуем не по чёрному, а по цветному небу — прозрачность считается под его яркость
        let sky = |c: Rgba| 0.2126 * c.0 + 0.7152 * c.1 + 0.0722 * c.2;
        let sky = (sky(top) + sky(bottom)) / 2.0;
        g.ground.set(sky);
        let shade = linear(
            g,
            &[
                (0.0, (0.0, 0.0, 0.0, 0x2E as f32 / 255.0), alpha),
                (0.55, (0.0, 0.0, 0.0, 0x52 as f32 / 255.0), alpha),
                (1.0, (0.0, 0.0, 0.0, 0x8A as f32 / 255.0), alpha),
            ],
            (ox, oy),
            (ox, oy + H),
        )?;
        unsafe {
            g.ctx.FillRoundedRectangle(&card, &bg);
            g.ctx.FillRoundedRectangle(&card, &shade);
        }
        g.ground.set(sky * 0.68); // небо под подложкой
        k.stroke_round(g, ox, oy, HERO_W, H, 16.0, theme::CARD_BORDER, alpha);

        let (l, r) = (ox + M, ox + M + IN_W);
        // шапка: город слева, восход/закат и «обновить» справа
        let (bx, by, bw, bh) = self.refresh_rect();
        if hover == Some(Hit::Refresh) {
            k.fill_round(g, ox + bx, oy + by, bw, bh, 8.0, theme::TAB_HOVER, alpha);
        }
        k.icon(g, &self.geo.refresh, ox + bx + 7.5, oy + by + 7.5, 13.0, 1.6, rgb(0xA1A1AB, 1.0), alpha);
        let head = |x0: f32, x1: f32| gfx::rect(x0, oy + M, x1, oy + M + HEAD_H);
        let mut city_r = r - 28.0 - 8.0;
        if let Some(d) = data {
            let row_w = 14.0 + 5.0 + self.sunrise_w + 8.0 + 14.0 + 5.0 + self.sunset_w;
            let mut x = r - 28.0 - 2.0 - row_w;
            city_r = x - 8.0;
            let iy = oy + M + (HEAD_H - 16.0) / 2.0;
            for (geo, c, text, w) in [
                (&self.geo.up, SUNRISE, d.sunrise.as_deref(), self.sunrise_w),
                (&self.geo.down, SUNSET, d.sunset.as_deref(), self.sunset_w),
            ] {
                self.sun_icon(g, k, geo, x, iy, c, alpha);
                x += 19.0;
                self.shadowed(g, k, text.unwrap_or("—"), &self.f.sun, head(x, x + w + 2.0), HERO_FG, alpha);
                x += w + 8.0;
            }
        }
        self.shadowed(g, k, &self.snap.city, &self.f.city, head(l, city_r.max(l + 20.0)), HERO_SUB, alpha);

        // значок и температура
        let ty = oy + TEMP_Y;
        let kind = data.map(|d| weather::kind_for(d.code, d.is_day, d.temp, d.wind)).unwrap_or("cloud");
        self.glyph(g, k, kind, l, ty + (TEMP_H - 54.0) / 2.0, 54.0, alpha);
        let temp = data.map(|d| format!("{}°", weather::deg(d.temp))).unwrap_or_else(|| "—".into());
        self.shadowed(g, k, &temp, &self.f.temp, gfx::rect(l + 64.0, ty, r, ty + TEMP_H), theme::FG, alpha);

        let line = |y: f32, h: f32| gfx::rect(l, oy + y, r, oy + y + h);
        let desc = match data {
            Some(d) => weather::describe(d.code).to_string(),
            None if self.snap.error => "Не удалось загрузить погоду. Проверь интернет".into(),
            None => "Загружаю погоду…".into(),
        };
        self.shadowed(g, k, &desc, &self.f.desc, line(DESC_Y, 20.0), theme::FG, alpha);

        let Some(d) = data else {
            if self.snap.error {
                // нет погоды: действия вместо одной строки об ошибке
                let ay = oy + ACT_Y;
                let ax = l;
                if hover == Some(Hit::Retry) {
                    k.fill_round(g, ax, ay, RETRY_W, ACT_H, 8.0, theme::TAB_HOVER, alpha);
                }
                if hover == Some(Hit::PickCity) {
                    k.fill_round(g, ax + RETRY_W + 4.0, ay, PICK_W, ACT_H, 8.0, theme::TAB_HOVER, alpha);
                }
                k.text(g, "Повторить", &self.f.btn, gfx::rect(ax, ay, ax + RETRY_W, ay + ACT_H), theme::ACCENT, alpha);
                let px = ax + RETRY_W + 4.0;
                k.text(g, "Выбрать город", &self.f.btn2, gfx::rect(px, ay, px + PICK_W, ay + ACT_H), theme::FG, alpha);
            }
            self.tiles(
                g,
                k,
                l,
                oy + DESC_Y + 83.0,
                3.0,
                7.0,
                [("Давление", "—"), ("Облака", "—"), ("Порывы", "—")],
                alpha,
            );
            self.tiles(
                g,
                k,
                l,
                oy + H - M - 41.0,
                4.0,
                6.0,
                [("Ветер", "—"), ("Влажность", "—"), ("Осадки", "—")],
                alpha,
            );
            return Ok(());
        };

        let mut y = DESC_Y + 20.0 + 3.0;
        self.shadowed(g, k, &d.summary, &self.f.small_b, line(y, 15.0), theme::FG, alpha);
        y += 15.0 + 2.0;
        let feels = format!("По ощущениям ≈ {}°", weather::deg(d.feels));
        self.shadowed(g, k, &feels, &self.f.small, line(y, 15.0), HERO_SUB, alpha);
        y += 15.0 + 3.0;
        let range = format!("Сегодня: {}° … {}°", weather::deg(d.today_min), weather::deg(d.today_max));
        self.shadowed(g, k, &range, &self.f.small, line(y, 15.0), HERO_SUB, alpha);
        y += 15.0 + 10.0;

        let pressure = if d.pressure > 0.0 {
            format!("{} гПа", d.pressure.round())
        } else {
            "—".into()
        };
        let cloud = if d.cloud < 0.0 {
            "—".into()
        } else {
            format!("{}\u{a0}%", d.cloud.round().clamp(0.0, 100.0))
        };
        let gust = if d.gust < 0.0 {
            "—".into()
        } else {
            format!("{} м/с", weather::num1(d.gust))
        };
        self.tiles(
            g,
            k,
            l,
            oy + y,
            3.0,
            7.0,
            [("Давление", &pressure), ("Облака", &cloud), ("Порывы", &gust)],
            alpha,
        );
        let wind_l = format!("Ветер {}", weather::wind_from(d.wind_deg));
        let wind = format!("{} м/с", weather::num1(d.wind));
        let hum = format!("{}\u{a0}%", d.humidity);
        let prec = format!("{} мм", weather::num1(d.precip));
        self.tiles(
            g,
            k,
            l,
            oy + H - M - 41.0,
            4.0,
            6.0,
            [(&wind_l, &wind), ("Влажность", &hum), ("Осадки", &prec)],
            alpha,
        );
        Ok(())
    }

    /// Ряд из трёх плашек «подпись / значение». `gap` — зазор между плашками, `pad` — поле сверху и снизу.
    fn tiles(&self, g: &Gfx, k: &Kit, x: f32, y: f32, gap: f32, pad: f32, items: [(&str, &str); 3], alpha: f32) {
        let w = (IN_W - 2.0 * gap) / 3.0;
        let h = pad * 2.0 + 13.0 + 16.0;
        for (i, (label, value)) in items.iter().enumerate() {
            let tx = x + i as f32 * (w + gap);
            k.fill_round(g, tx, y, w, h, 10.0, theme::PLATE, alpha);
            let (l, r) = (tx + 6.0, tx + w - 6.0);
            k.text(g, label, &self.f.label, gfx::rect(l, y + pad, r, y + pad + 13.0), theme::MUTED, alpha);
            k.text(g, value, &self.f.value, gfx::rect(l, y + pad + 13.0, r, y + pad + 29.0), theme::FG, alpha);
        }
    }

    /// Значок восхода/заката 14×16: полусолнце над чертой и стрелка.
    fn sun_icon(&self, g: &Gfx, k: &Kit, arrow: &ID2D1PathGeometry, x: f32, y: f32, c: Rgba, alpha: f32) {
        self.with(g, x, y, 1.0, || unsafe {
            let b = k.color(g, c, alpha);
            g.ctx.FillGeometry(&self.geo.sun_half, b, None);
            g.ctx.DrawGeometry(&self.geo.sun_line, b, 1.4, &self.round);
            g.ctx.DrawGeometry(arrow, b, 1.4, &self.round);
        });
    }

    /// Рисовать в своей системе координат: сдвиг (x, y) и масштаб `s`.
    fn with(&self, g: &Gfx, x: f32, y: f32, s: f32, f: impl FnOnce()) {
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
            f();
            g.ctx.SetTransform(&old);
        }
    }

    fn draw_hours(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, data: Option<&Data>, alpha: f32) {
        k.fill_round(g, ox, oy, RIGHT_W, HOURS_H, 16.0, theme::CARD, alpha);
        k.stroke_round(g, ox, oy, RIGHT_W, HOURS_H, 16.0, theme::CARD_BORDER, alpha);
        let Some(d) = data else { return };
        let n = d.hours.len().max(1) as f32;
        let cw = (RIGHT_W - 16.0) / n;
        for (i, h) in d.hours.iter().enumerate() {
            let x = ox + 8.0 + i as f32 * cw;
            let y = oy + 10.0;
            k.text(g, &h.label, &self.f.hour_t, gfx::rect(x, y, x + cw, y + 13.0), theme::MUTED, alpha);
            self.glyph(g, k, h.kind, x + (cw - 20.0) / 2.0, y + 16.0, 20.0, alpha);
            k.text(g, &h.temp, &self.f.hour_v, gfx::rect(x, y + 39.0, x + cw, y + 56.0), theme::FG, alpha);
        }
    }

    fn draw_days(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, data: Option<&Data>, alpha: f32) -> Result<()> {
        let h = H - DAYS_Y;
        k.fill_round(g, ox, oy, RIGHT_W, h, 16.0, theme::CARD, alpha);
        k.stroke_round(g, ox, oy, RIGHT_W, h, 16.0, theme::CARD_BORDER, alpha);
        let (l, r) = (ox + 14.0, ox + RIGHT_W - 14.0);
        k.text(
            g,
            "Прогноз Open-Meteo · модель по региону",
            &self.f.foot,
            gfx::rect(l, oy + h - 10.0 - 12.0, r, oy + h - 10.0),
            theme::MUTED,
            alpha,
        );
        let Some(d) = data else { return Ok(()) };
        // полоски «от минимума до максимума» — в общей шкале недели
        let gmin = d.days.iter().map(|x| x.min).fold(f64::INFINITY, f64::min);
        let gmax = d.days.iter().map(|x| x.max).fold(f64::NEG_INFINITY, f64::max);
        let span = (gmax - gmin).max(1.0);
        // колонки: день 72, значок 28, минимум 44, полоска *, максимум 44, осадки 120
        let bar_l = l + 72.0 + 28.0 + 44.0 + 4.0;
        let bar_r = r - 120.0 - 44.0 - 4.0;
        let bar_w = bar_r - bar_l;
        let bar = linear(g, &[(0.0, BAR_FROM, alpha), (1.0, BAR_TO, alpha)], (0.0, 0.0), (1.0, 0.0))?;
        for (i, day) in d.days.iter().enumerate() {
            let y = oy + 10.0 + i as f32 * ROW_H + 3.0;
            let mid = y + (ROW_H - 6.0) / 2.0;
            k.text(g, &day.name, &self.f.day, gfx::rect(l, y, l + 72.0, y + 16.0), theme::FG, alpha);
            k.text(g, &day.date, &self.f.date, gfx::rect(l, y + 17.0, l + 72.0, y + 30.0), DATE, alpha);
            self.glyph(g, k, day.kind, l + 72.0, mid - 9.0, 18.0, alpha);
            let mx = l + 100.0;
            let min = format!("{}°", weather::deg(day.min));
            k.text(g, &min, &self.f.min, gfx::rect(mx, mid - 9.0, mx + 44.0 - 8.0, mid + 9.0), theme::MUTED, alpha);
            k.fill_round(g, bar_l, mid - 2.5, bar_w, 5.0, 2.0, theme::TRACK, alpha);
            let bl = bar_l + ((day.min - gmin) / span) as f32 * bar_w;
            let bw = (((day.max - day.min) / span) as f32 * bar_w).max(6.0).min(bar_r - bl);
            unsafe {
                bar.SetStartPoint(gfx::pt(bl, 0.0));
                bar.SetEndPoint(gfx::pt(bl + bw, 0.0));
                let rr = D2D1_ROUNDED_RECT {
                    rect: gfx::rect(bl, mid - 2.5, bl + bw, mid + 1.5),
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                g.ctx.FillRoundedRectangle(&rr, &bar);
            }
            let xx = bar_r + 4.0 + 8.0;
            let max = format!("{}°", weather::deg(day.max));
            k.text(g, &max, &self.f.max, gfx::rect(xx, mid - 9.0, xx + 36.0, mid + 9.0), theme::FG, alpha);
            // осадки справа: «0,5 мм · 40 %»
            let pr = r - 6.0;
            let pw = self.prob_w.get(i).copied().unwrap_or(0.0);
            if day.prob > 0 {
                k.text(
                    g,
                    &prob_text(day.prob),
                    &self.f.prob,
                    gfx::rect(pr - pw - 4.0, mid - 9.0, pr, mid + 9.0),
                    theme::MUTED,
                    alpha * 0.75,
                );
            }
            if day.precip >= 0.1 {
                let tx = if day.prob > 0 { pr - pw - 4.0 } else { pr };
                let t = format!("{} мм", weather::num1(day.precip));
                k.text(g, &t, &self.f.prec, gfx::rect(tx - 90.0, mid - 9.0, tx, mid + 9.0), theme::MUTED, alpha);
            }
        }
        Ok(())
    }

    /// Рисованный значок погоды `size`×`size` (сетка 24×24, как `WeatherGlyph` в C#-версии).
    pub fn glyph(&self, g: &Gfx, k: &Kit, kind: &str, x: f32, y: f32, size: f32, alpha: f32) {
        let t = T0;
        self.with(g, x, y, size / 24.0, || {
            let cloud = |fill: Rgba, dy: f32, scale: f32, op: f32| {
                let (tx, ty) = (12.0 * (1.0 - scale), dy + 11.0 * (1.0 - scale));
                self.with(g, tx, ty, scale, || unsafe {
                    g.ctx.FillGeometry(&self.geo.cloud, k.color(g, fill, alpha * op), None);
                });
            };
            match kind {
                "sun" => self.sun(g, k, 12.0, 12.0, 1.0, t, alpha),
                "heat" => {
                    self.sun(g, k, 12.0, 10.0, 1.1, t, alpha);
                    self.heat(g, k, t, alpha);
                }
                "moon" => {
                    self.fill(g, k, &self.geo.moon_big, MOON, alpha);
                    for (sx, sy, ph) in [(19.0, 5.0, 0.0), (20.5, 12.0, 1.7), (16.0, 3.0, 3.1)] {
                        let a = 0.25 + 0.75 * (t * 2.2 + ph).sin().max(0.0);
                        k.circle(g, sx, sy, 0.8, MOON, alpha * a as f32);
                    }
                }
                "partly" => {
                    self.sun(g, k, 15.5, 8.5, 0.72, t, alpha);
                    cloud(CLOUD_LIGHT, 0.0, 1.0, 1.0);
                }
                "partly-night" => {
                    self.fill(g, k, &self.geo.moon_small, MOON, alpha);
                    cloud(CLOUD_LIGHT, 0.0, 1.0, 1.0);
                }
                "cloud" => {
                    cloud(CLOUD_DARK, -2.5, 0.65, 0.8);
                    cloud(CLOUD_LIGHT, 1.0, 1.0, 1.0);
                }
                "rain" => {
                    cloud(CLOUD_LIGHT, -2.0, 1.0, 1.0);
                    self.drops(g, k, 3, 1.1, t, alpha);
                }
                "shower" => {
                    cloud(CLOUD_DARK, -2.0, 1.0, 1.0);
                    self.drops(g, k, 5, 1.7, t, alpha);
                }
                "thunder" => {
                    cloud(CLOUD_DARK, -2.0, 1.0, 1.0);
                    self.drops(g, k, 3, 1.5, t, alpha);
                    self.fill(g, k, &self.geo.bolt, BOLT_C, alpha);
                }
                "hail" => {
                    cloud(CLOUD_DARK, -2.0, 1.0, 1.0);
                    for i in 0..4 {
                        let ph = (t * 1.4 + i as f64 * 0.27) % 1.0;
                        let bounce = if ph > 0.8 {
                            ((ph - 0.8) / 0.2 * std::f64::consts::PI).sin() * 1.2
                        } else {
                            0.0
                        };
                        let yy = 15.5 + ph.min(0.8) / 0.8 * 7.0 - bounce;
                        k.circle(g, 6.5 + i as f32 * 3.6, yy as f32, 1.1, ICE, alpha);
                    }
                    self.fill(g, k, &self.geo.bolt, BOLT_C, alpha);
                }
                "snow" => {
                    cloud(CLOUD_LIGHT, -2.0, 1.0, 1.0);
                    self.flakes(g, k, 4, t, alpha);
                }
                "sleet" => {
                    cloud(CLOUD_LIGHT, -2.0, 1.0, 1.0);
                    self.drops(g, k, 2, 1.2, t, alpha);
                    self.flakes(g, k, 2, t, alpha);
                }
                "fog" => {
                    cloud(CLOUD_LIGHT, -3.5, 0.8, 0.6);
                    for i in 0..3 {
                        let shift = ((t * 0.9 + i as f64 * 1.6).sin() * 2.2) as f32;
                        let yy = 15.0 + i as f32 * 3.0;
                        let o = (i % 2) as f32 * 2.0;
                        self.line(g, k, (4.0 + shift + o, yy), (19.0 + shift - o, yy), 1.6, FOG, alpha);
                    }
                }
                "wind" => self.wind(g, k, t, alpha),
                "frost" => {
                    for i in 0..6 {
                        let a = i as f32 * std::f32::consts::PI / 3.0;
                        let end = (12.0 + a.cos() * 8.0, 12.0 + a.sin() * 8.0);
                        self.line(g, k, (12.0, 12.0), end, 1.4, ICE, alpha);
                        let mid = (12.0 + a.cos() * 5.0, 12.0 + a.sin() * 5.0);
                        for s in [0.8f32, -0.8] {
                            self.line(g, k, mid, (mid.0 + (a + s).cos() * 2.0, mid.1 + (a + s).sin() * 2.0), 1.4, ICE, alpha);
                        }
                    }
                }
                _ => cloud(CLOUD_LIGHT, 0.0, 1.0, 1.0),
            }
        });
    }

    fn fill(&self, g: &Gfx, k: &Kit, geo: &ID2D1PathGeometry, c: Rgba, alpha: f32) {
        unsafe { g.ctx.FillGeometry(geo, k.color(g, c, alpha), None) };
    }

    fn line(&self, g: &Gfx, k: &Kit, a: (f32, f32), b: (f32, f32), w: f32, c: Rgba, alpha: f32) {
        unsafe { g.ctx.DrawLine(gfx::pt(a.0, a.1), gfx::pt(b.0, b.1), k.color(g, c, alpha), w, &self.round) };
    }

    fn sun(&self, g: &Gfx, k: &Kit, cx: f32, cy: f32, s: f32, t: f64, alpha: f32) {
        let angle = t * 25.0;
        let pulse = 1.0 + (t * 2.4).sin() * 0.08;
        for i in 0..8 {
            let a = ((angle + i as f64 * 45.0) * std::f64::consts::PI / 180.0) as f32;
            let r1 = 6.2 * s;
            let r2 = ((8.6 + (t * 3.0 + i as f64).sin() * 0.5) * pulse) as f32 * s;
            self.line(
                g,
                k,
                (cx + a.cos() * r1, cy + a.sin() * r1),
                (cx + a.cos() * r2, cy + a.sin() * r2),
                1.5 * s,
                SUN,
                alpha,
            );
        }
        k.circle(g, cx, cy, 4.6 * s, SUN, alpha);
    }

    fn drops(&self, g: &Gfx, k: &Kit, count: usize, speed: f64, t: f64, alpha: f32) {
        for i in 0..count {
            let x = 6.0 + i as f32 * (12.0 / (count.max(2) - 1) as f32);
            let ph = ((t * speed + i as f64 * 0.37) % 1.0) as f32;
            let y = 15.5 + ph * 7.0;
            self.line(g, k, (x - ph * 0.8, y), (x - 0.8 - ph * 0.8, y + 2.6), 1.2, DROP, alpha * (1.0 - ph));
        }
    }

    fn flakes(&self, g: &Gfx, k: &Kit, count: usize, t: f64, alpha: f32) {
        for i in 0..count {
            let ph = (t * 0.45 + i as f64 * 0.29) % 1.0;
            let x = 7.0 + i as f64 * (10.0 / (count.max(2) - 1) as f64) + (t * 2.0 + i as f64).sin() * 1.1;
            let y = 16.0 + ph * 7.5;
            k.circle(g, x as f32, y as f32, 1.05, WHITE, alpha * (1.0 - ph * 0.8) as f32);
        }
    }

    fn wind(&self, g: &Gfx, k: &Kit, t: f64, alpha: f32) {
        for i in 0..3 {
            let ph = (t * 0.8 + i as f64 * 0.33) % 1.0;
            let y = 7.0 + i as f32 * 5.0;
            let x0 = 2.0 + ph as f32 * 6.0;
            let len = 11.0 + if i == 1 { 4.0 } else { 0.0 };
            // линия и завиток вверх (полукруг радиусом 1,6)
            let d = format!("M{x0},{y} L{},{y} A1.6,1.6 0 1 0 {},{}", x0 + len, x0 + len, y - 3.2);
            if let Ok(geo) = crate::svgpath::geometry(&g.factory, &crate::svgpath::parse(&d), 1.0, 0.0, 0.0, false) {
                let a = (ph * std::f64::consts::PI).sin() as f32;
                unsafe { g.ctx.DrawGeometry(&geo, k.color(g, CLOUD_LIGHT, alpha * a), 1.5, &self.round) };
            }
        }
    }

    fn heat(&self, g: &Gfx, k: &Kit, t: f64, alpha: f32) {
        for i in 0..3 {
            let ph = (t * 0.5 + i as f64 * 0.33) % 1.0;
            let (x, y) = (7.0 + i as f32 * 5.0, 22.0 - ph as f32 * 4.0);
            let d = format!("M{x},{y} C{},{} {},{} {x},{}", x + 1.4, y - 0.8, x - 1.4, y - 1.6, y - 2.4);
            if let Ok(geo) = crate::svgpath::geometry(&g.factory, &crate::svgpath::parse(&d), 1.0, 0.0, 0.0, false) {
                let a = (ph * std::f64::consts::PI).sin() as f32;
                unsafe { g.ctx.DrawGeometry(&geo, k.color(g, HEAT, alpha * a), 1.1, &self.round) };
            }
        }
    }
}

fn prob_text(p: i32) -> String {
    format!("· {p}\u{a0}%")
}

/// Линейный градиент: остановки (позиция, цвет, прозрачность), от точки `a` к точке `b`.
pub fn linear(g: &Gfx, stops: &[(f32, Rgba, f32)], a: (f32, f32), b: (f32, f32)) -> Result<ID2D1LinearGradientBrush> {
    let st: Vec<D2D1_GRADIENT_STOP> = stops
        .iter()
        .map(|(p, c, al)| D2D1_GRADIENT_STOP {
            position: *p,
            color: g.srgb(c.0, c.1, c.2, c.3 * al),
        })
        .collect();
    unsafe {
        let coll = g.ctx.CreateGradientStopCollection(
            &st,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_16BPC_FLOAT,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: gfx::pt(a.0, a.1),
            endPoint: gfx::pt(b.0, b.1),
        };
        g.ctx.CreateLinearGradientBrush(&props, None, &coll)
    }
}
