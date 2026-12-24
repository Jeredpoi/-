//! Сам остров: свёрнутая чёлка и раскрытая панель, пружины размера, отрисовка.
//! Размеры — из C#-версии: окно 1010×660 DIP, чёлка 210×34 (углы 18), панель 900×470 (углы 40).

use std::time::Instant;

use crate::edge::{self, Rim};
use crate::gfx::{self, Gfx};
use crate::look::{Frame, Look};
use crate::motion;
use crate::panel::Panel;
use crate::pill::{self, Pill, PillHit};
use crate::spring::Spring;
use crate::theme::{self, Rgba};
use crate::toast::{Status, Toasts};
use crate::ui::{self, Kit};
use crate::winter::{Edge, Winter};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::core::{Interface, Result};
use windows_numerics::Matrix3x2;

/// Точек на дюйм у острова вместе с размером из настроек (`Scale`): нужен полёту снимка в чёлку.
pub static DPI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(96);

pub const FULL_W: f64 = 1010.0;
pub const FULL_H: f64 = 660.0;
const PANEL: (f64, f64) = (900.0, 470.0);
const RED: Rgba = theme::hex(0x5A1418, 1.0);
const GREY: Rgba = theme::hex(0x2A2A30, 1.0);
const PILL_R: f64 = 18.0;
const PANEL_R: f64 = 40.0;
/// полоска «Вернуть»: высота и ширина самого слова
const UNDO_H: f32 = 38.0;
const UNDO_W: f32 = 58.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Collapsed,
    Expanded,
    /// чёлка показывает плашку уведомления
    Toast,
}

/// Дальше чёлки с тенью и подсказкой.
const UP: f64 = -90.0;

pub struct Island {
    pub state: State,
    w: Spring,
    h: Spring,
    /// сдвиг вверх в режиме OLED: 0 — на месте, `UP` — за краем
    slide: Spring,
    /// проявление содержимого панели и чёлки, 0…1
    show: f32,
    pill_a: f32,
    frames: u32, // кадров с начала текущей анимации
    /// чёлка «тянется» к курсору: шире на 16 и выше до 38
    pub grown: bool,
    brush: ID2D1SolidColorBrush,
    pub panel: Panel,
    pub toasts: Toasts,
    /// содержимое чёлки: Клоди, часы, музыка, таймер
    pub pill: Pill,
    /// тень, обводка, подкраска обложкой, свечение статуса
    pub look: Look,
    /// снег из-под края и гирлянда
    pub winter: Winter,
    /// живой нижний край: музыка, волна, шипы будильника
    pub rim: Rim,
    /// впереди полноэкранное окно: чёлка спрятана, пока к ней не подвели курсор
    pub hidden: bool,
    pub peek: bool,
    /// непрозрачность чёрного (`IslandOpacity`)
    pub opacity: f32,
    /// над чёлкой держат файлы
    pub drop_hint: bool,
    kit: Kit,
    /// удалили в открытой панели: полоска «Вернуть» под ней, её ширина и когда появилась
    undo: Option<(Status, f32, Instant)>,
    undo_fmt: IDWriteTextFormat,
    /// фон «Заката» под яркость белого
    back: std::cell::RefCell<Option<(f32, ID2D1BitmapBrush1)>>,
    /// кадр панели на время раскрытия
    sheet: std::cell::RefCell<Option<ID2D1Bitmap1>>,
}

/// Что не рисовать в замере скорости: 1 — кадр панели (рисовать напрямую), 2 — тень, 4 — гирлянда и снег, 8 — панель.
#[cfg(test)]
pub static SKIP: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn skip(_bit: u8) -> bool {
    #[cfg(test)]
    return SKIP.load(std::sync::atomic::Ordering::Relaxed) & _bit != 0;
    #[cfg(not(test))]
    false
}

