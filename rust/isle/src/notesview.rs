//! Вкладка «Заметка» — как `NotesView.xaml` C#-версии: слева заметки с оформлением, справа таймер и напоминания.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use crate::cliptab::measure;
use crate::edit::{self, Edit, Field};
use crate::gfx::{self, Gfx};
use crate::motion;
use crate::notedata::{Note, Store};
use crate::panel::CONTENT_W;
use crate::remind::{self, Reminders};
use crate::rich::Mark;
use crate::richedit::RichEdit;
use crate::textview::{COPY, TRASH, flat, ghost};
use crate::theme::{self, Rgba, hex};
use crate::timer::{self, Timer};
use crate::ui::{self, Kit};
use crate::{alarm, caldata, clip};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

const H: f32 = 400.0;
const RIGHT_W: f32 = 300.0;
const LEFT_W: f32 = CONTENT_W - 12.0 - RIGHT_W;
// верхний ряд: заметки, поиск, «+»
const TABS_W: f32 = LEFT_W - 28.0 - 6.0 - SEARCH_W - 6.0;
const SEARCH_W: f32 = 110.0;
const SEARCH_X: f32 = TABS_W + 6.0;
const ROW_Y: f32 = 3.0;
const BTN: f32 = 28.0;
const EDIT_Y: f32 = 42.0;
const EDIT_H: f32 = H - EDIT_Y - BAR_H;
const BAR_H: f32 = 36.0;
const BAR_Y: f32 = H - BTN;
const REMIND_W: f32 = 96.0;
// правая карточка, от её внутреннего угла
const RX: f32 = LEFT_W + 12.0 + 15.0;
const RY: f32 = 15.0;
const RW: f32 = RIGHT_W - 30.0;
const RH: f32 = H - 30.0;
const RING: f32 = 84.0;
const COL_X: f32 = RING + 12.0;
const COL_W: f32 = RW - COL_X;
const START_Y: f32 = 5.0;
const START_H: f32 = 36.0;
const OWN_Y: f32 = START_Y + START_H + 6.0;
const OWN_H: f32 = 32.0;
const PRE_Y: f32 = RING + 10.0;
const HEAD_Y: f32 = PRE_Y + BTN + 14.0;
const LIST_Y: f32 = HEAD_Y + 22.0;
const REM_H: f32 = 32.0;
const REM_Y: f32 = RH - REM_H;
const ITEM_H: f32 = 42.0;
const ITEM_STEP: f32 = ITEM_H + 6.0;
const PRESETS: [u64; 5] = [5, 10, 15, 25, 45];
const SAVE_AFTER: Duration = Duration::from_millis(600);

pub const DANGER: Rgba = hex(0xF87171, 1.0);
const INK: Rgba = hex(0x000000, 1.0);

