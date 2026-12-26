//! Поле ввода на Direct2D: текст, курсор, выделение, прокрутка, буфер обмена — вид `TextBox` из `Styles.xaml`.
//! Сам текст и отмена — в `textbuf.rs`, раскладку строк считает DirectWrite.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use crate::clip;
use crate::gfx::{self, Gfx};
use crate::menu::popup;
use crate::textbuf::TextBuf;
use crate::theme::{self, Rgba, hex};
use crate::ui::Kit;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{MENU_ITEM_FLAGS, MF_GRAYED};
use windows::core::Result;

pub const FOCUS_BORDER: Rgba = hex(0x4A4A55, 1.0);
pub const SELECTION: Rgba = hex(0x3B5B8F, 1.0);
pub const THUMB: Rgba = hex(0x3A3A42, 1.0);
pub const BLINK: Duration = Duration::from_millis(530);
const RADIUS: f32 = 12.0;

/// Клавиатура поля ввода — общая для простого (`Edit`) и форматированного (`RichEdit`).
pub trait Field {
    /// Набранный символ. `true` — поле его взяло.
    fn char(&mut self, c: char) -> bool;
    /// Клавиша. `true` — поле её обработало (текст, курсор или выделение могли измениться).
    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool;
}

/// Строка на экране: с какой позиции, где кончается текст (без переноса), верх.
struct Line {
    start: usize,
    end: usize,
    y: f32,
}

pub struct Edit {
    pub buf: TextBuf,
    pub focused: bool,
    /// в поле ошибка — рамка красная
    pub error: bool,
    /// пароль: вместо букв — точки, в буфер обмена не отдаём
    pub secret: bool,
    multi: bool,
    hint: &'static str,
    w: f32,
    h: f32,
    pad: (f32, f32),
    scroll: (f32, f32),
    dwrite: IDWriteFactory,
    fmt: IDWriteTextFormat,
    layout: RefCell<Option<(u64, IDWriteTextLayout)>>,
    /// мышь тянет выделение
    dragging: bool,
    clicks: (u32, Instant, f32, f32),
    /// столбец, который держат стрелки вверх/вниз
    goal: Option<f32>,
    blink: Instant,
    shown: Cell<bool>,
}