impl Island {
    pub fn new(g: &Gfx) -> Result<Self> {
        let brush = unsafe { g.ctx.CreateSolidColorBrush(&g.srgb(1.0, 1.0, 1.0, 1.0), None)? };
        let panel = Panel::new(g)?;
        let toasts = Toasts::new(g)?;
        let look = Look::new(g)?;
        let pill = Pill::new(g)?;
        let (w, h) = pill.size();
        Ok(Self {
            state: State::Collapsed,
            w: Spring::new(w),
            h: Spring::new(h),
            slide: Spring::new(0.0),
            show: 0.0,
            pill_a: 1.0,
            frames: 0,
            grown: false,
            brush,
            panel,
            toasts,
            pill,
            look,
            winter: Winter::new(),
            rim: Rim::new(),
            hidden: false,
            peek: false,
            opacity: 1.0,
            drop_hint: false,
            kit: Kit::new(g)?,
            undo: None,
            undo_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            back: Default::default(),
            sheet: Default::default(),
        })
    }

    pub fn expand(&mut self) {
        if self.state == State::Expanded {
            return;
        }
        self.state = State::Expanded;
        self.winter.shake(true);
        self.panel.opened();
        self.look.glow(None); // панель раскрывается — цветная подсветка всплывашки не нужна
        // поверх открытой панели уведомления не показываем — подождут, пока она свернётся
        self.toasts.hide();
        // раскрытие — мягкая пружина: остров разливается, высота чуть отстаёт от ширины
        self.w.retarget(PANEL.0, 250.0, 1.0, 9.0);
        self.h.retarget(PANEL.1, 215.0, 1.0, 5.0);
        self.frames = 0;
    }

    pub fn collapse(&mut self) {
        if self.state == State::Collapsed {
            return;
        }
        // сворачивают прямо с плашки (началась запись, голос) — она не должна остаться поверх чёлки
        if self.state == State::Toast {
            self.toasts.hide();
            self.look.glow(None);
        }
        self.state = State::Collapsed;
        self.winter.shake(false);
        // сворачивание в чёлку — чуть быстрее и почти без перелёта
        let (w, h) = self.pill_size();
        self.w.retarget(w, 300.0, 1.0, 5.0);
        self.h.retarget(h, 330.0, 1.0, 2.5);
        self.frames = 0;
    }

    /// Показать плашку уведомления размера `w`×`h` (или сменить на следующую).
    pub fn show_toast(&mut self, w: f64, h: f64) {
        self.state = State::Toast;
        self.w.retarget(w, 290.0, 0.95, 7.0);
        self.h.retarget(h, 290.0, 0.95, 3.0);
        self.frames = 0;
    }

    /// Плашки кончились — обратно в чёлку.
    pub fn end_toast(&mut self) {
        if self.state != State::Toast {
            return;
        }
        self.toasts.hide();
        self.look.glow(None);
        self.collapse();
    }

    fn pill_size(&self) -> (f64, f64) {
        let (w, h) = self.pill.size();
        let w = if self.drop_hint { w.max(self.panel.drop_hint_w()) } else { w };
        if self.grown { (w + 16.0, h.max(38.0)) } else { (w, h) }
    }

    // ---------- чёлка ----------

    /// Содержимое чёлки могло смениться: сверить таймер и подогнать ширину. `true` — нужен кадр.
    pub fn pill_tick(&mut self) -> bool {
        let changed = self.pill.set_timer(&self.panel.notes.timer);
        self.pill
            .listen(self.state != State::Expanded || (self.panel.current == 0 && self.panel.home.alive()));
        if self.state != State::Collapsed {
            return false;
        }
        let (w, h) = self.pill_size();
        if (self.w.target - w).abs() > 0.5 || (self.h.target - h).abs() > 0.5 {
            self.w.retarget(w, 460.0, 0.85, 4.0);
            self.h.retarget(h, 460.0, 0.85, 2.0);
            self.frames = 0;
        }
        changed
    }

