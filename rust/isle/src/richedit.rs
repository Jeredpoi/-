//! Поле с форматированным текстом для заметок — вид и поведение `RichTextBox` C#-версии.
//! Сам документ — в `rich.rs`; здесь раскладка (своя у каждого абзаца), мышь, клавиши и рисование.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use crate::clip;
use crate::edit::{self, BLINK, Field, SELECTION};
use crate::gfx::{self, Gfx};
use crate::menu::popup;
use crate::rich::{Doc, Fragment, Mark, Para, Style};
use crate::textbuf as tb;
use crate::theme::{self, Rgba, hex};
use crate::ui::Kit;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{MENU_ITEM_FLAGS, MF_GRAYED};
use windows::core::{HSTRING, Interface, Result};

const PAD: (f32, f32) = (13.0, 9.0);
/// отступ под абзацем
const GAP: f32 = 4.0;
/// сдвиг списка на уровень
const INDENT: f32 = 22.0;
/// место метки левее текста пункта
const LABEL_W: f32 = 60.0;
/// поперечник кружка дела
const CIRCLE: f32 = 16.0;
/// сколько секунд «пружинит» отмеченный кружок
const POP: f32 = 0.22;

/// Раскладка одного абзаца. Правка одного абзаца не пересобирает остальные.
/// Абзац — дело с галочкой? Сделано ли оно.
fn task(text: &[u16]) -> Option<bool> {
    (text.len() >= 2 && crate::rich::is_box(text[0]) && text[1] == b' ' as u16).then(|| text[0] == 0x2611)
}

struct Block {
    text: Vec<u16>,
    runs: Vec<(usize, usize, Style)>,
    para: Para,
    label: String,
    layout: IDWriteTextLayout,
    x: f32,
    h: f32,
}

#[derive(Default)]
struct Page {
    rev: Option<u64>,
    blocks: Vec<Block>,
    /// начало абзаца в тексте и его верх
    at: Vec<(usize, f32)>,
    h: f32,
}

struct Line {
    start: usize,
    end: usize,
    y: f32,
}

thread_local! {
    /// последнее скопированное из заметки: вставка в заметку сохраняет оформление
    static COPIED: RefCell<Option<(String, Fragment)>> = const { RefCell::new(None) };
}

pub struct RichEdit {
    pub doc: Doc,
    pub focused: bool,
    hint: &'static str,
    w: f32,
    h: f32,
    scroll: f32,
    dwrite: IDWriteFactory,
    fmt: IDWriteTextFormat,
    f_label: IDWriteTextFormat,
    page: RefCell<Page>,
    dragging: bool,
    clicks: (u32, Instant, f32, f32),
    /// какое дело только что отметили — кружок «пружинит»
    popped: Option<(usize, Instant)>,
    goal: Option<f32>,
    blink: Instant,
    shown: Cell<bool>,
}

