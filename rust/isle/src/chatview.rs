//! Вкладка «Чат» — как `ChatView.xaml` C#-версии: лента с Клоди, поле ввода с вложениями и диктовкой, история над кружком.
//! Действия, которым нужен весь остров (запуск программ, микрофон, выбор файла), — в `chatacts.rs`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use crate::ai;
use crate::aiacts::Action;
use crate::character::{Character, Input, Mood};
use crate::chatdata::{self, History, Msg, Session};
use crate::clip::{self, Got};
use crate::clipimg::{self, Out, Worker};
use crate::edit::{self, Edit, Field};
use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::ink::Ink;
use crate::media::Cover;
use crate::motion;
use crate::notesview::CLOSE;
use crate::panel::CONTENT_W;
use crate::pill;
use crate::settings::Settings;
use crate::textbuf;
use crate::textview::{self, CARD_HOVER};
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use crate::voice::SharedWave;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::Result;

const H: f32 = 400.0;
const ROW: f32 = 44.0;
const GAP: f32 = 10.0;
/// поле ввода: левый край и ширина
const CX: f32 = ROW + GAP;
const CW: f32 = CONTENT_W - 2.0 * CX;
const EX: f32 = CX + 37.0;
const EW: f32 = CW - 74.0;
const EDIT_MAX: f32 = 110.0;
/// поля панели с лентой
const PAD: f32 = 14.0;
const BUBBLE_W: f32 = 680.0;
const BUBBLE_X: f32 = 12.0;
const BUBBLE_Y: f32 = 9.0;
const AVATAR: f32 = 34.0;
const PIC_W: f32 = 180.0;
const PIC_H: f32 = 120.0;
/// карточка вложения
const CARD: f32 = 56.0;
const FILE_W: f32 = 170.0;
/// история
const MENU_W: f32 = 330.0;
const MENU_ROW: f32 = 42.0;
const MENU_HEAD: f32 = 8.0 + 34.0 + 6.0 + 34.0 + 4.0;
const MENU_FOOT: f32 = 36.0;
const MAX_FILES: usize = 8;

const PANE: Rgba = hex(0x0B0B0D, 1.0);
const PANE_BORDER: Rgba = hex(0xFFFFFF, 0x0D as f32 / 255.0);
const DANGER: Rgba = theme::status::ERROR;
const INK: Rgba = hex(0x08080A, 1.0);

const HISTORY: &str = "M4.5 12a7.5 7.5 0 1 0 2.2-5.3L4.5 9M4.5 4.5V9H9M12 8v4l2.5 1.5";
const SEND: &str = "M12 19V5M6 11l6-6 6 6";
const FILE: &str = "M6.5 3.5h7l4 4v12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1v-15a1 1 0 0 1 1-1zM13.5 3.5v4h4";
const PLUS: &str = "M12 5v14M5 12h14";
const CHECK: &str = "M5 12.5l4.5 4.5L19 7.5";

const IDEAS: [&str; 3] = [
    "Объясни простыми словами, как работает VPN",
    "Помоги написать вежливое письмо о переносе встречи",
    "Придумай пять идей, чем заняться в выходные",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Pane,
    Badge,
    Add,
    Input,
    Mic,
    Send,
    /// карточка вложения и её ✕
    File(usize),
    FileX(usize),
    RecCancel,
    RecDone,
    Buddy,
    Connect,
    Recent(usize),
    RecentX(usize),
    Idea(usize),
    /// текст сообщения
    Text(usize),
    Run(usize),
    Skip(usize),
    /// вопрос, на который пришла ошибка, — ещё раз
    Retry,
    // история
    Menu,
    Search,
    New,
    Chat(usize),
    ChatX(usize),
    Clear,
}

impl Hit {
    pub fn is_text(self) -> bool {
        matches!(self, Hit::Input | Hit::Search | Hit::Text(_))
    }

    /// Просто фон — курсор обычный.
    pub fn is_blank(self) -> bool {
        matches!(self, Hit::Pane | Hit::Menu | Hit::File(_))
    }
}

/// Что должен сделать остров.
pub enum Act {
    None,
    Settings,
    Attach,
    Mic,
    MicCancel,
    Run(Action),
    /// разговор удалён — плашка «вернуть»
    Removed(Box<Session>),
}

/// Из фоновых потоков.
pub enum News {
    /// ответ на запрос с этим номером
    Answer(u64, std::result::Result<String, String>),
    Title(String, String),
    Limit(String, String),
    /// вложение готово (путь копии) или не вышло (имя файла)
    File(std::result::Result<String, String>),
    /// сервис рассказал, какие модели видят картинки
    Models,
}

const RETRY_W: f32 = 104.0;

struct Row {
    user: bool,
    text: String,
    files: Vec<String>,
    /// ждёт «Выполнить»
    ask: Option<Action>,
    /// ИИ ещё думает
    wait: bool,
    layout: Option<IDWriteTextLayout>,
    tw: f32,
    th: f32,
    /// верх пузыря, его размер
    y: f32,
    w: f32,
    h: f32,
    born: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Rec {
    Off,
    On(Instant),
    Busy,
}

struct Pic {
    cover: Cover,
    bitmap: RefCell<Option<ID2D1Bitmap1>>,
}

struct Link {
    hwnd: HWND,
    msg: u32,
    worker: Worker,
}

struct Fonts {
    title: IDWriteTextFormat,
    muted: IDWriteTextFormat,
    small: IDWriteTextFormat,
    head: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    left: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    tiny: IDWriteTextFormat,
    letter: IDWriteTextFormat,
    dot: IDWriteTextFormat,
    text: IDWriteTextFormat,
}

struct Icons {
    history: ID2D1PathGeometry,
    send: ID2D1PathGeometry,
    file: ID2D1PathGeometry,
    plus: ID2D1PathGeometry,
    check: ID2D1PathGeometry,
    close: ID2D1PathGeometry,
    mic: ID2D1PathGeometry,
    drop: ID2D1PathGeometry,
}

pub struct ChatView {
    pub edit: Edit,
    search: Edit,
    settings: Settings,
    ready: bool,
    sees: bool,
    line: String,
    /// про какую модель уже спросили сервис
    asked: String,
    history: History,
    session: Session,
    rows: Vec<Row>,
    files: Vec<String>,
    /// номер запроса: ответ на отменённый не нужен
    turn: u64,
    /// разговоры, из которых ушли, не дождавшись ответа: номер запроса и чей он
    away: Vec<(u64, String)>,
    /// «Очистить историю» нажали первый раз
    sure: bool,
    busy: bool,
    rec: Rec,
    pub wave: SharedWave,
    note: Option<(String, Instant)>,
    /// выделение в сообщении: строка ленты, начало, конец
    sel: Option<(usize, usize, usize)>,
    selecting: bool,
    click: (usize, Instant),
    scroll: f32,
    goal: f32,
    menu: bool,
    menu_t: f32,
    menu_scroll: f32,
    found: Vec<usize>,
    /// файлы держат над вкладкой
    pub over: bool,
    /// что Клоди знает о погоде и времени
    pub world: Input,
    buddy: RefCell<Character>,
    face: Character,
    thinker: Character,
    t: f64,
    enter: bool,
    tx: Sender<News>,
    rx: Receiver<News>,
    link: Option<Link>,
    pics: HashMap<String, Option<Pic>>,
    dwrite: IDWriteFactory,
    f: Fonts,
    i: Icons,
}

impl ChatView {
    pub fn new(g: &Gfx) -> Result<Self> {
        let (left, mid) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let (norm, semi) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let text = g.text_format(13.0, norm)?;
        unsafe { text.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)? };
        let (tx, rx) = channel();
        let mut face = Character::new(3);
        face.step(0.0, &Input::default());
        Ok(Self {
            edit: Edit::new(g, true, 13.0, EW, 42.0, (2.0, 12.0), "Напиши сообщение")?,
            search: Edit::new(g, false, 13.0, MENU_W - 16.0, 34.0, (10.0, 0.0), "Поиск по разговорам")?,
            settings: Settings::default(),
            ready: false,
            sees: false,
            line: String::new(),
            asked: String::new(),
            history: History::load(),
            session: Session::new(),
            rows: Vec::new(),
            files: Vec::new(),
            turn: 0,
            away: Vec::new(),
            sure: false,
            busy: false,
            rec: Rec::Off,
            wave: Default::default(),
            note: None,
            sel: None,
            selecting: false,
            click: (usize::MAX, Instant::now()),
            scroll: 0.0,
            goal: 0.0,
            menu: false,
            menu_t: 0.0,
            menu_scroll: 0.0,
            found: Vec::new(),
            over: false,
            world: Input::default(),
            buddy: RefCell::new(Character::new(5)),
            face,
            thinker: Character::new(7),
            t: 0.0,
            enter: false,
            tx,
            rx,
            link: None,
            pics: HashMap::new(),
            dwrite: g.dwrite.clone(),
            f: Fonts {
                title: ui::one_line(g, 15.0, semi, mid)?,
                muted: ui::one_line(g, 12.0, norm, mid)?,
                small: ui::one_line(g, 11.0, norm, left)?,
                head: ui::one_line(g, 10.0, semi, mid)?,
                btn: ui::one_line(g, 12.5, semi, mid)?,
                left: ui::one_line(g, 12.5, norm, left)?,
                bold: ui::one_line(g, 12.5, semi, left)?,
                tiny: ui::one_line(g, 10.5, norm, left)?,
                letter: ui::one_line(g, 15.0, semi, mid)?,
                dot: ui::one_line(g, 11.0, semi, mid)?,
                text,
            },
            i: Icons {
                history: ui::geo(g, HISTORY)?,
                send: ui::geo(g, SEND)?,
                file: ui::geo(g, FILE)?,
                plus: ui::geo(g, PLUS)?,
                check: ui::geo(g, CHECK)?,
                close: ui::geo(g, CLOSE)?,
                mic: ui::geo(g, crate::voiceacts::MIC)?,
                drop: ui::geo(g, crate::DOWNLOAD)?,
            },
        })
    }