    /// Жизнь в чёлке: Клоди, полоски, строка песни. Идёт, только пока чёлка видна.
    pub fn live(&mut self, dt: f64) {
        if self.state == State::Collapsed {
            self.pill.step(dt);
        } else if self.state == State::Expanded && self.panel.current == crate::panel::CHAT {
            self.panel.chat.world = self.pill.world();
            self.panel.chat.live(dt);
        } else if self.state == State::Expanded && self.panel.current == crate::panel::WEATHER {
            self.panel.weather.live(dt);
        } else if self.state == State::Expanded && self.panel.current == 0 {
            self.panel.home.live(dt, &self.pill.ear());
        }
        let ear = self.pill.ear();
        let low = self.state == State::Collapsed && !self.away();
        self.rim
            .step(dt, low.then_some(&ear.bands), self.state == State::Toast && self.toasts.ringing());
        // снег падает по экрану, а не вместе с окном: уезжающая чёлка его за собой не тащит
        let mut e = self.edge();
        e.h = if self.hidden && !self.peek { -1.0 } else { e.h + self.shift() };
        self.winter.step(dt, e, &ear);
    }

    fn edge(&self) -> Edge {
        let (x, _, w, h) = self.bounds();
        Edge { x, w, h, r: self.radius() }
    }

    /// Через сколько секунд после прошлого кадра чёлке нужен следующий.
    pub fn pill_wait(&self) -> Option<f64> {
        if self.away() {
            // чёлка уже за краем, а снежинки ещё долетают
            return (self.winter.falling() && !self.hidden).then(|| 1.0 / self.pill.max_fps.clamp(1.0, 60.0));
        }
        let own = self.own_wait();
        let snow = self.winter.wait(self.pill.max_fps);
        let rim = self.rim.moving().then_some(1.0 / self.pill.max_fps);
        own.into_iter().chain(snow).chain(rim).reduce(f64::min)
    }

    fn own_wait(&self) -> Option<f64> {
        if self.state == State::Collapsed && !self.drop_hint {
            self.pill.wait()
        } else if self.state == State::Expanded && self.panel.current == crate::panel::CHAT {
            self.panel.chat.wait()
        } else if self.state == State::Expanded && self.panel.current == crate::panel::WEATHER {
            self.panel.weather.wait(self.pill.max_fps)
        } else if self.state == State::Expanded && self.panel.current == 0 {
            self.panel.home.alive().then(|| 1.0 / self.pill.max_fps.clamp(1.0, 60.0))
        } else {
            None
        }
    }

    /// Что под курсором в чёлке (DIP внутри окна).
    pub fn pill_hit(&self, px: f64, py: f64) -> Option<PillHit> {
        if self.state != State::Collapsed || !self.hit(px, py, 0.0) {
            return None;
        }
        let (x, y, w, h) = self.bounds();
        self.pill.hit(px as f32, py as f32, x as f32, y as f32, w as f32, h as f32)
    }

    /// Курсор пришёл на чёлку или ушёл с неё. Мелкая смена размера — почти без перелёта.
    pub fn set_grown(&mut self, on: bool) {
        if self.grown == on {
            return;
        }
        self.grown = on;
        if self.state == State::Collapsed {
            let (w, h) = self.pill_size();
            self.w.retarget(w, 460.0, 0.85, 4.0);
            self.h.retarget(h, 460.0, 0.85, 2.0);
            self.frames = 0;
        }
    }

    /// Режим OLED: увезти чёлку за край экрана или вернуть.
    pub fn slide(&mut self, away: bool) {
        self.slide.retarget(if away { UP } else { 0.0 }, 210.0, 1.0, 0.5);
        self.frames = 0;
    }

    /// Насколько остров сейчас сдвинут (DIP, не больше нуля: щели у края экрана быть не должно).
    pub fn shift(&self) -> f64 {
        self.slide.x.min(0.0)
    }

    pub fn toggle(&mut self) {
        match self.state {
            State::Collapsed | State::Toast => self.expand(),
            State::Expanded => self.collapse(),
        }
    }

    pub fn animating(&self) -> bool {
        !(self.w.settled() && self.h.settled())
            || self.w.x != self.w.target
            || self.h.x != self.h.target
            || self.slide.x != self.slide.target
            || self.panel.animating()
            || self.look.animating(self.state == State::Collapsed)
            || self.toasts.animating()
            || self.show != self.show_to()
            || self.pill_a != self.pill_to()
    }

    /// Левый верхний угол содержимого панели: оно фиксированного размера и стоит по центру острова,
    /// поэтому, пока остров растёт, раскладка не пересчитывается (как FixedCenter в C#-версии).
    pub fn panel_origin(&self) -> (f32, f32) {
        (((FULL_W - PANEL.0) / 2.0) as f32, 0.0)
    }

