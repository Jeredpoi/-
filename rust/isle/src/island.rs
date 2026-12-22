//! Сам остров: свёрнутая чёлка и раскрытая панель, пружины размера, отрисовка.
//! Размеры — из C#-версии: окно 1010×660 DIP, чёлка 210×34 (углы 18), панель 900×470 (углы 40).

use crate::gfx::{self, Gfx};
use crate::look::{Frame, Look};
use crate::panel::Panel;
use crate::spring::Spring;
use crate::toast::Toasts;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{Interface, Result};

pub const FULL_W: f64 = 1010.0;
pub const FULL_H: f64 = 660.0;
const PILL: (f64, f64) = (210.0, 34.0);
const PANEL: (f64, f64) = (900.0, 470.0);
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
            frames: 0,
            grown: false,
            brush,
            clock_fmt,
            panel,
            toasts,
            clock: String::new(),
            look,
            drop_hint: false,
        })
    }

    pub fn expand(&mut self) {
        if self.state == State::Expanded {
            return;
        }
        self.state = State::Expanded;
        self.look.glow(None); // панель раскрывается — цветная подсветка всплывашки не нужна
        // поверх открытой панели уведомления не показываем — они остаются в центре уведомлений Windows
        self.toasts.clear();
        // раскрытие — мягкая пружина с заметным перелётом
        self.w.retarget(PANEL.0, 760.0, 0.9, 16.0);
        self.h.retarget(PANEL.1, 760.0, 0.9, 7.0);
        self.frames = 0;
    }

    pub fn collapse(&mut self) {
        if self.state == State::Collapsed {
            return;
        }
        self.state = State::Collapsed;
        // сворачивание в чёлку — жёстче и с меньшим перелётом
        let (w, h) = self.pill_size();
        self.w.retarget(w, 950.0, 0.8, 8.0);
        self.h.retarget(h, 950.0, 0.8, 4.0);
        self.frames = 0;
    }

    /// Показать плашку уведомления размера `w`×`h` (или сменить на следующую).
    pub fn show_toast(&mut self, w: f64, h: f64) {
        self.state = State::Toast;
        self.w.retarget(w, 700.0, 0.82, 6.0);
        self.h.retarget(h, 700.0, 0.82, 3.0);
        self.frames = 0;
    }

    /// Плашки кончились — обратно в чёлку.
    pub fn end_toast(&mut self) {
        if self.state != State::Toast {
            return;
        }
        self.toasts.clear();
        self.look.glow(None);
        self.collapse();
    }

    fn pill_size(&self) -> (f64, f64) {
        if self.grown { (PILL.0 + 16.0, PILL.1.max(38.0)) } else { PILL }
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
    }

    /// Левый верхний угол содержимого панели: оно фиксированного размера и стоит по центру острова,
    /// поэтому, пока остров растёт, раскладка не пересчитывается (как FixedCenter в C#-версии).
    pub fn panel_origin(&self) -> (f32, f32) {
        (((FULL_W - PANEL.0) / 2.0) as f32, 0.0)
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
            self.brush.SetColor(&g.srgb(0.0, 0.0, 0.0, 1.0));
            self.look.shadow(g, &shape)?;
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

            // свёрнутое содержимое гаснет, как только остров начал расти, раскрытое — проявляется ближе к концу
            let toast = self.state == State::Toast;
            let pill_a = if toast { 0.0 } else { (1.0 - (h - PILL.1) / 50.0).clamp(0.0, 1.0) as f32 };
            let panel_a = ((h - 220.0) / 200.0).clamp(0.0, 1.0) as f32;
            let (xf, yf, wf, hf) = (x as f32, y as f32, w as f32, h as f32);
            self.text(g, &self.clock, &self.clock_fmt, gfx::rect(xf, yf, xf + wf, yf + PILL.1 as f32), pill_a * 0.92);
            if toast {
                // плашка проявляется, пока чёлка дорастает до её размера
                let a = ((h - PILL.1 - 8.0) / 16.0).clamp(0.0, 1.0) as f32;
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                self.toasts.draw(g, xf, yf, wf, hf, a);
                g.ctx.PopAxisAlignedClip();
            }
            if panel_a > 0.01 {
                // содержимое не вылезает за остров, пока он ещё не дорос до панели
                g.ctx.PushAxisAlignedClip(&gfx::rect(xf, yf, xf + wf, yf + hf), D2D1_ANTIALIAS_MODE_ALIASED);
                let (ox, oy) = self.panel_origin();
                self.panel.draw(g, ox, oy, PANEL.1 as f32, panel_a);
                self.panel.draw_vpn_card(g, ox, oy, panel_a);
                self.panel.draw_tip(g, ox, oy, panel_a);
                g.ctx.PopAxisAlignedClip();
            }
            if self.drop_hint && self.state != State::Expanded {
                self.brush.SetColor(&g.srgb(0.0, 0.0, 0.0, 0.9));
                g.ctx.FillGeometry(&shape, &self.brush, None);
                self.panel.draw_drop_hint(g, xf, yf, wf, hf);
            }
            self.look.over(g, f)?;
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