const PLUS: &str = "M12 5v14M5 12h14";
pub const CLOSE: &str = "M6.5 6.5l11 11M17.5 6.5l-11 11";
const BELL: &str = "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4";
const BOLD: &str = "M7 4.5h6a3.75 3.75 0 0 1 0 7.5H7zM7 12h7a3.75 3.75 0 0 1 0 7.5H7z";
const ITALIC: &str = "M10 4.5h8M6 19.5h8M14 4.5l-4 15";
const STRIKE: &str = "M16.5 6.5A4 4 0 0 0 13 4.5h-2a3.5 3.5 0 0 0-1.5 6.7M4.5 12h15M7.5 17a4 4 0 0 0 4 2.5H13a3.5 3.5 0 0 0 3.2-5";
const BULLETS: &str = "M9 6.5h11M9 12h11M9 17.5h11M4.5 6.5h.01M4.5 12h.01M4.5 17.5h.01";
const NUMBERS: &str = "M10 6.5h10M10 12h10M10 17.5h10M4 5.5l1.5-1v4M4 10.5h2.5L4 14h2.5";
const CHECKS: &str = "M3.5 6.5L5 8l3-3M3.5 13.5L5 15l3-3M11 7h9.5M11 14h9.5M11 19.5h9.5";
const PLAY: &str = "M8 5.5v13l10-6.5z";
const PAUSE: &str = "M8.5 5.5v13M15.5 5.5v13";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fmt {
    Bold,
    Italic,
    Strike,
    Bullets,
    Numbers,
    Check,
}
const FMTS: [(Fmt, &str, &str); 6] = [
    (Fmt::Bold, BOLD, "Жирный (Ctrl+B)"),
    (Fmt::Italic, ITALIC, "Курсив (Ctrl+I)"),
    (Fmt::Strike, STRIKE, "Зачеркнуть"),
    (Fmt::Bullets, BULLETS, "Список"),
    (Fmt::Numbers, NUMBERS, "Нумерованный список"),
    (Fmt::Check, CHECKS, "Чек-лист"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// вкладка заметки (номер в списке заметок)
    Note(usize),
    Search,
    Add,
    Editor,
    /// кружок дела в заметке: номер абзаца
    Check(usize),
    Fmt(Fmt),
    Remind,
    Copy,
    Delete,
    Start,
    Own,
    Reset,
    Preset(u8),
    RemInput,
    Rem(usize),
    RemDelete(usize),
}

impl Hit {
    pub fn is_text(self) -> bool {
        matches!(self, Hit::Search | Hit::Editor | Hit::Own | Hit::RemInput)
    }
}

pub enum Act {
    None,
    /// заметка в буфере, столько знаков
    Copied(usize),
    /// удалена непустая заметка: место и сама заметка — чтобы вернуть
    Deleted(usize, Note),
    /// удалено напоминание
    Forgot(crate::remind::Reminder),
}

/// Вкладка заметки на полоске: номер заметки, название, x, ширина.
type Tab = (usize, String, f32, f32);

pub struct NotesView {
    pub timer: Timer,
    pub reminders: Reminders,
    pub h24: bool,
    store: Store,
    cur: usize,
    /// когда открыли эту заметку
    opened: Instant,
    pub editor: RichEdit,
    pub search: Edit,
    pub own: Edit,
    pub rem: Edit,
    /// правка документа и поисковой строки, которую уже учли
    seen: u64,
    seen_search: u64,
    seen_rem: u64,
    seen_own: u64,
    /// когда последний раз правили: пора ли записать
    edited: Option<Instant>,
    saved: String,
    rem_error: &'static str,
    rem_scroll: f32,
    tabs: RefCell<Vec<Tab>>,
    tabs_scroll: f32,
    /// Enter уже обработан как команда — символ переноса за ним не печатать
    eat_enter: bool,
    dwrite: IDWriteFactory,
    icons: Vec<ID2D1PathGeometry>,
    i_plus: ID2D1PathGeometry,
    i_close: ID2D1PathGeometry,
    i_bell: ID2D1PathGeometry,
    i_copy: ID2D1PathGeometry,
    i_trash: ID2D1PathGeometry,
    i_play: ID2D1PathGeometry,
    i_pause: ID2D1PathGeometry,
    f_chip: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    f_tiny: IDWriteTextFormat,
    f_btn: IDWriteTextFormat,
    f_start: IDWriteTextFormat,
    f_time: IDWriteTextFormat,
    f_time_long: IDWriteTextFormat,
    f_item: IDWriteTextFormat,
    f_error: IDWriteTextFormat,
    f_hint: IDWriteTextFormat,
}

fn width(d: &IDWriteFactory, s: &str, f: &IDWriteTextFormat) -> f32 {
    size(d, s, f, 4000.0).0
}

fn size(d: &IDWriteFactory, s: &str, f: &IDWriteTextFormat, w: f32) -> (f32, f32) {
    let u: Vec<u16> = s.encode_utf16().collect();
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        if let Ok(l) = d.CreateTextLayout(&u, f, w, 1000.0) {
            let _ = l.GetMetrics(&mut m);
        }
    }
    (m.widthIncludingTrailingWhitespace, m.height)
}