    fn show_to(&self) -> f32 {
        (self.state == State::Expanded) as u8 as f32
    }

    /// Часы и прочее в чёлке проявляются, когда остров уже почти сжался.
    fn pill_to(&self) -> f32 {
        (self.state == State::Collapsed && self.h.x < self.pill.size().1 + 40.0) as u8 as f32
    }

    pub fn step(&mut self, dt: f64) {
        let mut dt = dt.min(0.05); // после подвисания не «выстреливать» пружиной
        // первые кадры после простоя бывают долгими (видеокарта просыпается) — начало чуть растягиваем, зато без рывка
        if self.frames < 4 {
            dt = dt.min(1.0 / 60.0);
        }
        self.frames += 1;
        self.w.step(dt);
        self.h.step(dt);
        self.rim.height(self.h.x, dt);
        self.slide.step(dt);
        if self.slide.settled() {
            self.slide.snap();
        }
        self.panel.step(dt);
        self.toasts.step(dt as f32);
        let go = |x: f32, to: f32, up: f32, down: f32| {
            if x < to {
                (x + dt as f32 / up).min(to)
            } else {
                (x - dt as f32 / down).max(to)
            }
        };
        self.show = go(self.show, self.show_to(), 0.40, 0.15);
        self.pill_a = go(self.pill_a, self.pill_to(), 0.24, 0.09);
        self.look.step(dt, self.state == State::Collapsed);
        if self.w.settled() && self.h.settled() {
            self.w.snap();
            self.h.snap();
        }
    }

