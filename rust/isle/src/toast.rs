//! Плашка уведомления в чёлке: очередь, размер по тексту, отрисовка, что делать по клику.
//! Раскладка — как `ToastRow` в `MainWindow.xaml` C#-версии: поля 16, плитка значка 36 (углы 12), заголовок 15, текст 13.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::media::Cover;
use crate::notify::{self, Note};
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;
use windows_numerics::Matrix3x2;

const PAD: f32 = 16.0;
const TILE: f32 = 36.0;
const TILE_R: f32 = 12.0;
const GAP: f32 = 12.0;
const TILE_BG: Rgba = (0x0E as f32 / 255.0, 0x0E as f32 / 255.0, 0x10 as f32 / 255.0, 1.0);
const SUB: Rgba = (0x8B as f32 / 255.0, 0x8B as f32 / 255.0, 0x95 as f32 / 255.0, 1.0);
const BELL: &str = "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4";

const CHECK: &str = "M5 12.5l4.5 4.5L19 7.5";
const ALARM: Rgba = theme::status::ERROR;
/// кнопка «Ещё раз», зазор и круглая ✓
const AGAIN_W: f32 = 80.0;
const BTN: f32 = 32.0;
const BTN_GAP: f32 = 6.0;

/// Что сделать по клику на плашку.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// открыть ссылку из текста
    Url(String),
    /// открыть приложение-источник (AUMID)
    App(String),
    /// вернуть на полку убранные файлы
    Shelf(Vec<String>),
    /// вернуть удалённую заметку на её место
    Note(usize, Box<crate::notedata::Note>),
    None,
}

pub struct Shown {
    key: String,
    pub title: String,
    sub: String,
    sub_placeholder: bool,
    source: String,
    pub code: Option<String>,
    pub action: Action,
    /// звонок: выключается кликом; со временем — ещё и кнопки «Ещё раз» и ✓
    pub alarm: Option<Option<Duration>>,
    /// значок вместо колокольчика (плашки самого Isle) и его цвет
    glyph: Option<(ID2D1PathGeometry, Rgba)>,
    logo: Option<Arc<Cover>>,
    icon: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    pub w: f64,
    pub h: f64,
    dur: Duration,
}

/// Плашка самого Isle: «Скопировано», «Положено на полку»…
pub struct Status {
    pub title: String,
    pub sub: String,
    /// путь значка 24×24
    pub icon: &'static str,
    pub accent: Rgba,
    pub action: Action,
    pub ms: u64,
    /// показать, даже если открыта панель (когда она свернётся)
    pub important: bool,
}

pub struct Toasts {
    pub cur: Option<Shown>,
    queue: VecDeque<Shown>,
    /// повторы от того же отправителя подряд — «3 новых», а не очередь одинаковых
    repeats: HashMap<String, (u32, Instant)>,
    /// когда погасить текущую; None — не гасим (курсор над плашкой)
    until: Option<Instant>,
    kit: Kit,
    title_fmt: IDWriteTextFormat,
    src_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    sub_italic: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    check: ID2D1PathGeometry,
    since: Instant,
    bell: ID2D1PathGeometry,
}

impl Toasts {
    pub fn new(g: &Gfx) -> Result<Self> {
        let left = DWRITE_TEXT_ALIGNMENT_LEADING;
        let sub = |style| -> Result<IDWriteTextFormat> {
            let f = unsafe {
                g.dwrite.CreateTextFormat(
                    windows::core::w!("Segoe UI Variable Text"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    style,
                    DWRITE_FONT_STRETCH_NORMAL,
                    13.0,
                    windows::core::w!("ru-ru"),
                )?
            };
            unsafe {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                let sign = g.dwrite.CreateEllipsisTrimmingSign(&f)?;
                let t = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                f.SetTrimming(&t, &sign)?;
            }
            Ok(f)
        };
        Ok(Self {
            cur: None,
            queue: VecDeque::new(),
            repeats: HashMap::new(),
            until: None,
            kit: Kit::new(g)?,
            title_fmt: ui::one_line(g, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, left)?,
            src_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, left)?,
            sub_fmt: sub(DWRITE_FONT_STYLE_NORMAL)?,
            sub_italic: sub(DWRITE_FONT_STYLE_ITALIC)?,
            btn_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            check: ui::geo(g, CHECK)?,
            since: Instant::now(),
            bell: ui::geo(g, BELL)?,
        })
    }