    pub fn attach_to(&mut self, hwnd: HWND, msg: u32) {
        self.link = Some(Link {
            hwnd,
            msg,
            worker: Worker::start(hwnd, msg),
        });
    }

    /// Настройки ИИ сменились.
    pub fn apply(&mut self, s: &Settings) {
        self.settings = s.clone();
        self.ready = ai::ready(s);
        self.sees = ai::vision(s);
        self.line = if self.ready {
            format!("{} · {} · помнит весь разговор · Shift+Enter — новая строка", ai::service(s), ai::model(s))
        } else {
            "ИИ пока не подключён (Groq — бесплатно)".into()
        };
    }

    /// Вкладку показали.
    pub fn shown(&mut self) {
        self.edit.focus(true);
        self.close_menu();
        self.sync();
        let key = format!("{} {}", ai::service(&self.settings), ai::model(&self.settings));
        if self.ready && self.asked != key && self.link.is_some() {
            self.asked = key;
            let s = self.settings.clone();
            self.spawn(move |say| {
                if ai::models(&s).is_ok() {
                    say(News::Models);
                }
            });
        }
    }

    fn sync(&mut self) {
        self.history.sync();
        self.find();
    }

    /// Работа в фоне; каждая новость будит окно.
    fn spawn(&self, work: impl FnOnce(&dyn Fn(News)) + Send + 'static) {
        let Some(l) = &self.link else { return };
        let (tx, hwnd, msg) = (self.tx.clone(), l.hwnd.0 as isize, l.msg);
        std::thread::spawn(move || {
            work(&|n| {
                let _ = tx.send(n);
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
            });
        });
    }

    /// Всё, что пришло из фона; картинки разбирает сама вкладка.
    pub fn take(&mut self) -> Vec<News> {
        let loaded = self.link.as_ref().map(|l| l.worker.take()).unwrap_or_default();
        for o in loaded {
            if let Out::Loaded(d) = o {
                self.pics.insert(
                    d.key,
                    d.cover.map(|cover| Pic {
                        cover,
                        bitmap: RefCell::new(None),
                    }),
                );
                self.relayout();
            }
        }
        self.rx.try_iter().collect()
    }

    /// Белый экрана сменился — картинки переложить заново.
    pub fn rebuild(&self) {
        for p in self.pics.values().flatten() {
            *p.bitmap.borrow_mut() = None;
        }
    }

    pub fn say_note(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    // ---------- лента ----------

    fn row(&self, user: bool, text: String, files: Vec<String>) -> Row {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let max = BUBBLE_W - 2.0 * BUBBLE_X;
        let layout = unsafe { self.dwrite.CreateTextLayout(&wide, &self.f.text, max, 1e6) }.ok();
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = &layout {
            unsafe {
                let _ = l.GetMetrics(&mut m);
            }
        }
        for p in files.iter().filter(|p| chatdata::is_image(p)) {
            if !self.pics.contains_key(p)
                && let Some(l) = &self.link
            {
                l.worker.load(p.clone(), PathBuf::from(p), 720, 480, false);
            }
        }
        Row {
            user,
            text,
            files,
            ask: None,
            wait: false,
            layout,
            tw: m.widthIncludingTrailingWhitespace.min(max).ceil(),
            th: m.height.ceil(),
            y: 0.0,
            w: 0.0,
            h: 0.0,
            born: 0.0,
        }
    }

    fn push(&mut self, r: Row) {
        self.rows.push(r);
        self.relayout();
        self.goal = self.max_scroll();
    }

    /// Размеры картинок в пузыре: (x, ширина, высота).
    fn pics_of(&self, r: &Row) -> Vec<(String, f32, f32, f32)> {
        let mut x = 0.0;
        let mut out = Vec::new();
        for p in r.files.iter().filter(|p| chatdata::is_image(p)) {
            let (w, h) = match self.pics.get(p) {
                Some(Some(c)) => {
                    let (w, h) = (c.cover.w as f32 / 2.0, c.cover.h as f32 / 2.0);
                    let k = (PIC_W / w).min(PIC_H / h).min(1.0);
                    (w * k, h * k)
                }
                // файла уже нет
                Some(None) => continue,
                None => (CARD, CARD),
            };
            if x + w > BUBBLE_W - 2.0 * BUBBLE_X {
                break;
            }
            out.push((p.clone(), x, w, h));
            x += w + 6.0;
        }
        out
    }

    fn relayout(&mut self) {
        let mut y = 0.0;
        for i in 0..self.rows.len() {
            let r = &self.rows[i];
            let pics = self.pics_of(r);
            let ph = pics.iter().map(|p| p.3).fold(0.0, f32::max);
            let pw = pics.last().map_or(0.0, |p| p.1 + p.2);
            let mut h = r.th;
            let mut w = r.tw.max(pw);
            if r.wait {
                (w, h) = (26.0, 17.0);
            } else if r.ask.is_some() {
                h += 8.0 + 30.0;
                w = w.max(190.0);
            } else if self.can_retry(i) {
                h += 8.0 + 30.0;
                w = w.max(RETRY_W);
            } else if r.text.is_empty() {
                h = 0.0;
            }
            if ph > 0.0 {
                h += ph + if h > 0.0 { 6.0 } else { 0.0 };
            }
            let r = &mut self.rows[i];
            (r.y, r.w, r.h) = (y, w + 2.0 * BUBBLE_X, h + 2.0 * BUBBLE_Y);
            y += r.h + 8.0;
        }
        self.goal = self.goal.min(self.max_scroll());
    }

    fn pane_h(&self) -> f32 {
        H - GAP - self.composer_h()
    }

    fn max_scroll(&self) -> f32 {
        let all = self.rows.last().map_or(0.0, |r| r.y + r.h);
        (all - (self.pane_h() - 2.0 * PAD)).max(0.0)
    }

    /// Левый верхний угол пузыря в координатах вкладки.
    fn bubble(&self, r: &Row) -> (f32, f32) {
        let x = if r.user { CONTENT_W - PAD - 10.0 - r.w } else { PAD + AVATAR };
        (x, PAD + r.y - self.scroll)
    }

    /// Верх текста внутри пузыря: над ним могут быть картинки.
    fn text_top(&self, r: &Row) -> f32 {
        let ph = self.pics_of(r).iter().map(|p| p.3).fold(0.0, f32::max);
        BUBBLE_Y + if ph > 0.0 { ph + 6.0 } else { 0.0 }
    }

    fn at(&self, i: usize, x: f32, y: f32) -> usize {
        let r = &self.rows[i];
        let (bx, by) = self.bubble(r);
        let Some(l) = &r.layout else { return 0 };
        let (mut trail, mut inside) = (Default::default(), Default::default());
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = l.HitTestPoint(x - bx - BUBBLE_X, y - by - self.text_top(r), &mut trail, &mut inside, &mut m);
        }
        (m.textPosition + if trail.as_bool() { m.length } else { 0 }) as usize
    }

    fn selected(&self) -> Option<String> {
        let (i, a, b) = self.sel?;
        let wide: Vec<u16> = self.rows.get(i)?.text.encode_utf16().collect();
        let (a, b) = (a.min(b), a.max(b).min(wide.len()));
        (a < b).then(|| String::from_utf16_lossy(&wide[a..b]))
    }

    // ---------- разговор ----------