impl Edit {
    pub fn new(g: &Gfx, multi: bool, size: f32, w: f32, h: f32, pad: (f32, f32), hint: &'static str) -> Result<Self> {
        let fmt = g.text_format(size, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            fmt.SetWordWrapping(if multi { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
        }
        Ok(Self {
            buf: TextBuf::new(),
            focused: false,
            error: false,
            secret: false,
            multi,
            hint,
            w,
            h,
            // TextBox добавляет к полям ещё 2 точки
            pad: (pad.0 + 2.0, pad.1),
            scroll: (0.0, 0.0),
            dwrite: g.dwrite.clone(),
            fmt,
            layout: RefCell::new(None),
            dragging: false,
            clicks: (0, Instant::now(), 0.0, 0.0),
            goal: None,
            blink: Instant::now(),
            shown: Cell::new(false),
        })
    }

    fn inner(&self) -> (f32, f32) {
        (self.w - 2.0 * self.pad.0, self.h - 2.0 * self.pad.1)
    }

    fn layout(&self) -> Option<IDWriteTextLayout> {
        let mut slot = self.layout.borrow_mut();
        if let Some((rev, l)) = slot.as_ref()
            && *rev == self.buf.rev
        {
            return Some(l.clone());
        }
        let (w, _) = self.inner();
        let dots;
        let units = if self.secret {
            dots = vec!['●' as u16; self.buf.units().len()];
            &dots
        } else {
            self.buf.units()
        };
        let l = unsafe { self.dwrite.CreateTextLayout(units, &self.fmt, w, 100_000.0) }.ok()?;
        *slot = Some((self.buf.rev, l.clone()));
        Some(l)
    }

    fn lines(&self) -> Vec<Line> {
        let Some(l) = self.layout() else { return Vec::new() };
        let mut n = 0;
        unsafe {
            let _ = l.GetLineMetrics(None, &mut n);
            let mut m = vec![DWRITE_LINE_METRICS::default(); n as usize];
            if l.GetLineMetrics(Some(&mut m), &mut n).is_err() {
                return Vec::new();
            }
            let (mut at, mut y) = (0usize, 0f32);
            let count = m.len();
            m.iter()
                .enumerate()
                .map(|(i, m)| {
                    let next = at + m.length as usize;
                    // мягкий перенос: последняя позиция строки — перед пробелом, иначе курсор уедет на следующую
                    let end = if m.newlineLength > 0 || i + 1 == count {
                        next - m.newlineLength as usize
                    } else {
                        self.buf.prev(next).max(at)
                    };
                    let line = Line { start: at, end, y };
                    at = next;
                    y += m.height;
                    line
                })
                .collect()
        }
    }

    fn content(&self) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = self.layout() {
            unsafe {
                let _ = l.GetMetrics(&mut m);
            }
        }
        (m.widthIncludingTrailingWhitespace, m.height)
    }

    /// Место курсора внутри текста: x, верх, высота.
    fn caret_at(&self, pos: usize) -> (f32, f32, f32) {
        let (mut x, mut y) = (0f32, 0f32);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if let Some(l) = self.layout() {
            unsafe {
                let _ = l.HitTestTextPosition(pos as u32, false, &mut x, &mut y, &mut m);
            }
        }
        (x, y, if m.height > 0.0 { m.height } else { 17.0 })
    }

    /// Позиция в тексте под точкой (координаты текста).
    fn pos_at(&self, x: f32, y: f32) -> usize {
        let Some(l) = self.layout() else { return 0 };
        let (mut trail, mut inside) = (Default::default(), Default::default());
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = l.HitTestPoint(x, y, &mut trail, &mut inside, &mut m);
        }
        let pos = (m.textPosition + if trail.as_bool() { m.length } else { 0 }) as usize;
        // щелчок правее конца строки — конец этой строки, а не начало следующей
        match self.lines().iter().rfind(|l| l.y <= y.max(0.0)) {
            Some(l) => pos.clamp(l.start, l.end.max(l.start)),
            None => pos.min(self.buf.units().len()),
        }
    }

    fn max_scroll(&self) -> (f32, f32) {
        let (w, h) = self.inner();
        let (cw, ch) = self.content();
        if self.multi {
            (0.0, (ch - h).max(0.0))
        } else {
            ((cw + 2.0 - w).max(0.0), 0.0)
        }
    }

    /// После правки или движения курсора: он на виду и не мигает в этот момент.
    fn touched(&mut self) {
        self.blink = Instant::now();
        let (w, h) = self.inner();
        let (x, y, ch) = self.caret_at(self.buf.caret);
        let max = self.max_scroll();
        if self.multi {
            let s = self.scroll.1.min(y).max(y + ch - h);
            self.scroll.1 = s.clamp(0.0, max.1);
        } else {
            let s = self.scroll.0.min(x).max(x + 2.0 - w);
            self.scroll.0 = s.clamp(0.0, max.0);
        }
    }

    /// Высота по тексту: поле растёт вместе с ним до `max`.
    pub fn fit(&mut self, min: f32, max: f32) {
        let h = (self.content().1 + 2.0 * self.pad.1).clamp(min, max);
        if h != self.h {
            self.h = h;
            self.touched();
        }
    }

    /// Другая ширина поля: строки переносятся заново.
    pub fn set_width(&mut self, w: f32) {
        if w != self.w {
            self.w = w;
            *self.layout.borrow_mut() = None;
        }
    }

    pub fn height(&self) -> f32 {
        self.h
    }

    pub fn focus(&mut self, on: bool) {
        self.focused = on;
        self.dragging &= on;
        self.blink = Instant::now();
    }

    pub fn text(&self) -> String {
        self.buf.text()
    }