    /// Прямоугольник острова в DIP внутри окна: (x, y, w, h).
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        let w = self.w.x.max(1.0);
        let h = self.h.x.max(1.0);
        ((FULL_W - w) / 2.0, 0.0, w, h)
    }

    fn radius(&self) -> f64 {
        // углы растут вместе с высотой: от 18 у чёлки до 40 у панели, но не больше половины высоты
        let k = ((self.h.x - pill::H) / (PANEL.1 - pill::H)).clamp(0.0, 1.0);
        (PILL_R + (PANEL_R - PILL_R) * k).min(self.h.x / 2.0).max(1.0)
    }

    fn shape(&self, g: &Gfx) -> Result<ID2D1PathGeometry> {
        let (x, y, w, h) = self.bounds();
        let r = self.radius();
        // «плечи»: вогнутые скругления у верхнего края, остров перетекает из рамки экрана
        let s = (r * 0.5).min(8.0);
        let (x, y, w, h, r, s) = (x as f32, y as f32, w as f32, h as f32, r as f32, s as f32);
        unsafe {
            let path = g.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(gfx::pt(x - s, y), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(gfx::pt(x + w + s, y));
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: gfx::pt(x + w, y),
                point2: gfx::pt(x + w, y + s),
            });
            sink.AddLine(gfx::pt(x + w, y + h - r));
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: gfx::pt(x + w - r, y + h),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            if self.rim.moving() {
                sink.AddBeziers(&edge::curve(self.rim.dip(), x + w - r, x + r, y + h));
            } else {
                sink.AddLine(gfx::pt(x + r, y + h));
            }
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: gfx::pt(x, y + h - r),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.AddLine(gfx::pt(x, y + s));
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: gfx::pt(x, y),
                point2: gfx::pt(x - s, y),
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            path.cast()
        }
    }

    pub fn draw(&self, g: &Gfx) -> Result<()> {
        let (x, y, w, h) = self.bounds();
        let shape = self.shape(g)?;
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
            // уезжает за край весь остров, кроме снега: тот остаётся на месте
            let px = DPI.load(std::sync::atomic::Ordering::Relaxed).max(96) as f64 / 96.0;
            let up = ((self.shift() * px).round() / px) as f32;
            if self.away() {
                if !self.hidden {
                    self.winter.draw_snow(g, FULL_H);
                }
                return g.ctx.EndDraw(None, None);
            }
            g.ctx.SetTransform(&Matrix3x2 {
                m32: up,
                ..Matrix3x2::identity()
            });
            // звенит будильник — фон переливается от тёмно-красного к серому
            let bg = if self.state == State::Toast && self.toasts.ringing() {
                let p = self.toasts.pulse();
                let mix = |a: f32, b: f32| b + (a - b) * p;
                (mix(RED.0, GREY.0), mix(RED.1, GREY.1), mix(RED.2, GREY.2))
            } else {
                (0.0, 0.0, 0.0)
            };
            self.brush.SetColor(&g.srgb(bg.0, bg.1, bg.2, 1.0));
            if !skip(2) {
                self.look.shadow(g, &shape)?;
            }
            if !skip(4) {
                motion::placed(g, 1.0, 0.0, (0.0, 0.0), (0.0, -up), || self.winter.draw_snow(g, FULL_H));
            }
            // ждут ещё уведомления — под плашкой видна «стопка»
            for i in (0..2).rev() {
                let p = (self.toasts.stack() - i as f32).clamp(0.0, 1.0);
                if p > 0.01 && self.state == State::Toast {
                    let n = (i + 1) as f32;
                    let (inset, down) = (13.0 * n, 6.0 * n * p);
                    let c = if i == 0 { 0x1C1C21 } else { 0x131317 };
                    let r = (self.radius() as f32 - 2.0 * n).max(6.0);
                    let (hx, hh) = (x as f32 + inset, h as f32 * 0.5);
                    self.kit
                        .fill_round(g, hx, h as f32 - hh + down, w as f32 - inset * 2.0, hh, r, theme::hex(c, 1.0), p);
                }
            }
            self.brush.SetColor(&g.srgb(bg.0, bg.1, bg.2, self.opacity));
            g.ctx.FillGeometry(&shape, &self.brush, None);
            let r = self.radius() as f32;
            let f = Frame {
                x: x as f32,
                y: y as f32,
                w: w as f32,
                h: h as f32,
                r,
                s: (r * 0.5).min(8.0),
                dip: self.rim.dip(),
            };
            self.look.under(g, &shape, f)?;
            let (tips, red) = self.rim.tips();
            self.look.tips(g, &shape, f.h, self.rim.deepest() as f32, tips as f32, red)?;

            let toast = self.state == State::Toast;
            // свёрнутое содержимое гаснет, как только остров начал расти; содержимое панели всплывает следом за краем
            let pill_a = motion::both(self.pill_a);
            let panel_a = motion::both(motion::span(self.show, 0.2, 0.8));
            let (xf, yf, wf, hf) = (x as f32, y as f32, w as f32, h as f32);
            let hint = self.drop_hint && self.state != State::Expanded;
            let pill_a = if hint { 0.0 } else { pill_a };
            let ph = hf.min(self.pill_size().1 as f32);
            self.pill.draw(g, &self.kit, &self.panel.weather, xf, yf, wf, ph, pill_a);
            if toast || self.toasts.visible() {
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                self.toasts.draw(g, xf + wf / 2.0, yf, wf, 1.0);
                g.ctx.PopAxisAlignedClip();
            }
            self.sunset(g, &shape, panel_a);
            if panel_a > 0.01 && !skip(8) {
                let sheet = self.sheet(g, panel_a)?;
                // содержимое не вылезает за остров, пока он ещё не дорос до панели
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                let (ox, oy) = self.panel_origin();
                let s = 0.95 + 0.05 * motion::out(self.show);
                motion::placed(g, s, 0.0, (xf + wf / 2.0, yf), (0.0, 0.0), || match &sheet {
                    Some(b) => g.ctx.DrawBitmap(b, None, 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None),
                    None => {
                        theme::on_glass(|| self.panel.draw(g, ox, oy, panel_a));
                        self.panel.draw_vpn_card(g, ox, oy, panel_a);
                    }
                });
                g.ctx.PopAxisAlignedClip();
            } else {
                *self.sheet.borrow_mut() = None;
            }
            if hint {
                self.brush.SetColor(&g.srgb(0.0, 0.0, 0.0, 0.9));
                g.ctx.FillGeometry(&shape, &self.brush, None);
                // пока чёлка растёт под подсказку, текст за край не вылезает
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                self.panel.draw_drop_hint(g, xf, yf, wf, hf);
                g.ctx.PopAxisAlignedClip();
            }
            self.draw_undo(g, panel_a);
            self.look.over(g, f)?;
            if !skip(4) {
                self.winter.draw_lights(g, &self.brush, self.edge(), &self.rim);
            }
            self.pill.draw_tip(g, &self.kit, xf + wf / 2.0, yf + hf, pill_a);
            // подсказка может выходить за нижний край острова
            if panel_a > 0.01 {
                let (ox, oy) = self.panel_origin();
                self.panel.draw_tip(g, ox, oy, panel_a);
            }
            g.ctx.SetTransform(&Matrix3x2::identity());
            g.ctx.EndDraw(None, None)?;
        }
        Ok(())
    }

    /// Панель в натуральную величину отдельным кадром: пока она проявляется, увеличивается уже готовая картинка.
    /// Иначе размер букв меняется каждый кадр, и все надписи приходится рисовать заново — раскрытие шло вдвое реже монитора.
    fn sheet(&self, g: &Gfx, alpha: f32) -> Result<Option<ID2D1Bitmap1>> {
        let mut slot = self.sheet.borrow_mut();
        if self.show >= 1.0 || skip(1) {
            *slot = None;
            return Ok(None);
        }
        unsafe {
            let (mut dpi, mut dpi_y) = (96.0, 96.0);
            g.ctx.GetDpi(&mut dpi, &mut dpi_y);
            let same = |b: &ID2D1Bitmap1| {
                let s = b.GetPixelSize();
                let (mut x, mut y) = (0.0, 0.0);
                b.GetDpi(&mut x, &mut y);
                (s.width, s.height, x) == (g.width, g.height, dpi)
            };
            if !slot.as_ref().is_some_and(same) {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                    ..Default::default()
                };
                let size = D2D_SIZE_U {
                    width: g.width,
                    height: g.height,
                };
                *slot = Some(g.ctx.CreateBitmap(size, None, 0, &props)?);
            }
            let Some(b) = slot.clone() else { return Ok(None) };
            let mut place = Matrix3x2::default();
            g.ctx.GetTransform(&mut place);
            let old = g.ctx.GetTarget()?;
            g.ctx.SetTarget(&b);
            g.ctx.SetTransform(&Matrix3x2::identity());
            g.ctx.Clear(Some(&gfx::clear()));
            let (ox, oy) = self.panel_origin();
            theme::on_glass(|| self.panel.draw(g, ox, oy, alpha));
            self.panel.draw_vpn_card(g, ox, oy, alpha);
            g.ctx.SetTarget(&old);
            g.ctx.SetTransform(&place);
            Ok(Some(b))
        }
    }

    /// Предложить вернуть удалённое, не сворачивая панель.
    pub fn offer_undo(&mut self, g: &Gfx, s: Status) {
        let w = crate::cliptab::measure(g, &s.title, &self.undo_fmt).ceil() + 18.0 * 2.0 + 14.0 + UNDO_W;
        self.undo = Some((s, w, Instant::now()));
    }

    /// Полоска «Вернуть»: x, y, ширина — в точках окна.
    fn undo_box(&self) -> Option<(f32, f32, f32)> {
        let (_, w, _) = self.undo.as_ref().filter(|_| self.state == State::Expanded)?;
        Some((((FULL_W as f32 - w) / 2.0).round(), PANEL.1 as f32 + 10.0, *w))
    }

    /// Нажали на «Вернуть» — отдаёт, что вернуть.
    pub fn undo_hit(&mut self, (x, y): (f64, f64)) -> Option<Status> {
        let (l, t, w) = self.undo_box()?;
        let on = (l..l + w).contains(&(x as f32)) && (t..t + UNDO_H).contains(&(y as f32));
        if on { self.undo.take().map(|u| u.0) } else { None }
    }

    /// Время вышло — убрать; панель свернули раньше — отдать, чтобы показать плашкой.
    pub fn undo_tick(&mut self) -> Option<Status> {
        let (s, _, at) = self.undo.as_ref()?;
        let old = at.elapsed().as_millis() as u64 >= s.ms;
        if old && self.state == State::Expanded {
            // последний кадр — уже без неё
            self.undo = None;
            self.frames = 0;
            self.show = self.show.min(0.999);
            return None;
        }
        if old || self.state != State::Expanded {
            self.undo.take().map(|u| u.0)
        } else {
            None
        }
    }

    fn draw_undo(&self, g: &Gfx, a: f32) {
        let (Some((l, t, w)), Some((s, ..))) = (self.undo_box(), &self.undo) else {
            return;
        };
        if a <= 0.01 {
            return;
        }
        let k = &self.kit;
        k.fill_round(g, l, t, w, UNDO_H, UNDO_H / 2.0, theme::hex(0x2C2C33, 1.0), a);
        k.stroke_round(g, l, t, w, UNDO_H, UNDO_H / 2.0, theme::hex(0x4A4A55, 1.0), a);
        let r = l + w - 18.0;
        k.text(g, &s.title, &self.undo_fmt, gfx::rect(l + 18.0, t, r - UNDO_W, t + UNDO_H), theme::FG, a);
        k.text(g, "Вернуть", &self.undo_fmt, gfx::rect(r - UNDO_W, t, r + 4.0, t + UNDO_H), theme::accent(), a);
    }

    /// Тема «Закат»: размытые пальмы на панели. Картинка запечена заранее: 300×157, синий-зелёный-красный.
    fn sunset(&self, g: &Gfx, shape: &ID2D1PathGeometry, alpha: f32) {
        const PALMS: &[u8] = include_bytes!("../assets/sunset.bgr");
        const SIZE: (u32, u32) = (300, 157);
        let mut slot = self.back.borrow_mut();
        if !theme::sunset() {
            *slot = None;
            return;
        }
        if alpha <= 0.01 {
            return;
        }
        if slot.as_ref().is_none_or(|s| s.0 != g.white) {
            let c = crate::media::Cover {
                w: SIZE.0,
                h: SIZE.1,
                bgra: PALMS.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            };
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let b = crate::home::cover_bitmap(g, &c).and_then(|b| unsafe { g.ctx.CreateBitmapBrush(&b, Some(&props), None) });
            *slot = b.ok().map(|b| (g.white, b));
        }
        let Some((_, b)) = slot.as_ref() else { return };
        unsafe {
            let size = b.GetBitmap().map(|b| b.GetSize()).unwrap_or_default();
            if size.width < 1.0 {
                return;
            }
            let (ox, oy) = self.panel_origin();
            b.SetTransform(&Matrix3x2 {
                m11: PANEL.0 as f32 / size.width,
                m22: PANEL.1 as f32 / size.height,
                m31: ox,
                m32: oy,
                ..Default::default()
            });
            b.SetOpacity(alpha);
            g.ctx.FillGeometry(shape, b, None);
        }
    }

    /// Курсор над островом? Координаты — DIP внутри окна, `m` — запас вокруг края в точках.
    /// Чёлки сейчас не видно.
    pub fn away(&self) -> bool {
        self.state == State::Collapsed && (self.hidden && !self.peek || self.slide.x == UP)
    }

    pub fn hit(&self, px: f64, py: f64, m: f64) -> bool {
        if self.away() || self.slide.target != 0.0 {
            return false;
        }
        // полоска «Вернуть» висит под панелью — курсор на ней ещё «над островом»
        if let Some((l, t, w)) = self.undo_box()
            && (l..l + w).contains(&(px as f32))
            && (t - 10.0..t + UNDO_H).contains(&(py as f32))
        {
            return true;
        }
        let (x, y, w, h) = self.bounds();
        if px < x - m || px > x + w + m || py < y - m || py > y + h + m {
            return false;
        }
        let r = self.radius();
        // нижние углы скруглены: проверяем попадание в четверть круга
        let cy = y + h - r;
        if py <= cy {
            return true;
        }
        let cx = if px < x + r {
            x + r
        } else if px > x + w - r {
            x + w - r
        } else {
            return true;
        };
        let (dx, dy) = (px - cx, py - cy);
        dx * dx + dy * dy <= (r + m) * (r + m)
    }
}
