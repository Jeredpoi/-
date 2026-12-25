//! Вкладка «Погода»: сверху города, слева карточка «сейчас» на живом фоне по погоде, справа часы, график осадков и неделя.
//! Раскладка — как в `WeatherView.xaml` C#-версии: карточка 240 DIP, зазор 12, поля 16; значки — рисованные (`WeatherGlyph`).

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::time::Instant;

use crate::edit::{Edit, Field};
use crate::gfx::{self, Gfx};
use crate::motion;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use crate::weather::{self, City, Data, Snap};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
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
    City(usize),
    /// × у выбранного города
    Drop(usize),
    Add,
    Field,
    /// строка о ближайшем явлении: целиком — в подсказке
    Summary,
    Feels,
    /// прогноз по часам (`false`) или на неделю
    Mode(bool),
    /// плитка: подробности в подсказке
    Wind,
    Uv,
    /// час графика осадков
    Rain(usize),
}

/// Что сделать приложению.
pub enum Act {
    /// показывают этот город (`None` — основной)
    Show(Option<City>),
    Refresh,
    Find(String),
    Save(Vec<City>),
    OpenApp,
    Settings,
}

// раскладка, DIP от левого верхнего угла содержимого вкладки
const CHIP_H: f32 = 28.0;
const TOP: f32 = CHIP_H + 8.0; // под городами
const H: f32 = 400.0 - TOP; // панель 470 − полоса вкладок − нижнее поле − города
const NAME_W: f32 = 110.0; // длиннее имя города не показываем
const FIELD_W: f32 = 170.0;
const HERO_W: f32 = 240.0;
const M: f32 = 16.0; // поля карточки
const IN_W: f32 = HERO_W - 2.0 * M;
const HEAD_H: f32 = 28.0;
const ICON_Y: f32 = M + HEAD_H + 6.0;
const TEMP_Y: f32 = ICON_Y + 54.0;
const TEMP_H: f32 = 62.0;
const DESC_Y: f32 = TEMP_Y + TEMP_H + 2.0;
const ACT_Y: f32 = DESC_Y + 20.0 + 8.0;
const ACT_H: f32 = 30.0;
/// плашка с ближайшим явлением внизу карточки
const NEWS_H: f32 = 50.0;
const NEWS_Y: f32 = H - M - 14.0 - 8.0 - NEWS_H;
const RIGHT_X: f32 = HERO_W + 12.0;
const RIGHT_W: f32 = crate::panel::CONTENT_W - RIGHT_X;
const HOURS_H: f32 = 98.0;
/// переключатель «Часы / Неделя»
const MODE_W: f32 = 78.0;
const MODE_X: f32 = RIGHT_W - 12.0 - MODE_W;
const MODE_H: f32 = 31.0;
const MODE_Y: f32 = (HOURS_H - MODE_H * 2.0 - 6.0) / 2.0;
const GAP: f32 = 8.0;
const TILE_W: f32 = (RIGHT_W - 2.0 * GAP) / 3.0;
const TILE_H: f32 = (H - HOURS_H - 2.0 * GAP) / 2.0;
/// поля плитки
const P: f32 = 14.0;
const RETRY_W: f32 = 92.0;
const PICK_W: f32 = 112.0;

const REFRESH: &str = "M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4.5v4.5H15";
const CLOUD: &str = "M 6,17 C 3.6,17 2,15.3 2,13.3 C 2,11.3 3.6,9.8 5.6,9.7 C 6.3,7 8.7,5 11.6,5 C 14.4,5 16.7,6.9 17.3,9.5 C 19.6,9.6 21.5,11.4 21.5,13.6 C 21.5,15.5 20,17 18,17 Z";
const BOLT: &str = "M 12.8,13 L 9.6,18.4 L 12,18.4 L 10.6,23 L 15,16.8 L 12.6,16.8 L 14.2,13 Z";
const PIN: &str = "M12 21s6.5-5.8 6.5-11a6.5 6.5 0 0 0-13 0c0 5.2 6.5 11 6.5 11zM12 7.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5";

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
const MINT: Rgba = rgb(0x5FD0A5, 1.0);
const BLUE: Rgba = rgb(0x7DB4F5, 1.0);
const VIOLET: Rgba = rgb(0x8B86F0, 1.0);
const CROSS: &str = "M7 7l10 10M17 7L7 17";
const PLUS: &str = "M12 6v12M6 12h12";
const RAIN_DROP: Rgba = rgb(0xC8E8FF, 205.0 / 255.0);
const HAZE: Rgba = rgb(0xE1E9F0, 45.0 / 255.0);
const GUST: Rgba = rgb(0xFFFFFF, 90.0 / 255.0);
/// Числа перетекают к новым столько секунд.
const COUNT: f32 = 0.45;
/// Появление вкладки: последняя строка недели и её полоска встают к этому времени.
const OPEN: f32 = 1.8;
/// Кадр неподвижных значков: капли, хлопья и молния — в удачных местах.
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
    temp: IDWriteTextFormat,
    desc: IDWriteTextFormat,
    small: IDWriteTextFormat,
    news: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    btn2: IDWriteTextFormat,
    hour_t: IDWriteTextFormat,
    hour_v: IDWriteTextFormat,
    day: IDWriteTextFormat,
    foot: IDWriteTextFormat,
    chip: IDWriteTextFormat,
    /// плитки: заголовок, крупное число, единица, подпись, стороны света
    head: IDWriteTextFormat,
    big: IDWriteTextFormat,
    unit: IDWriteTextFormat,
    note: IDWriteTextFormat,
    side: IDWriteTextFormat,
    note_r: IDWriteTextFormat,
}

/// Число, которое плавно идёт к новому значению.
#[derive(Clone, Copy, Default)]
struct Num {
    from: f64,
    to: f64,
    now: f64,
    t: f32,
}

impl Num {
    fn set(&mut self, to: f64, smooth: bool) {
        if smooth && self.to == to {
            return;
        }
        *self = Num {
            from: self.now,
            to,
            now: if smooth { self.now } else { to },
            t: if smooth { 0.0 } else { COUNT },
        };
    }

    fn step(&mut self, dt: f32) {
        self.t = (self.t + dt).min(COUNT);
        let p = motion::out(self.t / COUNT) as f64;
        self.now = if p >= 1.0 { self.to } else { self.from + (self.to - self.from) * p };
    }
}

/// Номера чисел в `WeatherView::nums`.
const TEMP: usize = 0;
const FEELS: usize = 1;
const WIND: usize = 2;
const HUM: usize = 3;
/// осадки за сутки
const PREC: usize = 4;

/// Случайное, но постоянное число 0…1 для `i`-й частицы.
fn rnd(i: usize, salt: usize) -> f64 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ (salt as u32).wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    x as f64 / u32::MAX as f64
}

/// Туда-обратно 0…1…0: в одну сторону `dur` секунд.
fn sway(t: f64, dur: f64) -> f64 {
    let p = (t / dur).rem_euclid(2.0);
    if p > 1.0 { 2.0 - p } else { p }
}

fn quint(p: f32) -> f32 {
    1.0 - (1.0 - p).powi(5)
}

struct Geos {
    puff: ID2D1Geometry,
    cross: ID2D1PathGeometry,
    plus: ID2D1PathGeometry,
    cloud: ID2D1PathGeometry,
    bolt: ID2D1PathGeometry,
    moon_big: ID2D1PathGeometry,
    moon_small: ID2D1PathGeometry,
    refresh: ID2D1PathGeometry,
    pin: ID2D1PathGeometry,
}