    /// Текст в пустом поле.
    pub fn set_hint(&mut self, hint: &'static str) {
        self.hint = hint;
    }

    /// Забыть всё: текст, отмену и готовую раскладку.
    pub fn wipe(&mut self) {
        self.buf = TextBuf::new();
        *self.layout.borrow_mut() = None;
        self.scroll = (0.0, 0.0);
    }

    pub fn set_text(&mut self, s: &str) {
        self.buf.set(s);
        self.touched();
    }

    pub fn insert(&mut self, s: &str, select: bool) {
        self.buf.insert(s, select);
        self.touched();
    }

    // ---------- мышь (координаты — от левого верхнего угла поля) ----------

    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        let ty = if self.multi { 0.0 } else { self.center() };
        (x - self.pad.0 + self.scroll.0, y - self.pad.1 - ty + self.scroll.1)
    }

    /// Сдвиг однострочного текста вниз, чтобы он стоял по центру поля.
    fn center(&self) -> f32 {
        ((self.inner().1 - self.content().1) / 2.0).max(-self.pad.1)
    }

    pub fn down(&mut self, x: f32, y: f32, shift: bool) {
        self.focus(true);
        let (lx, ly) = self.local(x, y);
        let pos = self.pos_at(lx, ly);
        let (n, t, px, py) = self.clicks;
        let again = t.elapsed().as_millis() < unsafe { GetDoubleClickTime() } as u128 && (x - px).abs() < 4.0 && (y - py).abs() < 4.0;
        let n = if again { n % 3 + 1 } else { 1 };
        self.clicks = (n, Instant::now(), x, y);
        self.goal = None;
        match n {
            2 => self.buf.select_word(pos),
            3 => {
                if let Some(l) = self.lines().iter().rfind(|l| l.y <= ly.max(0.0)) {
                    self.buf.go(l.start, false);
                    self.buf.go(l.end, true);
                }
            }
            _ => self.buf.go(pos, shift),
        }
        self.dragging = n == 1;
        self.touched();
    }

    /// Мышь поехала с нажатой кнопкой. `true` — выделение изменилось.
    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        if !self.dragging {
            return false;
        }
        let (lx, ly) = self.local(x, y);
        let pos = self.pos_at(lx, ly);
        if pos == self.buf.caret {
            return false;
        }
        self.buf.go(pos, true);
        self.touched();
        true
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    pub fn up(&mut self) {
        self.dragging = false;
    }

    pub fn wheel(&mut self, delta: i32) -> bool {
        let old = self.scroll.1;
        self.scroll.1 = (old - delta as f32 * 0.4).clamp(0.0, self.max_scroll().1);
        self.scroll.1 != old
    }

    // ---------- клавиатура ----------

    fn vertical(&mut self, dy: f32, keep: bool) {
        let (x, y, h) = self.caret_at(self.buf.caret);
        let gx = *self.goal.get_or_insert(x);
        let to = y + h / 2.0 + dy;
        let bottom = self.content().1;
        if to >= 0.0 && to <= bottom {
            let p = self.pos_at(gx, to);
            self.buf.go(p, keep);
        } else if dy.abs() > h * 1.5 {
            // PageUp/PageDown у края — до самого края
            let p = self.pos_at(gx, to.clamp(0.0, bottom - 1.0));
            self.buf.go(p, keep);
        }
    }

    /// Меню правой кнопки: вырезать, скопировать, вставить (как у `TextBox`).
    pub fn menu(&mut self, hwnd: HWND) {
        let (a, b) = self.buf.sel();
        let part = if a == b || self.secret { MF_GRAYED } else { MENU_ITEM_FLAGS(0) };
        let items = [
            (1, "Вырезать".to_string(), part),
            (2, "Копировать".into(), part),
            (3, "Вставить".into(), MENU_ITEM_FLAGS(0)),
        ];
        self.focus(true);
        match popup(hwnd, &items) {
            1 => self.cut(hwnd),
            2 => {
                clip::copy_text(hwnd, &self.buf.selected());
            }
            3 => self.paste(hwnd),
            _ => return,
        }
        self.touched();
    }

    fn cut(&mut self, hwnd: HWND) {
        if clip::copy_text(hwnd, &self.buf.selected()) {
            self.buf.erase(false, false);
        }
    }

    fn paste(&mut self, hwnd: HWND) {
        let Some(t) = clip::paste_text(hwnd) else { return };
        // в однострочное поле — только первая строка, как в WPF
        let t = if self.multi { t.as_str() } else { t.lines().next().unwrap_or("") };
        if !t.is_empty() {
            self.buf.insert(t, false);
        }
    }

    /// Курсор мигает: пора перерисовать?
    pub fn tick(&self) -> bool {
        self.focused && self.caret_on() != self.shown.get()
    }

    fn caret_on(&self) -> bool {
        (self.blink.elapsed().as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }

    // ---------- рисование ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, x: f32, y: f32, alpha: f32) {
        self.draw_w(g, k, x, y, self.w, alpha);
    }

    /// Только текст, без подложки и рамки: они свои у того, кто рисует.
    pub fn draw_bare(&self, g: &Gfx, k: &Kit, x: f32, y: f32, alpha: f32) {
        self.draw_text(g, k, x, y, self.w, alpha);
    }

    /// Нарисовать поле уже его обычной ширины (рядом появилась кнопка).
    pub fn draw_w(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, alpha: f32) {
        k.fill_round(g, x, y, w, self.h, RADIUS, theme::CARD, alpha);
        let border = if self.error {
            theme::status::ERROR
        } else if self.focused {
            FOCUS_BORDER
        } else {
            theme::CARD_BORDER
        };
        k.stroke_round(g, x, y, w, self.h, RADIUS, border, alpha);
        self.draw_text(g, k, x, y, w, alpha);
    }

    fn draw_text(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, alpha: f32) {
        let (w, h) = (w - 2.0 * self.pad.0, self.inner().1);
        let top = if self.multi { 0.0 } else { self.center() };
        let (tx, ty) = (x + self.pad.0, y + self.pad.1);
        let (ox, oy) = (tx - self.scroll.0, ty + top - self.scroll.1);
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(tx - 1.0, y + 2.0, tx + w + 1.0, y + self.h - 2.0), D2D1_ANTIALIAS_MODE_ALIASED);
            if self.buf.is_empty() {
                k.text(g, self.hint, &self.fmt, gfx::rect(tx, ty + top, tx + w, ty + h), theme::MUTED, alpha * 0.8);
            } else if let Some(l) = self.layout() {
                let (a, b) = self.buf.sel();
                if a != b {
                    highlight(g, k, &l, a, b, ox, oy, alpha);
                }
                g.ctx
                    .DrawTextLayout(gfx::pt(ox, oy), &l, k.color(g, theme::FG, alpha), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            let on = self.focused && self.caret_on();
            self.shown.set(on);
            if on {
                let (cx, cy, ch) = self.caret_at(self.buf.caret);
                let r = gfx::rect(ox + cx, oy + cy, ox + cx + 1.0, oy + cy + ch);
                g.ctx.FillRectangle(&r, k.color(g, theme::FG, alpha));
            }
            g.ctx.PopAxisAlignedClip();
        }
        let max = self.max_scroll().1;
        if max > 0.0 {
            bar(g, k, x + self.w - self.pad.0 + 3.0, ty, h, self.scroll.1, max, alpha);
        }
    }
}