    /// Спросить ИИ. Пока он отвечает, вопрос ложится в поле ввода.
    pub fn ask(&mut self, text: &str, files: Vec<String>) {
        if self.busy {
            if self.edit.text().trim().is_empty() {
                self.edit.set_text(text);
                self.edit.fit(42.0, EDIT_MAX);
            } else {
                self.say_note("ИИ ещё отвечает — отправь, когда придёт ответ");
            }
            return;
        }
        // файлы, кроме картинок, — строкой «📎 имя»
        let mut shown = text.to_string();
        for f in files.iter().filter(|f| !chatdata::is_image(f)) {
            if !shown.is_empty() {
                shown.push('\n');
            }
            shown += &format!("📎 {}", chatdata::name_of(f));
        }
        let r = self.row(true, shown, files);
        self.push(r);
        self.dispatch();
    }

    /// Последним в ленте — ответ с ошибкой: его можно попросить заново.
    fn can_retry(&self, i: usize) -> bool {
        let r = &self.rows[i];
        i + 1 == self.rows.len() && !self.busy && !r.user && !r.wait && r.ask.is_none() && chatdata::service_error(&r.text) && self.rows.iter().any(|r| r.user)
    }

    fn retry(&mut self) {
        if self.rows.is_empty() || !self.can_retry(self.rows.len() - 1) {
            return;
        }
        while self.rows.last().is_some_and(|r| !r.user) {
            self.rows.pop();
        }
        self.sel = None;
        self.dispatch();
    }

    /// Разговор из ленты — сервису; в ленте появляется «думает».
    fn dispatch(&mut self) {
        self.busy = true;
        self.turn += 1;
        let list = chatdata::wire(&self.msgs());
        let mut wait = self.row(false, String::new(), vec![]);
        wait.wait = true;
        self.push(wait);
        let (s, turn) = (self.settings.clone(), self.turn);
        self.spawn(move |say| {
            let r = ai::ask(&s, &list, &|a, b| say(News::Limit(a, b)));
            say(News::Answer(turn, r));
        });
    }

    pub fn is_now(&self, turn: u64) -> bool {
        self.busy && self.turn == turn
    }

    /// Ответ пришёл: `text` — уже с отчётами о сделанном, `ask` — что ждёт подтверждения.
    pub fn answered(&mut self, text: String, ask: Vec<Action>) {
        self.busy = false;
        self.rows.retain(|r| !r.wait);
        let first = self.rows.iter().filter(|r| r.user).count() == 1;
        let question = self.rows.iter().find(|r| r.user).map(|r| r.text.clone()).unwrap_or_default();
        let failed = chatdata::service_error(&text);
        // ИИ прислал одни команды: кнопка «Выполнить» скажет всё сама
        let bare = text.trim().is_empty() && !ask.is_empty();
        let text = if text.trim().is_empty() { "(пустой ответ)".into() } else { text };
        if !bare {
            let r = self.row(false, text.clone(), vec![]);
            self.push(r);
        }
        self.push_asks(ask);
        self.save();
        if failed {
            return;
        }
        self.buddy.borrow_mut().cheer();
        if first && !self.session.ai_title {
            let (s, id) = (self.settings.clone(), self.session.id.clone());
            let question = if question.is_empty() { "Картинка".into() } else { question };
            self.spawn(move |say| {
                if let Some(t) = ai::title(&s, &question, &text) {
                    say(News::Title(id, t));
                }
            });
        }
    }

    /// Ответ пришёл, когда открыт уже другой разговор: дописать в свой. `false` — того разговора больше нет.
    pub fn late(&mut self, turn: u64, text: String) -> bool {
        let Some(i) = self.away.iter().position(|a| a.0 == turn) else { return false };
        let id = self.away.remove(i).1;
        // успели вернуться
        if id == self.session.id {
            let r = self.row(false, text, vec![]);
            self.push(r);
            self.save();
            return true;
        }
        self.history.sync();
        let Some(mut s) = self.history.chats.iter().find(|c| c.id == id).cloned() else {
            return false;
        };
        s.msgs.push(Msg {
            user: false,
            text,
            files: vec![],
        });
        s.updated = crate::caldata::now();
        self.history.save(&s);
        self.find();
        true
    }

    /// Голосовая команда, часть которой ждёт подтверждения.
    pub fn add_exchange(&mut self, said: &str, answer: &str, ask: Vec<Action>) {
        let r = self.row(true, format!("🎙 {said}"), vec![]);
        self.push(r);
        if !answer.is_empty() {
            let r = self.row(false, answer.into(), vec![]);
            self.push(r);
        }
        self.push_asks(ask);
        self.save();
    }

    fn push_asks(&mut self, ask: Vec<Action>) {
        for a in ask {
            let mut r = self.row(false, format!("Нужно подтверждение: {}", a.label()), vec![]);
            r.ask = Some(a);
            self.push(r);
        }
    }

    pub fn titled(&mut self, id: &str, title: String) {
        if self.session.id == id && !self.rows.is_empty() {
            (self.session.title, self.session.ai_title) = (title, true);
            self.save();
        }
    }

    /// Действие с подтверждением выполнено или отменено.
    pub fn resolved(&mut self, i: usize, text: String) {
        if i < self.rows.len() {
            self.rows[i] = self.row(false, text, vec![]);
            self.sel = None;
            self.relayout();
            self.save();
        }
    }

    fn msgs(&self) -> Vec<Msg> {
        // кнопки переживут только открытый разговор, а запись о том, что ждало подтверждения, останется
        let text = |r: &Row| match &r.ask {
            Some(a) => format!("Не подтверждено и не выполнено: {}", a.label()),
            None => r.text.clone(),
        };
        self.rows
            .iter()
            .filter(|r| !r.wait)
            .map(|r| Msg {
                user: r.user,
                text: text(r),
                files: r.files.clone(),
            })
            .collect()
    }

    fn save(&mut self) {
        let msgs = self.msgs();
        if msgs.is_empty() {
            return;
        }
        if !self.session.ai_title {
            self.session.title = chatdata::title_of(&msgs);
        }
        self.session.msgs = msgs;
        self.session.updated = crate::caldata::now();
        self.history.save(&self.session);
        self.find();
    }

    fn reset(&mut self, s: Session) {
        if self.busy {
            self.away.push((self.turn, self.session.id.clone()));
        }
        self.busy = false;
        self.turn += 1;
        self.sel = None;
        self.rows.clear();
        for m in s.msgs.clone() {
            let mut r = self.row(m.user, m.text, m.files);
            r.born = 1.0;
            self.rows.push(r);
        }
        self.session = s;
        self.relayout();
        self.goal = self.max_scroll();
        self.scroll = self.goal;
    }

    pub fn open(&mut self, s: Session) {
        // уже открыт: перезагрузка оборвала бы ответ ИИ и «Выполнить / Отмена»
        if s.id == self.session.id && !self.rows.is_empty() {
            return;
        }
        self.save();
        self.reset(s);
    }

    fn new_chat(&mut self) {
        self.save();
        self.reset(Session::new());
        self.close_menu();
    }

    fn delete(&mut self, i: usize) -> Act {
        let Some(id) = self.history.chats.get(i).map(|c| c.id.clone()) else {
            return Act::None;
        };
        if id == self.session.id {
            self.reset(Session::new());
        }
        let gone = self.history.delete(&id);
        self.find();
        gone.map_or(Act::None, |s| Act::Removed(Box::new(s)))
    }

    pub fn restore(&mut self, s: &Session) {
        self.history.save(s);
        self.find();
    }

    // ---------- вложения ----------

    pub fn attach(&mut self, paths: Vec<String>) {
        for p in paths {
            if !std::path::Path::new(&p).is_file() {
                continue;
            }
            // картинка — уменьшенной копией в папку чата: история не зависит от исходного файла, запрос меньше
            if chatdata::is_image(&p) {
                self.spawn(move |say| {
                    let made = clipimg::shrink(clipimg::Source::File(PathBuf::from(&p)), &chatdata::files_dir());
                    say(News::File(made.ok_or_else(|| chatdata::name_of(&p).to_string())));
                });
            } else {
                self.attached(Ok(p));
            }
        }
    }

    pub fn attached(&mut self, r: std::result::Result<String, String>) {
        match r {
            Err(name) => self.say_note(format!("Не удалось прикрепить: {name}")),
            Ok(p) if self.files.contains(&p) => {}
            Ok(_) if self.files.len() >= MAX_FILES => self.say_note("Больше 8 вложений не прикрепить — отправь сообщение или убери лишние"),
            Ok(p) => {
                if chatdata::is_image(&p)
                    && let Some(l) = &self.link
                {
                    l.worker.load(p.clone(), PathBuf::from(&p), 720, 480, false);
                }
                if !chatdata::is_image(&p) && !chatdata::is_text(&p) {
                    self.say_note("Такой файл ИИ не прочитает — увидит только название. Скопируй из него текст");
                }
                self.files.push(p);
            }
        }
        self.relayout();
    }

