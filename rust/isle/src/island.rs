//! Сам остров: свёрнутая чёлка и раскрытая панель, пружины размера, отрисовка.
//! Размеры — из C#-версии: окно 1010×660 DIP, чёлка 210×34 (углы 18), панель 900×470 (углы 40).

use crate::gfx::{self, Gfx};
use crate::look::{Frame, Look};
use crate::motion;
use crate::panel::Panel;
use crate::spring::Spring;
use crate::theme::{self, Rgba};
use crate::toast::Toasts;
use crate::ui::{self, Kit};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{Interface, Result};

pub const FULL_W: f64 = 1010.0;
pub const FULL_H: f64 = 660.0;
const PILL: (f64, f64) = (210.0, 34.0);
const PANEL: (f64, f64) = (900.0, 470.0);
/// чёлка с таймером: ширина, поля, место под время
const TIMER_W: f64 = 240.0;
const PILL_PAD: f64 = 14.0;
const TIME_W: f64 = 66.0;
const WARN: Rgba = theme::hex(0xFF8A8A, 1.0);
const RED: Rgba = theme::hex(0x5A1418, 1.0);
const GREY: Rgba = theme::hex(0x2A2A30, 1.0);
const PILL_R: f64 = 18.0;
const PANEL_R: f64 = 40.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Collapsed,
    Expanded,
    /// чёлка показывает плашку уведомления
    Toast,
}

pub struct Island {
    pub state: State,
    w: Spring,
    h: Spring,
    /// проявление содержимого панели и чёлки, 0…1
    show: f32,
    pill: f32,
    frames: u32, // кадров с начала текущей анимации
    /// чёлка «тянется» к курсору: шире на 16 и выше до 38
    pub grown: bool,
    brush: ID2D1SolidColorBrush,
    clock_fmt: IDWriteTextFormat,
    pub panel: Panel,
    pub toasts: Toasts,
    pub clock: String,
    /// тень, обводка, подкраска обложкой, свечение статуса
    pub look: Look,
    /// над чёлкой держат файлы
    pub drop_hint: bool,
    /// время вышло: пару секунд в чёлке стоит «Готово»
    done_until: Option<Instant>,
    /// что сейчас показывает таймер в чёлке — чтобы не рисовать кадр впустую
    pill_key: (u64, u8),
    label_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    cross: ID2D1PathGeometry,
    kit: Kit,
}

/// Кнопка в чёлке с таймером.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PillHit {
    Cancel,
    Row,
}