impl Field for Edit {
    fn char(&mut self, c: char) -> bool {
        if !self.focused || (c.is_control() && !(self.multi && matches!(c, '\r' | '\t'))) {
            return false;
        }
        self.buf.typed(c);
        self.goal = None;
        self.touched();
        true
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        if !self.focused {
            return false;
        }
        let vk = VIRTUAL_KEY(vk);
        let (a, b) = self.buf.sel();
        let line_h = self.caret_at(self.buf.caret).2;
        let page = self.inner().1;
        let vertical = matches!(vk, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT);
        if !vertical {
            self.goal = None;
        }
        match vk {
            VK_LEFT if ctrl => self.buf.go(self.buf.word_left(self.buf.caret), shift),
            VK_RIGHT if ctrl => self.buf.go(self.buf.word_right(self.buf.caret), shift),
            VK_LEFT if a != b && !shift => self.buf.go(a, false),
            VK_RIGHT if a != b && !shift => self.buf.go(b, false),
            VK_LEFT => self.buf.go(self.buf.prev(self.buf.caret), shift),
            VK_RIGHT => self.buf.go(self.buf.next(self.buf.caret), shift),
            VK_HOME if ctrl => self.buf.go(0, shift),
            VK_END if ctrl => self.buf.go(self.buf.units().len(), shift),
            VK_HOME | VK_END => {
                let c = self.buf.caret;
                if let Some(l) = self.lines().iter().rfind(|l| l.start <= c) {
                    self.buf.go(if vk == VK_HOME { l.start } else { l.end }, shift);
                }
            }
            VK_UP if self.multi => self.vertical(-line_h, shift),
            VK_DOWN if self.multi => self.vertical(line_h, shift),
            VK_PRIOR if self.multi => self.vertical(-page, shift),
            VK_NEXT if self.multi => self.vertical(page, shift),
            VK_INSERT | VK_C | VK_X if ctrl && self.secret => {}
            VK_DELETE if shift && self.secret => {}
            VK_DELETE if shift && a != b => self.cut(hwnd),
            VK_BACK | VK_DELETE => {
                self.buf.erase(vk == VK_DELETE, ctrl);
            }
            VK_INSERT if shift => self.paste(hwnd),
            VK_INSERT if ctrl && a != b => {
                clip::copy_text(hwnd, &self.buf.selected());
            }
            VK_A if ctrl => {
                self.buf.select_all();
                self.blink = Instant::now();
                return true; // прокрутку «Выделить всё» не трогает
            }
            VK_C if ctrl && a != b => {
                clip::copy_text(hwnd, &self.buf.selected());
            }
            VK_X if ctrl && a != b => self.cut(hwnd),
            VK_V if ctrl => self.paste(hwnd),
            VK_Z if ctrl && !shift => {
                self.buf.undo();
            }
            VK_Y | VK_Z if ctrl => {
                self.buf.redo();
            }
            _ => return false,
        }
        self.touched();
        true
    }
}