    /// Ctrl+V: картинка или файлы из буфера — вложением. `false` — там обычный текст.
    fn paste(&mut self, hwnd: HWND) -> bool {
        match clip::for_chat(hwnd) {
            Some(Got::Files(f)) => self.attach(f),
            Some(Got::Image(px, w, h)) => self.spawn(move |say| {
                let made = clipimg::shrink(clipimg::Source::Pixels(px, w, h), &chatdata::files_dir());
                say(News::File(made.ok_or_else(|| "картинка из буфера".into())));
            }),
            _ => return false,
        }
        true
    }

    fn send(&mut self) {
        let text = self.edit.text().trim().to_string();
        if (text.is_empty() && self.files.is_empty()) || self.busy {
            return;
        }
        self.edit.wipe();
        self.edit.fit(42.0, EDIT_MAX);
        let files = std::mem::take(&mut self.files);
        self.note = None;
        self.ask(&text.replace("\r\n", "\n").replace('\r', "\n"), files);
    }

    // ---------- диктовка в поле ----------

    pub fn recording(&self) -> bool {
        matches!(self.rec, Rec::On(_))
    }

    /// Запись начата отсюда — её текст придёт в поле.
    pub fn owns_voice(&self) -> bool {
        self.rec != Rec::Off
    }

    pub fn rec_start(&mut self) {
        self.rec = Rec::On(Instant::now());
        self.note = None;
    }

    pub fn rec_busy(&mut self) {
        self.rec = Rec::Busy;
    }

    pub fn rec_end(&mut self, text: Option<String>, why: &str) {
        self.rec = Rec::Off;
        if let Some(t) = text {
            let old = self.edit.text();
            let old = old.trim_end();
            let gap = if old.is_empty() { "" } else { " " };
            self.edit.set_text(&format!("{old}{gap}{t}"));
            self.edit.fit(42.0, EDIT_MAX);
            self.edit.focus(true);
            self.relayout();
        } else if !why.is_empty() {
            self.say_note(why);
        }
    }

    // ---------- размеры ----------

    /// Строка над полем: что пошло не так или что модель не видит картинки.
    fn hint(&self) -> Option<&str> {
        if let Some((s, _)) = &self.note {
            return Some(s);
        }
        (!self.sees && self.files.iter().any(|f| chatdata::is_image(f))).then_some("Модель не видит картинки — уйдёт только текст")
    }

    fn composer_h(&self) -> f32 {
        let edit = if self.rec == Rec::Off { self.edit.height() } else { 42.0 };
        let hint = if self.hint().is_some() { 22.0 } else { 0.0 };
        let strip = if self.files.is_empty() { 0.0 } else { CARD + 8.0 };
        edit + 2.0 + hint + strip
    }

    fn file_w(f: &str) -> f32 {
        if chatdata::is_image(f) { CARD } else { FILE_W }
    }