impl NotesView {
    pub fn new(g: &Gfx) -> Result<Self> {
        let (left, center) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let semi = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let f_error = g.text_format(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let f_hint = g.text_format(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            f_error.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            f_hint.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            f_hint.SetTextAlignment(center)?;
            f_hint.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let mut v = Self {
            timer: Timer::new(),
            reminders: Reminders::load(),
            h24: true,
            store: Store::load(),
            cur: 0,
            opened: Instant::now(),
            editor: RichEdit::new(
                g,
                LEFT_W,
                EDIT_H,
                "Пиши сюда что угодно: номер заказа, список дел, кусок кода. Сохраняется само.",
            )?,
            search: Edit::new(g, false, 12.0, SEARCH_W, BTN, (8.0, 4.0), "Поиск (Ctrl+F)")?,
            own: Edit::new(g, false, 12.0, COL_W, OWN_H, (10.0, 6.0), "Своё: 3, 30с, 1:30")?,
            rem: Edit::new(g, false, 12.0, RW, REM_H, (10.0, 7.0), "Позвонить маме завтра в 9")?,
            seen: 0,
            seen_search: 0,
            seen_rem: 0,
            seen_own: 0,
            edited: None,
            saved: "Сохраняется само".into(),
            rem_error: "",
            rem_scroll: 0.0,
            tabs: RefCell::default(),
            tabs_scroll: 0.0,
            eat_enter: false,
            dwrite: g.dwrite.clone(),
            icons: FMTS.iter().map(|f| ui::geo(g, f.1)).collect::<Result<_>>()?,
            i_plus: ui::geo(g, PLUS)?,
            i_close: ui::geo(g, CLOSE)?,
            i_bell: ui::geo(g, BELL)?,
            i_copy: ui::geo(g, COPY)?,
            i_trash: ui::geo(g, TRASH)?,
            i_play: ui::geo(g, PLAY)?,
            i_pause: ui::geo(g, PAUSE)?,
            f_chip: ui::one_line(g, 11.0, semi, center)?,
            f_small: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, left)?,
            f_tiny: ui::one_line(g, 10.0, DWRITE_FONT_WEIGHT_NORMAL, left)?,
            f_btn: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, center)?,
            f_start: ui::one_line(g, 12.0, semi, left)?,
            f_time: ui::one_line(g, 18.0, semi, center)?,
            f_time_long: ui::one_line(g, 14.0, semi, center)?,
            f_item: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, left)?,
            f_error,
            f_hint,
        };
        v.open(0);
        Ok(v)
    }

    // ---------- заметки ----------

    fn note(&self) -> &Note {
        &self.store.notes[self.cur]
    }

    pub fn animating(&self) -> bool {
        self.opened.elapsed().as_millis() < 220 || self.editor.animating()
    }

    fn open(&mut self, i: usize) {
        self.opened = Instant::now();
        self.cur = i.min(self.store.notes.len() - 1);
        let n = &self.store.notes[self.cur];
        self.editor.open(&n.xaml, &n.text);
        self.seen = self.editor.doc.rev;
        self.build_tabs();
        self.show_tab();
    }

    fn build_tabs(&mut self) {
        let q = self.search.text().trim().to_string();
        let mut x = 0.0;
        let mut tabs = Vec::new();
        for (i, n) in self.store.notes.iter().enumerate() {
            // поиск прячет заметки без этого текста; открытая остаётся
            if !q.is_empty() && i != self.cur && !n.has(&q) {
                continue;
            }
            let name = n.name();
            let w = width(&self.dwrite, &name, &self.f_chip).ceil() + 18.0;
            tabs.push((i, name, x, w));
            x += w + 6.0;
        }
        self.tabs.replace(tabs);
        self.tabs_scroll = self.tabs_scroll.clamp(0.0, self.tabs_max());
    }

    fn tabs_max(&self) -> f32 {
        self.tabs.borrow().last().map_or(0.0, |t| (t.2 + t.3 - TABS_W).max(0.0))
    }

    /// Прокрутить полоску так, чтобы открытая заметка была видна.
    fn show_tab(&mut self) {
        let at = self.tabs.borrow().iter().find(|t| t.0 == self.cur).map(|t| (t.2, t.3));
        if let Some((x, w)) = at {
            self.tabs_scroll = self.tabs_scroll.min(x).max(x + w - TABS_W).clamp(0.0, self.tabs_max());
        }
    }

    /// Учесть правки в полях: текст заметки, строка поиска, подсказки об ошибках.
    fn after_edit(&mut self) {
        if self.editor.doc.rev != self.seen {
            self.seen = self.editor.doc.rev;
            let text = self.editor.doc.plain();
            let n = &mut self.store.notes[self.cur];
            n.text = text;
            n.updated = caldata::to_json_dt(caldata::now());
            self.edited = Some(Instant::now());
            self.saved = "Сохраняю…".into();
        }
        if self.search.buf.rev != self.seen_search {
            self.seen_search = self.search.buf.rev;
            self.build_tabs();
        }
        if self.rem.buf.rev != self.seen_rem {
            self.seen_rem = self.rem.buf.rev;
            self.rem_error = ""; // ошибка уходит, как только начали исправлять
        }
        if self.own.buf.rev != self.seen_own {
            self.seen_own = self.own.buf.rev;
            self.own.error = false;
        }
    }

    /// Записать несохранённое. Вызывается и при выходе, и когда панель сворачивается.
    pub fn flush(&mut self) {
        if self.edited.is_some() {
            self.save_now();
        }
    }

    fn save_now(&mut self) {
        // форматированный текст собираем только при записи, а не на каждую букву
        if self.edited.take().is_some() {
            self.store.notes[self.cur].xaml = self.editor.doc.xaml();
        }
        let id = self.note().id.clone();
        self.store.save(Some(&id));
        self.saved = format!("Сохранено {}", remind::time(caldata::now(), self.h24));
        self.build_tabs();
    }

    fn add(&mut self) {
        // уже открыта пустая заметка — не плодим новые, а ставим курсор в неё
        if !self.note().blank() {
            self.flush();
            self.store.notes.push(Note::new());
            self.open(self.store.notes.len() - 1);
            self.save_now();
        }
        self.focus(Some(Hit::Editor));
    }

    fn delete(&mut self) -> Act {
        self.flush();
        let i = self.cur;
        let gone = self.store.remove(i);
        self.open(i);
        self.save_now();
        if gone.blank() { Act::None } else { Act::Deleted(i, gone) }
    }

    /// Новая заметка со стороны (ИИ): открытая остаётся открытой, а пустая становится этой.
    pub fn jot(&mut self, text: &str) {
        self.flush();
        if self.note().blank() {
            self.store.notes[self.cur].text = text.into();
            // от стёртого текста осталось пустое оформление — открылось бы оно, а не новый текст
            self.store.notes[self.cur].xaml.clear();
            self.store.notes[self.cur].updated = caldata::to_json_dt(caldata::now());
            self.open(self.cur);
        } else {
            let n = Note {
                text: text.into(),
                ..Note::new()
            };
            self.store.notes.push(n);
        }
        self.save_now();
    }

    /// Вернуть удалённую заметку (клик по плашке).
    pub fn restore(&mut self, i: usize, n: Note) {
        self.flush();
        let i = self.store.put_back(i, n);
        self.open(i);
        self.save_now();
    }

    /// Вкладку открыли: подхватить то, что записала C#-версия, если она работает рядом.
    pub fn shown(&mut self) {
        self.reminders.sync();
        if self.edited.is_none() {
            let id = self.note().id.clone();
            if self.store.sync(None) {
                let i = self.store.notes.iter().position(|n| n.id == id).unwrap_or(0);
                self.open(i);
            }
        }
        self.build_tabs();
    }

    // ---------- поля ----------

    /// Поставить курсор в поле (или убрать из всех).
    pub fn focus(&mut self, to: Option<Hit>) {
        self.editor.focus(to == Some(Hit::Editor));
        self.search.focus(to == Some(Hit::Search));
        self.own.focus(to == Some(Hit::Own));
        self.rem.focus(to == Some(Hit::RemInput));
    }

    fn field(&mut self) -> Option<&mut dyn Field> {
        if self.editor.focused {
            Some(&mut self.editor)
        } else if self.search.focused {
            Some(&mut self.search)
        } else if self.own.focused {
            Some(&mut self.own)
        } else if self.rem.focused {
            Some(&mut self.rem)
        } else {
            None
        }
    }

    pub fn char(&mut self, c: char) -> bool {
        if c == '\r' && std::mem::take(&mut self.eat_enter) {
            return true;
        }
        let done = self.field().is_some_and(|f| f.char(c));
        self.after_edit();
        done
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        self.eat_enter = false;
        let done = match VIRTUAL_KEY(vk) {
            VK_N if ctrl && !shift => {
                self.add();
                true
            }
            VK_F if ctrl => {
                self.focus(Some(Hit::Search));
                self.search.buf.select_all();
                true
            }
            VK_RETURN if !ctrl && !self.editor.focused => {
                self.eat_enter = self.search.focused || self.own.focused || self.rem.focused;
                if self.search.focused {
                    self.open_found();
                } else if self.own.focused {
                    // Enter в пустом поле ничего не задаёт
                    if !self.own.text().trim().is_empty() {
                        self.start_own();
                    }
                } else if self.rem.focused {
                    self.add_reminder();
                }
                self.eat_enter
            }
            _ => self.field().is_some_and(|f| f.key(vk, ctrl, shift, hwnd)),
        };
        self.after_edit();
        done
    }

    /// Esc в поиске очищает его и возвращает курсор в заметку.
    pub fn escape(&mut self) -> bool {
        if !self.search.focused {
            return false;
        }
        self.search.set_text("");
        self.focus(Some(Hit::Editor));
        self.after_edit();
        true
    }

    fn open_found(&mut self) {
        let q = self.search.text().trim().to_string();
        let hit = self.store.notes.iter().position(|n| !q.is_empty() && n.has(&q));
        if let Some(i) = hit {
            self.flush();
            self.open(i);
            self.focus(Some(Hit::Editor));
        }
    }

    // ---------- таймер и напоминания ----------

    fn start(&mut self) {
        alarm::stop();
        if self.timer.running() {
            self.timer.pause();
        } else if !self.own.text().trim().is_empty() {
            // ввели своё время и нажали «Старт» — запускаем его
            self.start_own();
        } else {
            self.timer.start();
        }
    }

    fn start_own(&mut self) {
        match timer::parse(&self.own.text()) {
            Some(d) => {
                self.timer.start_new(d);
                self.own.set_text("");
            }
            None => {
                self.own.buf.select_all();
                self.own.error = true;
            }
        }
        self.seen_own = self.own.buf.rev;
    }

    fn add_reminder(&mut self) {
        if self.reminders.add(&self.rem.text()) {
            self.rem.set_text("");
            self.rem_error = "";
        } else {
            self.rem_error = "Не понял, когда. Пример: «через 20 минут», «завтра в 9», «в 18:30»";
        }
        self.seen_rem = self.rem.buf.rev;
    }

    /// Напоминание из строки, где стоит курсор.
    fn remind_line(&mut self) {
        let line = self.editor.doc.line();
        if line.is_empty() {
            self.rem_error = "В этой строке пусто. Поставь курсор на строку с текстом и нажми «Напомнить»";
            return;
        }
        self.rem.set_text(&line);
        self.add_reminder();
    }

    /// Пора сохранить или мигнуть курсором? `true` — надо перерисовать.
    pub fn tick(&mut self, open: bool) -> bool {
        if self.edited.is_some_and(|t| t.elapsed() >= SAVE_AFTER) {
            self.save_now();
            return true;
        }
        open && (self.editor.tick() || self.search.tick() || self.own.tick() || self.rem.tick())
    }

    // ---------- мышь ----------

    fn error_h(&self) -> f32 {
        if self.rem_error.is_empty() {
            0.0
        } else {
            size(&self.dwrite, self.rem_error, &self.f_error, RW).1.ceil() + 4.0
        }
    }

    /// Высота списка напоминаний.
    fn list_h(&self) -> f32 {
        REM_Y - 4.0 - self.error_h() - LIST_Y
    }

    fn rem_max(&self) -> f32 {
        (self.reminders.items.len() as f32 * ITEM_STEP - 6.0 - self.list_h()).max(0.0)
    }

    fn own_w(&self) -> f32 {
        if self.timer.active() { COL_W - OWN_H - 6.0 } else { COL_W }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(0.0..H).contains(&y) || x < 0.0 {
            return None;
        }
        if x < LEFT_W {
            return self.hit_left(x, y);
        }
        let (x, y) = (x - RX, y - RY);
        if !(0.0..RW).contains(&x) {
            return None;
        }
        if x >= COL_X && (START_Y..START_Y + START_H).contains(&y) {
            return Some(Hit::Start);
        }
        if x >= COL_X && (OWN_Y..OWN_Y + OWN_H).contains(&y) {
            if x < COL_X + self.own_w() {
                return Some(Hit::Own);
            }
            return (x >= RW - OWN_H).then_some(Hit::Reset);
        }
        if (PRE_Y..PRE_Y + BTN).contains(&y) {
            let step = RW / PRESETS.len() as f32;
            return (x % step < step - 4.0).then_some(Hit::Preset((x / step) as u8));
        }
        if (REM_Y..REM_Y + REM_H).contains(&y) {
            return Some(Hit::RemInput);
        }
        if (LIST_Y..LIST_Y + self.list_h()).contains(&y) {
            let at = y - LIST_Y + self.rem_scroll;
            let i = (at / ITEM_STEP) as usize;
            if i < self.reminders.items.len() && at % ITEM_STEP < ITEM_H {
                let del = (RW - 38.0..RW - 10.0).contains(&x);
                return Some(if del { Hit::RemDelete(i) } else { Hit::Rem(i) });
            }
        }
        None
    }

    fn hit_left(&self, x: f32, y: f32) -> Option<Hit> {
        if (ROW_Y..ROW_Y + BTN).contains(&y) {
            if x < TABS_W {
                let at = x + self.tabs_scroll;
                return self.tabs.borrow().iter().find(|t| (t.2..t.2 + t.3).contains(&at)).map(|t| Hit::Note(t.0));
            }
            if (SEARCH_X..SEARCH_X + SEARCH_W).contains(&x) {
                return Some(Hit::Search);
            }
            return (x >= LEFT_W - BTN).then_some(Hit::Add);
        }
        if (EDIT_Y..EDIT_Y + EDIT_H).contains(&y) {
            return Some(self.editor.box_at(x, y - EDIT_Y).map_or(Hit::Editor, Hit::Check));
        }
        if y < BAR_Y {
            return None;
        }
        if x >= LEFT_W - BTN {
            return Some(Hit::Delete);
        }
        if x >= LEFT_W - 2.0 * BTN {
            return Some(Hit::Copy);
        }
        if x >= LEFT_W - 2.0 * BTN - REMIND_W {
            return Some(Hit::Remind);
        }
        (0..FMTS.len()).find(|&i| (fmt_x(i)..fmt_x(i) + BTN).contains(&x)).map(|i| Hit::Fmt(FMTS[i].0))
    }

    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::Add => "Новая заметка (Ctrl+N)".into(),
            Hit::Fmt(f) => FMTS.iter().find(|x| x.0 == f).map_or("", |x| x.2).into(),
            Hit::Remind => "Сделать напоминание из текущей строки".into(),
            Hit::Copy => "Скопировать заметку".into(),
            Hit::Delete => "Удалить заметку".into(),
            Hit::Reset => "Отменить таймер".into(),
            Hit::Preset(i) => format!("Запустить таймер на {} мин", PRESETS[i as usize]),
            Hit::Own if self.own.error => "Не понял время. Примеры: 5 (минут), 30с, 1:30, 1ч 20м".into(),
            Hit::Rem(i) => self.reminders.items.get(i).map(|r| r.text.clone()).unwrap_or_default(),
            Hit::RemDelete(_) => "Удалить".into(),
            _ => String::new(),
        }
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool, hwnd: HWND) -> Act {
        if h.is_text() {
            self.focus(Some(h));
        }
        match h {
            Hit::Note(i) => {
                self.flush();
                self.open(i);
            }
            Hit::Add => self.add(),
            Hit::Search => self.search.down(x - SEARCH_X, y - ROW_Y, shift),
            Hit::Editor => self.editor.down(x, y - EDIT_Y, shift),
            Hit::Check(i) => self.editor.check(i),
            Hit::Own => self.own.down(x - RX - COL_X, y - RY - OWN_Y, shift),
            Hit::RemInput => self.rem.down(x - RX, y - RY - REM_Y, shift),
            Hit::Fmt(f) => {
                let d = &mut self.editor.doc;
                match f {
                    Fmt::Bold => d.toggle(Mark::Bold),
                    Fmt::Italic => d.toggle(Mark::Italic),
                    Fmt::Strike => d.toggle(Mark::Strike),
                    Fmt::Bullets => d.toggle_list("Disc"),
                    Fmt::Numbers => d.toggle_list("Decimal"),
                    Fmt::Check => d.toggle_check(),
                }
                self.editor.changed();
                self.focus(Some(Hit::Editor));
            }
            Hit::Remind => self.remind_line(),
            Hit::Copy => {
                let t = self.editor.doc.plain();
                if !t.is_empty() && clip::copy_text(hwnd, &t) {
                    return Act::Copied(t.encode_utf16().count());
                }
            }
            Hit::Delete => return self.delete(),
            Hit::Start => self.start(),
            Hit::Reset => {
                alarm::stop();
                self.timer.reset();
            }
            Hit::Preset(i) => self.timer.start_new(Duration::from_secs(PRESETS[i as usize] * 60)),
            Hit::RemDelete(i) => {
                let gone = self.reminders.items.get(i).cloned();
                self.reminders.remove(i);
                self.rem_scroll = self.rem_scroll.min(self.rem_max());
                return gone.map_or(Act::None, Act::Forgot);
            }
            Hit::Rem(_) => {}
        }
        self.after_edit();
        Act::None
    }

    pub fn dragging(&self) -> bool {
        self.editor.dragging() || self.search.dragging() || self.own.dragging() || self.rem.dragging()
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        self.editor.drag(x, y - EDIT_Y)
            || self.search.drag(x - SEARCH_X, y - ROW_Y)
            || self.own.drag(x - RX - COL_X, y - RY - OWN_Y)
            || self.rem.drag(x - RX, y - RY - REM_Y)
    }

    /// Кнопку мыши отпустили.
    pub fn up(&mut self) {
        self.search.up();
        self.own.up();
        self.rem.up();
        self.editor.up();
    }

    /// Правая кнопка в поле ввода — меню.
    pub fn menu(&mut self, h: Hit, hwnd: HWND) {
        if h.is_text() {
            self.focus(Some(h));
        }
        match h {
            Hit::Editor | Hit::Check(_) => self.editor.menu(hwnd),
            Hit::Search => self.search.menu(hwnd),
            Hit::Own => self.own.menu(hwnd),
            Hit::RemInput => self.rem.menu(hwnd),
            _ => {}
        }
        self.after_edit();
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        let step = delta as f32 * 0.4;
        if x < LEFT_W {
            if (EDIT_Y..EDIT_Y + EDIT_H).contains(&y) {
                return self.editor.wheel(delta);
            }
            if y < EDIT_Y && x < TABS_W {
                let old = self.tabs_scroll;
                self.tabs_scroll = (old - step).clamp(0.0, self.tabs_max());
                return old != self.tabs_scroll;
            }
        } else if y - RY >= LIST_Y {
            let old = self.rem_scroll;
            self.rem_scroll = (old - step).clamp(0.0, self.rem_max());
            return old != self.rem_scroll;
        }
        false
    }

    // ---------- рисование ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        self.draw_notes(g, k, ox, oy, hover, a);
        let (cx, cy) = (ox + LEFT_W + 12.0, oy);
        k.fill_round(g, cx, cy, RIGHT_W, H, 16.0, theme::CARD, a);
        k.stroke_round(g, cx, cy, RIGHT_W, H, 16.0, theme::CARD_BORDER, a);
        self.draw_timer(g, k, ox + RX, oy + RY, hover, a);
        self.draw_reminders(g, k, ox + RX, oy + RY, hover, a);
    }

    fn draw_notes(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let ry = oy + ROW_Y;
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(ox, oy, ox + TABS_W, oy + EDIT_Y), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let chips = motion::key("note chips");
        for (i, name, x, w) in self.tabs.borrow().iter() {
            let id = self.store.notes.get(*i).map_or(0, |n| motion::key(&n.id));
            let (x, _, seen) = k.flow.at(chips, id, (*x, 0.0), 400.0);
            let (x, a) = (ox + x - self.tabs_scroll, a * seen);
            let on = *i == self.cur;
            let lit = k.flow.ease(("note on", id), on as u8 as f32);
            let bg = if lit > 0.0 {
                theme::mix(theme::CHIP_BG, theme::SEL_BG, lit)
            } else if hover == Some(Hit::Note(*i)) {
                theme::CHIP_HOVER
            } else {
                theme::CHIP_BG
            };
            k.fill_round(g, x, ry, *w, BTN, 13.0, bg, a);
            let fg = theme::mix(theme::CHIP_FG, theme::accent(), lit);
            k.text(g, name, &self.f_chip, gfx::rect(x, ry, x + w, ry + BTN), fg, a);
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        self.search.draw(g, k, ox + SEARCH_X, ry, a);
        let px = ox + LEFT_W - BTN;
        flat(g, k, "", &self.f_btn, px, ry, BTN, BTN, hover == Some(Hit::Add), a);
        k.icon(g, &self.i_plus, px + 8.0, ry + 8.0, 12.0, 1.75, theme::FG, a);

        // другая заметка проявляется, а не подменяет прежнюю рывком
        let p = if cfg!(test) {
            1.0
        } else {
            motion::out((self.opened.elapsed().as_secs_f32() / 0.18).min(1.0))
        };
        let hot = match hover {
            Some(Hit::Check(i)) => Some(i),
            _ => None,
        };
        self.editor.draw(g, k, ox, oy + EDIT_Y, hot, a * p);

        let by = oy + BAR_Y;
        for (i, (f, _, _)) in FMTS.iter().enumerate() {
            let x = ox + fmt_x(i);
            let doc = &self.editor.doc;
            // нажатые «Ж», «К», «З» видно и без выделения — понятно, как ляжет следующая буква
            let on = self.editor.focused
                && match f {
                    Fmt::Bold => doc.has(Mark::Bold),
                    Fmt::Italic => doc.has(Mark::Italic),
                    Fmt::Strike => doc.has(Mark::Strike),
                    _ => false,
                };
            if on {
                k.fill_round(g, x, by, BTN, BTN, 12.0, theme::SEL_BG, a);
            }
            ghost(g, k, &self.icons[i], x, by, 13.0, hover == Some(Hit::Fmt(*f)), a);
        }
        let sep = ox + fmt_x(3) - 7.0;
        k.fill_round(g, sep, by + 7.0, 1.0, 14.0, 0.0, theme::CARD_BORDER, a);
        let sx = ox + fmt_x(FMTS.len()) + 10.0;
        let rx = ox + LEFT_W - 2.0 * BTN - REMIND_W;
        k.text(g, &self.saved, &self.f_small, gfx::rect(sx, by, rx - 6.0, by + BTN), theme::MUTED, a);
        if hover == Some(Hit::Remind) {
            k.fill_round(g, rx, by, REMIND_W, BTN, 12.0, crate::textview::CARD_HOVER, a);
        }
        k.icon(g, &self.i_bell, rx + 6.0, by + 7.0, 14.0, 1.75, theme::FG, a);
        k.text(g, "Напомнить", &self.f_small, gfx::rect(rx + 26.0, by, rx + REMIND_W, by + BTN), theme::FG, a);
        ghost(g, k, &self.i_copy, ox + LEFT_W - 2.0 * BTN, by, 14.0, hover == Some(Hit::Copy), a);
        ghost(g, k, &self.i_trash, ox + LEFT_W - BTN, by, 14.0, hover == Some(Hit::Delete), a);
    }

    fn draw_timer(&self, g: &Gfx, k: &Kit, x: f32, y: f32, hover: Option<Hit>, a: f32) {
        let t = &self.timer;
        let c = RING / 2.0;
        k.ring(g, x + c, y + c, 39.5, 5.0, t.fraction() as f32, theme::TRACK, theme::accent(), a);
        let secs = t.left().as_secs();
        let f = if secs >= 3600 { &self.f_time_long } else { &self.f_time };
        k.text(g, &timer::format(secs), f, gfx::rect(x, y, x + RING, y + RING), theme::FG, a);

        let (sx, sy) = (x + COL_X, y + START_Y);
        let dim = if hover == Some(Hit::Start) { 0.9 } else { 1.0 };
        k.fill_round(g, sx, sy, COL_W, START_H, 12.0, theme::accent(), a * dim);
        let (icon, label) = if t.running() {
            (&self.i_pause, "Пауза")
        } else {
            (&self.i_play, if t.paused() { "Дальше" } else { "Старт" })
        };
        let w = 20.0 + measure(g, label, &self.f_start);
        let ix = sx + (COL_W - w) / 2.0;
        k.icon(g, icon, ix, sy + (START_H - 13.0) / 2.0, 13.0, 1.75, INK, a);
        k.text(g, label, &self.f_start, gfx::rect(ix + 20.0, sy, ix + w + 4.0, sy + START_H), INK, a);

        self.own.draw_w(g, k, sx, y + OWN_Y, self.own_w(), a);
        if t.active() {
            let rx = x + RW - OWN_H;
            flat(g, k, "", &self.f_btn, rx, y + OWN_Y, OWN_H, OWN_H, hover == Some(Hit::Reset), a);
            k.icon(g, &self.i_close, rx + 10.0, y + OWN_Y + 10.0, 12.0, 1.75, theme::FG, a);
        }
        let step = RW / PRESETS.len() as f32;
        for (i, m) in PRESETS.iter().enumerate() {
            let on = hover == Some(Hit::Preset(i as u8));
            // поля у кнопки нулевые: «45 мин» шире, чем позволяет обычный отступ
            let (px, py, w) = (x + i as f32 * step, y + PRE_Y, step - 4.0);
            flat(g, k, "", &self.f_btn, px, py, w, BTN, on, a);
            k.text(g, &format!("{m} мин"), &self.f_btn, gfx::rect(px, py, px + w, py + BTN), theme::FG, a);
        }
    }

    fn draw_reminders(&self, g: &Gfx, k: &Kit, x: f32, y: f32, hover: Option<Hit>, a: f32) {
        k.text(
            g,
            "Напоминания",
            &self.f_start,
            gfx::rect(x, y + HEAD_Y, x + RW, y + HEAD_Y + 16.0),
            theme::FG,
            a,
        );
        let h = self.list_h();
        let top = y + LIST_Y;
        if self.reminders.items.is_empty() {
            let s = "Напиши по-человечески, о чём и когда: «позвонить маме завтра в 9», «таблетки каждый день в 23:00», «через 20 минут выключить плиту»";
            k.text(g, s, &self.f_hint, gfx::rect(x, top, x + RW, top + h), theme::MUTED, a);
        }
        let today = caldata::today();
        let view = ui::view(g, gfx::rect(x - 1.0, top, x + RW + 1.0, top + h), self.rem_scroll, self.rem_max());
        let list = motion::key("reminders");
        for (i, r) in self.reminders.items.iter().enumerate() {
            let (_, iy, seen) = k.flow.at(list, motion::key(&r.id), (0.0, i as f32 * ITEM_STEP), 130.0);
            let (iy, a) = (top + iy - self.rem_scroll, a * seen);
            if iy + ITEM_H < top || iy > top + h {
                continue;
            }
            let over = matches!(hover, Some(Hit::Rem(n) | Hit::RemDelete(n)) if n == i);
            let bg = if over { theme::CHIP_HOVER } else { theme::PLATE };
            k.fill_round(g, x, iy, RW, ITEM_H, 10.0, bg, a);
            let right = x + RW - 42.0;
            k.text(g, &r.text, &self.f_item, gfx::rect(x + 10.0, iy + 6.0, right, iy + 22.0), theme::FG, a);
            let when = remind::when_text(r, today, self.h24);
            k.text(g, &when, &self.f_tiny, gfx::rect(x + 10.0, iy + 22.0, right, iy + 36.0), theme::MUTED, a);
            let (dx, dy) = (x + RW - 38.0, iy + (ITEM_H - BTN) / 2.0);
            ghost(g, k, &self.i_close, dx, dy, 11.0, hover == Some(Hit::RemDelete(i)), a);
        }
        drop(view);
        let max = self.rem_max();
        if max > 0.0 {
            edit::bar(g, k, x + RW + 4.0, top, h, self.rem_scroll, max, a);
        }
        if !self.rem_error.is_empty() {
            let ey = y + REM_Y - self.error_h();
            k.text(g, self.rem_error, &self.f_error, gfx::rect(x, ey, x + RW, y + REM_Y), DANGER, a);
        }
        self.rem.draw(g, k, x, y + REM_Y, a);
    }
}

/// Левый край кнопки оформления; после третьей — разделитель.
fn fmt_x(i: usize) -> f32 {
    2.0 + i as f32 * BTN + if i >= 3 { 13.0 } else { 0.0 }
}