/// Подложка выделенного текста `a..b`; (ox, oy) — начало раскладки.
#[allow(clippy::too_many_arguments)]
pub fn highlight(g: &Gfx, k: &Kit, l: &IDWriteTextLayout, a: usize, b: usize, ox: f32, oy: f32, alpha: f32) {
    unsafe {
        let mut n = 0;
        let _ = l.HitTestTextRange(a as u32, (b - a) as u32, ox, oy, None, &mut n);
        let mut m = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
        if l.HitTestTextRange(a as u32, (b - a) as u32, ox, oy, Some(&mut m), &mut n).is_ok() {
            for m in &m {
                // у пустой строки виден хотя бы узкий след выделения
                let r = gfx::rect(m.left, m.top, m.left + m.width.max(4.0), m.top + m.height);
                g.ctx.FillRectangle(&r, k.color(g, SELECTION, alpha));
            }
        }
    }
}

/// Тонкий ползунок прокрутки, как `ScrollBar` в `Styles.xaml`. `h` — высота видимой части, `max` — сколько можно прокрутить.
pub fn bar(g: &Gfx, k: &Kit, x: f32, y: f32, h: f32, scroll: f32, max: f32, alpha: f32) {
    let th = (h * h / (h + max)).max(24.0);
    k.fill_round(g, x, y + (h - th) * (scroll / max), 6.0, th, 3.0, THUMB, alpha);
}