    /// Карточки вложений: левый край и ширина.
    fn cards(&self) -> impl Iterator<Item = (f32, f32)> + '_ {
        // много карточек — ужимаем шаг, чтобы все остались на виду
        let all: f32 = self.files.iter().map(|f| Self::file_w(f) + 8.0).sum();
        let k = ((CW - 16.0) / all).min(1.0);
        self.files.iter().scan(CX + 8.0, move |x, f| {
            let w = Self::file_w(f) * k;
            let l = *x;
            *x += w + 8.0 * k;
            Some((l, w))
        })
    }

    fn welcome(&self) -> bool {
        self.rows.is_empty()
    }

    fn recent(&self) -> usize {
        self.history.chats.len().min(3)
    }

    /// Приветствие: верх блока, верх строк с недавними разговорами или подсказками.
    fn welcome_y(&self) -> (f32, f32) {
        let list = if self.recent() > 0 {
            28.0 + self.recent() as f32 * 30.0
        } else {
            8.0 + 3.0 * 36.0
        };
        let connect = if self.ready { 0.0 } else { 38.0 };
        let h = 54.0 + 16.0 + 20.0 + 4.0 + 18.0 + connect + 8.0 + list;
        let top = ((self.pane_h() - h) / 2.0).max(6.0);
        (top, top + h - list)
    }

    /// Строка недавнего разговора: левый край и ширина (без ✕).
    const RECENT: (f32, f32) = (CONTENT_W / 2.0 - 190.0, 356.0);
    const IDEA: (f32, f32) = (CONTENT_W / 2.0 - 190.0, 380.0);

    fn menu_rect(&self) -> (f32, f32) {
        let foot = if self.history.chats.is_empty() { 8.0 } else { MENU_FOOT };
        let h = MENU_HEAD + self.menu_list_h() + foot;
        (H - ROW - 8.0 - h, h)
    }

    fn menu_list_h(&self) -> f32 {
        (self.found.len().max(1) as f32 * MENU_ROW).min(H - ROW - 12.0 - MENU_HEAD - MENU_FOOT)
    }

    fn menu_max(&self) -> f32 {
        (self.found.len() as f32 * MENU_ROW - self.menu_list_h()).max(0.0)
    }

    fn find(&mut self) {
        let q = self.search.text().trim().to_lowercase();
        self.found = (0..self.history.chats.len())
            .filter(|&i| q.is_empty() || self.history.chats[i].matches(&q))
            .collect();
        self.menu_scroll = self.menu_scroll.min(self.menu_max());
    }

    fn open_menu(&mut self) {
        self.search.wipe();
        self.sync();
        self.menu = true;
        self.sure = false;
        self.menu_scroll = 0.0;
        self.edit.focus(false);
        self.search.focus(true);
    }

    fn close_menu(&mut self) {
        if std::mem::take(&mut self.menu) {
            self.search.focus(false);
            self.edit.focus(true);
        }
    }

    // ---------- мышь ----------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(0.0..CONTENT_W).contains(&x) || !(0.0..H).contains(&y) {
            return None;
        }
        if self.menu {
            let (t, h) = self.menu_rect();
            if x < MENU_W && (t..t + h).contains(&y) {
                return Some(self.menu_hit(x, y - t));
            }
        }
        let ch = self.composer_h();
        let top = H - ch;
        if y < top - GAP {
            return Some(self.pane_hit(x, y));
        }
        if y < top {
            return Some(Hit::Pane);
        }
        if x < ROW {
            return Some(if y >= H - ROW { Hit::Badge } else { Hit::Pane });
        }
        if x >= CONTENT_W - ROW {
            return Some(if y >= H - ROW { Hit::Send } else { Hit::Pane });
        }
        if !(CX..CX + CW).contains(&x) {
            return Some(Hit::Pane);
        }
        let low = y >= H - 38.0;
        if self.rec != Rec::Off {
            return Some(match x - CX {
                d if low && d < 37.0 => Hit::RecCancel,
                d if low && d >= CW - 37.0 => Hit::RecDone,
                _ => Hit::Pane,
            });
        }
        let cy = self.cards_y();
        if !self.files.is_empty() && (cy - 5.0..cy + CARD).contains(&y) {
            let on = self.cards().position(|(l, w)| x >= l && x < l + w + 5.0);
            return Some(on.map_or(Hit::Pane, |i| {
                let (l, w) = self.cards().nth(i).unwrap_or_default();
                if x >= l + w - 15.0 && y < cy + 15.0 { Hit::FileX(i) } else { Hit::File(i) }
            }));
        }
        Some(match x - CX {
            d if low && d < 37.0 => Hit::Add,
            d if low && d >= CW - 37.0 => Hit::Mic,
            _ => Hit::Input,
        })
    }

    fn cards_y(&self) -> f32 {
        H - self.composer_h() + 8.0 + if self.hint().is_some() { 22.0 } else { 0.0 }
    }

    fn menu_hit(&self, x: f32, y: f32) -> Hit {
        match y {
            y if (8.0..42.0).contains(&y) => Hit::Search,
            y if (48.0..82.0).contains(&y) => Hit::New,
            y if y >= MENU_HEAD && y < MENU_HEAD + self.menu_list_h() => {
                let i = ((y - MENU_HEAD + self.menu_scroll) / MENU_ROW) as usize;
                match self.found.get(i) {
                    Some(&c) if (MENU_W - 44.0..MENU_W - 12.0).contains(&x) => Hit::ChatX(c),
                    Some(&c) => Hit::Chat(c),
                    None => Hit::Menu,
                }
            }
            y if y >= MENU_HEAD + self.menu_list_h() && !self.history.chats.is_empty() && x < 150.0 => Hit::Clear,
            _ => Hit::Menu,
        }
    }

    fn pane_hit(&self, x: f32, y: f32) -> Hit {
        if self.welcome() {
            let (t, list) = self.welcome_y();
            let dx = (x - CONTENT_W / 2.0).abs();
            if (t..t + 54.0).contains(&y) && dx < 39.0 {
                return Hit::Buddy;
            }
            if !self.ready && (t + 118.0..t + 148.0).contains(&y) && dx < 70.0 {
                return Hit::Connect;
            }
            if self.recent() > 0 {
                let dy = y - list - 28.0;
                let i = (dy / 30.0) as usize;
                let (l, w) = Self::RECENT;
                return match x - l {
                    d if dy < 0.0 || i >= self.recent() || d < 0.0 => Hit::Pane,
                    d if d < w => Hit::Recent(i),
                    d if d < w + 26.0 => Hit::RecentX(i),
                    _ => Hit::Pane,
                };
            }
            let dy = y - list - 8.0;
            let ok = dy >= 0.0 && dy % 36.0 < 30.0 && dy < 108.0 && dx < Self::IDEA.1 / 2.0;
            return if ok { Hit::Idea((dy / 36.0) as usize) } else { Hit::Pane };
        }
        for (i, r) in self.rows.iter().enumerate() {
            let (bx, by) = self.bubble(r);
            if r.wait || !(bx..bx + r.w).contains(&x) || !(by..by + r.h).contains(&y) {
                continue;
            }
            if r.ask.is_some() && y >= by + r.h - BUBBLE_Y - 30.0 {
                return match x - bx - BUBBLE_X {
                    d if (0.0..96.0).contains(&d) => Hit::Run(i),
                    d if (104.0..184.0).contains(&d) => Hit::Skip(i),
                    _ => Hit::Pane,
                };
            }
            if self.can_retry(i) && y >= by + r.h - BUBBLE_Y - 30.0 {
                return if (0.0..RETRY_W).contains(&(x - bx - BUBBLE_X)) {
                    Hit::Retry
                } else {
                    Hit::Pane
                };
            }
            return if y >= by + self.text_top(r) - 2.0 { Hit::Text(i) } else { Hit::Pane };
        }
        Hit::Pane
    }

    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::Badge if self.menu => "",
            Hit::Badge => "Разговоры · Ctrl+N — новый",
            Hit::Add => "Прикрепить файл или картинку (или перетащи сюда, или Ctrl+V)",
            Hit::Mic => "Надиктовать голосом",
            Hit::Send => "Отправить (Enter)",
            Hit::RecCancel => "Отменить запись (Esc)",
            Hit::RecDone if self.recording() => "Готово — вставить текст",
            Hit::Connect => "Открыть настройки ИИ — Groq бесплатный",
            Hit::RecentX(_) | Hit::ChatX(_) => "Удалить этот разговор",
            Hit::FileX(_) => "Убрать",
            Hit::File(i) => return self.files.get(i).map(|f| chatdata::name_of(f).to_string()).unwrap_or_default(),
            _ => "",
        }
        .into()
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool) -> Act {
        let inside = matches!(h, Hit::Menu | Hit::Search | Hit::New | Hit::Chat(_) | Hit::ChatX(_) | Hit::Clear);
        if self.menu && !inside {
            self.close_menu();
            return Act::None;
        }
        if !matches!(h, Hit::Text(_)) {
            self.sel = None;
        }
        match h {
            Hit::Pane | Hit::Menu | Hit::File(_) => {}
            Hit::Badge => self.open_menu(),
            Hit::Add => return Act::Attach,
            Hit::Mic => return Act::Mic,
            Hit::RecDone if self.recording() => return Act::Mic,
            Hit::RecDone => {}
            Hit::RecCancel => return Act::MicCancel,
            Hit::Send => self.send(),
            Hit::Input => self.edit.down(x - EX, y - (H - 1.0 - self.edit.height()), shift),
            Hit::FileX(i) => {
                if i < self.files.len() {
                    self.files.remove(i);
                }
                self.relayout();
            }
            Hit::Buddy => self.buddy.borrow_mut().poke(),
            Hit::Connect => return Act::Settings,
            Hit::Recent(i) | Hit::Chat(i) => {
                self.close_menu();
                if let Some(c) = self.history.chats.get(i).cloned() {
                    self.open(c);
                }
            }
            Hit::RecentX(i) | Hit::ChatX(i) => return self.delete(i),
            Hit::Idea(i) => self.ask(IDEAS[i.min(2)], vec![]),
            Hit::Text(i) => {
                let p = self.at(i, x, y);
                let double = self.click.0 == i && self.click.1.elapsed().as_millis() < unsafe { GetDoubleClickTime() } as u128;
                self.click = (i, Instant::now());
                let word = double && self.sel.is_some_and(|(j, a, b)| j == i && a == b);
                self.selecting = !word;
                self.sel = Some(match self.sel {
                    _ if word => {
                        let wide: Vec<u16> = self.rows[i].text.encode_utf16().collect();
                        let (a, b) = textbuf::word_at(&wide, p.min(wide.len()));
                        (i, a, b)
                    }
                    Some((j, a, _)) if shift && j == i => (i, a, p),
                    _ => (i, p, p),
                });
            }
            Hit::Run(i) => {
                if let Some(a) = self.rows.get(i).and_then(|r| r.ask.clone()) {
                    return Act::Run(a);
                }
            }
            Hit::Retry => self.retry(),
            Hit::Skip(i) => {
                if let Some(a) = self.rows.get(i).and_then(|r| r.ask.clone()) {
                    self.resolved(i, format!("Отменено: {}", a.label()));
                }
            }
            Hit::Search => {
                let t = self.menu_rect().0;
                self.search.down(x - 8.0, y - t - 8.0, shift);
            }
            Hit::New => self.new_chat(),
            Hit::Clear if !std::mem::replace(&mut self.sure, true) => {}
            Hit::Clear => {
                self.history.clear();
                self.close_menu();
                self.reset(Session::new());
                self.find();
            }
        }
        Act::None
    }

    pub fn dragging(&self) -> bool {
        self.selecting || self.edit.dragging() || self.search.dragging()
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        if self.menu {
            let t = self.menu_rect().0;
            return self.search.drag(x - 8.0, y - t - 8.0);
        }
        if self.selecting
            && let Some((i, a, b)) = self.sel
        {
            let p = self.at(i, x, y);
            self.sel = Some((i, a, p));
            return p != b;
        }
        let top = H - 1.0 - self.edit.height();
        self.edit.drag(x - EX, y - top)
    }

    pub fn up(&mut self) {
        self.selecting = false;
        self.edit.up();
        self.search.up();
    }

    /// Правая кнопка: меню поля или «Копировать» у сообщения.
    pub fn menu(&mut self, h: Hit, hwnd: HWND) {
        match h {
            Hit::Input => {
                self.edit.menu(hwnd);
                self.edit.fit(42.0, EDIT_MAX);
                self.relayout();
            }
            Hit::Search => {
                self.search.menu(hwnd);
                self.find();
            }
            Hit::Text(i) => {
                let part = self.sel.filter(|s| s.0 == i).and_then(|_| self.selected());
                let Some(all) = self.rows.get(i).map(|r| r.text.clone()) else { return };
                let name = if part.is_some() {
                    "Копировать выделенное"
                } else {
                    "Копировать сообщение"
                };
                if crate::menu::popup(hwnd, &[(1, name.into(), Default::default())]) == 1 {
                    clip::copy_text(hwnd, &part.unwrap_or(all));
                }
            }
            _ => {}
        }
    }

    pub fn wheel(&mut self, x: f32, _y: f32, delta: i32) -> bool {
        let d = delta as f32 * 0.6;
        if self.menu && x < MENU_W {
            self.menu_scroll = (self.menu_scroll - d).clamp(0.0, self.menu_max());
            return true;
        }
        if _y >= H - self.composer_h() {
            return self.edit.wheel(delta);
        }
        let old = self.goal;
        self.goal = (old - d).clamp(0.0, self.max_scroll());
        self.goal != old
    }

    // ---------- клавиатура ----------

    pub fn char(&mut self, c: char) -> bool {
        // Enter уже отправил сообщение клавишей — его символ не печатаем
        if c == '\r' && std::mem::take(&mut self.enter) {
            return true;
        }
        if self.menu {
            let r = self.search.char(c);
            self.find();
            return r;
        }
        if self.rec != Rec::Off {
            return false;
        }
        let r = self.edit.char(c);
        self.edit.fit(42.0, EDIT_MAX);
        self.relayout();
        r
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        let k = VIRTUAL_KEY(vk);
        self.enter = false;
        if ctrl && k == VK_N {
            self.new_chat();
            return true;
        }
        if self.menu {
            if k == VK_RETURN {
                self.enter = true;
                if let Some(c) = self.found.first().and_then(|&i| self.history.chats.get(i)).cloned() {
                    self.close_menu();
                    self.open(c);
                }
                return true;
            }
            let r = self.search.key(vk, ctrl, shift, hwnd);
            self.find();
            return r;
        }
        if self.rec != Rec::Off {
            return false;
        }
        let empty = self.edit.buf.is_empty();
        match k {
            VK_C if ctrl => {
                let (a, b) = self.edit.buf.sel();
                if a == b
                    && let Some(t) = self.selected()
                {
                    return clip::copy_text(hwnd, &t);
                }
            }
            VK_V if ctrl && self.paste(hwnd) => return true,
            VK_UP if empty && !shift && !ctrl && !self.busy => {
                let last = self.rows.iter().rfind(|r| r.user && !r.text.trim().is_empty()).map(|r| r.text.clone());
                if let Some(t) = last {
                    self.edit.set_text(&t);
                    self.edit.fit(42.0, EDIT_MAX);
                    self.relayout();
                    return true;
                }
            }
            VK_BACK if empty && !self.files.is_empty() => {
                self.files.pop();
                self.relayout();
                return true;
            }
            VK_RETURN if !shift && !ctrl => {
                self.enter = true;
                self.send();
                return true;
            }
            _ => {}
        }
        let r = self.edit.key(vk, ctrl, shift, hwnd);
        self.edit.fit(42.0, EDIT_MAX);
        self.relayout();
        r
    }

    pub fn escape(&mut self) -> bool {
        let was = self.menu;
        self.close_menu();
        was
    }

    // ---------- движение ----------

    pub fn animating(&self) -> bool {
        self.scroll != self.goal || self.menu_t != self.menu as u8 as f32 || self.rows.iter().any(|r| r.born < 1.0)
    }

    pub fn step(&mut self, dt: f64) {
        let d = dt as f32;
        motion::toward(&mut self.scroll, self.goal, 16.0, d);
        motion::toward(&mut self.menu_t, self.menu as u8 as f32, 18.0, d);
        for r in &mut self.rows {
            r.born = (r.born + d / 0.26).min(1.0);
        }
    }

    /// Клоди и волна живут в своём темпе, пока вкладка на виду.
    pub fn live(&mut self, dt: f64) {
        self.t += dt;
        let night = self.world.night;
        let mood = if night { Mood::Drowsy } else { Mood::Idle };
        if self.welcome() {
            self.buddy.borrow_mut().step(dt, &Input { mood, ..self.world });
        }
        if self.busy {
            let mood = Mood::Thinking;
            self.thinker.step(dt, &Input { mood, ..Input::default() });
        }
    }

    /// Через сколько секунд после прошлого кадра нужен следующий.
    pub fn wait(&self) -> Option<f64> {
        let fps: f64 = match self.rec {
            Rec::On(_) => 60.0,
            _ if self.welcome() => self.buddy.borrow().fps(60.0),
            _ if self.busy => 30.0,
            _ => return None,
        };
        Some(1.0 / fps)
    }

    pub fn tick(&mut self) -> bool {
        if self.note.as_ref().is_some_and(|n| n.1.elapsed().as_secs() >= 6) {
            self.note = None;
            self.relayout();
            return true;
        }
        if self.menu { self.search.tick() } else { self.edit.tick() }
    }

    // ---------- рисование ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let ph = self.pane_h();
        k.fill_round(g, ox, oy, CONTENT_W, ph, 16.0, PANE, a);
        k.stroke_round(g, ox, oy, CONTENT_W, ph, 16.0, PANE_BORDER, a);
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(ox, oy + 1.0, ox + CONTENT_W, oy + ph - 1.0), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        if self.welcome() {
            self.draw_welcome(g, k, ox, oy, hover, a);
        } else {
            for (i, r) in self.rows.iter().enumerate() {
                let y = self.bubble(r).1;
                if y < ph && y + r.h > 0.0 {
                    self.draw_row(g, k, i, r, ox, oy, hover, a);
                }
            }
            let max = self.max_scroll();
            if max > 0.0 {
                edit::bar(g, k, ox + CONTENT_W - 11.0, oy + PAD, ph - 2.0 * PAD, self.scroll.min(max), max, a);
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        if self.over {
            k.fill_round(g, ox + 4.0, oy + 4.0, CONTENT_W - 8.0, ph - 8.0, 14.0, hex(0x18181C, 0.94), a);
            k.stroke_round(g, ox + 4.0, oy + 4.0, CONTENT_W - 8.0, ph - 8.0, 14.0, theme::accent(), a);
            let m = oy + ph / 2.0;
            k.icon(g, &self.i.drop, ox + CONTENT_W / 2.0 - 14.0, m - 32.0, 28.0, 1.75, theme::FG, a);
            let r = gfx::rect(ox, m + 6.0, ox + CONTENT_W, m + 26.0);
            k.text(g, "Отпусти, чтобы прикрепить", &self.f.btn, r, theme::FG, a);
        }
        self.draw_composer(g, k, ox, oy, hover, a);
        self.draw_badge(g, k, ox, oy, hover, a);
        if self.menu_t > 0.01 {
            let t = motion::both(self.menu_t);
            self.draw_menu(g, k, ox, oy + (1.0 - t) * 8.0, hover, a * t);
        }
    }

    fn draw_badge(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (cx, cy, r) = (ox + ROW / 2.0, oy + H - ROW / 2.0, ROW / 2.0);
        let bg = if self.menu {
            theme::SEL_BG
        } else if hover == Some(Hit::Badge) {
            CARD_HOVER
        } else {
            theme::CARD
        };
        k.circle(g, cx, cy, r, bg, a);
        k.stroke_round(g, cx - r, cy - r, ROW, ROW, r, theme::CARD_BORDER, a);
        match self.session.letter().filter(|_| !self.welcome()) {
            Some(l) => k.text(g, &l, &self.f.letter, gfx::rect(cx - r, cy - r, cx + r, cy + r), theme::accent(), a),
            None => k.icon(g, &self.i.history, cx - 8.0, cy - 8.0, 16.0, 1.75, theme::MUTED, a),
        }
        // отправить
        let cx = ox + CONTENT_W - r;
        let can = !self.busy && self.rec == Rec::Off && !(self.edit.buf.is_empty() && self.files.is_empty());
        let on = hover == Some(Hit::Send) && can;
        k.circle(
            g,
            cx,
            cy,
            r,
            if on { hex(0xFFFFFF, 1.0) } else { theme::accent() },
            a * if can { 1.0 } else { 0.35 },
        );
        k.icon(g, &self.i.send, cx - 8.0, cy - 8.0, 16.0, 2.0, INK, a);
    }

    fn draw_composer(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let h = self.composer_h();
        let (l, t) = (ox + CX, oy + H - h);
        k.fill_round(g, l, t, CW, h, 22.0, theme::CARD, a);
        let border = if self.recording() {
            (DANGER.0, DANGER.1, DANGER.2, 0.4)
        } else if self.edit.focused && !self.menu {
            hex(0xFFFFFF, 0.13)
        } else {
            theme::CARD_BORDER
        };
        k.stroke_round(g, l, t, CW, h, 22.0, border, a);
        if let Some(s) = self.hint() {
            k.text(g, s, &self.f.small, gfx::rect(l + 16.0, t + 6.0, l + CW - 16.0, t + 24.0), theme::MUTED, a);
        }
        let cy = oy + self.cards_y();
        for (i, (f, (cx, w))) in self.files.iter().zip(self.cards()).enumerate() {
            self.draw_card(g, k, i, f, ox + cx, cy, w, hover, a);
        }
        let by = oy + H - 37.0;
        if self.rec != Rec::Off {
            return self.draw_rec(g, k, l, by, hover, a);
        }
        self.ghost(g, k, &self.i.plus, l + 5.0, by, hover == Some(Hit::Add), a);
        self.ghost(g, k, &self.i.mic, l + CW - 37.0, by, hover == Some(Hit::Mic), a);
        self.edit.draw_bare(g, k, ox + EX, oy + H - 1.0 - self.edit.height(), a);
    }

    fn ghost(&self, g: &Gfx, k: &Kit, icon: &ID2D1PathGeometry, x: f32, y: f32, hover: bool, a: f32) {
        if hover {
            k.circle(g, x + 16.0, y + 16.0, 16.0, theme::SEL_BG, a);
        }
        let c = if hover { theme::FG } else { theme::CHIP_FG };
        k.icon(g, icon, x + 8.0, y + 8.0, 16.0, 1.75, c, a);
    }

    /// Запись вместо поля: ✕, красная точка, время, волна, ✓.
    fn draw_rec(&self, g: &Gfx, k: &Kit, l: f32, by: f32, hover: Option<Hit>, a: f32) {
        self.ghost(g, k, &self.i.close, l + 5.0, by, hover == Some(Hit::RecCancel), a);
        let my = by + 16.0;
        let Rec::On(t0) = self.rec else {
            let r = gfx::rect(l + 48.0, by, l + CW - 48.0, by + 32.0);
            return k.text(g, "Распознаю…", &self.f.left, r, theme::MUTED, a);
        };
        let secs = t0.elapsed();
        let pulse = 0.675 + 0.325 * (secs.as_secs_f32() * 7.0).cos();
        k.circle(g, l + 49.0, my, 4.0, DANGER, a * pulse);
        let time = crate::timer::format(secs.as_secs());
        k.text(g, &time, &self.f.left, gfx::rect(l + 61.0, by, l + 110.0, by + 32.0), theme::MUTED, a);
        if let Ok(w) = self.wave.lock() {
            let x = l + 108.0;
            for (bx, bw, bh, o) in w.bars(CW - 108.0 - 50.0, 26.0) {
                k.fill_round(g, x + bx, my - bh / 2.0, bw, bh, bw / 2.0, theme::accent(), a * o);
            }
        }
        let on = hover == Some(Hit::RecDone);
        let c = if on { hex(0xFFFFFF, 1.0) } else { theme::accent() };
        k.circle(g, l + CW - 21.0, my, 16.0, c, a);
        k.icon(g, &self.i.check, l + CW - 28.0, my - 7.0, 14.0, 2.2, INK, a);
    }

    fn draw_card(&self, g: &Gfx, k: &Kit, i: usize, f: &str, x: f32, y: f32, w: f32, hover: Option<Hit>, a: f32) {
        k.fill_round(g, x, y, w, CARD, 10.0, theme::CHIP_BG, a);
        if chatdata::is_image(f) {
            self.draw_pic(g, f, gfx::rect(x, y, x + w, y + CARD), true, a * if self.sees { 1.0 } else { 0.45 });
        } else {
            k.icon(g, &self.i.file, x + 10.0, y + 20.0, 16.0, 1.75, theme::MUTED, a);
            let size = std::fs::metadata(f).map_or(0, |m| m.len());
            let size = if size >= 1 << 20 {
                format!("{:.1} МБ", size as f64 / 1048576.0).replace('.', ",")
            } else {
                format!("{} КБ", (size / 1024).max(1))
            };
            let r = |t: f32, b: f32| gfx::rect(x + 34.0, y + t, x + w - 8.0, y + b);
            k.text(g, chatdata::name_of(f), &self.f.left, r(11.0, 29.0), theme::FG, a);
            k.text(g, &size, &self.f.tiny, r(29.0, 45.0), theme::MUTED, a);
        }
        if matches!(hover, Some(Hit::File(j) | Hit::FileX(j)) if j == i) {
            let (cx, cy) = (x + w - 5.0, y + 5.0);
            let c = if hover == Some(Hit::FileX(i)) {
                hex(0x4A4A55, 1.0)
            } else {
                hex(0x35353D, 1.0)
            };
            k.circle(g, cx, cy, 9.0, c, a);
            k.icon(g, &self.i.close, cx - 5.0, cy - 5.0, 10.0, 2.2, theme::FG, a);
        }
    }

    /// Картинка со скруглёнными углами; `fill` — заполнить рамку, лишнее обрезать.
    fn draw_pic(&self, g: &Gfx, key: &str, r: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F, fill: bool, a: f32) {
        let Some(Some(p)) = self.pics.get(key) else { return };
        let mut slot = p.bitmap.borrow_mut();
        if slot.is_none() {
            *slot = cover_bitmap(g, &p.cover).ok();
        }
        let Some(b) = slot.as_ref() else { return };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (bw, bh) = (p.cover.w as f32, p.cover.h as f32);
        let k = if fill { (w / bw).max(h / bh) } else { (w / bw).min(h / bh) };
        let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
        };
        unsafe {
            let Ok(br) = g.ctx.CreateBitmapBrush(b, Some(&props), None) else { return };
            br.SetTransform(&windows_numerics::Matrix3x2 {
                m11: k,
                m12: 0.0,
                m21: 0.0,
                m22: k,
                m31: r.left + (w - bw * k) / 2.0,
                m32: r.top + (h - bh * k) / 2.0,
            });
            br.SetOpacity(a);
            let rr = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            g.ctx.FillRoundedRectangle(&rr, &br);
        }
    }

    fn clawd(&self, g: &Gfx, k: &Kit, c: &Character, x: f32, y: f32, cell: f32, a: f32) {
        let mut ink = Ink::new([cell, 0.0, 0.0, cell, x, y]);
        c.draw(&mut ink);
        pill::paint(g, k, &ink.shapes, a);
    }

    fn draw_row(&self, g: &Gfx, k: &Kit, i: usize, r: &Row, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let born = motion::out(r.born);
        let a = a * born;
        let (bx, by) = self.bubble(r);
        let (x, y) = (ox + bx, oy + by + (1.0 - born) * 10.0);
        let bg = if r.user { theme::CHIP_HOVER } else { theme::CARD };
        k.fill_round(g, x, y, r.w, r.h, 14.0, bg, a);
        if r.ask.is_some() {
            k.stroke_round(g, x, y, r.w, r.h, 14.0, DANGER, a);
        }
        if !r.user {
            let c = if r.wait { &self.thinker } else { &self.face };
            self.clawd(g, k, c, ox + PAD, y + 6.0, 2.0, a);
        }
        if r.wait {
            for n in 0..3 {
                let p = (self.t as f32 * 5.0 - n as f32 * 0.8).sin() * 0.5 + 0.5;
                let c = theme::MUTED;
                k.circle(g, x + BUBBLE_X + 4.0 + n as f32 * 9.0, y + r.h / 2.0 - p * 2.5, 2.6, c, a * (0.4 + 0.6 * p));
            }
            return;
        }
        for (p, px, w, h) in self.pics_of(r) {
            let (l, t) = (x + BUBBLE_X + px, y + BUBBLE_Y);
            self.draw_pic(g, &p, gfx::rect(l, t, l + w, t + h), false, a);
        }
        let (tx, ty) = (x + BUBBLE_X, y + self.text_top(r));
        if let Some(l) = &r.layout {
            if let Some((j, s, e)) = self.sel
                && j == i
                && s != e
            {
                edit::highlight(g, k, l, s.min(e), s.max(e), tx, ty, a);
            }
            unsafe {
                // цветные смайлики
                let opt = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
                g.ctx.DrawTextLayout(gfx::pt(tx, ty), l, k.color(g, theme::FG, a), opt);
            }
        }
        if self.can_retry(i) {
            let t = y + r.h - BUBBLE_Y - 30.0;
            textview::flat(g, k, "Повторить", &self.f.btn, tx, t, RETRY_W, 30.0, hover == Some(Hit::Retry), a);
        }
        if r.ask.is_some() {
            let t = y + r.h - BUBBLE_Y - 30.0;
            let c = if hover == Some(Hit::Run(i)) { hex(0xFFFFFF, 1.0) } else { theme::accent() };
            k.fill_round(g, tx, t, 96.0, 30.0, 12.0, c, a);
            k.text(g, "Выполнить", &self.f.btn, gfx::rect(tx, t, tx + 96.0, t + 30.0), INK, a);
            textview::flat(g, k, "Отмена", &self.f.btn, tx + 104.0, t, 80.0, 30.0, hover == Some(Hit::Skip(i)), a);
        }
    }

    fn draw_welcome(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (t, list) = self.welcome_y();
        let (t, list) = (oy + t, oy + list);
        let mid = ox + CONTENT_W / 2.0;
        self.clawd(g, k, &self.buddy.borrow(), mid - 39.0, t, 6.0, a);
        let line = |y: f32, h: f32| gfx::rect(ox + 20.0, y, ox + CONTENT_W - 20.0, y + h);
        k.text(g, "Спроси что угодно", &self.f.title, line(t + 70.0, 20.0), theme::FG, a);
        k.text(g, &self.line, &self.f.muted, line(t + 94.0, 18.0), theme::MUTED, a);
        if !self.ready {
            let bg = if hover == Some(Hit::Connect) { CARD_HOVER } else { theme::PLATE };
            k.fill_round(g, mid - 70.0, t + 118.0, 140.0, 30.0, 12.0, bg, a);
            k.stroke_round(g, mid - 70.0, t + 118.0, 140.0, 30.0, 12.0, theme::CARD_BORDER, a);
            k.text(g, "Подключить ИИ", &self.f.btn, line(t + 118.0, 30.0), theme::accent(), a);
        }
        if self.recent() == 0 {
            let (l, w) = Self::IDEA;
            for (i, s) in IDEAS.iter().enumerate() {
                let y = list + 8.0 + i as f32 * 36.0;
                textview::flat(g, k, s, &self.f.muted, ox + l, y, w, 30.0, hover == Some(Hit::Idea(i)), a);
            }
            return;
        }
        k.text(g, "НЕДАВНИЕ РАЗГОВОРЫ", &self.f.head, line(list + 8.0, 14.0), theme::MUTED, a);
        let (l, w) = Self::RECENT;
        for (i, c) in self.history.chats.iter().take(3).enumerate() {
            let y = list + 28.0 + i as f32 * 30.0;
            let on = matches!(hover, Some(Hit::Recent(j) | Hit::RecentX(j)) if j == i);
            if on {
                k.fill_round(g, ox + l, y, w + 26.0, 28.0, 10.0, theme::CHIP_BG, a);
            }
            let fg = if hover == Some(Hit::Recent(i)) { theme::FG } else { theme::CHIP_FG };
            k.text(g, &c.title, &self.f.left, gfx::rect(ox + l + 12.0, y, ox + l + w - 84.0, y + 28.0), fg, a);
            k.text(
                g,
                &c.when(),
                &self.f.small,
                gfx::rect(ox + l + w - 74.0, y, ox + l + w, y + 28.0),
                theme::MUTED,
                a,
            );
            if on {
                let c = if hover == Some(Hit::RecentX(i)) { theme::FG } else { theme::MUTED };
                k.icon(g, &self.i.close, ox + l + w + 6.0, y + 8.0, 12.0, 1.75, c, a);
            }
        }
    }

    fn draw_menu(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (t, h) = self.menu_rect();
        let t = oy + t;
        // мягкая тень вместо размытия: несколько полупрозрачных слоёв
        for i in 1..5 {
            let d = i as f32 * 3.0;
            k.fill_round(g, ox - d, t - d + 3.0, MENU_W + 2.0 * d, h + 2.0 * d, 14.0 + d, theme::BG, a * 0.16);
        }
        k.fill_round(g, ox, t, MENU_W, h, 14.0, hex(0x17171B, 1.0), a);
        k.stroke_round(g, ox, t, MENU_W, h, 14.0, theme::CARD_BORDER, a);
        self.search.draw(g, k, ox + 8.0, t + 8.0, a);
        if hover == Some(Hit::New) {
            k.fill_round(g, ox + 8.0, t + 48.0, MENU_W - 16.0, 34.0, 10.0, theme::CHIP_HOVER, a);
        }
        k.icon(g, &self.i.plus, ox + 17.0, t + 58.0, 14.0, 1.9, theme::accent(), a);
        k.text(
            g,
            "Новый разговор",
            &self.f.bold,
            gfx::rect(ox + 42.0, t + 48.0, ox + 220.0, t + 82.0),
            theme::FG,
            a,
        );
        k.text(
            g,
            "Ctrl+N",
            &self.f.small,
            gfx::rect(ox + MENU_W - 56.0, t + 48.0, ox + MENU_W - 12.0, t + 82.0),
            theme::MUTED,
            a,
        );
        let (lt, lh) = (t + MENU_HEAD, self.menu_list_h());
        if self.found.is_empty() {
            let s = if self.history.chats.is_empty() {
                "Пока нет сохранённых разговоров"
            } else {
                "Ничего не нашлось"
            };
            k.text(g, s, &self.f.left, gfx::rect(ox + 18.0, lt, ox + MENU_W - 12.0, lt + lh), theme::MUTED, a);
        }
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(ox, lt, ox + MENU_W, lt + lh), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        for (n, &i) in self.found.iter().enumerate() {
            let y = lt + n as f32 * MENU_ROW - self.menu_scroll;
            if y + MENU_ROW < lt || y > lt + lh {
                continue;
            }
            let c = &self.history.chats[i];
            let now = c.id == self.session.id && !self.welcome();
            let on = matches!(hover, Some(Hit::Chat(j) | Hit::ChatX(j)) if j == i);
            if now || on {
                let bg = if now { theme::SEL_BG } else { theme::CHIP_HOVER };
                k.fill_round(g, ox + 8.0, y, MENU_W - 16.0, 40.0, 10.0, bg, a);
            }
            let (cx, cy) = (ox + 28.0, y + 20.0);
            k.circle(g, cx, cy, 12.0, if now { theme::CHIP_BG } else { theme::SEL_BG }, a);
            let l = c.letter().unwrap_or("•".into());
            k.text(g, &l, &self.f.dot, gfx::rect(cx - 12.0, cy - 12.0, cx + 12.0, cy + 12.0), theme::FG, a);
            let r = |t: f32, b: f32| gfx::rect(ox + 50.0, y + t, ox + MENU_W - 46.0, y + b);
            k.text(g, &c.title, if now { &self.f.bold } else { &self.f.left }, r(4.0, 22.0), theme::FG, a);
            k.text(g, &c.when(), &self.f.tiny, r(21.0, 36.0), theme::MUTED, a);
            if on {
                let c = if hover == Some(Hit::ChatX(i)) { theme::FG } else { theme::MUTED };
                k.icon(g, &self.i.close, ox + MENU_W - 34.0, y + 14.0, 12.0, 1.75, c, a);
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        let max = self.menu_max();
        if max > 0.0 {
            edit::bar(g, k, ox + MENU_W - 7.0, lt, lh, self.menu_scroll, max, a);
        }
        if !self.history.chats.is_empty() {
            let c = if hover == Some(Hit::Clear) || self.sure { DANGER } else { theme::MUTED };
            let y = lt + lh;
            let t = if self.sure {
                "Точно стереть всё?"
            } else {
                "Очистить историю"
            };
            k.text(g, t, &self.f.left, gfx::rect(ox + 18.0, y, ox + 170.0, y + MENU_FOOT), c, a);
        }
    }

    // ---------- для снимков ----------

    #[cfg(test)]
    pub fn fake(&mut self, what: &str) {
        let mk = |t: &str, d: i64| Session {
            title: t.into(),
            updated: crate::caldata::Dt(1_781_000_000 - d * 86_400),
            ..Session::new()
        };
        match what {
            "recent" => {
                self.ready = true;
                self.line = "Groq · llama-3.3-70b-versatile · помнит весь разговор · Shift+Enter — новая строка".into();
                self.history.chats = vec![
                    mk("Столицы стран Европы", 0),
                    mk("Рецепт блинов на кефире", 1),
                    mk("Как выбрать монитор", 3),
                    mk("Письмо о переносе встречи", 5),
                ];
                self.find();
            }
            "talk" => {
                self.session = self.history.chats[0].clone();
                for (u, t) in [
                    (true, "Столица Италии?"),
                    (false, "Рим."),
                    (
                        true,
                        "А Германия? И расскажи, что там стоит посмотреть за один день, если я люблю музеи и спокойные прогулки без спешки",
                    ),
                    (
                        false,
                        "Берлин.\n\nУтром — Музейный остров: Пергамский и Новый музей стоят рядом. Днём — парк Тиргартен, до него полчаса пешком по Унтер-ден-Линден. Вечером — набережная Шпрее.\n\n✓ Напомню завтра в 09:00",
                    ),
                ] {
                    let r = self.row(u, t.into(), vec![]);
                    self.push(r);
                }
                self.sel = Some((3, 9, 60));
            }
            // для видео: вопрос ушёл, ИИ думает — без сети
            "asked" => {
                self.session.ai_title = true;
                self.edit.set_text("");
                let r = self.row(true, "Напомни завтра в 9 позвонить маме".into(), vec![]);
                self.push(r);
                self.busy = true;
                let mut wait = self.row(false, String::new(), vec![]);
                wait.wait = true;
                self.push(wait);
            }
            "retry" => {
                for (u, t) in [(true, "Сколько будет лететь посылка из Алматы?"), (false, "Ошибка сети: Нет связи")]
                {
                    let r = self.row(u, t.into(), vec![]);
                    self.push(r);
                }
            }
            "ask" => {
                let a = Action {
                    name: "cmd".into(),
                    arg: "ipconfig /all".into(),
                    ..Default::default()
                };
                self.busy = true;
                self.answered("Покажу настройки сети.".into(), vec![a]);
                self.ask("Спасибо", vec![]);
                self.edit.set_text("Две строки\nв поле ввода");
                self.edit.fit(42.0, EDIT_MAX);
                self.sees = false;
                self.files = vec!["C:\\Documents\\отчёт за декабрь.txt".into()];
                self.say_note("ИИ ещё отвечает — отправь, когда придёт ответ");
                self.relayout();
                self.goal = self.max_scroll();
            }
            "rec" => {
                self.files.clear();
                self.note = None;
                self.rec_start();
                let mut w = self.wave.lock().unwrap();
                for i in 0..200 {
                    w.step(0.02 + 0.2 * (i as f32 * 0.4).sin().abs() * (i as f32 * 0.07).cos().abs(), 0.05);
                }
            }
            "menu" => {
                self.rec = Rec::Off;
                self.open_menu();
                self.history.chats.retain(|c| c.title != "Спасибо");
                self.find();
            }
            _ => {}
        }
    }
}