pub struct WeatherView {
    snap: Snap,
    cities: Vec<City>,
    /// ширина имён городов
    names: Vec<f32>,
    sel: usize,
    /// что на экране; пока грузится другой город — прежнее, приглушённо
    data: Option<Arc<Data>>,
    foreign: bool,
    error: bool,
    /// «Обновляю…»
    busy: bool,
    adding: bool,
    pub edit: Edit,
    said: &'static str,
    acts: Vec<Act>,
    nums: [Num; 5],
    /// часы живого фона и значка
    t: f64,
    /// секунд с показа вкладки
    open_t: f32,
    /// проявление фона после смены погоды
    fx_a: f32,
    dim: f32,
    /// когда вкладку рисовали последний раз: скрытой числа перетекать незачем
    seen: Option<Instant>,
    dwrite: IDWriteFactory,
    f: Fmts,
    geo: Geos,
    round: ID2D1StrokeStyle1,
    /// сверху неделя, а не часы
    week: bool,
    /// где сейчас светлая подложка переключателя: 0 — часы, 1 — неделя
    slide: f32,
    /// секунд с переключения
    flip: f32,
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

/// Мягкое облако: скруглённое основание и несколько кругов; место в своей сетке — (8, 6)…(122, 60).
fn puff(g: &Gfx) -> Result<ID2D1Geometry> {
    let mut parts: Vec<Option<ID2D1Geometry>> = Vec::new();
    unsafe {
        let base = D2D1_ROUNDED_RECT {
            rect: gfx::rect(8.0, 36.0, 122.0, 60.0),
            radiusX: 12.0,
            radiusY: 12.0,
        };
        parts.push(Some(g.factory.CreateRoundedRectangleGeometry(&base)?.cast()?));
        for (x, y, rx, ry) in [
            (36.0, 38.0, 19.0, 17.0),
            (60.0, 28.0, 24.0, 22.0),
            (88.0, 33.0, 21.0, 19.0),
            (106.0, 44.0, 15.0, 14.0),
        ] {
            let e = D2D1_ELLIPSE {
                point: gfx::pt(x, y),
                radiusX: rx,
                radiusY: ry,
            };
            parts.push(Some(g.factory.CreateEllipseGeometry(&e)?.cast()?));
        }
        g.factory.CreateGeometryGroup(D2D1_FILL_MODE_WINDING, &parts)?.cast()
    }
}

fn measure(dw: &IDWriteFactory, f: &IDWriteTextFormat, s: &str) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dw.CreateTextLayout(&wide, f, 1000.0, 100.0) else {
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
        let (n, sb) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let f = Fmts {
            city: ui::one_line(g, 15.0, sb, lead)?,
            temp: ui::one_line(g, 54.0, DWRITE_FONT_WEIGHT_LIGHT, lead)?,
            desc: ui::one_line(g, 15.0, sb, lead)?,
            small: ui::one_line(g, 12.5, n, lead)?,
            news: ui::one_line(g, 12.5, n, lead)?,
            btn: ui::one_line(g, 13.0, sb, center)?,
            btn2: ui::one_line(g, 12.0, n, center)?,
            hour_t: ui::one_line(g, 11.0, n, center)?,
            hour_v: ui::one_line(g, 13.5, sb, center)?,
            day: ui::one_line(g, 12.0, n, lead)?,
            foot: ui::one_line(g, 10.5, n, lead)?,
            chip: ui::one_line(g, 12.0, sb, lead)?,
            head: ui::one_line(g, 10.5, sb, lead)?,
            big: ui::one_line(g, 25.0, sb, lead)?,
            unit: ui::one_line(g, 12.5, n, lead)?,
            note: ui::one_line(g, 12.0, n, lead)?,
            side: ui::one_line(g, 8.5, n, center)?,
            note_r: ui::one_line(g, 12.0, n, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
        };
        unsafe { f.news.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)? };
        let geo = Geos {
            puff: puff(g)?,
            cross: ui::geo(g, CROSS)?,
            plus: ui::geo(g, PLUS)?,
            cloud: fill_geo(g, CLOUD)?,
            bolt: fill_geo(g, BOLT)?,
            moon_big: crescent(g, 12.0, 12.0, 1.0)?,
            moon_small: crescent(g, 15.5, 8.5, 0.7)?,
            refresh: ui::geo(g, REFRESH)?,
            pin: ui::geo(g, PIN)?,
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
            cities: Vec::new(),
            names: Vec::new(),
            sel: 0,
            data: None,
            foreign: false,
            error: false,
            busy: false,
            adding: false,
            edit: Edit::new(g, false, 12.0, FIELD_W, CHIP_H, (10.0, 0.0), "Город и Enter")?,
            said: "",
            acts: Vec::new(),
            nums: [Num::default(); 5],
            t: T0,
            open_t: OPEN,
            fx_a: 1.0,
            dim: 1.0,
            seen: None,
            dwrite: g.dwrite.clone(),
            f,
            geo,
            round,
            week: false,
            slide: 0.0,
            flip: OPEN,
        })
    }

    /// Новые данные от сервиса.
    pub fn set(&mut self, snap: Snap) {
        self.snap = snap;
        self.busy = false;
        self.sync();
    }

    /// Список городов из настроек.
    pub fn set_cities(&mut self, list: Vec<City>) {
        if list == self.cities {
            return;
        }
        let key = self.cities.get(self.sel).map(City::key);
        self.names = list.iter().map(|c| measure(&self.dwrite, &self.f.chip, &c.name)).collect();
        self.cities = list;
        if self.sel > 0 {
            self.sel = self.cities.iter().position(|c| Some(c.key()) == key).unwrap_or(0);
        }
        self.sync();
    }

    /// Показать погоду выбранного города; не загружена — прежние числа приглушить.
    fn sync(&mut self) {
        let Some(c) = self.cities.get(self.sel) else { return };
        let st = self.snap.of(c);
        self.error = st.error;
        let Some(d) = st.data else {
            self.foreign = !st.error && self.data.is_some();
            if st.error {
                self.data = None;
            }
            return;
        };
        self.foreign = false;
        if self.data.as_ref().is_some_and(|o| Arc::ptr_eq(o, &d)) {
            return;
        }
        let rain: f64 = d.rain.iter().map(|r| r.mm).sum();
        let first = self.data.is_none();
        let smooth = !first && self.seen.is_some_and(|t| t.elapsed().as_millis() < 500);
        for (i, v) in [d.temp, d.feels, d.wind, d.humidity as f64, rain].into_iter().enumerate() {
            self.nums[i].set(v, smooth);
        }
        if first {
            self.open_t = 0.0;
        }
        if self.data.as_ref().is_none_or(|o| (o.code, o.is_day) != (d.code, d.is_day)) {
            self.fx_a = 0.0;
        }
        self.data = Some(d);
    }

    fn selected(&self) -> Option<City> {
        (self.sel > 0).then(|| self.cities.get(self.sel).cloned()).flatten()
    }

    /// Вкладку открыли: часы и дни встают по очереди, устаревшая погода обновляется.
    pub fn shown(&mut self) {
        self.open_t = 0.0;
        self.fx_a = 0.0;
        self.acts.push(Act::Show(self.selected()));
    }

    pub fn take_acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    fn select(&mut self, i: usize) {
        self.stop_adding();
        self.sel = i.min(self.cities.len().saturating_sub(1));
        self.busy = false;
        self.sync();
        self.acts.push(Act::Show(self.selected()));
    }

    fn stop_adding(&mut self) {
        self.adding = false;
        self.said = "";
        self.edit.focus(false);
        self.edit.wipe();
    }

    fn refresh(&mut self) {
        self.busy = true;
        self.acts.push(Act::Refresh);
    }

    fn remove(&mut self, i: usize) {
        if self.cities.len() < 2 || i >= self.cities.len() {
            return;
        }
        self.cities.remove(i);
        self.names.remove(i);
        self.acts.push(Act::Save(self.cities.clone()));
        let sel = if self.sel >= i { self.sel.saturating_sub(1) } else { self.sel };
        self.select(sel);
    }

    /// Ответ на поиск города.
    pub fn found(&mut self, r: weather::Found) {
        if !self.adding {
            return;
        }
        let c = match r {
            Ok(Some(c)) => c,
            Ok(None) => return self.said = "Город не найден — напиши по-другому",
            Err(()) => return self.said = "Нет связи с сервисом погоды",
        };
        let at = self.cities.iter().position(|o| weather::same_name(&o.name, &c.name)).unwrap_or_else(|| {
            self.names.push(measure(&self.dwrite, &self.f.chip, &c.name));
            self.cities.push(c);
            self.acts.push(Act::Save(self.cities.clone()));
            self.cities.len() - 1
        });
        self.select(at);
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool) {
        match h {
            Hit::Refresh | Hit::Retry => self.refresh(),
            Hit::OpenApp => self.acts.push(Act::OpenApp),
            Hit::PickCity => self.acts.push(Act::Settings),
            Hit::City(i) => self.select(i),
            Hit::Drop(i) => self.remove(i),
            Hit::Add => {
                self.adding = true;
                self.edit.focus(true);
            }
            Hit::Field => {
                self.edit.focus(true);
                self.edit.down(x - self.field_x(), y, shift);
            }
            Hit::Mode(week) => {
                if week != self.week {
                    (self.week, self.flip) = (week, 0.0);
                }
            }
            Hit::Summary | Hit::Feels | Hit::Wind | Hit::Uv | Hit::Rain(_) => {}
        }
    }

    /// Правая кнопка: у города — «Убрать город», в поле — обычное меню.
    pub fn right(&mut self, h: Hit, hwnd: HWND) {
        match h {
            Hit::Field => self.edit.menu(hwnd),
            Hit::City(i) | Hit::Drop(i) if self.cities.len() > 1 && drop_menu(hwnd) => self.remove(i),
            _ => {}
        }
    }

    pub fn char(&mut self, c: char) -> bool {
        self.adding && self.edit.char(c)
    }

    /// Клавиша полю города; Enter — искать.
    pub fn type_key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        if !self.adding || !self.edit.focused {
            return false;
        }
        if vk == VK_RETURN.0 {
            let t = self.edit.text().trim().to_string();
            if !t.is_empty() {
                self.said = "Ищу…";
                self.acts.push(Act::Find(t));
            }
            return true;
        }
        self.edit.key(vk, ctrl, shift, hwnd)
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        let fx = self.field_x();
        self.adding && self.edit.drag(x - fx, y)
    }

    pub fn escape(&mut self) -> bool {
        let was = self.adding;
        if was {
            self.stop_adding();
        }
        was
    }

    /// ←/→ — соседний город, F5 или R — обновить.
    pub fn key(&mut self, vk: u16) -> bool {
        if self.adding {
            return false;
        }
        match vk {
            v if v == VK_LEFT.0 => self.beside(true),
            v if v == VK_RIGHT.0 => self.beside(false),
            v if v == VK_F5.0 || v == VK_R.0 => {
                self.refresh();
                true
            }
            _ => false,
        }
    }

    fn beside(&mut self, back: bool) -> bool {
        let n = self.cities.len();
        if n > 1 {
            self.select((self.sel + if back { n - 1 } else { 1 }) % n);
        }
        n > 1
    }

    /// Колесо над городами листает их.
    pub fn wheel(&mut self, y: f32, delta: i32) -> bool {
        (0.0..TOP).contains(&y) && !self.adding && self.beside(delta > 0)
    }

    /// Время вкладки на экране.
    pub fn live(&mut self, dt: f64) {
        self.seen = Some(Instant::now());
        // после простоя первый шаг длинный — появление бы проскочило
        let dt = dt.min(0.05);
        self.t += dt;
        let dt = dt as f32;
        self.open_t = (self.open_t + dt).min(OPEN);
        self.flip = (self.flip + dt).min(OPEN);
        self.fx_a = (self.fx_a + dt / 0.3).min(1.0);
        motion::toward(&mut self.slide, if self.week { 1.0 } else { 0.0 }, 14.0, dt);
        motion::toward(&mut self.dim, if self.foreign { 0.35 } else { 1.0 }, 9.0, dt);
        self.nums.iter_mut().for_each(|n| n.step(dt));
    }

    /// Через сколько секунд нужен следующий кадр: без погоды двигаться нечему.
    pub fn wait(&self, max_fps: f64) -> Option<f64> {
        self.data.is_some().then(|| 1.0 / max_fps.max(1.0))
    }

    /// (x, ширина) городов по порядку: не помещаются — длинные имена сокращаются.
    fn chips(&self) -> Vec<(f32, f32)> {
        let n = self.cities.len();
        let room = crate::panel::CONTENT_W - if self.adding { FIELD_W + 250.0 } else { 36.0 };
        let w = |i: usize, cap: f32| 24.0 + self.names[i].min(cap) + if i == self.sel && n > 1 { 18.0 } else { 0.0 };
        let mut cap = NAME_W;
        while cap > 24.0 && (0..n).map(|i| w(i, cap) + 6.0).sum::<f32>() > room {
            cap -= 4.0;
        }
        let mut x = 0.0;
        (0..n)
            .map(|i| {
                let c = (x, w(i, cap));
                x += c.1 + 6.0;
                c
            })
            .collect()
    }

    /// Левый край поля «добавить город» и кнопки «+».
    fn field_x(&self) -> f32 {
        self.chips().last().map_or(0.0, |c| c.0 + c.1 + 6.0)
    }

    fn refresh_rect(&self) -> (f32, f32, f32, f32) {
        (M + IN_W - 28.0, M, 28.0, 28.0)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if y < CHIP_H {
            if let Some(i) = self.chips().iter().position(|c| x >= c.0 && x < c.0 + c.1) {
                let c = self.chips()[i];
                let cross = i == self.sel && self.cities.len() > 1 && x >= c.0 + c.1 - 24.0;
                return Some(if cross { Hit::Drop(i) } else { Hit::City(i) });
            }
            let fx = x - self.field_x();
            return match self.adding {
                true => (0.0..FIELD_W).contains(&fx).then_some(Hit::Field),
                false => ((0.0..30.0).contains(&fx) && self.cities.len() < weather::MAX_CITIES).then_some(Hit::Add),
            };
        }
        let y = y - TOP;
        let inside = |(l, t, w, h): (f32, f32, f32, f32)| x >= l && x < l + w && y >= t && y < t + h;
        if inside(self.refresh_rect()) {
            return Some(Hit::Refresh);
        }
        if let Some(d) = &self.data {
            if inside((M, ICON_Y, IN_W, TEMP_Y + TEMP_H - ICON_Y)) {
                return Some(Hit::OpenApp);
            }
            if inside((M, NEWS_Y, IN_W, NEWS_H)) {
                return Some(Hit::Summary);
            }
            if inside((M, DESC_Y + 22.0, IN_W, 18.0)) {
                return Some(Hit::Feels);
            }
            for week in [false, true] {
                let t = MODE_Y + if week { MODE_H + 3.0 } else { 0.0 };
                if inside((RIGHT_X + MODE_X, t, MODE_W, MODE_H + 3.0)) {
                    return Some(Hit::Mode(week));
                }
            }
            for (i, h) in [(0, Hit::Wind), (5, Hit::Uv)] {
                let (l, t) = tile(i);
                if inside((RIGHT_X + l, t, TILE_W, TILE_H)) {
                    return Some(h);
                }
            }
            let (l, t) = tile(4);
            let i = (x - RIGHT_X - l - P) / rain_step(d.rain.len());
            if inside((RIGHT_X + l, t, TILE_W, TILE_H)) && i >= 0.0 && (i as usize) < d.rain.len() {
                return Some(Hit::Rain(i as usize));
            }
        } else if self.error {
            if inside((M, ACT_Y, RETRY_W, ACT_H)) {
                return Some(Hit::Retry);
            }
            if inside((M + RETRY_W + 4.0, ACT_Y, PICK_W, ACT_H)) {
                return Some(Hit::PickCity);
            }
        }
        None
    }

    pub fn tip(&self, h: Hit) -> String {
        let d = self.data.as_deref();
        match h {
            Hit::Refresh => "Обновить · F5".into(),
            Hit::Retry => "Загрузить погоду ещё раз".into(),
            Hit::OpenApp => "Подробный прогноз в приложении «Погода»".into(),
            Hit::PickCity => "Открыть настройки: город для погоды".into(),
            Hit::City(0) => "Основной город: его температура — в острове".into(),
            Hit::Drop(_) => "Убрать город".into(),
            Hit::Add => "Добавить город".into(),
            Hit::Summary => d.map_or(String::new(), |d| d.summary.clone()),
            Hit::Feels => {
                let sky = d
                    .filter(|d| d.cloud >= 0.0)
                    .map_or(String::new(), |d| format!(" · облачность {}\u{a0}%", d.cloud.round()));
                format!("С учётом ветра и влажности{sky}")
            }
            Hit::Uv => d
                .filter(|d| d.uv >= 0.0)
                .map_or(String::new(), |d| format!("УФ-индекс сейчас: {}", weather::uv_text(d.uv))),
            Hit::Wind => d.map_or(String::new(), |d| {
                let gust = if d.gust >= 0.0 {
                    format!(", порывы до {} м/с", weather::num1(d.gust))
                } else {
                    String::new()
                };
                format!("Ветер {} м/с{gust}", weather::num1(d.wind))
            }),
            Hit::Rain(i) => d
                .and_then(|d| d.rain.get(i))
                .map_or(String::new(), |r| format!("{} · {} мм · {}\u{a0}%", r.label, weather::num1(r.mm), r.prob)),
            Hit::City(_) | Hit::Field | Hit::Mode(_) => String::new(),
        }
    }

    /// Появление `i`-й строки: (прозрачность, сдвиг вниз).
    fn rise(&self, i: usize, step: f32, by: f32) -> (f32, f32) {
        let at = 0.06 + i as f32 * step;
        let a = motion::span(self.open_t, at, 0.56);
        (a, by * (1.0 - quint(motion::span(self.open_t, at, 0.76))))
    }

    /// Значок «выпрыгивает», когда вкладку открыли.
    fn pop(&self) -> f32 {
        let t = self.open_t;
        if t < 0.5 {
            0.55 + 0.55 * quint(t / 0.5)
        } else {
            1.1 - 0.1 * motion::both(motion::span(t, 0.5, 0.32))
        }
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        self.draw_chips(g, k, ox, oy, hover, alpha);
        let oy = oy + TOP;
        if let Err(e) = self.draw_hero(g, k, ox, oy, hover, alpha) {
            crate::journal::debug("weather", &format!("карточка: {e}"));
        }
        g.ground.set(gfx::DARK);
        let data = self.data.as_deref();
        self.draw_top(g, k, ox + RIGHT_X, oy, data, hover, alpha);
        if let Err(e) = self.draw_tiles(g, k, ox + RIGHT_X, oy, data, hover, alpha) {
            crate::journal::debug("weather", &format!("плитки: {e}"));
        }
    }

    fn draw_chips(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let many = self.cities.len() > 1;
        let color = |on: bool, hov: bool| match (on, hov) {
            (true, _) => (theme::SEL_BG, theme::FG),
            (_, true) => (theme::CHIP_HOVER, theme::FG),
            _ => (theme::CHIP_BG, theme::CHIP_FG),
        };
        for (i, (c, (x, w))) in self.cities.iter().zip(self.chips()).enumerate() {
            let (on, x) = (i == self.sel, ox + x);
            let (bg, fg) = color(on, hover == Some(Hit::City(i)));
            k.fill_round(g, x, oy, w, CHIP_H, 14.0, bg, alpha);
            let cross = on && many;
            let r = x + w - if cross { 28.0 } else { 10.0 };
            k.text(g, &c.name, &self.f.chip, gfx::rect(x + 12.0, oy, r, oy + CHIP_H), fg, alpha);
            if cross {
                let c = if hover == Some(Hit::Drop(i)) { theme::FG } else { theme::MUTED };
                k.icon(g, &self.geo.cross, x + w - 24.0, oy + 7.0, 14.0, 1.6, c, alpha);
            }
        }
        let x = ox + self.field_x();
        if self.adding {
            self.edit.draw(g, k, x, oy, alpha);
            let l = x + FIELD_W + 10.0;
            let r = gfx::rect(l, oy, ox + crate::panel::CONTENT_W, oy + CHIP_H);
            k.text(g, self.said, &self.f.day, r, theme::MUTED, alpha);
        } else if !self.cities.is_empty() && self.cities.len() < weather::MAX_CITIES {
            let (bg, fg) = color(false, hover == Some(Hit::Add));
            k.fill_round(g, x, oy, 30.0, CHIP_H, 14.0, bg, alpha);
            k.icon(g, &self.geo.plus, x + 8.0, oy + 7.0, 14.0, 1.6, fg, alpha);
        }
    }

    /// Текст с мягкой тенью (вместо DropShadowEffect): читается на любом фоне, от снега до заката.
    fn shadowed(&self, g: &Gfx, k: &Kit, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, c: Rgba, alpha: f32) {
        let sh = gfx::rect(r.left, r.top + 1.0, r.right, r.bottom + 1.0);
        k.text(g, s, f, sh, (0.0, 0.0, 0.0, 1.0), alpha * 0.45);
        k.text(g, s, f, r, c, alpha);
    }

    fn draw_hero(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) -> Result<()> {
        let data = self.data.as_deref();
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
            if let Some(d) = data {
                self.backdrop(g, k, d, card, alpha)?;
            }
            g.ctx.FillRoundedRectangle(&card, &shade);
        }
        g.ground.set(sky * 0.68); // небо под подложкой
        k.stroke_round(g, ox, oy, HERO_W, H, 16.0, theme::CARD_BORDER, alpha);

        // числа прежнего города, пока грузится новый, приглушены
        let bright = alpha;
        let alpha = alpha * self.dim;
        let (l, r) = (ox + M, ox + M + IN_W);
        // шапка: город слева, «обновить» справа
        let (bx, by, bw, bh) = self.refresh_rect();
        if hover == Some(Hit::Refresh) {
            k.fill_round(g, ox + bx, oy + by, bw, bh, 8.0, theme::TAB_HOVER, alpha);
        }
        k.icon(g, &self.geo.refresh, ox + bx + 7.0, oy + by + 7.0, 14.0, 1.6, HERO_SUB, bright);
        k.icon(g, &self.geo.pin, l - 2.0, oy + M + 6.0, 16.0, 1.6, HERO_FG, bright);
        let city = self.cities.get(self.sel).map_or("", |c| c.name.as_str());
        let head = gfx::rect(l + 19.0, oy + M, r - 34.0, oy + M + HEAD_H);
        self.shadowed(g, k, city, &self.f.city, head, HERO_FG, bright);

        // значок и температура
        let ty = oy + TEMP_Y;
        let kind = data.map(|d| weather::kind_for(d.code, d.is_day, d.temp, d.wind)).unwrap_or("cloud");
        let (gy, pop) = (oy + ICON_Y, self.pop());
        motion::placed(g, pop, 0.0, (l + 27.0, gy + 27.0), (0.0, 0.0), || {
            self.glyph_at(g, k, kind, l, gy, 54.0, self.t, alpha)
        });
        let now = |i: usize| self.nums[i].now;
        let temp = data.map(|_| format!("{}°", weather::deg(now(TEMP)))).unwrap_or_else(|| "—".into());
        self.shadowed(g, k, &temp, &self.f.temp, gfx::rect(l - 2.0, ty, r, ty + TEMP_H), theme::FG, alpha);

        let line = |y: f32, h: f32| gfx::rect(l, oy + y, r, oy + y + h);
        let desc = match data {
            _ if self.busy => "Обновляю…".into(),
            _ if self.foreign => "Загружаю погоду…".into(),
            Some(d) => weather::describe(d.code).to_string(),
            None if self.error => "Погода не загрузилась".into(),
            None => "Загружаю погоду…".into(),
        };
        self.shadowed(g, k, &desc, &self.f.desc, line(DESC_Y, 20.0), theme::FG, bright);

        let Some(d) = data else {
            if self.error {
                // нет погоды: действия вместо одной строки об ошибке
                let ay = oy + ACT_Y;
                let ax = l;
                if hover == Some(Hit::Retry) {
                    k.fill_round(g, ax, ay, RETRY_W, ACT_H, 8.0, theme::TAB_HOVER, alpha);
                }
                if hover == Some(Hit::PickCity) {
                    k.fill_round(g, ax + RETRY_W + 4.0, ay, PICK_W, ACT_H, 8.0, theme::TAB_HOVER, alpha);
                }
                k.text(g, "Повторить", &self.f.btn, gfx::rect(ax, ay, ax + RETRY_W, ay + ACT_H), theme::accent(), alpha);
                let px = ax + RETRY_W + 4.0;
                k.text(g, "Выбрать город", &self.f.btn2, gfx::rect(px, ay, px + PICK_W, ay + ACT_H), theme::FG, alpha);
            }
            return Ok(());
        };

        let feels = format!("Ощущается как {}°", weather::deg(now(FEELS)));
        self.shadowed(g, k, &feels, &self.f.small, line(DESC_Y + 22.0, 17.0), HERO_SUB, alpha);
        let range = format!("Сегодня {}°…{}°", weather::deg(d.today_min), weather::deg(d.today_max));
        self.shadowed(g, k, &range, &self.f.small, line(DESC_Y + 40.0, 17.0), HERO_SUB, alpha);
        let on = if hover == Some(Hit::Summary) { 0.42 } else { 0.32 };
        k.fill_round(g, l, oy + NEWS_Y, IN_W, NEWS_H, 12.0, rgb(0x000000, on), alpha);
        let news = gfx::rect(l + 11.0, oy + NEWS_Y + 4.0, r - 8.0, oy + NEWS_Y + NEWS_H - 4.0);
        k.text(g, &d.summary, &self.f.news, news, HERO_FG, alpha);
        let from = if d.met { "Данные MET Norway" } else { "Данные Open-Meteo" };
        k.text(g, from, &self.f.foot, gfx::rect(l, oy + H - M - 14.0, r, oy + H - M), HERO_SUB, alpha * 0.7);
        Ok(())
    }

    /// Живой фон карточки: солнце, облака, осадки, туман, звёзды, молния, ветер — приглушённо, под цифрами.
    unsafe fn backdrop(&self, g: &Gfx, k: &Kit, d: &Data, card: D2D1_ROUNDED_RECT, alpha: f32) -> Result<()> {
        let params = |mask| D2D1_LAYER_PARAMETERS1 {
            contentBounds: card.rect,
            geometricMask: ManuallyDrop::new(mask),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 0.6 * self.fx_a * alpha,
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe {
            let mask: ID2D1Geometry = g.factory.CreateRoundedRectangleGeometry(&card)?.cast()?;
            let mut p = params(Some(mask));
            g.ctx.PushLayer(&p, None);
            ManuallyDrop::drop(&mut p.geometricMask);
            let mut drawn = Ok(());
            self.with(g, card.rect.left, card.rect.top, 1.0, || drawn = self.sky(g, k, d));
            g.ctx.PopLayer();
            drawn
        }
    }

    /// То же, от левого верхнего угла карточки.
    fn sky(&self, g: &Gfx, k: &Kit, d: &Data) -> Result<()> {
        let (t, c, w, h) = (self.t, d.code, HERO_W as f64, H as f64);
        let snow = matches!(c, 71..=77 | 85 | 86);
        let thunder = c >= 95;
        let rain = thunder || matches!(c, 51..=67 | 80..=82);
        if d.is_day && (0..=2).contains(&c) {
            // свечение из угла, над градусами, а не за ними
            let a = (0.86 + 0.14 * sway(t, 3.2)) as f32;
            let glow = rgb(0xFFD88A, 1.0);
            let b = radial(g, &[(0.0, glow, 0.9 * a), (1.0, glow, 0.0)], (HERO_W - 73.0, 12.0), 42.0)?;
            unsafe { g.ctx.FillRectangle(&gfx::rect(HERO_W - 115.0, -30.0, HERO_W - 31.0, 54.0), &b) };
        }
        if !d.is_day && (0..=2).contains(&c) {
            for i in 0..14 {
                let a = 0.15 + 0.7 * sway(t + rnd(i, 1) * 4.0, 1.2 + rnd(i, 2) * 2.0);
                let (x, y, r) = (rnd(i, 3) * w, rnd(i, 4) * h * 0.55, 0.6 + rnd(i, 5) * 0.8);
                k.circle(g, x as f32, y as f32, r as f32, WHITE, a as f32);
            }
        }
        let mut source = (w * 0.54, w * 0.34, 30.0);
        if snow || rain || matches!(c, 1..=3 | 45 | 48) {
            let (x, cw, bottom) = self.puff(g, w, c, 0.82, -16.0, 0.36, 0)?;
            source = (x + cw * 0.18, cw * 0.64, bottom - 3.0);
        }
        if c == 3 || rain || snow {
            self.puff(g, w - 64.0, c, 0.55, 4.0, 0.26, 1)?;
        }
        if snow {
            let (x0, span, top) = source;
            let way = (h - top + 10.0).max(15.0);
            for i in 0..24 {
                let p = (t / (3.2 + rnd(i, 1) * 3.5) + rnd(i, 2)).fract();
                let x = x0 + rnd(i, 3) * span - 7.0 + 14.0 * sway(t + rnd(i, 4) * 5.0, 2.4 + rnd(i, 5) * 1.6);
                let y = top + rnd(i, 6) * 22.0 + p * way;
                k.circle(g, x as f32, y as f32, (1.0 + rnd(i, 7) * 1.4) as f32, WHITE, (0.68 + rnd(i, 8) * 0.3) as f32);
            }
        } else if rain {
            for i in 0..32 {
                let p = (t / (0.72 + rnd(i, 1) * 0.72) + rnd(i, 2)).fract();
                let (x, len) = (rnd(i, 3) * (w + 12.0) - 12.0 + p * 12.0, 10.0 + rnd(i, 4) * 7.0);
                let y = p * (h + 32.0) - 16.0;
                let (a, b) = ((x as f32, y as f32), ((x + 0.4) as f32, (y + len) as f32));
                self.line(g, k, a, b, 1.5, RAIN_DROP, (0.35 + rnd(i, 5) * 0.35) as f32);
            }
        } else if matches!(c, 45 | 48) {
            for i in 0..4 {
                let x = if i % 2 == 0 { 8.0 } else { w * 0.24 } - 8.0 + 18.0 * sway(t, 5.0 + i as f64);
                k.fill_round(g, x as f32, (h * (0.35 + i as f64 * 0.11)) as f32, HERO_W * 0.72, 12.0, 6.0, HAZE, 1.0);
            }
        }
        if thunder {
            // раз в 5,5 с — двойная вспышка
            let p = t.rem_euclid(5.5);
            let a = match p {
                p if p < 3.0 => 0.0,
                p if p < 3.08 => 0.35,
                p if p < 3.16 => 0.05,
                p if p < 3.6 => 0.45 * (1.0 - (p - 3.16) / 0.44),
                _ => 0.0,
            };
            unsafe { g.ctx.FillRectangle(&gfx::rect(0.0, 0.0, HERO_W, H), k.color(g, WHITE, a as f32)) };
        }
        if d.wind >= 8.0 {
            for i in 0..5 {
                let p = (t / (1.1 + rnd(i, 1) * 0.8) + rnd(i, 2)).fract();
                let (x, y) = (p * (w + 120.0) - 60.0, h * (0.2 + rnd(i, 3) * 0.6));
                k.fill_round(g, x as f32, y as f32, (26.0 + rnd(i, 4) * 30.0) as f32, 1.6, 0.8, GUST, 1.0);
            }
        }
        Ok(())
    }

    /// Облако, которое медленно плывёт туда-сюда. Возвращает (левый край, ширина, низ).
    #[allow(clippy::too_many_arguments)]
    fn puff(&self, g: &Gfx, width: f64, code: i32, scale: f64, top: f64, op: f32, n: usize) -> Result<(f64, f64, f64)> {
        let c = match code {
            95.. => rgb(0xE2E2FF, 1.0),
            51..=67 | 80..=82 => rgb(0xD1EDFF, 1.0),
            _ => rgb(0xF5FAFF, 1.0),
        };
        let low = (c.0 * 0.86, c.1 * 0.88, c.2 * 0.95, 1.0);
        let left = (HERO_W as f64 * 0.48).max(width - 142.0 * scale);
        let (w, h) = (130.0 * scale, 64.0 * scale);
        let p = sway(self.t + 3.0 * n as f64, 9.0 + 2.0 * n as f64);
        let x = left - 14.0 + 24.0 * (0.5 - 0.5 * (p * std::f64::consts::PI).cos());
        // край мягкий: под облаком — оно же чуть крупнее и прозрачнее
        for (grow, a) in [(1.10, 0.14), (1.05, 0.28), (1.0, 1.0)] {
            let (sx, sy) = ((w / 114.0 * grow) as f32, (h / 54.0 * grow) as f32);
            let (cx, cy) = ((x + w / 2.0) as f32, (top + h / 2.0) as f32);
            let b = linear(g, &[(0.0, c, op * a), (1.0, low, op * a * 0.92)], (0.0, 6.0), (0.0, 60.0))?;
            unsafe {
                let mut old = Matrix3x2::default();
                g.ctx.GetTransform(&mut old);
                let m = Matrix3x2 {
                    m11: sx,
                    m12: 0.0,
                    m21: 0.0,
                    m22: sy,
                    m31: cx - 65.0 * sx,
                    m32: cy - 33.0 * sy,
                };
                g.ctx.SetTransform(&(m * old));
                g.ctx.FillGeometry(&self.geo.puff, &b, None);
                g.ctx.SetTransform(&old);
            }
        }
        Ok((left, w, top + h))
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

    /// Полоса сверху: ближайшие часы или неделя, справа — переключатель.
    #[allow(clippy::too_many_arguments)]
    fn draw_top(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, data: Option<&Data>, hover: Option<Hit>, alpha: f32) {
        k.fill_round(g, ox, oy, RIGHT_W, HOURS_H, 16.0, theme::CARD, alpha);
        k.stroke_round(g, ox, oy, RIGHT_W, HOURS_H, 16.0, theme::CARD_BORDER, alpha);
        let room = MODE_X - 14.0;
        let Some(d) = data else {
            // погоды ещё нет — бледные заготовки вместо пустой карточки
            let cw = room / 8.0;
            for i in 0..8 {
                let cx = ox + 8.0 + (i as f32 + 0.5) * cw;
                for (y, w, h) in [(14.0, 26.0, 8.0), (31.0, 20.0, 20.0), (60.0, 18.0, 9.0), (77.0, 24.0, 7.0)] {
                    k.fill_round(g, cx - w / 2.0, oy + y, w, h, h / 2.0, theme::PLATE, alpha);
                }
            }
            return;
        };
        let (mx, my) = (ox + MODE_X, oy + MODE_Y);
        k.fill_round(g, mx - 3.0, my - 3.0, MODE_W + 6.0, MODE_H * 2.0 + 9.0, 12.0, theme::PLATE, alpha);
        k.fill_round(g, mx, my + self.slide * (MODE_H + 3.0), MODE_W, MODE_H, 9.5, theme::SEL_BG, alpha);
        for (week, name) in [(false, "Часы"), (true, "Неделя")] {
            let t = my + if week { MODE_H + 3.0 } else { 0.0 };
            let on = self.week == week || hover == Some(Hit::Mode(week));
            let c = if on { theme::FG } else { theme::MUTED };
            k.text(g, name, &self.f.btn2, gfx::rect(mx, t, mx + MODE_W, t + MODE_H), c, alpha);
        }
        let rows: Vec<(&str, &'static str, String, f64)> = if self.week {
            let range = |x: &weather::Day| format!("{}° {}°", weather::deg(x.max), weather::deg(x.min));
            d.days.iter().map(|x| (x.name.as_str(), x.kind, range(x), x.precip)).collect()
        } else {
            d.hours.iter().map(|h| (h.label.as_str(), h.kind, h.temp.clone(), h.mm)).collect()
        };
        let cw = room / rows.len().max(1) as f32;
        for (i, (label, kind, temp, mm)) in rows.iter().enumerate() {
            // после переключения столбики проявляются заново
            let (up, dy) = self.rise(i, 0.06, 10.0);
            let p = motion::out(motion::span(self.flip, i as f32 * 0.025, 0.3));
            let alpha = alpha * self.dim * up * p;
            let x = ox + 8.0 + i as f32 * cw;
            let y = oy + 9.0 + dy + 6.0 * (1.0 - p);
            let col = |t: f32, h: f32| gfx::rect(x, y + t, x + cw, y + t + h);
            k.text(g, label, &self.f.hour_t, col(0.0, 15.0), theme::MUTED, alpha);
            self.glyph(g, k, kind, x + (cw - 22.0) / 2.0, y + 19.0, 22.0, alpha);
            k.text(g, temp, &self.f.hour_v, col(45.0, 18.0), theme::FG, alpha);
            if *mm >= 0.05 {
                k.text(g, &format!("{} мм", weather::num1(*mm)), &self.f.hour_t, col(64.0, 15.0), BLUE, alpha);
            }
        }
    }

    /// Ломаная с круглыми концами.
    fn path(&self, g: &Gfx, k: &Kit, pts: &[(f32, f32)], w: f32, c: Rgba, alpha: f32) -> Result<()> {
        unsafe {
            let p = g.factory.CreatePathGeometry()?;
            let s = p.Open()?;
            s.BeginFigure(gfx::pt(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
            for a in &pts[1..] {
                s.AddLine(gfx::pt(a.0, a.1));
            }
            s.EndFigure(D2D1_FIGURE_END_OPEN);
            s.Close()?;
            g.ctx.DrawGeometry(&p, k.color(g, c, alpha), w, &self.round);
        }
        Ok(())
    }

    /// Крупное число и единица за ним.
    fn value(&self, g: &Gfx, k: &Kit, x: f32, y: f32, n: &str, unit: &str, alpha: f32) {
        k.text(g, n, &self.f.big, gfx::rect(x, y, x + 120.0, y + 32.0), theme::FG, alpha);
        let l = x + measure(&self.dwrite, &self.f.big, n) + 6.0;
        k.text(g, unit, &self.f.unit, gfx::rect(l, y + 9.0, l + 130.0, y + 27.0), theme::CHIP_FG, alpha);
    }

    /// Полоса с переливом от `a` к `b`.
    fn blend(&self, g: &Gfx, (l, t, w, h): (f32, f32, f32, f32), list: &[(f32, Rgba, f32)], alpha: f32) -> Result<()> {
        let b = linear(g, list, (l, t), (l + w, t))?;
        let rr = D2D1_ROUNDED_RECT {
            rect: gfx::rect(l, t, l + w, t + h),
            radiusX: h / 2.0,
            radiusY: h / 2.0,
        };
        unsafe {
            b.SetOpacity(alpha);
            g.ctx.FillRoundedRectangle(&rr, &b);
        }
        Ok(())
    }

    /// Шесть плиток: ветер, влажность, давление, солнце, осадки, ультрафиолет.
    #[allow(clippy::too_many_arguments)]
    fn draw_tiles(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, data: Option<&Data>, hover: Option<Hit>, alpha: f32) -> Result<()> {
        const HEADS: [&str; 6] = ["ВЕТЕР", "ВЛАЖНОСТЬ", "ДАВЛЕНИЕ", "СОЛНЦЕ", "ОСАДКИ", "УФ-ИНДЕКС"];
        let now = |i: usize| self.nums[i].now;
        for (i, head) in HEADS.into_iter().enumerate() {
            let (x, y) = tile(i);
            let (x, y) = (ox + x, oy + y);
            k.fill_round(g, x, y, TILE_W, TILE_H, 16.0, theme::CARD, alpha);
            k.stroke_round(g, x, y, TILE_W, TILE_H, 16.0, theme::CARD_BORDER, alpha);
            let (l, r) = (x + P, x + TILE_W - P);
            k.text(g, head, &self.f.head, gfx::rect(l, y + 11.0, r, y + 26.0), theme::MUTED, alpha);
            let Some(d) = data else {
                for (t, w, h) in [(40.0, 70.0, 16.0), (72.0, TILE_W - 2.0 * P, 7.0), (100.0, 96.0, 9.0)] {
                    k.fill_round(g, l, y + t, w, h, h / 2.0, theme::PLATE, alpha);
                }
                continue;
            };
            let (a, dy) = self.rise(i, 0.05, 8.0);
            let a = alpha * self.dim * a;
            let y = y + dy;
            // стрелки и полоски доезжают до места, когда вкладку открыли
            let go = quint(motion::span(self.open_t, 0.12 + i as f32 * 0.05, 1.0));
            let foot = gfx::rect(l, y + TILE_H - 29.0, r, y + TILE_H - 11.0);
            let note = |s: &str| k.text(g, s, &self.f.note, foot, theme::CHIP_FG, a);
            match i {
                0 => {
                    let (cx, cy, rad) = (l + 34.0, y + 74.0, 33.0);
                    k.ring(g, cx, cy, rad, 2.0, 0.0, theme::SEL_BG, theme::SEL_BG, a);
                    for (n, s) in ["С", "В", "Ю", "З"].into_iter().enumerate() {
                        let t = n as f32 * std::f32::consts::FRAC_PI_2;
                        let (sx, sy) = (cx + t.sin() * (rad - 8.0), cy - t.cos() * (rad - 8.0));
                        let box_ = gfx::rect(sx - 8.0, sy - 6.5, sx + 8.0, sy + 6.5);
                        k.text(g, s, &self.f.side, box_, theme::MUTED, a);
                    }
                    // стрелка — куда дует: северный ветер — вниз
                    let t = (d.wind_deg as f32 + 180.0 - 90.0 * (1.0 - go)).to_radians();
                    let at = |f: f32, side: f32| (cx + t.sin() * f + t.cos() * side, cy - t.cos() * f + t.sin() * side);
                    self.path(g, k, &[at(-17.0, 0.0), at(10.0, 0.0)], 2.4, theme::FG, a)?;
                    self.path(g, k, &[at(10.0, -5.5), at(18.0, 0.0), at(10.0, 5.5), at(10.0, -5.5)], 2.0, theme::FG, a)?;
                    let tx = cx + rad + 15.0;
                    self.value(g, k, tx, y + 44.0, &format!("{}", now(WIND).round()), "м/с", a);
                    let name = gfx::rect(tx, y + 77.0, r + 8.0, y + 95.0);
                    k.text(g, wind_name(d.wind_deg), &self.f.note, name, theme::CHIP_FG, a);
                }
                1 => {
                    self.value(g, k, l, y + 32.0, &format!("{}%", now(HUM).round()), "", a);
                    let (w, t) = (r - l, y + 74.0);
                    k.fill_round(g, l, t, w, 6.0, 3.0, theme::SEL_BG, a);
                    let on = (w * now(HUM) as f32 / 100.0 * go).max(6.0);
                    self.blend(g, (l, t, on, 6.0), &[(0.0, MINT, 1.0), (1.0, BLUE, 1.0)], a)?;
                    note(&format!("Точка росы {}°", weather::deg(d.dew)));
                }
                2 => {
                    let (cx, cy, rad) = (l + 34.0, y + 80.0, 31.0);
                    let mm = d.pressure * 0.750_062;
                    // шкала от 720 до 780 мм: обычная погода — посередине
                    let part = ((mm as f32 - 720.0) / 60.0).clamp(0.03, 0.97) * go;
                    let arc = |to: f32| -> Vec<(f32, f32)> {
                        let n = (to * 32.0).ceil().max(1.0) as usize;
                        (0..=n)
                            .map(|i| std::f32::consts::PI * (1.0 + to * i as f32 / n as f32))
                            .map(|t| (cx + rad * t.cos(), cy + rad * t.sin()))
                            .collect()
                    };
                    self.path(g, k, &arc(1.0), 5.0, theme::SEL_BG, a)?;
                    if d.pressure > 0.0 {
                        self.path(g, k, &arc(part), 5.0, VIOLET, a)?;
                        let t = std::f32::consts::PI * (1.0 + part);
                        self.path(g, k, &[(cx, cy), (cx + 20.0 * t.cos(), cy + 20.0 * t.sin())], 2.4, theme::FG, a)?;
                    }
                    k.circle(g, cx, cy, 4.0, theme::FG, a);
                    let tx = cx + rad + 17.0;
                    let n = if d.pressure > 0.0 { format!("{}", mm.round()) } else { "—".into() };
                    self.value(g, k, tx, y + 44.0, &n, "", a);
                    let unit = gfx::rect(tx, y + 75.0, r + 8.0, y + 92.0);
                    k.text(g, "мм рт. ст.", &self.f.note, unit, theme::CHIP_FG, a);
                    note(["↓ падает", "→ не меняется", "↑ растёт"][(d.trend + 1) as usize]);
                }
                3 => {
                    let (base, top) = (y + 84.0, y + 36.0);
                    let at = |p: f32| (l + 8.0 + (r - l - 16.0) * p, base - (base - top) * 4.0 * p * (1.0 - p));
                    let day = match d.sun {
                        (n, Some(up), Some(down)) if down > up => Some((n - up) as f32 / (down - up) as f32),
                        _ => None,
                    };
                    let part = day.unwrap_or(0.0).clamp(0.0, 1.0) * go;
                    k.fill_round(g, l, base, r - l, 1.0, 0.5, theme::SEL_BG, a);
                    for n in 0..=30 {
                        let p = n as f32 / 30.0;
                        let (px, py) = at(p);
                        let done = p <= part;
                        k.circle(g, px, py, if done { 1.3 } else { 1.0 }, SUN, a * if done { 0.95 } else { 0.35 });
                    }
                    if day.is_some_and(|p| (0.0..=1.0).contains(&p)) {
                        let (px, py) = at(part);
                        k.circle(g, px, py, 10.0, SUN, a * 0.18);
                        k.circle(g, px, py, 6.0, SUN, a);
                    }
                    let t = |arrow: &str, v: &Option<String>| format!("{arrow} {}", v.as_deref().unwrap_or("—"));
                    note(&t("↑", &d.sunrise));
                    k.text(g, &t("↓", &d.sunset), &self.f.note_r, foot, theme::CHIP_FG, a);
                }
                4 => {
                    self.value(g, k, l, y + 30.0, &weather::num1(now(PREC)), "мм за сутки", a);
                    let step = rain_step(d.rain.len());
                    let (base, full, w) = (y + TILE_H - 13.0, 38.0, (step - 2.0).max(2.0));
                    let max = d.rain.iter().map(|r| r.mm).fold(1.0, f64::max);
                    for (n, h) in d.rain.iter().enumerate() {
                        let grow = quint(motion::span(self.open_t, 0.12 + n as f32 * 0.02, 0.7));
                        let on = hover == Some(Hit::Rain(n));
                        let (high, c) = if h.mm >= 0.05 {
                            (((h.mm / max).sqrt() as f32 * full).max(4.0), BLUE)
                        } else {
                            (3.0, theme::SEL_BG)
                        };
                        let high = high * grow;
                        let c = if on { theme::FG } else { c };
                        k.fill_round(g, l + n as f32 * step, base - high, w, high, (w / 2.0).min(high / 2.0), c, a);
                    }
                }
                _ => {
                    let v = d.uv.max(0.0);
                    let (n, word) = if d.uv < 0.0 {
                        ("—".to_string(), "")
                    } else {
                        (format!("{}", v.round()), weather::uv_word(v))
                    };
                    self.value(g, k, l, y + 32.0, &n, word, a);
                    let (w, t) = (r - l, y + 74.0);
                    let list = [(0.0, MINT, 1.0), (0.35, SUN, 1.0), (0.65, rgb(0xFF7A59, 1.0), 1.0), (1.0, VIOLET, 1.0)];
                    self.blend(g, (l, t, w, 6.0), &list, a)?;
                    if d.uv >= 0.0 {
                        let kx = l + 6.0 + (w - 12.0) * (v as f32 / 11.0).min(1.0) * go;
                        k.circle(g, kx, t + 3.0, 7.5, theme::CARD, a);
                        k.circle(g, kx, t + 3.0, 6.0, theme::FG, a);
                    }
                    if d.uv_next >= 0.0 {
                        note(&format!("Завтра до {}", d.uv_next.round()));
                    }
                }
            }
        }
        Ok(())
    }

    /// Рисованный значок погоды `size`×`size` (сетка 24×24, как `WeatherGlyph` в C#-версии).
    pub fn glyph(&self, g: &Gfx, k: &Kit, kind: &str, x: f32, y: f32, size: f32, alpha: f32) {
        self.glyph_at(g, k, kind, x, y, size, T0, alpha);
    }

    /// Значок в момент `t` секунд: капли падают, лучи вертятся.
    #[allow(clippy::too_many_arguments)]
    fn glyph_at(&self, g: &Gfx, k: &Kit, kind: &str, x: f32, y: f32, size: f32, t: f64, alpha: f32) {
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

/// Вероятность дня; точка впереди — только когда перед ней стоят миллиметры.
/// Контурный значок предупреждения для плашки.
pub fn alert_icon(kind: &str) -> &'static str {
    match kind {
        "thunder" | "hail" => "M7 14.5a4 4 0 0 1 .3-8A5.5 5.5 0 0 1 17.8 8a3.6 3.6 0 0 1-.6 6.5M13 10.5l-3 5h4l-3 5",
        "snow" | "sleet" => "M12 3.5v17M4.6 7.8l14.8 8.4M19.4 7.8L4.6 16.2M9.8 5l2.2 2 2.2-2M9.8 19l2.2-2 2.2 2",
        "rain" => "M7 14a4 4 0 0 1 .3-8A5.5 5.5 0 0 1 17.8 7.5a3.6 3.6 0 0 1-.6 6.5zM8.5 17l-1 3M12.5 17l-1 3M16.5 17l-1 3",
        "fog" => "M4 8h12M8 12h12M4 16h12",
        "wind" => "M3.5 9.5H14a2.8 2.8 0 1 0-2.8-2.8M3.5 13.5h14a2.8 2.8 0 1 1-2.8 2.8M3.5 17.5H10",
        _ => "M10 13.5V6a2 2 0 0 1 4 0v7.5a4 4 0 1 1-4 0zM12 9.5v7",
    }
}

/// Место плитки от левого верхнего угла правой половины.
fn tile(i: usize) -> (f32, f32) {
    let (col, row) = ((i % 3) as f32, (i / 3) as f32);
    (col * (TILE_W + GAP), HOURS_H + GAP + row * (TILE_H + GAP))
}

/// «Северо-западный»: откуда дует.
fn wind_name(d: f64) -> &'static str {
    match weather::wind_from(d) {
        "С" => "Северный",
        "СВ" => "Сев.-восточный",
        "В" => "Восточный",
        "ЮВ" => "Юго-восточный",
        "Ю" => "Южный",
        "ЮЗ" => "Юго-западный",
        "З" => "Западный",
        _ => "Сев.-западный",
    }
}

/// Ширина часа на графике осадков.
fn rain_step(n: usize) -> f32 {
    (TILE_W - 2.0 * P) / n.max(1) as f32
}

/// Меню города из одного пункта. `true` — выбрали «Убрать город».
fn drop_menu(hwnd: HWND) -> bool {
    crate::menu::popup(hwnd, &[(1, "Убрать город".into(), Default::default())]) == 1
}

fn stops(g: &Gfx, stops: &[(f32, Rgba, f32)]) -> Result<ID2D1GradientStopCollection1> {
    let st: Vec<D2D1_GRADIENT_STOP> = stops
        .iter()
        .map(|(p, c, al)| D2D1_GRADIENT_STOP {
            position: *p,
            color: g.srgb(c.0, c.1, c.2, c.3 * al),
        })
        .collect();
    unsafe {
        g.ctx.CreateGradientStopCollection(
            &st,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_16BPC_FLOAT,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )
    }
}

/// Круговой градиент от центра `c` до радиуса `r`.
fn radial(g: &Gfx, list: &[(f32, Rgba, f32)], c: (f32, f32), r: f32) -> Result<ID2D1RadialGradientBrush> {
    let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
        center: gfx::pt(c.0, c.1),
        gradientOriginOffset: gfx::pt(0.0, 0.0),
        radiusX: r,
        radiusY: r,
    };
    unsafe { g.ctx.CreateRadialGradientBrush(&props, None, &stops(g, list)?) }
}

/// Линейный градиент: остановки (позиция, цвет, прозрачность), от точки `a` к точке `b`.
pub fn linear(g: &Gfx, list: &[(f32, Rgba, f32)], a: (f32, f32), b: (f32, f32)) -> Result<ID2D1LinearGradientBrush> {
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: gfx::pt(a.0, a.1),
        endPoint: gfx::pt(b.0, b.1),
    };
    unsafe { g.ctx.CreateLinearGradientBrush(&props, None, &stops(g, list)?) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn числа_перетекают_и_доезжают() {
        let mut n = Num::default();
        n.set(10.0, false);
        assert_eq!(n.now, 10.0);
        n.set(-4.0, true);
        n.step(0.2);
        assert!(n.now < 10.0 && n.now > -4.0);
        n.step(1.0);
        assert_eq!(n.now, -4.0);
        assert!((0..500).all(|i| (0.0..=1.0).contains(&rnd(i, 3))));
        assert!((sway(4.0, 2.0) - 0.0).abs() < 1e-9 && (sway(3.0, 2.0) - 0.5).abs() < 1e-9);
    }
}