impl Island {
    pub fn new(g: &Gfx) -> Result<Self> {
        let brush = unsafe { g.ctx.CreateSolidColorBrush(&g.srgb(1.0, 1.0, 1.0, 1.0), None)? };
        let clock_fmt = g.text_format(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let panel = Panel::new(g)?;
        let toasts = Toasts::new(g)?;
        let look = Look::new(g)?;
        unsafe {
            clock_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            clock_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        Ok(Self {
            state: State::Collapsed,
            w: Spring::new(PILL.0),
            h: Spring::new(PILL.1),
            show: 0.0,
            pill: 1.0,
            frames: 0,
            grown: false,
            brush,
            clock_fmt,
            panel,
            toasts,
            clock: String::new(),
            look,
            drop_hint: false,
            done_until: None,
            pill_key: (0, 0),
            label_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            time_fmt: ui::one_line(g, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            cross: ui::geo(g, crate::notesview::CLOSE)?,
            kit: Kit::new(g)?,
        })
    }

    pub fn expand(&mut self) {
        if self.state == State::Expanded {
            return;
        }
        self.state = State::Expanded;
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
        self.state = State::Collapsed;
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
        let w = if self.timer_shown() { TIMER_W } else { PILL.0 };
        if self.grown { (w + 16.0, PILL.1.max(38.0)) } else { (w, PILL.1) }
    }

    // ---------- таймер в чёлке ----------

    fn timer_done(&self) -> bool {
        self.done_until.is_some_and(|t| Instant::now() < t)
    }

    /// Вместо часов — таймер: идёт, на паузе или только что вышел.
    pub fn timer_shown(&self) -> bool {
        self.panel.notes.timer.active() || self.timer_done()
    }

    pub fn timer_finished(&mut self) {
        self.done_until = Some(Instant::now() + Duration::from_millis(2500));
    }

    /// Последние 10 секунд — красным.
    fn timer_warn(&self) -> bool {
        let t = &self.panel.notes.timer;
        t.running() && (1..=10).contains(&t.secs_up())
    }

    /// Время в чёлке сменилось, таймер появился или пропал. `true` — нужен кадр.
    pub fn timer_tick(&mut self) -> bool {
        if self.done_until.is_some() && !self.timer_done() {
            self.done_until = None;
        }
        let t = &self.panel.notes.timer;
        let flags = self.timer_shown() as u8 | (t.paused() as u8) << 1 | (self.timer_done() as u8) << 2;
        let key = (if t.active() { t.secs_up() } else { 0 }, flags);
        let changed = key != self.pill_key;
        self.pill_key = key;
        if self.state == State::Collapsed {
            let (w, h) = self.pill_size();
            if (self.w.target - w).abs() > 0.5 {
                self.w.retarget(w, 460.0, 0.85, 4.0);
                self.h.retarget(h, 460.0, 0.85, 2.0);
                self.frames = 0;
            }
        }
        // последние секунды время мигает — кадры нужны постоянно
        changed || (self.state == State::Collapsed && self.timer_warn())
    }

    /// Что под курсором в чёлке с таймером (DIP внутри окна).
    pub fn pill_hit(&self, px: f64, py: f64) -> Option<PillHit> {
        if self.state != State::Collapsed || !self.timer_shown() || !self.hit(px, py, 0.0) {
            return None;
        }
        let (x, _, w, _) = self.bounds();
        let l = x + w - PILL_PAD - TIME_W - 6.0 - 24.0;
        let cancel = self.panel.notes.timer.active() && (l..l + 24.0).contains(&px);
        Some(if cancel { PillHit::Cancel } else { PillHit::Row })
    }

    fn draw_timer(&self, g: &Gfx, x: f32, y: f32, w: f32, h: f32, alpha: f32) {
        let k = &self.kit;
        let t = &self.panel.notes.timer;
        let pad = PILL_PAD as f32;
        k.text(g, "Таймер", &self.label_fmt, gfx::rect(x + pad, y, x + w / 2.0, y + h), theme::MUTED, alpha);
        let right = x + w - pad;
        let tw = TIME_W as f32;
        let warn = self.timer_warn();
        let (text, color) = if self.timer_done() {
            ("Готово".to_string(), theme::ACCENT)
        } else if t.paused() {
            (format!("❚❚ {}", crate::timer::format(t.secs_up())), theme::MUTED)
        } else {
            (crate::timer::format(t.secs_up()), if warn { WARN } else { theme::ACCENT })
        };
        let a = if warn {
            // мягко мигает: 1 → 0,5 → 1 за секунду
            0.75 + 0.25 * (t.left().as_secs_f32() * std::f32::consts::TAU).cos()
        } else {
            1.0
        };
        k.text(g, &text, &self.time_fmt, gfx::rect(right - tw, y, right, y + h), color, alpha * a);
        if t.active() {
            let l = right - tw - 6.0 - 24.0;
            k.icon(g, &self.cross, l + 6.5, y + (h - 11.0) / 2.0, 11.0, 1.75, theme::MUTED, alpha);
        }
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
            || self.panel.animating()
            || self.look.animating(self.state == State::Collapsed)
            || self.toasts.animating()
            || self.show != self.show_to()
            || self.pill != self.pill_to()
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
        (self.state == State::Collapsed && self.h.x < PILL.1 + 40.0) as u8 as f32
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
        self.pill = go(self.pill, self.pill_to(), 0.24, 0.09);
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
        let k = ((self.h.x - PILL.1) / (PANEL.1 - PILL.1)).clamp(0.0, 1.0);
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
            sink.AddLine(gfx::pt(x + r, y + h));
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

    fn text(&self, g: &Gfx, s: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F, alpha: f32) {
        if alpha <= 0.01 {
            return;
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&g.srgb(1.0, 1.0, 1.0, alpha));
            g.ctx
                .DrawText(&wide, fmt, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn draw(&self, g: &Gfx) -> Result<()> {
        let (x, y, w, h) = self.bounds();
        let shape = self.shape(g)?;
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
            // звенит будильник — фон переливается от тёмно-красного к серому
            let bg = if self.state == State::Toast && self.toasts.ringing() {
                let p = self.toasts.pulse();
                let mix = |a: f32, b: f32| b + (a - b) * p;
                (mix(RED.0, GREY.0), mix(RED.1, GREY.1), mix(RED.2, GREY.2))
            } else {
                (0.0, 0.0, 0.0)
            };
            self.brush.SetColor(&g.srgb(bg.0, bg.1, bg.2, 1.0));
            self.look.shadow(g, &shape)?;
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
            self.brush.SetColor(&g.srgb(bg.0, bg.1, bg.2, 1.0));
            g.ctx.FillGeometry(&shape, &self.brush, None);
            let r = self.radius() as f32;
            let f = Frame {
                x: x as f32,
                y: y as f32,
                w: w as f32,
                h: h as f32,
                r,
                s: (r * 0.5).min(8.0),
            };
            self.look.under(g, &shape, f)?;

            let toast = self.state == State::Toast;
            // свёрнутое содержимое гаснет, как только остров начал расти; содержимое панели всплывает следом за краем
            let pill_a = motion::both(self.pill);
            let panel_a = motion::both(motion::span(self.show, 0.2, 0.8));
            let (xf, yf, wf, hf) = (x as f32, y as f32, w as f32, h as f32);
            let hint = self.drop_hint && self.state != State::Expanded;
            let pill_a = if hint { 0.0 } else { pill_a };
            if self.timer_shown() {
                if pill_a > 0.01 {
                    self.draw_timer(g, xf, yf, wf, hf.min(38.0), pill_a);
                }
            } else {
                self.text(g, &self.clock, &self.clock_fmt, gfx::rect(xf, yf, xf + wf, yf + PILL.1 as f32), pill_a * 0.92);
            }
            if toast || self.toasts.visible() {
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                self.toasts.draw(g, xf + wf / 2.0, yf, wf, 1.0);
                g.ctx.PopAxisAlignedClip();
            }
            if panel_a > 0.01 {
                // содержимое не вылезает за остров, пока он ещё не дорос до панели
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                let (ox, oy) = self.panel_origin();
                let s = 0.95 + 0.05 * motion::out(self.show);
                motion::placed(g, s, 0.0, (xf + wf / 2.0, yf), (0.0, 0.0), || {
                    self.panel.draw(g, ox, oy, PANEL.1 as f32, panel_a);
                    self.panel.draw_vpn_card(g, ox, oy, panel_a);
                });
                g.ctx.PopAxisAlignedClip();
            }
            if hint {
                self.brush.SetColor(&g.srgb(0.0, 0.0, 0.0, 0.9));
                g.ctx.FillGeometry(&shape, &self.brush, None);
                self.panel.draw_drop_hint(g, xf, yf, wf, hf);
            }
            self.look.over(g, f)?;
            // подсказка может выходить за нижний край острова
            if panel_a > 0.01 {
                let (ox, oy) = self.panel_origin();
                self.panel.draw_tip(g, ox, oy, panel_a);
            }
            g.ctx.EndDraw(None, None)?;
        }
        Ok(())
    }

    /// Курсор над островом? Координаты — DIP внутри окна, `m` — запас вокруг края в точках.
    pub fn hit(&self, px: f64, py: f64, m: f64) -> bool {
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