impl RichEdit {
    pub fn new(g: &Gfx, w: f32, h: f32, hint: &'static str) -> Result<Self> {
        let fmt = g.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let f_label = g.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            f_label.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        }
        Ok(Self {
            doc: Doc::new(),
            focused: false,
            hint,
            w,
            h,
            scroll: 0.0,
            dwrite: g.dwrite.clone(),
            fmt,
            f_label,
            page: RefCell::default(),
            dragging: false,
            clicks: (0, Instant::now(), 0.0, 0.0),
            popped: None,
            goal: None,
            blink: Instant::now(),
            shown: Cell::new(false),
        })
    }

    /// Открыть другую заметку.
    pub fn open(&mut self, xaml: &str, text: &str) {
        self.doc = Doc::load(xaml, text);
        self.page = RefCell::default();
        self.scroll = 0.0;
        self.dragging = false;
        self.popped = None;
        self.goal = None;
    }

    fn inner(&self) -> (f32, f32) {
        (self.w - 2.0 * PAD.0, self.h - 2.0 * PAD.1)
    }

    fn build(&self, text: Vec<u16>, runs: Vec<(usize, usize, Style)>, para: Para, label: String) -> Option<Block> {
        let x = para.list.as_ref().map_or(0.0, |l| (l.level + 1) as f32 * INDENT);
        let w = (self.inner().0 - x).max(40.0);
        unsafe {
            // ☑ Windows рисует цветным смайликом: прозрачная кисть его не прячет, и он ложится поверх кружка.
            // Для раскладки берём обычный ☐ — заодно строка не прыгает вбок, когда дело отмечают
            let mut shown = text.clone();
            if task(&text).is_some() {
                shown[0] = 0x2610;
            }
            let layout = self.dwrite.CreateTextLayout(&shown, &self.fmt, w, 100_000.0).ok()?;
            let align = match para.attrs.get("TextAlignment").map(String::as_str) {
                Some("Center") => DWRITE_TEXT_ALIGNMENT_CENTER,
                Some("Right") => DWRITE_TEXT_ALIGNMENT_TRAILING,
                Some("Justify") => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            };
            let _ = layout.SetTextAlignment(align);
            // вместо знака ☐ рисуется кружок: ему нужно чуть больше места
            if let Some(done) = task(&text)
                && let Ok(l) = layout.cast::<IDWriteTextLayout1>()
            {
                let at = |from, length| DWRITE_TEXT_RANGE { startPosition: from, length };
                let _ = l.SetCharacterSpacing(0.0, 7.0, 0.0, at(0, 1));
                if done {
                    let _ = layout.SetStrikethrough(true, at(2, text.len() as u32 - 2));
                }
            }
            for (a, b, st) in &runs {
                let r = DWRITE_TEXT_RANGE {
                    startPosition: *a as u32,
                    length: (b - a) as u32,
                };
                if Mark::Bold.on(st) {
                    let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, r);
                } else if let Some(w) = st.get("FontWeight").and_then(|w| weight(w)) {
                    let _ = layout.SetFontWeight(w, r);
                }
                if Mark::Italic.on(st) {
                    let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r);
                }
                if Mark::Strike.on(st) {
                    let _ = layout.SetStrikethrough(true, r);
                }
                if Mark::Underline.on(st) {
                    let _ = layout.SetUnderline(true, r);
                }
                if let Some(s) = st.get("FontSize").and_then(|s| s.parse::<f32>().ok()).filter(|s| (1.0..=400.0).contains(s)) {
                    let _ = layout.SetFontSize(s, r);
                }
                // «Segoe UI, Arial» — берём первый шрифт; встроенные в приложение («./#Имя») пропускаем
                if let Some(f) = st.get("FontFamily").and_then(|f| f.split(',').next()).filter(|f| !f.contains('#')) {
                    let _ = layout.SetFontFamilyName(&HSTRING::from(f.trim()), r);
                }
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m).ok()?;
            Some(Block {
                text,
                runs,
                para,
                label,
                layout,
                x,
                h: m.height,
            })
        }
    }

    /// Раскладка под текущий текст: собираются заново только изменившиеся абзацы.
    fn page(&self) -> std::cell::RefMut<'_, Page> {
        let mut p = self.page.borrow_mut();
        if p.rev == Some(self.doc.rev) {
            return p;
        }
        let bounds = self.doc.bounds();
        let labels = self.doc.labels();
        let mut old: Vec<Option<Block>> = std::mem::take(&mut p.blocks).into_iter().map(Some).collect();
        let (was, now) = (old.len(), bounds.len());
        p.at.clear();
        let mut y = 0.0;
        for (i, ((a, b), label)) in bounds.into_iter().zip(labels).enumerate() {
            let text = self.doc.units()[a..b].to_vec();
            let runs: Vec<_> = self.doc.runs(a, b).into_iter().map(|(s, e, st)| (s - a, e - a, st.clone())).collect();
            let para = self.doc.paras()[i].clone();
            // тот же абзац ищем на прежнем месте и с поправкой на вставленные/удалённые выше
            let same = |o: &Option<Block>| {
                o.as_ref()
                    .is_some_and(|o| o.text == text && o.runs == runs && o.para == para && o.label == label)
            };
            let hit = [Some(i), (i + was).checked_sub(now)]
                .into_iter()
                .flatten()
                .find(|&k| old.get(k).is_some_and(same));
            let block = match hit {
                Some(k) => old[k].take(),
                None => self.build(text, runs, para, label),
            };
            let Some(block) = block else { continue };
            p.at.push((a, y));
            y += block.h + GAP;
            p.blocks.push(block);
        }
        p.h = y - GAP;
        p.rev = Some(self.doc.rev);
        p
    }

    fn max_scroll(&self) -> f32 {
        (self.page().h - self.inner().1).max(0.0)
    }

    /// Место курсора: x, верх, высота — в координатах текста.
    fn caret_at(&self, pos: usize) -> (f32, f32, f32) {
        let p = self.page();
        let i = p.at.partition_point(|a| a.0 <= pos).saturating_sub(1);
        let Some(b) = p.blocks.get(i) else { return (0.0, 0.0, 17.0) };
        let (start, top) = p.at[i];
        let (mut x, mut y) = (0f32, 0f32);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = b.layout.HitTestTextPosition((pos - start) as u32, false, &mut x, &mut y, &mut m);
        }
        (b.x + x, top + y, if m.height > 0.0 { m.height } else { 17.0 })
    }

    fn lines(&self) -> Vec<Line> {
        let p = self.page();
        let mut out = Vec::new();
        for (b, &(start, top)) in p.blocks.iter().zip(&p.at) {
            let mut n = 0;
            let mut m = Vec::new();
            unsafe {
                let _ = b.layout.GetLineMetrics(None, &mut n);
                m.resize(n as usize, DWRITE_LINE_METRICS::default());
                if b.layout.GetLineMetrics(Some(&mut m), &mut n).is_err() {
                    continue;
                }
            }
            let (mut at, mut y) = (0usize, top);
            for (i, l) in m.iter().enumerate() {
                let next = at + l.length as usize;
                // мягкий перенос: последняя позиция строки — перед пробелом, иначе курсор уедет на следующую
                let end = if l.newlineLength > 0 || i + 1 == m.len() {
                    next - l.newlineLength as usize
                } else {
                    tb::prev(&b.text, next).max(at)
                };
                out.push(Line {
                    start: start + at,
                    end: start + end,
                    y,
                });
                at = next;
                y += l.height;
            }
        }
        out
    }

    fn pos_at(&self, x: f32, y: f32) -> usize {
        let pos = {
            let p = self.page();
            let i = p.at.partition_point(|a| a.1 <= y.max(0.0)).saturating_sub(1);
            let Some(b) = p.blocks.get(i) else { return 0 };
            let (mut trail, mut inside) = (Default::default(), Default::default());
            let mut m = DWRITE_HIT_TEST_METRICS::default();
            unsafe {
                let _ = b.layout.HitTestPoint(x - b.x, y - p.at[i].1, &mut trail, &mut inside, &mut m);
            }
            let local = (m.textPosition + if trail.as_bool() { m.length } else { 0 }) as usize;
            p.at[i].0 + local.min(b.text.len())
        };
        // щелчок правее конца строки — конец этой строки, а не начало следующей
        match self.lines().iter().rfind(|l| l.y <= y.max(0.0)) {
            Some(l) => pos.clamp(l.start, l.end.max(l.start)),
            None => pos,
        }
    }

    /// После правки или движения курсора: он на виду и не мигает в этот момент.
    fn touched(&mut self) {
        self.blink = Instant::now();
        let h = self.inner().1;
        let (_, y, ch) = self.caret_at(self.doc.caret);
        self.scroll = self.scroll.min(y).max(y + ch - h).clamp(0.0, self.max_scroll());
    }

    /// Поправить вид после правки документа снаружи (кнопки оформления).
    pub fn changed(&mut self) {
        self.goal = None;
        self.touched();
    }

    pub fn focus(&mut self, on: bool) {
        self.focused = on;
        self.dragging &= on;
        self.blink = Instant::now();
    }

    // ---------- мышь (координаты — от левого верхнего угла поля) ----------

    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        (x - PAD.0, y - PAD.1 + self.scroll)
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
            2 => {
                let (a, b) = tb::word_at(self.doc.units(), pos);
                self.doc.select(a, b);
            }
            3 => {
                let i = self.doc.para_of(pos);
                let (a, b) = self.doc.bounds()[i];
                self.doc.select(a, b);
            }
            _ => self.doc.go(pos, shift),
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
        if pos == self.doc.caret {
            return false;
        }
        self.doc.go(pos, true);
        self.touched();
        true
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    pub fn up(&mut self) {
        self.dragging = false;
    }

    /// Кружок дела под мышью — номер абзаца. Попасть можно и чуть мимо: вся высота строки и место до текста.
    pub fn box_at(&self, x: f32, y: f32) -> Option<usize> {
        let (lx, ly) = self.local(x, y);
        let p = self.page();
        let i = p.at.partition_point(|a| a.1 <= ly).checked_sub(1)?;
        let b = p.blocks.get(i)?;
        task(&b.text)?;
        let m = *Self::spans(b, 0, 1, b.x, p.at[i].1).first()?;
        let near = (m.left - 6.0..m.left + CIRCLE + 4.0).contains(&lx) && (m.top - 2.0..m.top + m.height + 2.0).contains(&ly);
        near.then_some(i)
    }

    /// Щёлкнули по кружку: дело сделано или снова нет. Курсор и выделение не трогаем.
    pub fn check(&mut self, i: usize) {
        if self.doc.check(i) {
            self.popped = Some((i, Instant::now()));
        }
    }

    pub fn animating(&self) -> bool {
        self.popped.is_some_and(|p| p.1.elapsed().as_secs_f32() < POP)
    }

    pub fn wheel(&mut self, delta: i32) -> bool {
        let old = self.scroll;
        self.scroll = (old - delta as f32 * 0.4).clamp(0.0, self.max_scroll());
        self.scroll != old
    }

    // ---------- клавиатура ----------

    fn vertical(&mut self, dy: f32, keep: bool) {
        let (x, y, h) = self.caret_at(self.doc.caret);
        let gx = *self.goal.get_or_insert(x);
        let to = y + h / 2.0 + dy;
        let bottom = self.page().h;
        // у самого края стрелка никуда не ведёт, а PageUp/PageDown доводят до края
        if (0.0..=bottom).contains(&to) || dy.abs() > h * 2.0 {
            let p = self.pos_at(gx, to.clamp(0.0, (bottom - 1.0).max(0.0)));
            self.doc.go(p, keep);
        }
    }

    fn copy(&self, hwnd: HWND) -> bool {
        let text = self.doc.selected();
        let ok = !text.is_empty() && clip::copy_text(hwnd, &text);
        if ok {
            COPIED.set(Some((text, self.doc.copy())));
        }
        ok
    }

    fn cut(&mut self, hwnd: HWND) {
        if self.copy(hwnd) {
            self.doc.erase(false, false);
        }
    }

    fn paste(&mut self, hwnd: HWND) {
        let Some(t) = clip::paste_text(hwnd) else { return };
        if t.is_empty() {
            return;
        }
        match COPIED.with_borrow(|c| c.as_ref().filter(|c| c.0 == t).map(|c| c.1.clone())) {
            Some(part) => self.doc.paste(part),
            None => self.doc.insert(&t),
        }
    }

    /// Меню правой кнопки: вырезать, скопировать, вставить.
    pub fn menu(&mut self, hwnd: HWND) {
        let (a, b) = self.doc.sel();
        let part = if a == b { MF_GRAYED } else { MENU_ITEM_FLAGS(0) };
        let items = [
            (1, "Вырезать".to_string(), part),
            (2, "Копировать".into(), part),
            (3, "Вставить".into(), MENU_ITEM_FLAGS(0)),
        ];
        self.focus(true);
        match popup(hwnd, &items) {
            1 => self.cut(hwnd),
            2 => {
                self.copy(hwnd);
            }
            3 => self.paste(hwnd),
            _ => return,
        }
        self.changed();
    }

    /// Курсор мигает: пора перерисовать?
    pub fn tick(&self) -> bool {
        self.focused && self.caret_on() != self.shown.get()
    }

    fn caret_on(&self) -> bool {
        (self.blink.elapsed().as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }

    // ---------- рисование ----------

    /// Прямоугольники куска `a..b` абзаца `i`.
    fn spans(b: &Block, from: usize, to: usize, ox: f32, oy: f32) -> Vec<DWRITE_HIT_TEST_METRICS> {
        let mut n = 0;
        unsafe {
            let _ = b.layout.HitTestTextRange(from as u32, (to - from) as u32, ox, oy, None, &mut n);
            let mut m = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
            match b.layout.HitTestTextRange(from as u32, (to - from) as u32, ox, oy, Some(&mut m), &mut n) {
                Ok(()) => m,
                Err(_) => Vec::new(),
            }
        }
    }

    /// Кружок дела: пустой или с галочкой.
    fn circle(&self, g: &Gfx, k: &Kit, m: &DWRITE_HIT_TEST_METRICS, i: usize, done: bool, hot: bool, alpha: f32) {
        let r = CIRCLE / 2.0;
        let (cx, cy) = (m.left + r, m.top + m.height / 2.0);
        let t = match self.popped {
            Some((n, at)) if n == i => (at.elapsed().as_secs_f32() / POP).min(1.0),
            _ => 1.0,
        };
        // сначала меньше, потом чуть больше нужного — и на место
        let s = 1.0 + (t * std::f32::consts::TAU).sin() * -0.16 * (1.0 - t);
        if done {
            k.fill_round(g, cx - r * s, cy - r * s, CIRCLE * s, CIRCLE * s, r * s, theme::accent(), alpha);
            let ink = theme::hex(0x08080A, 1.0);
            let (a, b, c) = ((cx - 3.4 * s, cy + 0.3 * s), (cx - 0.9 * s, cy + 2.9 * s), (cx + 3.7 * s, cy - 2.6 * s));
            // галочка прочерчивается: короткая черта, затем длинная
            let on = |f: (f32, f32), to: (f32, f32), p: f32| (f.0 + (to.0 - f.0) * p, f.1 + (to.1 - f.1) * p);
            k.line(g, a, on(a, b, (t / 0.4).min(1.0)), 1.8, ink, alpha);
            if t > 0.4 {
                k.line(g, b, on(b, c, (t - 0.4) / 0.6), 1.8, ink, alpha);
            }
        } else {
            let c = if hot { theme::accent() } else { theme::MUTED };
            if hot {
                k.fill_round(g, cx - r, cy - r, CIRCLE, CIRCLE, r, theme::accent(), alpha * 0.18);
            }
            k.ring(g, cx, cy, 7.3 * s, 1.4, 1.0, c, c, alpha);
        }
    }

    /// `hot` — дело, над чьим кружком мышь.
    pub fn draw(&self, g: &Gfx, k: &Kit, x: f32, y: f32, hot: Option<usize>, alpha: f32) {
        k.fill_round(g, x, y, self.w, self.h, 12.0, theme::CARD, alpha);
        k.stroke_round(g, x, y, self.w, self.h, 12.0, theme::CARD_BORDER, alpha);
        let (w, h) = self.inner();
        let (tx, ty) = (x + PAD.0, y + PAD.1);
        let (sa, sb) = self.doc.sel();
        let clip = gfx::rect(x + 1.0, y + 2.0, x + self.w - 1.0, y + self.h - 2.0);
        unsafe { g.ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED) };
        if self.doc.is_empty() && !self.focused && self.doc.paras()[0].list.is_none() {
            k.text(g, self.hint, &self.fmt, gfx::rect(tx, ty, tx + w, ty + h), theme::MUTED, alpha * 0.75);
        }
        let page = self.page();
        for (i, (b, &(start, top))) in page.blocks.iter().zip(&page.at).enumerate() {
            let (ox, oy) = (tx + b.x, ty + top - self.scroll);
            if oy + b.h < y || oy > y + self.h {
                continue;
            }
            for (a, e, st) in &b.runs {
                if let Some(c) = st.get("Background").and_then(|c| color(c)) {
                    for m in Self::spans(b, *a, *e, ox, oy) {
                        let r = gfx::rect(m.left, m.top, m.left + m.width, m.top + m.height);
                        unsafe { g.ctx.FillRectangle(&r, k.color(g, c, alpha)) };
                    }
                }
            }
            let end = start + b.text.len();
            if sa < sb && sa <= end && sb > start {
                // кружок дела не выделяется — только текст за ним
                let head = if task(&b.text).is_some() { 2 } else { 0 };
                let to = sb.min(end) - start;
                let from = (sa.max(start) - start).max(head).min(to);
                for m in Self::spans(b, from, to, ox, oy) {
                    // у пустой строки виден хотя бы узкий след выделения
                    let r = gfx::rect(m.left, m.top, m.left + m.width.max(4.0), m.top + m.height);
                    unsafe { g.ctx.FillRectangle(&r, k.color(g, SELECTION, alpha)) };
                }
            }
            if !b.label.is_empty() {
                let r = gfx::rect(ox - 7.0 - LABEL_W, oy, ox - 7.0, oy + b.h);
                k.text(g, &b.label, &self.f_label, r, theme::FG, alpha);
            }
            unsafe {
                // свой цвет у куска — из Word или браузера; кисть зависит от яркости экрана, поэтому не хранится
                for (a, e, st) in &b.runs {
                    let Some(c) = st.get("Foreground").and_then(|c| color(c)) else { continue };
                    if let Ok(br) = g.ctx.CreateSolidColorBrush(&g.srgb(c.0, c.1, c.2, c.3 * alpha), None) {
                        let r = DWRITE_TEXT_RANGE {
                            startPosition: *a as u32,
                            length: (e - a) as u32,
                        };
                        let _ = b.layout.SetDrawingEffect(&br, r);
                    }
                }
                if let Some(done) = task(&b.text) {
                    if let Some(m) = Self::spans(b, 0, 1, ox, oy).first() {
                        self.circle(g, k, m, i, done, hot == Some(i), alpha);
                    }
                    if let Ok(none) = g.ctx.CreateSolidColorBrush(&g.srgb(0.0, 0.0, 0.0, 0.0), None) {
                        let _ = b.layout.SetDrawingEffect(&none, DWRITE_TEXT_RANGE { startPosition: 0, length: 1 });
                    }
                    let c = theme::MUTED;
                    if done && let Ok(dim) = g.ctx.CreateSolidColorBrush(&g.srgb(c.0, c.1, c.2, 0.8 * alpha), None) {
                        let r = DWRITE_TEXT_RANGE {
                            startPosition: 2,
                            length: b.text.len() as u32 - 2,
                        };
                        let _ = b.layout.SetDrawingEffect(&dim, r);
                    }
                }
                g.ctx.DrawTextLayout(
                    gfx::pt(ox, oy),
                    &b.layout,
                    k.color(g, theme::FG, alpha),
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
        }
        let height = page.h;
        drop(page);
        let on = self.focused && self.caret_on();
        self.shown.set(on);
        if on {
            let (cx, cy, ch) = self.caret_at(self.doc.caret);
            let (cx, cy) = (tx + cx, ty + cy - self.scroll);
            unsafe {
                g.ctx.FillRectangle(&gfx::rect(cx, cy, cx + 1.0, cy + ch), k.color(g, theme::FG, alpha));
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        if height > h {
            edit::bar(g, k, x + self.w - 10.0, ty, h, self.scroll, height - h, alpha);
        }
    }
}

impl Field for RichEdit {
    fn char(&mut self, c: char) -> bool {
        if !self.focused || (c.is_control() && !matches!(c, '\r' | '\t')) {
            return false;
        }
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        match c {
            '\r' if shift => self.doc.line_break(),
            '\t' if shift => {
                self.doc.outdent();
            }
            '\t' if self.doc.tab_indents() && self.doc.indent() => {}
            _ => self.doc.typed(c),
        }
        self.changed();
        true
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        if !self.focused {
            return false;
        }
        let vk = VIRTUAL_KEY(vk);
        let (a, b) = self.doc.sel();
        let end = self.doc.units().len();
        let caret = self.doc.caret;
        let line_h = self.caret_at(caret).2 + GAP / 2.0;
        let page = self.inner().1;
        if !matches!(vk, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) {
            self.goal = None;
        }
        match vk {
            VK_LEFT if ctrl => self.doc.go(self.doc.left(true), shift),
            VK_RIGHT if ctrl => self.doc.go(tb::word_right(self.doc.units(), caret), shift),
            VK_LEFT if a != b && !shift => self.doc.go(a, false),
            VK_RIGHT if a != b && !shift => self.doc.go(b, false),
            VK_LEFT => self.doc.go(self.doc.left(false), shift),
            VK_RIGHT => self.doc.go(tb::next(self.doc.units(), caret), shift),
            VK_HOME if ctrl => self.doc.go(0, shift),
            VK_END if ctrl => self.doc.go(end, shift),
            VK_HOME | VK_END => {
                if let Some(l) = self.lines().iter().rfind(|l| l.start <= caret) {
                    self.doc.go(if vk == VK_HOME { l.start } else { l.end }, shift);
                }
            }
            VK_UP => self.vertical(-line_h, shift),
            VK_DOWN => self.vertical(line_h, shift),
            VK_PRIOR => self.vertical(-page, shift),
            VK_NEXT => self.vertical(page, shift),
            VK_DELETE if shift && a != b => self.cut(hwnd),
            VK_BACK | VK_DELETE => {
                self.doc.erase(vk == VK_DELETE, ctrl);
            }
            VK_INSERT if shift => self.paste(hwnd),
            VK_INSERT | VK_C if ctrl => {
                self.copy(hwnd);
            }
            VK_A if ctrl => {
                self.doc.select(0, end);
                self.blink = Instant::now();
                return true;
            }
            VK_X if ctrl => self.cut(hwnd),
            VK_V if ctrl => self.paste(hwnd),
            VK_Z if ctrl && !shift => {
                self.doc.undo();
            }
            VK_Y | VK_Z if ctrl => {
                self.doc.redo();
            }
            VK_B if ctrl => self.doc.toggle(Mark::Bold),
            VK_I if ctrl => self.doc.toggle(Mark::Italic),
            VK_U if ctrl => self.doc.toggle(Mark::Underline),
            // те же сочетания, что у RichTextBox: списки и выравнивание
            VK_L if ctrl && shift => self.doc.toggle_list("Disc"),
            VK_N if ctrl && shift => self.doc.toggle_list("Decimal"),
            VK_L if ctrl => self.doc.align("Left"),
            VK_E if ctrl => self.doc.align("Center"),
            VK_R if ctrl => self.doc.align("Right"),
            VK_J if ctrl => self.doc.align("Justify"),
            _ => return false,
        }
        self.touched();
        true
    }
}

fn weight(s: &str) -> Option<DWRITE_FONT_WEIGHT> {
    Some(match s {
        "Light" => DWRITE_FONT_WEIGHT_LIGHT,
        "Medium" => DWRITE_FONT_WEIGHT_MEDIUM,
        "SemiBold" | "DemiBold" => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        "ExtraBold" | "UltraBold" => DWRITE_FONT_WEIGHT_EXTRA_BOLD,
        "Black" | "Heavy" => DWRITE_FONT_WEIGHT_BLACK,
        _ => return None,
    })
}

/// «#FF112233» или «#112233».
fn color(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(hex(v, 1.0)),
        8 => Some(hex(v & 0xFF_FFFF, (v >> 24) as f32 / 255.0)),
        _ => None,
    }
}