    /// Новое уведомление. Возвращает true, если плашку надо показать сейчас (до этого ничего не показывали).
    pub fn push(&mut self, g: &Gfx, n: Note) -> bool {
        let key = format!("{}|{}", if n.app_id.is_empty() { &n.app } else { &n.app_id }, n.title);
        let now = Instant::now();
        let count = {
            let e = self.repeats.entry(key.clone()).or_insert((0, now));
            if !n.updated {
                // «подряд» — в пределах минуты
                e.0 = if now.duration_since(e.1) < Duration::from_secs(60) { e.0 + 1 } else { 1 };
            }
            e.1 = now;
            e.0.max(1)
        };
        self.repeats.retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(120));
        let mut s = build(n, key, count);
        if let Some(cur) = &self.cur
            && cur.key == s.key
        {
            // тот же отправитель — обновляем плашку на месте, без мигания
            s.icon = None;
            self.cur = Some(s);
            self.load_icon(g);
            self.restart();
            return false;
        }
        self.queue.retain(|q| q.key != s.key);
        self.queue.push_back(s);
        self.cur.is_none()
    }

    /// Плашка самого Isle — в очередь. `true` — сейчас ничего не показывается.
    pub fn status(&mut self, g: &Gfx, s: Status) -> bool {
        let (w, h) = size(&s.title, "", &s.sub);
        self.queue.push_back(Shown {
            key: format!("isle|{}", s.title),
            title: s.title,
            sub: s.sub,
            sub_placeholder: false,
            source: String::new(),
            code: None,
            action: s.action,
            alarm: None,
            glyph: ui::geo(g, s.icon).ok().map(|i| (i, s.accent)),
            logo: None,
            icon: None,
            w,
            h,
            dur: Duration::from_millis(s.ms),
        });
        self.cur.is_none()
    }

    /// Звонок таймера или напоминания: впереди всей очереди. `repeat` — длительность таймера для кнопки «Ещё раз».
    pub fn alarm(&mut self, g: &Gfx, title: &str, sub: &str, repeat: Option<Duration>) {
        let sub = match repeat {
            Some(_) => sub.to_string(),
            None if sub.is_empty() => "нажми, чтобы выключить".into(),
            None => format!("{} · нажми, чтобы выключить", truncate(sub, 160)),
        };
        let (mut w, h) = size(title, "", &sub);
        if repeat.is_some() {
            w += 128.0;
        }
        self.queue.retain(|q| q.alarm.is_none());
        self.queue.push_front(Shown {
            key: "alarm".into(),
            title: title.into(),
            sub,
            sub_placeholder: false,
            source: String::new(),
            code: None,
            action: Action::None,
            alarm: Some(repeat),
            glyph: ui::geo(g, BELL).ok().map(|i| (i, ALARM)),
            logo: None,
            icon: None,
            w,
            h,
            dur: crate::alarm::MAX,
        });
        self.since = Instant::now();
    }

    pub fn ringing(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.alarm.is_some())
    }

    /// Звонок выключили раньше, чем до него дошла очередь.
    pub fn drop_alarms(&mut self) {
        self.queue.retain(|q| q.alarm.is_none());
    }

    /// Время таймера, если точка — на кнопке «Ещё раз». Координаты — от угла плашки размером `w`×`h`.
    pub fn again_at(&self, x: f32, y: f32, w: f32, h: f32) -> Option<Duration> {
        let total = self.cur.as_ref()?.alarm??;
        let l = w - PAD - BTN - BTN_GAP - AGAIN_W;
        ((l..l + AGAIN_W).contains(&x) && (y - h / 2.0).abs() <= BTN / 2.0).then_some(total)
    }

    /// Доля красного в фоне звенящей чёлки: 1 → 0 → 1 за секунду.
    pub fn pulse(&self) -> f32 {
        wave(self.since, 1.04)
    }

    /// Следующая из очереди. None — очередь пуста, чёлка возвращается.
    pub fn next(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        self.cur = self.queue.pop_front();
        self.load_icon(g);
        self.restart();
        self.cur.as_ref().map(|c| (c.w, c.h))
    }

    /// Убрать всё (открыли панель — уведомления не показываем поверх неё).
    pub fn clear(&mut self) {
        self.cur = None;
        self.queue.clear();
        self.until = None;
    }

    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    fn restart(&mut self) {
        self.until = self.cur.as_ref().map(|c| Instant::now() + c.dur);
    }

    /// Курсор над плашкой — не гасим; ушёл — ещё 2,5 с на дочитать.
    pub fn hold(&mut self, on: bool) {
        // звонок гаснет только сам или по клику
        if self.cur.is_none() || self.ringing() {
            return;
        }
        if on {
            self.until = None;
        } else if self.until.is_none() {
            self.until = Some(Instant::now() + Duration::from_millis(2500));
        }
    }

    /// Время текущей вышло?
    pub fn expired(&self) -> bool {
        matches!(self.until, Some(t) if Instant::now() >= t)
    }

    fn load_icon(&mut self, g: &Gfx) {
        let Some(c) = &mut self.cur else { return };
        if c.icon.is_some() {
            return;
        }
        let Some(src) = c.logo.clone() else { return };
        match cover_bitmap(g, &src) {
            Ok(b) => unsafe {
                let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                };
                if let Ok(br) = g.ctx.CreateBitmapBrush(&b, Some(&props), None) {
                    c.icon = Some((b, br));
                }
            },
            Err(e) => crate::journal::debug("notify", &format!("значок не лёг в кадр: {e}")),
        }
    }

    /// Пересобрать значок под новую яркость белого (HDR, яркость SDR).
    pub fn rebuild(&mut self, g: &Gfx) {
        if let Some(c) = &mut self.cur {
            c.icon = None;
        }
        self.load_icon(g);
    }

    /// Нарисовать текущую плашку в прямоугольнике острова.
    pub fn draw(&self, g: &Gfx, x: f32, y: f32, w: f32, h: f32, alpha: f32) {
        let Some(c) = &self.cur else { return };
        if alpha <= 0.01 {
            return;
        }
        let k = &self.kit;
        let tl = x + PAD;
        let tt = y + (h - TILE) / 2.0;
        let rr = D2D1_ROUNDED_RECT {
            rect: gfx::rect(tl, tt, tl + TILE, tt + TILE),
            radiusX: TILE_R,
            radiusY: TILE_R,
        };
        unsafe { g.ctx.FillRoundedRectangle(&rr, k.color(g, TILE_BG, alpha)) };
        match &c.icon {
            Some((b, br)) => unsafe {
                // значок вписан в плитку целиком; мелкий не растягиваем больше чем до 3/4 плитки (мыло)
                let sz = b.GetSize();
                let side = sz.width.max(sz.height).max(1.0);
                let (mut dx, mut dy) = (96.0f32, 96.0f32);
                g.ctx.GetDpi(&mut dx, &mut dy);
                let px = side / (dx / 96.0).max(0.5); // родной размер значка в DIP
                let fit = if px < TILE - 4.0 {
                    (px * (TILE * 0.75 / px).max(1.0)).min(TILE)
                } else {
                    TILE
                };
                let s = fit / side;
                let (ox, oy) = (tl + (TILE - sz.width * s) / 2.0, tt + (TILE - sz.height * s) / 2.0);
                br.SetTransform(&Matrix3x2 {
                    m11: s,
                    m12: 0.0,
                    m21: 0.0,
                    m22: s,
                    m31: ox,
                    m32: oy,
                });
                br.SetOpacity(alpha);
                g.ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: gfx::rect(ox.max(tl), oy.max(tt), (ox + sz.width * s).min(tl + TILE), (oy + sz.height * s).min(tt + TILE)),
                        radiusX: TILE_R - 1.0,
                        radiusY: TILE_R - 1.0,
                    },
                    br,
                );
            },
            None => {
                let (geo, col) = c.glyph.as_ref().map_or((&self.bell, theme::ACCENT), |i| (&i.0, i.1));
                let (ix, iy) = (tl + (TILE - 17.0) / 2.0, tt + (TILE - 17.0) / 2.0);
                if c.alarm.is_some() {
                    // колокольчик качается вокруг своего верха и мигает
                    let ang = (0.5 - wave(self.since, 0.9)) * 2.0 * 22f32.to_radians();
                    let (sin, cos) = ang.sin_cos();
                    let (px, py) = (ix + 8.5, iy + 2.5);
                    let mut old = Matrix3x2::default();
                    unsafe {
                        g.ctx.GetTransform(&mut old);
                        let m = Matrix3x2 {
                            m11: cos,
                            m12: sin,
                            m21: -sin,
                            m22: cos,
                            m31: px - px * cos + py * sin,
                            m32: py - px * sin - py * cos,
                        };
                        g.ctx.SetTransform(&(m * old));
                    }
                    k.icon(g, geo, ix, iy, 17.0, 1.6, col, alpha * (0.3 + 0.7 * wave(self.since, 0.52)));
                    unsafe { g.ctx.SetTransform(&old) };
                } else {
                    k.icon(g, geo, ix, iy, 17.0, 1.6, col, alpha);
                }
            }
        }

        // текст: заголовок и источник в одной строке, под ними до двух строк текста
        let left = tl + TILE + GAP;
        let mut right = x + w - PAD;
        if let Some(Some(_)) = c.alarm {
            let (dl, bt) = (right - BTN, y + (h - BTN) / 2.0);
            k.fill_round(g, dl, bt, BTN, BTN, BTN / 2.0, theme::FG, alpha);
            k.icon(g, &self.check, dl + 8.0, bt + 8.0, 16.0, 2.4, theme::hex(0x08080A, 1.0), alpha);
            let al = dl - BTN_GAP - AGAIN_W;
            k.fill_round(g, al, bt, AGAIN_W, BTN, BTN / 2.0, theme::hex(0x2C2C33, 1.0), alpha);
            k.text(g, "Ещё раз", &self.btn_fmt, gfx::rect(al, bt, al + AGAIN_W, bt + BTN), theme::FG, alpha);
            right = al - 10.0;
        }
        let two = c.h > 70.0;
        let block = 20.0
            + if c.sub.is_empty() {
                0.0
            } else if two {
                36.0
            } else {
                18.0
            };
        let top = y + (h - block) / 2.0;
        let src_w = if c.source.is_empty() {
            0.0
        } else {
            measure(g, &c.source, &self.src_fmt).min(160.0) + 10.0
        };
        let title_w = measure(g, &c.title, &self.title_fmt).min(right - left - src_w).max(0.0);
        k.text(g, &c.title, &self.title_fmt, gfx::rect(left, top, left + title_w, top + 20.0), theme::FG, alpha);
        if src_w > 0.0 {
            let sl = left + title_w + 10.0;
            k.text(g, &c.source, &self.src_fmt, gfx::rect(sl, top + 1.0, right, top + 21.0), theme::MUTED, alpha);
        }
        if !c.sub.is_empty() {
            let fmt = if c.sub_placeholder { &self.sub_italic } else { &self.sub_fmt };
            let wide: Vec<u16> = c.sub.encode_utf16().collect();
            let r = gfx::rect(left, top + 20.0, right, top + block);
            unsafe {
                g.ctx.DrawText(
                    &wide,
                    fmt,
                    &r,
                    k.color(g, SUB, alpha),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
}

/// Плавные качели 1 → 0 → 1 с периодом `period` секунд.
fn wave(since: Instant, period: f32) -> f32 {
    (1.0 + (since.elapsed().as_secs_f32() / period * std::f32::consts::TAU).cos()) / 2.0
}

/// Ширина строки в DIP.
fn measure(g: &Gfx, s: &str, fmt: &IDWriteTextFormat) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        g.dwrite
            .CreateTextLayout(&wide, fmt, 2000.0, 40.0)
            .and_then(|l| {
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m).map(|_| m.widthIncludingTrailingWhitespace)
            })
            .unwrap_or(0.0)
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Плашка из уведомления — как `BuildToast` в C#.
fn build(n: Note, key: String, count: u32) -> Shown {
    let app = n.app.trim().to_string();
    let title = if n.title.trim().is_empty() { app.clone() } else { n.title.trim().to_string() };
    let body = n.body.trim().to_string();
    let placeholder = notify::placeholder(&body);
    let all = format!("{title} {body}");
    let (code, url) = if placeholder {
        (None, None)
    } else {
        (notify::find_code(&all), notify::find_url(&format!("{body} {title}")))
    };
    let mut source = if app.eq_ignore_ascii_case(&title) { String::new() } else { app.clone() };
    if count > 1 {
        source = format!(
            "{count} {}{}",
            notify::new_word(count),
            if source.is_empty() { String::new() } else { format!(" · {source}") }
        );
    }
    // у мессенджеров ссылка в тексте — часть переписки, клик открывает сам чат
    let messenger = ["telegram", "whatsapp", "discord", "viber", "signal", "slack", "teams", "вконтакте", "vk"]
        .iter()
        .any(|m| app.to_lowercase().contains(m));
    let action = match url {
        Some(u) if !messenger => Action::Url(u),
        _ if !n.app_id.is_empty() => Action::App(n.app_id.clone()),
        _ => Action::None,
    };
    let sub = truncate(&body, 220);
    let (w, h) = size(&title, &source, &sub);
    let secs = if count > 1 { 6 } else { 5 } + (body.chars().count() / 60).min(4) as u64;
    Shown {
        key,
        title,
        sub,
        sub_placeholder: placeholder,
        source,
        code,
        action,
        alarm: None,
        glyph: None,
        logo: n.logo,
        icon: None,
        w,
        h,
        dur: Duration::from_secs(secs),
    }
}

/// Размер плашки по длине текста — формула C#-версии (`RenderToast`).
fn size(title: &str, source: &str, sub: &str) -> (f64, f64) {
    let (tl, sl, bl) = (title.chars().count() as f64, source.chars().count() as f64, sub.chars().count() as f64);
    let head = tl + if sl > 0.0 { sl.min(22.0) * 0.8 + 2.0 } else { 0.0 };
    let text = head.max((bl * 0.86).min(44.0));
    let w = (TILE as f64 + 64.0 + text * 8.3).clamp(280.0, 460.0);
    let mut h = 64.0;
    // текст не влезает в строку — плашка выше на вторую строку
    if bl * 6.9 > w - PAD as f64 * 2.0 - TILE as f64 - GAP as f64 {
        h += 17.0;
    }
    (w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn размер_плашки() {
        assert_eq!(size("Hi", "", ""), (280.0, 64.0));
        let (w, h) = size("Иван", "Telegram", &"очень длинное сообщение ".repeat(6));
        assert_eq!(w, 460.0);
        assert_eq!(h, 81.0);
    }

    #[test]
    fn обрезка() {
        assert_eq!(truncate("абвгд", 10), "абвгд");
        assert_eq!(truncate("абвгд", 3), "аб…");
    }
}
