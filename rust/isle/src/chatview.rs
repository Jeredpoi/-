//! Вкладка «Чат»: слева разговоры, справа — сам разговор и поле ввода в одной карточке. Ответы ИИ — с разметкой (`chatmd.rs`).
//! Действия, которым нужен весь остров (запуск программ, микрофон, выбор файла), — в `chatacts.rs`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use crate::ai;
use crate::aiacts::Action;
use crate::character::{Act as BuddyAct, Character, Input, Mood, Rng};
use crate::chatdata::{self, History, Msg, Session};
use crate::chatlife::{self, Deed, Picks};
use crate::chatmd::{self, Block, Kind, Mark};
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
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{PCWSTR, Result, w};

const H: f32 = 400.0;
/// слева — разговоры
const SIDE: f32 = 190.0;
const NEW_H: f32 = 38.0;
const SEEK_Y: f32 = 46.0;
const LIST_Y: f32 = 88.0;
const FOOT: f32 = 30.0;
const CHAT_H: f32 = 32.0;
const DAY_H: f32 = 24.0;
/// справа — разговор: левый край и ширина карточки
const MX: f32 = SIDE + 12.0;
const MW: f32 = CONTENT_W - MX;
/// строка с названием разговора
const HEAD: f32 = 42.0;
/// поле ввода: отступ от краёв карточки, левый край и ширина
const EDGE: f32 = 12.0;
const CX: f32 = MX + EDGE;
const CW: f32 = MW - 2.0 * EDGE;
const EX: f32 = CX + 42.0;
const EW: f32 = CW - 42.0 - 80.0;
const EDIT_MIN: f32 = 44.0;
const EDIT_MAX: f32 = 98.0;
/// текст длиннее строки стоит над кнопками: левый край, ширина и высота ряда кнопок под ним
const TALL_X: f32 = CX + 14.0;
const TALL_W: f32 = CW - 28.0;
const TALL_ROW: f32 = 34.0;
/// кнопка в поле ввода
const KEY: f32 = 32.0;
/// лента: отступ сверху и между репликами
const PAD: f32 = 14.0;
const NEXT: f32 = 12.0;
/// вопрос: наибольшая ширина текста, поля пузыря, правый край
const ASK_W: f32 = 430.0;
const BUBBLE_X: f32 = 14.0;
const BUBBLE_Y: f32 = 9.0;
const ASK_R: f32 = CONTENT_W - 26.0;
/// ответ: Клоди слева, текст без пузыря
const FACE_X: f32 = MX + 18.0;
const SAY_X: f32 = FACE_X + 40.0;
const SAY_W: f32 = CONTENT_W - 34.0 - SAY_X;
/// строчка с кнопками под ответом
const TOOLS: f32 = 30.0;
/// карточка с просьбой подтвердить или с ошибкой
const BOX: f32 = 14.0;
/// код: шапка с языком и поля
const CODE_TOP: f32 = 28.0;
const CODE_PAD: f32 = 12.0;
const PIC_W: f32 = 180.0;
const PIC_H: f32 = 120.0;
/// карточка вложения
const CARD: f32 = 56.0;
const FILE_W: f32 = 170.0;
const MAX_FILES: usize = 8;

/// Настройка: список разговоров спрятан.
pub const HIDDEN: &str = "ChatListHidden";

/// шрифт кода есть в любой Windows
const MONO: PCWSTR = w!("Consolas");

const PANE: Rgba = hex(0x0B0B0D, 1.0);
const PANE_BORDER: Rgba = hex(0xFFFFFF, 0x0D as f32 / 255.0);
const DANGER: Rgba = theme::status::ERROR;
const INK: Rgba = hex(0x08080A, 1.0);
/// текст итога: зелёный, но светлый — читается на тёмном
const GREEN: Rgba = hex(0xA7F3C4, 1.0);

const SEND: &str = "M12 19V5M6 11l6-6 6 6";
const FILE: &str = "M6.5 3.5h7l4 4v12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1v-15a1 1 0 0 1 1-1zM13.5 3.5v4h4";
const PLUS: &str = "M12 5v14M5 12h14";
const CHECK: &str = "M5 12.5l4.5 4.5L19 7.5";

const COPY: &str = "M9 9h10v10a1 1 0 0 1-1 1H10a1 1 0 0 1-1-1zM5 15V5a1 1 0 0 1 1-1h9";
const AGAIN: &str = "M4.5 12a7.5 7.5 0 0 1 13-5l2 2M19.5 4.5V9H15M19.5 12a7.5 7.5 0 0 1-13 5l-2-2M4.5 19.5V15H9";
const LIST: &str = "M5 5h14a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM9.5 5v14";
const DOWN: &str = "M12 5v14M6 13l6 6 6-6";

const IDEA: (f32, f32) = (296.0, 54.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// просто фон
    Pane,
    // разговоры слева
    New,
    Search,
    Chat(usize),
    ChatX(usize),
    /// поле с новым названием
    Name,
    Clear,
    /// спрятать или показать список разговоров
    Fold,
    // шапка
    Model,
    // поле ввода
    Add,
    Input,
    Mic,
    Send,
    /// карточка вложения и её ✕
    File(usize),
    FileX(usize),
    RecCancel,
    RecDone,
    // пустой разговор
    Buddy,
    Connect,
    Idea(usize),
    // лента
    /// строка ответа рядом с текстом: видны кнопки под ним
    Row(usize),
    Text(usize),
    /// ссылка: реплика, кусок, номер в куске
    Link(usize, usize, usize),
    Copy(usize),
    /// «Копировать» у кода: реплика и кусок
    Code(usize, usize),
    Again,
    Run(usize),
    Skip(usize),
    /// вопрос, на который пришла ошибка, — ещё раз
    Retry,
    /// в конец ленты
    Down,
}

impl Hit {
    pub fn is_text(self) -> bool {
        matches!(self, Hit::Input | Hit::Search | Hit::Text(_))
    }

    /// Просто фон — курсор обычный.
    pub fn is_blank(self) -> bool {
        matches!(self, Hit::Pane | Hit::File(_) | Hit::Row(_))
    }
}

/// Что должен сделать остров.
pub enum Act {
    None,
    /// ушло в буфер — плашка «Скопировано»
    Copied,
    Settings,
    Attach,
    Mic,
    MicCancel,
    Run(Action),
    /// открыть ссылку из ответа
    Open(String),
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
/// строка ожидания: крупный Клоди и место для знаков над ним
const WAIT_H: f32 = 42.0;
/// отступы текста в плашке итога: слева (там галочка), сверху; справа
const FINAL: (f32, f32, f32) = (40.0, 10.0, 18.0);

/// Где на экране буквы `a..b` раскладки.
fn rects(l: &IDWriteTextLayout, a: usize, b: usize) -> Vec<D2D_RECT_F> {
    let (a, n) = (a as u32, (b - a) as u32);
    let mut count = 0;
    unsafe {
        let _ = l.HitTestTextRange(a, n, 0.0, 0.0, None, &mut count);
        let mut m = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
        if l.HitTestTextRange(a, n, 0.0, 0.0, Some(&mut m), &mut count).is_err() {
            return Vec::new();
        }
        m.iter().map(|m| gfx::rect(m.left, m.top, m.left + m.width, m.top + m.height)).collect()
    }
}

/// Кусок реплики, готовый к показу. Место — от угла текста реплики.
struct Piece {
    b: Block,
    lay: Option<IDWriteTextLayout>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    /// с какой единицы UTF-16 начинается в тексте реплики
    start: usize,
    len: usize,
    /// подложки кода внутри строки и места ссылок — от начала раскладки
    chips: Vec<D2D_RECT_F>,
    links: Vec<(Vec<D2D_RECT_F>, String)>,
}

impl Piece {
    /// Где начинается сама раскладка текста.
    fn text(&self) -> (f32, f32) {
        if self.b.kind == Kind::Code {
            (self.x + CODE_PAD, self.y + CODE_TOP + 8.0)
        } else if self.b.kind == Kind::Final {
            (self.x + FINAL.0, self.y + FINAL.1)
        } else {
            (self.x, self.y)
        }
    }
}

struct Row {
    user: bool,
    text: String,
    files: Vec<String>,
    /// ждёт «Выполнить»
    ask: Option<Action>,
    /// ИИ ещё думает — с какого времени
    wait: Option<Instant>,
    /// вместо ответа — ошибка
    bad: bool,
    pieces: Vec<Piece>,
    tw: f32,
    th: f32,
    /// верх реплики, её размер
    y: f32,
    w: f32,
    h: f32,
    /// сколько секунд реплика на экране: появляется куском за куском
    age: f32,
}

impl Row {
    /// За сколько секунд реплика появляется целиком.
    fn life(&self) -> f32 {
        0.34 + 0.07 * (self.pieces.len().saturating_sub(1)).min(14) as f32
    }

    fn done(&self) -> bool {
        self.age >= self.life()
    }

    /// Проявление куска номер `n`, 0…1.
    fn come(&self, n: usize) -> f32 {
        motion::out(motion::span(self.age, 0.07 * n.min(14) as f32, 0.34))
    }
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
    day: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    left: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    tiny: IDWriteTextFormat,
    /// номер пункта — вплотную к тексту
    sign: IDWriteTextFormat,
    right: IDWriteTextFormat,
    text: IDWriteTextFormat,
    head: IDWriteTextFormat,
    code: IDWriteTextFormat,
}

struct Icons {
    send: ID2D1PathGeometry,
    file: ID2D1PathGeometry,
    plus: ID2D1PathGeometry,
    check: ID2D1PathGeometry,
    close: ID2D1PathGeometry,
    mic: ID2D1PathGeometry,
    drop: ID2D1PathGeometry,
    copy: ID2D1PathGeometry,
    again: ID2D1PathGeometry,
    down: ID2D1PathGeometry,
    list: ID2D1PathGeometry,
    ideas: Vec<ID2D1PathGeometry>,
}

/// Строка списка разговоров: день или сам разговор.
enum Line {
    Day(&'static str),
    Chat(usize),
}

pub struct ChatView {
    pub edit: Edit,
    /// текст длиннее строки — стоит над кнопками
    tall: bool,
    /// поле ввода на экране: высота, левый край текста — догоняют нужные
    comp: f32,
    ex: f32,
    /// разговор сменили — лента проявляется, 0…1
    swap: f32,
    /// где сейчас на экране строки списка и насколько видны; `moving` — ещё едут
    spots: HashMap<String, (f32, f32)>,
    moving: bool,
    search: Edit,
    /// новое название разговора; `naming` — какого
    name: Edit,
    naming: Option<String>,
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
    last_turn: u64,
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
    /// печатают в поиске по разговорам
    seek: bool,
    side: f32,
    side_goal: f32,
    /// список слева: строка и её верх
    lines: Vec<(Line, f32)>,
    lines_h: f32,
    /// подложка открытого разговора: где она и насколько видна
    mark: (f32, f32),
    /// что скопировали: реплика, кусок (код) и когда — на кнопке галочка
    copied: Option<(usize, Option<usize>, Instant)>,
    /// список разговоров спрятан, и насколько он уже уехал
    pub hidden: bool,
    fold: f32,
    /// ширина плашки с моделью
    chip_w: f32,
    /// кнопка «вниз»: насколько видна
    down: f32,
    /// цвет ссылок в раскладке; прозрачность — своя у каждого кадра
    ink: ID2D1SolidColorBrush,
    /// файлы держат над вкладкой
    pub over: bool,
    /// что Клоди знает о погоде и времени
    pub world: Input,
    buddy: RefCell<Character>,
    face: Character,
    /// хозяин последнего ответа: занят вопросом, пока ждём, а потом живёт рядом
    thinker: Character,
    /// чем он занят по этому вопросу и с какого времени
    deed: Deed,
    since: f64,
    /// чем занят после ответа и когда сменить занятие
    act: BuddyAct,
    act_to: f64,
    /// пока думает — крупнее, 0…1
    big: f32,
    /// карточки «с чего начать»
    picks: Picks,
    rnd: Rng,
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
        // строки ленты стоят просторнее обычного: длинный ответ легче читать
        let body = |size: f32, weight, step: f32| -> Result<IDWriteTextFormat> {
            let f = g.text_format(size, weight)?;
            unsafe {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
                f.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, step, step * 0.78)?;
            }
            Ok(f)
        };
        let (tx, rx) = channel();
        let mut face = Character::new(3);
        face.step(0.0, &Input::default());
        Ok(Self {
            edit: Edit::new(g, true, 13.0, EW, EDIT_MIN, (2.0, 13.0), "Спроси что угодно")?,
            tall: false,
            comp: EDIT_MIN,
            ex: EX,
            swap: 1.0,
            spots: HashMap::new(),
            moving: true,
            search: Edit::new(g, false, 12.5, SIDE, 34.0, (12.0, 0.0), "Поиск")?,
            name: Edit::new(g, false, 12.5, SIDE - 8.0, CHAT_H - 2.0, (10.0, 0.0), "Название")?,
            naming: None,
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
            last_turn: 0,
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
            seek: false,
            side: 0.0,
            side_goal: 0.0,
            lines: Vec::new(),
            lines_h: 0.0,
            mark: (0.0, 0.0),
            copied: None,
            hidden: false,
            fold: 0.0,
            chip_w: 0.0,
            down: 0.0,
            ink: unsafe { g.ctx.CreateSolidColorBrush(&g.srgb(1.0, 1.0, 1.0, 1.0), None)? },
            over: false,
            world: Input::default(),
            buddy: RefCell::new(Character::new(5)),
            face,
            thinker: Character::new(7),
            deed: chatlife::PLAIN,
            since: 0.0,
            act: BuddyAct::Stand,
            act_to: 0.0,
            big: 0.0,
            picks: chatlife::FIRST,
            rnd: Rng::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |d| d.as_nanos() as u64)),
            t: 0.0,
            enter: false,
            tx,
            rx,
            link: None,
            pics: HashMap::new(),
            dwrite: g.dwrite.clone(),
            f: Fonts {
                title: ui::one_line(g, 20.0, semi, mid)?,
                muted: ui::one_line(g, 12.5, norm, mid)?,
                small: ui::one_line(g, 11.0, norm, left)?,
                day: ui::one_line(g, 10.5, semi, left)?,
                btn: ui::one_line(g, 12.5, semi, mid)?,
                left: ui::one_line(g, 12.5, norm, left)?,
                bold: ui::one_line(g, 13.0, semi, left)?,
                tiny: ui::one_line(g, 10.5, norm, left)?,
                sign: ui::one_line(g, 13.0, norm, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                right: ui::one_line(g, 11.0, norm, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                text: body(13.5, norm, 20.0)?,
                head: body(15.5, semi, 23.0)?,
                code: unsafe {
                    let f = body(12.0, norm, 17.0)?;
                    f.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
                    f
                },
            },
            i: Icons {
                send: ui::geo(g, SEND)?,
                file: ui::geo(g, FILE)?,
                plus: ui::geo(g, PLUS)?,
                check: ui::geo(g, CHECK)?,
                close: ui::geo(g, CLOSE)?,
                mic: ui::geo(g, crate::voiceacts::MIC)?,
                drop: ui::geo(g, crate::DOWNLOAD)?,
                copy: ui::geo(g, COPY)?,
                again: ui::geo(g, AGAIN)?,
                down: ui::geo(g, DOWN)?,
                list: ui::geo(g, LIST)?,
                ideas: chatlife::TOPICS.iter().map(|t| ui::geo(g, t.icon)).collect::<Result<_>>()?,
            },
        })
    }

    pub fn attach_to(&mut self, hwnd: HWND, msg: u32) {
        self.link = Some(Link {
            hwnd,
            msg,
            worker: Worker::start(hwnd, msg),
        });
        self.fit_chip();
    }

    /// Настройки ИИ сменились.
    pub fn apply(&mut self, s: &Settings) {
        self.settings = s.clone();
        self.ready = ai::ready(s);
        self.sees = ai::vision(s);
        self.line = if self.ready {
            // «meta-llama/llama-4-scout» — хватит и последней части
            let m = ai::model(s);
            format!("{} · {}", ai::service(s), m.rsplit('/').next().unwrap_or(&m))
        } else {
            "ИИ не подключён".into()
        };
        self.fit_chip();
        let hidden = ai::flag(s, HIDDEN, false);
        if hidden != self.hidden {
            self.hidden = hidden;
            self.fold = hidden as u8 as f32;
        }
    }

    /// Левый край карточки с разговором.
    fn left(&self) -> f32 {
        MX * (1.0 - self.fold)
    }

    /// На сколько сдвинуты лента и поле: они всегда посередине карточки. Ширина у них прежняя — строки не прыгают.
    fn shift(&self) -> f32 {
        -MX / 2.0 * self.fold
    }

    pub fn toggle_list(&mut self) {
        self.renamed(true);
        self.hidden = !self.hidden;
        if self.hidden {
            self.leave_search();
        }
    }

    fn fit_chip(&mut self) {
        let wide: Vec<u16> = self.line.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if let Ok(l) = self.dwrite.CreateTextLayout(&wide, &self.f.small, 1e4, 24.0) {
                let _ = l.GetMetrics(&mut m);
            }
        }
        self.chip_w = (m.width.ceil() + 34.0).min(260.0);
    }

    /// Ширина короткой подписи.
    fn wide(&self, s: &str) -> f32 {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if let Ok(l) = self.dwrite.CreateTextLayout(&wide, &self.f.left, 1e4, 24.0) {
                let _ = l.GetMetrics(&mut m);
            }
        }
        m.width.ceil()
    }

    /// Вкладку показали.
    pub fn shown(&mut self) {
        if self.welcome() && self.act_to == 0.0 {
            self.act_to = 0.1;
            self.deal();
        }
        self.renamed(false);
        self.leave_search();
        self.edit.focus(true);
        (self.comp, self.ex) = (self.composer_to(), self.ex_to());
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

    /// Кусок текста, разложенный по строкам шириной не больше `max`.
    fn piece(&self, b: Block, x: f32, max: f32) -> Piece {
        let f = match b.kind {
            Kind::Head | Kind::Final => &self.f.head,
            Kind::Code => &self.f.code,
            _ => &self.f.text,
        };
        let wide: Vec<u16> = b.text.encode_utf16().collect();
        let (mut chips, mut links) = (Vec::new(), Vec::new());
        let mut m = DWRITE_TEXT_METRICS::default();
        let room = match b.kind {
            Kind::Code => max - 2.0 * CODE_PAD,
            Kind::Final => max - FINAL.0 - FINAL.2,
            _ => max,
        };
        let lay = unsafe { self.dwrite.CreateTextLayout(&wide, f, room, 1e6) }.ok();
        if let Some(l) = &lay {
            unsafe {
                for s in &b.spans {
                    let r = DWRITE_TEXT_RANGE {
                        startPosition: s.a as u32,
                        length: (s.b - s.a) as u32,
                    };
                    let _ = match &s.mark {
                        Mark::Bold => l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, r),
                        Mark::Italic => l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r),
                        Mark::Strike => l.SetStrikethrough(true, r),
                        Mark::Code => l.SetFontFamilyName(MONO, r).and_then(|_| l.SetFontSize(12.5, r)),
                        Mark::Link(_) => l.SetUnderline(true, r).and_then(|_| l.SetDrawingEffect(&self.ink, r)),
                    };
                }
                if b.kind == Kind::Code {
                    let all = DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    };
                    let _ = l.SetFontFamilyName(MONO, all);
                }
                let _ = l.GetMetrics(&mut m);
            }
            for s in &b.spans {
                match &s.mark {
                    Mark::Code => chips.extend(rects(l, s.a, s.b)),
                    Mark::Link(u) => links.push((rects(l, s.a, s.b), u.clone())),
                    _ => {}
                }
            }
        }
        let (w, h) = match b.kind {
            Kind::Code => (max, m.height.ceil() + CODE_TOP + 18.0),
            Kind::Rule => (max, 1.0),
            Kind::Final => (m.width.ceil() + FINAL.0 + FINAL.2, m.height.ceil() + 2.0 * FINAL.1),
            _ => (m.widthIncludingTrailingWhitespace.min(max).ceil(), m.height.ceil()),
        };
        Piece {
            len: wide.len(),
            b,
            lay,
            x,
            y: 0.0,
            w,
            h,
            start: 0,
            chips,
            links,
        }
    }

    fn row(&self, user: bool, text: String, files: Vec<String>) -> Row {
        let bad = !user && chatdata::service_error(&text);
        let blocks = if user || bad { vec![Block::plain(&text)] } else { chatmd::parse(&text) };
        let mut r = Row {
            user,
            text,
            files,
            ask: None,
            wait: None,
            bad,
            pieces: Vec::new(),
            tw: 0.0,
            th: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            age: 0.0,
        };
        self.lay_out(&mut r, blocks);
        for p in r.files.iter().filter(|p| chatdata::is_image(p)) {
            if !self.pics.contains_key(p)
                && let Some(l) = &self.link
            {
                l.worker.load(p.clone(), PathBuf::from(p), 720, 480, false);
            }
        }
        r
    }

    /// Куски реплики — сверху вниз.
    fn lay_out(&self, r: &mut Row, blocks: Vec<Block>) {
        let max = if r.user {
            ASK_W
        } else if r.bad || r.ask.is_some() {
            SAY_W - 2.0 * BOX
        } else {
            SAY_W
        };
        let (mut y, mut start) = (0.0, 0);
        let mut last: Option<Kind> = None;
        for b in blocks {
            let x = match b.kind {
                Kind::Item => 20.0 + b.level as f32 * 18.0,
                Kind::Quote => 14.0,
                Kind::Done | Kind::Fail => 26.0,
                _ => 0.0,
            };
            let kind = b.kind;
            let mut p = self.piece(b, x, max - x);
            y += match (last, kind) {
                (None, _) => 0.0,
                (Some(Kind::Item), Kind::Item) => 4.0,
                (Some(Kind::Quote), Kind::Quote) => 0.0,
                (Some(Kind::Done | Kind::Fail), Kind::Done | Kind::Fail) => 6.0,
                (Some(Kind::Head), _) => 5.0,
                (_, Kind::Head) => 14.0,
                (_, Kind::Rule) | (Some(Kind::Rule), _) => 12.0,
                _ => 9.0,
            };
            (p.y, p.start) = (y, start);
            y += p.h;
            start += p.len + 1;
            r.tw = r.tw.max(x + p.w);
            last = Some(kind);
            r.pieces.push(p);
        }
        r.th = y;
    }

    fn push(&mut self, r: Row) {
        self.rows.push(r);
        self.relayout();
        self.follow();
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
            if x + w > ASK_W {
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
            let (w, h) = if r.user {
                let pics = self.pics_of(r);
                let ph = pics.iter().map(|p| p.3).fold(0.0, f32::max);
                let pw = pics.last().map_or(0.0, |p| p.1 + p.2);
                let th = if r.text.is_empty() { 0.0 } else { r.th };
                let gap = if ph > 0.0 && th > 0.0 { 6.0 } else { 0.0 };
                (r.tw.max(pw) + 2.0 * BUBBLE_X, ph + gap + th + 2.0 * BUBBLE_Y)
            } else if r.wait.is_some() {
                (SAY_W, WAIT_H)
            } else if r.ask.is_some() {
                (SAY_W, BOX + 24.0 + r.th + 12.0 + 30.0 + BOX)
            } else if r.bad {
                let btn = if self.can_retry(i) { 10.0 + 30.0 } else { 0.0 };
                (SAY_W, r.th + btn + 2.0 * BOX)
            } else {
                (SAY_W, r.th + TOOLS)
            };
            // под кнопками ответа и так просторно
            let gap = if !r.user && r.ask.is_none() && !r.bad { 6.0 } else { NEXT };
            let r = &mut self.rows[i];
            (r.y, r.w, r.h) = (y, w, h);
            y += h + gap;
        }
        self.goal = self.goal.min(self.max_scroll());
    }

    /// Лента: верх и высота видимой части.
    fn view(&self) -> (f32, f32) {
        (HEAD, H - EDGE - self.composer_h() - 6.0 - HEAD)
    }

    fn max_scroll(&self) -> f32 {
        let all = self.rows.last().map_or(0.0, |r| r.y + r.h);
        (all - (self.view().1 - 2.0 * PAD)).max(0.0)
    }

    /// Куда листать, когда появилось новое: в конец, но так, чтобы начало длинного ответа осталось на виду вместе с вопросом.
    fn follow(&mut self) {
        let top = self.rows.iter().rfind(|r| r.user).map_or(0.0, |r| r.y);
        self.goal = self.max_scroll().min(top);
    }

    /// Левый верхний угол реплики в координатах вкладки.
    fn bubble(&self, r: &Row) -> (f32, f32) {
        let x = if r.user { ASK_R - r.w } else { SAY_X };
        (x, HEAD + PAD + r.y - self.scroll)
    }

    /// Где внутри реплики начинается текст.
    fn text_at(&self, r: &Row) -> (f32, f32) {
        if r.user {
            let ph = self.pics_of(r).iter().map(|p| p.3).fold(0.0, f32::max);
            return (BUBBLE_X, BUBBLE_Y + if ph > 0.0 { ph + 6.0 } else { 0.0 });
        }
        match () {
            _ if r.ask.is_some() => (BOX, BOX + 24.0),
            _ if r.bad => (BOX, BOX),
            _ => (0.0, 0.0),
        }
    }

    /// Точка вкладки → место от начала текста реплики.
    fn inside(&self, r: &Row, x: f32, y: f32) -> (f32, f32) {
        let ((bx, by), (tx, ty)) = (self.bubble(r), self.text_at(r));
        (x - bx - tx, y - by - ty)
    }

    /// Какая буква реплики под точкой.
    fn at(&self, i: usize, x: f32, y: f32) -> usize {
        let r = &self.rows[i];
        let (x, y) = self.inside(r, x - self.shift(), y);
        // между кусками — ближайший сверху
        let Some(p) = r.pieces.iter().rfind(|p| p.y <= y).or(r.pieces.first()) else {
            return 0;
        };
        let Some(l) = &p.lay else { return p.start };
        let (tx, ty) = p.text();
        let (mut trail, mut inside) = (Default::default(), Default::default());
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = l.HitTestPoint(x - tx, y - ty, &mut trail, &mut inside, &mut m);
        }
        p.start + (m.textPosition + if trail.as_bool() { m.length } else { 0 }) as usize
    }

    /// Текст реплики, как он виден: место буквы в нём — то же, что в выделении.
    fn seen(r: &Row) -> Vec<u16> {
        let mut out = Vec::new();
        for p in &r.pieces {
            out.resize(p.start, b'\n' as u16);
            out.extend(p.b.text.encode_utf16());
        }
        out
    }

    fn selected(&self) -> Option<String> {
        let (i, a, b) = self.sel?;
        let wide = Self::seen(self.rows.get(i)?);
        let (a, b) = (a.min(b), a.max(b).min(wide.len()));
        (a < b).then(|| String::from_utf16_lossy(&wide[a..b]))
    }

    /// Реплика целиком — без значков разметки.
    fn whole(r: &Row) -> String {
        if r.user { r.text.clone() } else { chatmd::plain(&r.text) }
    }

    // ---------- разговор ----------

    /// Спросить ИИ. Пока он отвечает, вопрос ложится в поле ввода.
    pub fn ask(&mut self, text: &str, files: Vec<String>) {
        if self.busy {
            if self.edit.text().trim().is_empty() {
                self.edit.set_text(text);
                self.fit_edit();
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
        i + 1 == self.rows.len() && !self.busy && r.bad && self.rows.iter().any(|r| r.user)
    }

    fn retry(&mut self) {
        if self.busy || !self.rows.iter().any(|r| r.user) {
            return;
        }
        while self.rows.last().is_some_and(|r| !r.user) {
            self.rows.pop();
        }
        self.sel = None;
        self.dispatch();
    }

    /// Последний ответ можно попросить заново — если по нему остров ничего не сделал: иначе напоминание поставилось бы дважды.
    fn can_again(&self, i: usize) -> bool {
        let r = &self.rows[i];
        let Some(q) = self.rows.iter().rposition(|r| r.user) else { return false };
        // ответ бывает из нескольких строк: сделанное и то, что ждало подтверждения
        let acted = |r: &Row| r.ask.is_some() || r.pieces.iter().any(|p| matches!(p.b.kind, Kind::Done | Kind::Fail));
        i + 1 == self.rows.len() && !self.busy && !r.user && !r.bad && !self.rows[q..].iter().any(acted)
    }

    /// Не ждать ответа.
    fn stop(&mut self) {
        if !self.busy {
            return;
        }
        self.busy = false;
        self.next_turn();
        self.rows.retain(|r| r.wait.is_none());
        let r = self.row(false, chatdata::STOPPED.into(), vec![]);
        self.push(r);
        self.save();
    }

    /// Новый номер вопроса. Номера не повторяются: вернувшись в разговор, берём его прежний номер.
    fn next_turn(&mut self) {
        self.last_turn += 1;
        self.turn = self.last_turn;
    }

    /// Разговор из ленты — сервису; в ленте появляется «думает».
    fn dispatch(&mut self) {
        self.busy = true;
        self.ponder();
        self.next_turn();
        let list = chatdata::wire(&self.msgs());
        let mut wait = self.row(false, String::new(), vec![]);
        wait.wait = Some(Instant::now());
        self.push(wait);
        let (s, turn) = (self.settings.clone(), self.turn);
        self.spawn(move |say| {
            let r = ai::ask(&s, &list, &|a, b| say(News::Limit(a, b)));
            say(News::Answer(turn, r));
        });
    }

    /// Клоди берётся за вопрос: занятие — по его теме.
    fn ponder(&mut self) {
        let q = self.rows.iter().rfind(|r| r.user);
        let pic = q.is_some_and(|r| r.files.iter().any(|f| chatdata::is_image(f)));
        self.deed = chatlife::about(q.map_or("", |r| &r.text), pic);
        self.since = self.t;
    }

    /// Чем Клоди отзовётся на пришедший ответ.
    fn react(&mut self, text: &str, failed: bool, asks: bool) {
        let end = text.trim_end().trim_end_matches(['*', '_', ')', '»']);
        self.act = match () {
            _ if failed => BuddyAct::Sit,
            // ИИ спросил сам или ждёт «Выполнить» — машет: твой ход
            _ if asks || end.ends_with('?') => BuddyAct::Wave,
            _ => BuddyAct::Hop,
        };
        self.act_to = self.t + if failed { 6.0 } else { 2.0 };
        if !failed {
            self.thinker.cheer();
        }
    }

    /// Реплика, у которой сидит живой Клоди: первая из последних ответов подряд.
    fn host(&self) -> Option<usize> {
        self.rows.last().filter(|r| !r.user)?;
        Some(self.rows.iter().rposition(|r| r.user).map_or(0, |i| i + 1))
    }

    pub fn is_now(&self, turn: u64) -> bool {
        self.busy && self.turn == turn
    }

    /// Ответ пришёл: `text` — уже с отчётами о сделанном, `ask` — что ждёт подтверждения.
    pub fn answered(&mut self, text: String, ask: Vec<Action>) {
        self.busy = false;
        self.rows.retain(|r| r.wait.is_none());
        let first = self.rows.iter().filter(|r| r.user).count() == 1;
        let question = self.rows.iter().find(|r| r.user).map(|r| r.text.clone()).unwrap_or_default();
        let failed = chatdata::service_error(&text);
        // ИИ прислал одни команды: кнопка «Выполнить» скажет всё сама
        let bare = text.trim().is_empty() && !ask.is_empty();
        self.react(&text, failed, !ask.is_empty());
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
            let mut r = self.row(false, String::new(), vec![]);
            r.ask = Some(a.clone());
            r.text = format!("Нужно подтверждение: {}", a.label());
            self.lay_out(&mut r, vec![Block::plain(&a.label())]);
            self.push(r);
        }
    }

    pub fn titled(&mut self, id: &str, title: String) {
        if self.session.id == id && !self.rows.is_empty() {
            (self.session.title, self.session.ai_title) = (title, true);
            self.save();
            return;
        }
        // уже открыли другой разговор — название всё равно пригодится в списке
        self.history.sync();
        if let Some(mut s) = self.history.chats.iter().find(|c| c.id == id).cloned() {
            (s.title, s.ai_title) = (title, true);
            self.history.save(&s);
            self.find();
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
            .filter(|r| r.wait.is_none())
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

    /// Сохранить, если есть новое: разговор, который только открывали посмотреть, вверх списка не поднимается.
    fn keep(&mut self) {
        if self.msgs() != self.session.msgs {
            self.save();
        }
    }

    fn reset(&mut self, s: Session) {
        if self.busy {
            self.away.push((self.turn, self.session.id.clone()));
        }
        self.busy = false;
        self.next_turn();
        self.sel = None;
        self.rows.clear();
        for m in s.msgs.clone() {
            let mut r = self.row(m.user, m.text, m.files);
            r.age = r.life();
            self.rows.push(r);
        }
        // вернулись, а ответ ещё идёт: снова ждём его, иначе он встал бы под следующим вопросом
        if let Some(i) = self.away.iter().position(|a| a.1 == s.id) {
            self.turn = self.away.remove(i).0;
            self.busy = true;
            self.ponder();
            let mut wait = self.row(false, String::new(), vec![]);
            wait.wait = Some(Instant::now());
            self.rows.push(wait);
        }
        self.session = s;
        self.act_to = 0.0;
        self.deal();
        self.swap = 0.0;
        self.copied = None;
        self.find();
        self.relayout();
        self.goal = self.max_scroll();
        self.scroll = self.goal;
    }

    pub fn open(&mut self, s: Session) {
        // уже открыт: перезагрузка оборвала бы ответ ИИ и «Выполнить / Отмена»
        if s.id == self.session.id && !self.rows.is_empty() {
            return;
        }
        self.keep();
        self.reset(s);
    }

    /// Новые карточки «с чего начать»; на снимках они всегда одни и те же.
    fn deal(&mut self) {
        if !cfg!(test) {
            self.picks = chatlife::shuffle(&self.picks, &mut self.rnd);
        }
    }

    fn new_chat(&mut self) {
        self.keep();
        self.reset(Session::new());
        self.leave_search();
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
        self.fit_edit();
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
            self.fit_edit();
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

    /// Высота поля по тексту. Одна строка стоит между кнопками, длинный текст — над ними во всю ширину.
    fn fit_edit(&mut self) {
        // решаем всегда по узкому полю, иначе вид прыгал бы туда-сюда
        self.edit.set_width(EW);
        self.edit.fit(EDIT_MIN, EDIT_MAX);
        self.tall = self.edit.height() > EDIT_MIN + 1.0;
        if self.tall {
            self.edit.set_width(TALL_W);
            self.edit.fit(EDIT_MIN, EDIT_MAX);
        }
    }

    /// Левый верхний угол поля на вкладке.
    fn edit_at(&self) -> (f32, f32) {
        // верх держится за верх рамки: пока она растёт, текст едет вместе с ней
        (self.ex, H - EDGE - self.comp + self.above())
    }

    /// Высота подсказки и вложений над текстом.
    fn above(&self) -> f32 {
        let hint = if self.hint().is_some() { 22.0 } else { 0.0 };
        let strip = if self.files.is_empty() { 0.0 } else { CARD + 8.0 };
        hint + strip
    }

    /// Высота рамки ввода на экране.
    fn composer_h(&self) -> f32 {
        self.comp
    }

    /// Какой ей надо быть.
    fn composer_to(&self) -> f32 {
        let edit = match self.rec {
            Rec::Off => self.edit.height() + if self.tall { TALL_ROW } else { 0.0 },
            _ => EDIT_MIN,
        };
        edit + self.above()
    }

    fn ex_to(&self) -> f32 {
        // к левому краю текст идёт, когда рамка уже почти выросла: раньше там ещё стоит «+»
        if self.tall && self.composer_to() - self.comp < 20.0 { TALL_X } else { EX }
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

    /// Приветствие: верх Клоди и верх карточек под ним.
    fn welcome_y(&self) -> (f32, f32) {
        let low = if self.ready { 2.0 * IDEA.1 + 8.0 } else { 36.0 };
        let h = 54.0 + 14.0 + 28.0 + 22.0 + 20.0 + low;
        let top = ((H - EDGE - self.composer_h() - h) / 2.0).max(8.0);
        (top, top + h - low)
    }

    /// Карточка-подсказка: левый верхний угол.
    fn idea_at(i: usize, top: f32) -> (f32, f32) {
        let l = MX + MW / 2.0 - IDEA.0 - 4.0;
        (l + (i % 2) as f32 * (IDEA.0 + 8.0), top + (i / 2) as f32 * (IDEA.1 + 8.0))
    }

    fn list_h(&self) -> f32 {
        H - LIST_Y - if self.history.chats.is_empty() { 0.0 } else { FOOT }
    }

    fn side_max(&self) -> f32 {
        (self.lines_h - self.list_h()).max(0.0)
    }

    /// Список слева: что подходит под поиск, по дням.
    fn find(&mut self) {
        let q = self.search.text().trim().to_lowercase();
        let today = crate::caldata::now().0.div_euclid(86_400);
        self.lines.clear();
        let mut y = 0.0;
        let mut day = "";
        let all = || self.history.chats.iter().enumerate();
        for (i, c) in all().filter(|c| c.1.pinned).chain(all().filter(|c| !c.1.pinned)) {
            if !q.is_empty() && !c.matches(&q) {
                continue;
            }
            let d = match today - c.updated.0.div_euclid(86_400) {
                _ if c.pinned => "Закреплённые",
                ..=0 => "Сегодня",
                1 => "Вчера",
                2..=7 => "На этой неделе",
                8..=31 => "В этом месяце",
                _ => "Раньше",
            };
            if d != day {
                day = d;
                self.lines.push((Line::Day(d), y));
                y += DAY_H;
            }
            self.lines.push((Line::Chat(i), y));
            y += CHAT_H;
        }
        self.lines_h = y;
        self.moving = true;
        self.side_goal = self.side_goal.min(self.side_max());
    }

    /// Верх открытого разговора в списке.
    fn mark_to(&self) -> Option<f32> {
        let now = |l: &Line| matches!(l, Line::Chat(i) if self.history.chats.get(*i).is_some_and(|c| c.id == self.session.id));
        self.lines.iter().find(|l| now(&l.0)).map(|l| l.1).filter(|_| !self.welcome())
    }

    fn enter_search(&mut self) {
        self.hidden = false;
        self.seek = true;
        self.edit.focus(false);
        self.search.focus(true);
    }

    fn leave_search(&mut self) {
        if std::mem::take(&mut self.seek) {
            self.search.focus(false);
            self.edit.focus(true);
            if !self.search.buf.is_empty() {
                self.search.wipe();
                self.find();
            }
        }
    }

    // ---------- правка разговора из списка ----------

    fn is_named(&self, i: usize) -> bool {
        self.naming.is_some() && self.history.chats.get(i).map(|c| &c.id) == self.naming.as_ref()
    }

    /// Поправить разговор в истории (и открытый, если это он). Время не трогаем: место в списке прежнее.
    fn retouch(&mut self, id: &str, f: impl Fn(&mut Session)) {
        self.history.sync();
        if self.session.id == id {
            f(&mut self.session);
        }
        if let Some(mut s) = self.history.chats.iter().find(|c| c.id == id).cloned() {
            f(&mut s);
            self.history.save(&s);
        }
        self.find();
    }

    fn rename(&mut self, id: String, title: &str) {
        self.leave_search();
        self.name.set_text(title);
        self.name.buf.select_all();
        self.edit.focus(false);
        self.name.focus(true);
        self.naming = Some(id);
    }

    /// Закончить с названием: `keep` — сохранить набранное.
    fn renamed(&mut self, keep: bool) {
        let Some(id) = self.naming.take() else { return };
        self.name.focus(false);
        self.edit.focus(true);
        let t = self.name.text().trim().to_string();
        if keep && !t.is_empty() {
            self.retouch(&id, |s| (s.title, s.ai_title) = (t.clone(), true));
        }
    }

    /// Правая кнопка по разговору в списке.
    fn chat_menu(&mut self, i: usize, hwnd: HWND) -> Act {
        self.renamed(true);
        let Some((id, title, pinned)) = self.history.chats.get(i).map(|c| (c.id.clone(), c.title.clone(), c.pinned)) else {
            return Act::None;
        };
        let no = Default::default();
        let items = [
            (1, if pinned { "Открепить" } else { "Закрепить" }.to_string(), no),
            (2, "Переименовать".into(), no),
            (3, "Копировать разговор".into(), no),
            (4, "Удалить".into(), no),
        ];
        match crate::menu::popup(hwnd, &items) {
            1 => self.retouch(&id, |s| s.pinned = !pinned),
            2 => self.rename(id, &title),
            3 => {
                if let Some(c) = self.history.chats.iter().find(|c| c.id == id)
                    && clip::copy_text(hwnd, &chatdata::transcript(&c.msgs))
                {
                    return Act::Copied;
                }
            }
            4 => {
                if let Some(i) = self.history.chats.iter().position(|c| c.id == id) {
                    return self.delete(i);
                }
            }
            _ => {}
        }
        Act::None
    }

    // ---------- мышь ----------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(0.0..CONTENT_W).contains(&x) || !(0.0..H).contains(&y) {
            return None;
        }
        if !self.hidden && x < SIDE {
            return Some(self.side_hit(x, y));
        }
        if x < self.left() {
            return Some(Hit::Pane);
        }
        let ch = self.composer_h();
        if y < H - EDGE - ch {
            return Some(self.pane_hit(x, y));
        }
        let x = x - self.shift();
        if y >= H - EDGE || !(CX..CX + CW).contains(&x) {
            return Some(Hit::Pane);
        }
        let low = y >= H - EDGE - EDIT_MIN;
        let (first, last) = ((CX..CX + 42.0).contains(&x), x >= CX + CW - 42.0);
        if self.rec != Rec::Off {
            return Some(match () {
                _ if low && first => Hit::RecCancel,
                _ if low && last => Hit::RecDone,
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
        Some(match () {
            _ if low && first => Hit::Add,
            _ if low && last => Hit::Send,
            _ if low && x >= CX + CW - 78.0 => Hit::Mic,
            _ => Hit::Input,
        })
    }

    fn cards_y(&self) -> f32 {
        H - EDGE - self.composer_h() + 8.0 + if self.hint().is_some() { 22.0 } else { 0.0 }
    }

    fn side_hit(&self, x: f32, y: f32) -> Hit {
        if y < NEW_H {
            if x >= SIDE - NEW_H {
                return Hit::Fold;
            }
            return if x < SIDE - NEW_H - 6.0 { Hit::New } else { Hit::Pane };
        }
        if (SEEK_Y..SEEK_Y + 34.0).contains(&y) {
            return Hit::Search;
        }
        if y >= H - FOOT && !self.history.chats.is_empty() {
            return Hit::Clear;
        }
        if y < LIST_Y || y >= LIST_Y + self.list_h() {
            return Hit::Pane;
        }
        let y = y - LIST_Y + self.side;
        match self.lines.iter().rfind(|l| l.1 <= y) {
            Some((Line::Chat(i), t)) if y < t + CHAT_H => {
                if self.is_named(*i) {
                    return Hit::Name;
                }
                if x >= SIDE - 30.0 { Hit::ChatX(*i) } else { Hit::Chat(*i) }
            }
            _ => Hit::Pane,
        }
    }

    fn pane_hit(&self, x: f32, y: f32) -> Hit {
        if y < HEAD && x >= CONTENT_W - 14.0 - self.chip_w && x < CONTENT_W - 14.0 && (9.0..33.0).contains(&y) {
            return Hit::Model;
        }
        if self.hidden && y < HEAD {
            let d = x - self.left() - 8.0;
            return match () {
                _ if (0.0..30.0).contains(&d) => Hit::Fold,
                _ if (32.0..62.0).contains(&d) => Hit::New,
                _ => Hit::Pane,
            };
        }
        let x = x - self.shift();
        if self.welcome() {
            let (t, low) = self.welcome_y();
            let dx = (x - MX - MW / 2.0).abs();
            if (t..t + 54.0).contains(&y) && dx < 39.0 {
                return Hit::Buddy;
            }
            if !self.ready {
                return if (low..low + 34.0).contains(&y) && dx < 80.0 {
                    Hit::Connect
                } else {
                    Hit::Pane
                };
            }
            let on = (0..self.picks.len()).find(|&i| {
                let (l, t) = Self::idea_at(i, low);
                (l..l + IDEA.0).contains(&x) && (t..t + IDEA.1).contains(&y)
            });
            return on.map_or(Hit::Pane, Hit::Idea);
        }
        let (vt, vh) = self.view();
        if !(vt..vt + vh).contains(&y) {
            return Hit::Pane;
        }
        if self.down > 0.5 && (x - MX - MW / 2.0).hypot(y - (vt + vh - 22.0)) < 16.0 {
            return Hit::Down;
        }
        for (i, r) in self.rows.iter().enumerate() {
            let (bx, by) = self.bubble(r);
            if r.wait.is_some() || !(bx..bx + r.w).contains(&x) || !(by..by + r.h).contains(&y) {
                continue;
            }
            let foot = by + r.h - BOX - 30.0;
            if r.ask.is_some() && y >= foot {
                return match x - bx - BOX {
                    d if (0.0..100.0).contains(&d) => Hit::Run(i),
                    d if (108.0..188.0).contains(&d) => Hit::Skip(i),
                    _ => Hit::Pane,
                };
            }
            if self.can_retry(i) && y >= foot {
                let on = (0.0..RETRY_W).contains(&(x - bx - BOX));
                return if on { Hit::Retry } else { Hit::Pane };
            }
            if r.user || r.bad || r.ask.is_some() {
                return if y >= by + self.text_at(r).1 - 2.0 { Hit::Text(i) } else { Hit::Pane };
            }
            if y >= by + r.th {
                return match x - bx + 6.0 {
                    d if d < 28.0 => Hit::Copy(i),
                    d if d < 56.0 && self.can_again(i) => Hit::Again,
                    _ => Hit::Row(i),
                };
            }
            let (ix, iy) = self.inside(r, x, y);
            for (n, p) in r.pieces.iter().enumerate() {
                if iy < p.y || iy >= p.y + p.h {
                    continue;
                }
                if p.b.kind == Kind::Code && iy < p.y + CODE_TOP {
                    return if ix >= p.x + p.w - 96.0 { Hit::Code(i, n) } else { Hit::Row(i) };
                }
                let (tx, ty) = p.text();
                let on = |r: &D2D_RECT_F| (r.left..r.right).contains(&(ix - tx)) && (r.top..r.bottom).contains(&(iy - ty));
                if let Some(l) = p.links.iter().position(|l| l.0.iter().any(on)) {
                    return Hit::Link(i, n, l);
                }
            }
            return Hit::Text(i);
        }
        Hit::Pane
    }

    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::New => "Новый разговор (Ctrl+N)",
            Hit::Fold if self.hidden => "Показать разговоры (Ctrl+B)",
            Hit::Fold => "Скрыть разговоры (Ctrl+B)",
            Hit::Model if self.ready => "Сменить сервис или модель",
            Hit::Model => "Открыть настройки ИИ",
            Hit::Copy(_) => "Копировать ответ",
            Hit::Again => "Ответить заново",
            Hit::Down => "В конец разговора",
            Hit::Link(i, n, l) => {
                let link = self.rows.get(i).and_then(|r| r.pieces.get(n)).and_then(|p| p.links.get(l));
                return link.map(|l| l.1.clone()).unwrap_or_default();
            }
            Hit::Chat(i) => {
                return self.history.chats.get(i).map(|c| format!("{} · {}", c.title, c.when())).unwrap_or_default();
            }
            Hit::Add => "Прикрепить файл или картинку (или перетащи сюда, или Ctrl+V)",
            Hit::Mic => "Надиктовать голосом",
            Hit::Send if self.busy => "Остановить",
            Hit::Send => "Отправить (Enter) · Shift+Enter — новая строка",
            Hit::RecCancel => "Отменить запись (Esc)",
            Hit::RecDone if self.recording() => "Готово — вставить текст",
            Hit::Connect => "Открыть настройки ИИ — Groq бесплатный",
            Hit::ChatX(_) => "Удалить этот разговор",
            Hit::FileX(_) => "Убрать",
            Hit::File(i) => return self.files.get(i).map(|f| chatdata::name_of(f).to_string()).unwrap_or_default(),
            _ => "",
        }
        .into()
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool) -> Act {
        if !matches!(h, Hit::Search | Hit::Chat(_) | Hit::ChatX(_)) {
            self.leave_search();
        }
        if h != Hit::Name && self.naming.is_some() {
            // название сохранилось, список мог перестроиться — этот щелчок только заканчивает правку
            self.renamed(true);
            if matches!(h, Hit::Chat(_) | Hit::ChatX(_)) {
                return Act::None;
            }
        }
        if h != Hit::Clear {
            self.sure = false;
        }
        if !matches!(h, Hit::Text(_)) {
            self.sel = None;
        }
        match h {
            Hit::Pane | Hit::File(_) | Hit::Row(_) => {}
            Hit::Model => return Act::Settings,
            Hit::Fold => self.toggle_list(),
            Hit::Down => self.goal = self.max_scroll(),
            Hit::Copy(i) => {
                if let Some(t) = self.rows.get(i).map(Self::whole) {
                    self.copy(&t, i, None);
                }
            }
            Hit::Code(i, n) => {
                if let Some(t) = self.rows.get(i).and_then(|r| r.pieces.get(n)).map(|p| p.b.text.clone()) {
                    self.copy(&t, i, Some(n));
                }
            }
            Hit::Link(i, n, l) => {
                let link = self.rows.get(i).and_then(|r| r.pieces.get(n)).and_then(|p| p.links.get(l));
                return link.map_or(Act::None, |l| Act::Open(l.1.clone()));
            }
            Hit::Add => return Act::Attach,
            Hit::Mic => return Act::Mic,
            Hit::RecDone if self.recording() => return Act::Mic,
            Hit::RecDone => {}
            Hit::RecCancel => return Act::MicCancel,
            Hit::Send if self.busy => self.stop(),
            Hit::Send => self.send(),
            Hit::Input => {
                let (ex, ey) = self.edit_at();
                self.edit.down(x - self.shift() - ex, y - ey, shift);
            }
            Hit::FileX(i) => {
                if i < self.files.len() {
                    self.files.remove(i);
                }
                self.relayout();
            }
            Hit::Buddy => self.buddy.borrow_mut().poke(),
            Hit::Connect => return Act::Settings,
            Hit::Chat(i) => {
                self.leave_search();
                if let Some(c) = self.history.chats.get(i).cloned() {
                    self.open(c);
                }
            }
            Hit::ChatX(i) => return self.delete(i),
            Hit::Name => self.name.down(x, y - self.name_y(), shift),
            Hit::Idea(i) => self.ask(chatlife::ask(self.picks[i.min(3)]), vec![]),
            Hit::Text(i) => {
                let p = self.at(i, x, y);
                let double = self.click.0 == i && self.click.1.elapsed().as_millis() < unsafe { GetDoubleClickTime() } as u128;
                self.click = (i, Instant::now());
                let word = double && self.sel.is_some_and(|(j, a, b)| j == i && a == b);
                self.selecting = !word;
                self.sel = Some(match self.sel {
                    _ if word => {
                        let wide = Self::seen(&self.rows[i]);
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
            Hit::Retry | Hit::Again => self.retry(),
            Hit::Skip(i) => {
                if let Some(a) = self.rows.get(i).and_then(|r| r.ask.clone()) {
                    self.resolved(i, format!("Отменено: {}", a.label()));
                }
            }
            Hit::Search => {
                self.enter_search();
                self.search.down(x, y - SEEK_Y, shift);
            }
            Hit::New => self.new_chat(),
            Hit::Clear if !std::mem::replace(&mut self.sure, true) => {}
            Hit::Clear => {
                self.history.clear();
                self.sure = false;
                self.reset(Session::new());
                self.find();
            }
        }
        Act::None
    }

    fn copy(&mut self, text: &str, i: usize, n: Option<usize>) {
        let Some(hwnd) = self.link.as_ref().map(|l| l.hwnd) else { return };
        if clip::copy_text(hwnd, text) {
            self.copied = Some((i, n, Instant::now()));
        }
    }

    pub fn dragging(&self) -> bool {
        self.selecting || self.edit.dragging() || self.search.dragging() || self.name.dragging()
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        if self.seek {
            return self.search.drag(x, y - SEEK_Y);
        }
        if self.naming.is_some() {
            return self.name.drag(x, y - self.name_y());
        }
        if self.selecting
            && let Some((i, a, b)) = self.sel
        {
            let p = self.at(i, x, y);
            self.sel = Some((i, a, p));
            return p != b;
        }
        let (ex, ey) = self.edit_at();
        self.edit.drag(x - self.shift() - ex, y - ey)
    }

    pub fn up(&mut self) {
        self.selecting = false;
        self.edit.up();
        self.search.up();
        self.name.up();
    }

    /// Верх поля с названием на вкладке.
    fn name_y(&self) -> f32 {
        let y = self
            .lines
            .iter()
            .find(|l| matches!(l.0, Line::Chat(i) if self.is_named(i)))
            .map_or(0.0, |l| l.1);
        LIST_Y + y - self.side
    }

    /// Правая кнопка: меню поля или «Копировать» у сообщения.
    pub fn menu(&mut self, h: Hit, hwnd: HWND) -> Act {
        match h {
            Hit::Chat(i) | Hit::ChatX(i) => return self.chat_menu(i, hwnd),
            Hit::Name => self.name.menu(hwnd),
            Hit::Input => {
                self.edit.menu(hwnd);
                self.fit_edit();
                self.relayout();
            }
            Hit::Search => {
                self.search.menu(hwnd);
                self.find();
            }
            Hit::Text(i) | Hit::Row(i) | Hit::Link(i, ..) => {
                let part = self.sel.filter(|s| s.0 == i).and_then(|_| self.selected());
                let Some(all) = self.rows.get(i).map(Self::whole) else { return Act::None };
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
        Act::None
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        let d = delta as f32 * 0.6;
        if !self.hidden && x < SIDE {
            let old = self.side_goal;
            self.side_goal = (old - d).clamp(0.0, self.side_max());
            return self.side_goal != old;
        }
        if y >= H - EDGE - self.composer_h() {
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
        if self.naming.is_some() {
            return self.name.char(c);
        }
        if self.seek {
            let r = self.search.char(c);
            self.find();
            return r;
        }
        if self.rec != Rec::Off {
            return false;
        }
        let r = self.edit.char(c);
        self.fit_edit();
        self.relayout();
        r
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        let k = VIRTUAL_KEY(vk);
        self.enter = false;
        if self.naming.is_some() {
            if k == VK_RETURN {
                self.enter = true;
                self.renamed(true);
                return true;
            }
            return self.name.key(vk, ctrl, shift, hwnd);
        }
        if ctrl && k == VK_N {
            self.new_chat();
            return true;
        }
        if ctrl && k == VK_B {
            self.toggle_list();
            return true;
        }
        if ctrl && k == VK_F {
            self.enter_search();
            return true;
        }
        if self.seek {
            if k == VK_RETURN {
                self.enter = true;
                let first = self.lines.iter().find_map(|l| if let Line::Chat(i) = l.0 { Some(i) } else { None });
                if let Some(c) = first.and_then(|i| self.history.chats.get(i)).cloned() {
                    self.leave_search();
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
                    self.fit_edit();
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
        self.fit_edit();
        self.relayout();
        r
    }

    pub fn escape(&mut self) -> bool {
        let was = self.seek || self.naming.is_some();
        self.renamed(false);
        self.leave_search();
        was
    }

    // ---------- движение ----------

    pub fn animating(&self) -> bool {
        self.scroll != self.goal
            || self.side != self.side_goal
            || self.fold != self.hidden as u8 as f32
            || self.down != self.down_to()
            || self.mark != self.mark_goal()
            || self.comp != self.composer_to()
            || self.ex != self.ex_to()
            || self.swap < 1.0
            || self.moving
            || self.rows.iter().any(|r| !r.done())
    }

    /// Кнопка «вниз» видна, когда до конца ленты далеко.
    fn down_to(&self) -> f32 {
        (!self.welcome() && self.max_scroll() - self.goal > 90.0) as u8 as f32
    }

    fn mark_goal(&self) -> (f32, f32) {
        self.mark_to().map_or((self.mark.0, 0.0), |y| (y, 1.0))
    }

    pub fn step(&mut self, dt: f64) {
        let d = dt as f32;
        motion::toward(&mut self.scroll, self.goal, 16.0, d);
        motion::toward(&mut self.side, self.side_goal, 18.0, d);
        motion::toward(&mut self.fold, self.hidden as u8 as f32, 15.0, d);
        let to = self.down_to();
        motion::toward(&mut self.down, to, 16.0, d);
        let (y, a) = self.mark_goal();
        // подложка появляется сразу на месте, а между разговорами переезжает
        if self.mark.1 < 0.02 {
            self.mark.0 = y;
        }
        motion::toward(&mut self.mark.0, y, 20.0, d);
        motion::toward(&mut self.mark.1, a, 16.0, d);
        for r in &mut self.rows {
            r.age = (r.age + d).min(r.life());
        }
        self.swap = (self.swap + d / 0.26).min(1.0);
        // рамка ввода подросла — конец разговора остаётся на виду
        let end = self.goal >= self.max_scroll() - 0.5;
        let (comp, ex) = (self.composer_to(), self.ex_to());
        if motion::toward(&mut self.comp, comp, 24.0, d) && end {
            self.goal = self.max_scroll();
        }
        motion::toward(&mut self.ex, ex, 24.0, d);
        if self.moving {
            self.glide(d);
        }
    }

    /// Строки списка едут на свои места. Новая и та, которой ехать далеко, проявляются сразу на месте: иначе летели бы поверх чужих.
    fn glide(&mut self, d: f32) {
        let mut spots = HashMap::with_capacity(self.lines.len());
        let mut moving = false;
        for (l, to) in &self.lines {
            let Some(id) = self.line_id(l) else { continue };
            // первый показ — всё сразу на месте
            let none = if self.spots.is_empty() { 1.0 } else { 0.0 };
            let old = self.spots.get(id).copied().filter(|s| (s.0 - to).abs() < 2.5 * CHAT_H);
            let (mut y, mut a) = old.unwrap_or((*to, none));
            motion::toward(&mut y, *to, 20.0, d);
            motion::toward(&mut a, 1.0, 11.0, d);
            moving |= y != *to || a != 1.0;
            spots.insert(id.to_string(), (y, a));
        }
        (self.spots, self.moving) = (spots, moving);
    }

    fn line_id(&self, l: &Line) -> Option<&str> {
        match l {
            Line::Day(d) => Some(d),
            Line::Chat(i) => self.history.chats.get(*i).map(|c| c.id.as_str()),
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
        if self.host().is_some() {
            self.host_live(dt);
        }
    }

    /// Клоди у последнего ответа: пока ждём — занят вопросом, потом — своими делами, а когда пишут — следит за текстом.
    fn host_live(&mut self, dt: f64) {
        motion::toward(&mut self.big, self.busy as u8 as f32, 9.0, dt as f32);
        let mut inp = Input {
            hour: self.world.hour,
            screen: (1000.0, 1000.0),
            ..Input::default()
        };
        if self.busy {
            let act = chatlife::phase(self.t - self.since).map(|n| self.deed.acts[n]);
            inp.mood = match act {
                None => Mood::Thinking,
                Some(None) => Mood::Working,
                Some(Some(_)) => Mood::Idle,
            };
            inp.signs = Some(self.deed.signs);
            self.thinker.step(dt, &inp);
            if let Some(Some(a)) = act {
                self.thinker.force_act(a);
            }
            return;
        }
        let typed = self.edit.text().chars().count();
        if typed > 0 {
            // глаза идут за набором
            inp.cursor = Some((300.0 + (typed % 60) as f32 * 8.0, 900.0));
            self.act_to = self.act_to.min(self.t + 1.0);
        }
        if self.t >= self.act_to {
            (self.act, self.act_to) = if typed > 0 {
                (BuddyAct::Stand, self.t + 1.0)
            } else {
                (self.rnd.pick(&chatlife::REST), self.t + 7.0 + self.rnd.f() * 8.0)
            };
        }
        self.thinker.step(dt, &inp);
        self.thinker.force_act(self.act);
    }

    /// Живого Клоди видно на экране, а не пролистали.
    fn host_seen(&self) -> bool {
        let (top, h) = self.view();
        self.host().is_some_and(|i| {
            let y = self.bubble(&self.rows[i]).1;
            y + 40.0 > top && y < top + h
        })
    }

    /// Через сколько секунд после прошлого кадра нужен следующий.
    pub fn wait(&self) -> Option<f64> {
        let fps: f64 = match self.rec {
            Rec::On(_) => 60.0,
            _ if self.welcome() => self.buddy.borrow().fps(60.0),
            _ if self.busy => self.thinker.fps(60.0).max(30.0),
            _ if self.host_seen() => self.thinker.fps(60.0),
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
        if self.copied.is_some_and(|c| c.2.elapsed().as_millis() >= 1400) {
            self.copied = None;
            return true;
        }
        match () {
            _ if self.naming.is_some() => self.name.tick(),
            _ if self.seek => self.search.tick(),
            _ => self.edit.tick(),
        }
    }

    // ---------- рисование ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (l, mw) = (ox + self.left(), CONTENT_W - self.left());
        if self.fold < 0.99 {
            // список уезжает влево под карточку
            unsafe {
                g.ctx
                    .PushAxisAlignedClip(&gfx::rect(ox - 1.0, oy - 1.0, l, oy + H + 1.0), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            self.draw_side(g, k, ox - 40.0 * self.fold, oy, hover, a * (1.0 - self.fold));
            unsafe { g.ctx.PopAxisAlignedClip() };
        }
        let cx0 = ox + self.shift();
        k.fill_round(g, l, oy, mw, H, 18.0, PANE, a);
        k.stroke_round(g, l, oy, mw, H, 18.0, PANE_BORDER, a);
        // другой разговор проявляется, чуть поднимаясь
        let p = motion::out(self.swap);
        let (body, a0) = (oy + 12.0 * (1.0 - p), a * p);
        if self.welcome() {
            self.draw_welcome(g, k, cx0, body, hover, a0);
        } else {
            let (vt, vh) = self.view();
            let view = ui::view(g, gfx::rect(l + 1.0, oy + vt, l + mw - 1.0, oy + vt + vh), self.scroll, self.max_scroll());
            for (i, r) in self.rows.iter().enumerate() {
                let y = self.bubble(r).1;
                if y < vt + vh && y + r.h > vt {
                    self.draw_row(g, k, i, r, cx0, body, hover, a0);
                }
            }
            drop(view);
            // лента уходит под шапку — их разделяет тонкая черта
            let under = (self.scroll / 12.0).clamp(0.0, 1.0);
            k.fill_round(g, l + 1.0, oy + vt - 1.0, mw - 2.0, 1.0, 0.0, theme::CARD_BORDER, a * under);
            let max = self.max_scroll();
            if max > 0.0 {
                edit::bar(g, k, l + mw - 10.0, oy + vt + 4.0, vh - 8.0, self.scroll.min(max), max, a);
            }
            let r = gfx::rect(l + 20.0 + 56.0 * self.fold, oy, l + mw - 30.0 - self.chip_w, oy + HEAD);
            k.text(g, &self.session.title, &self.f.bold, r, theme::FG, a);
            if self.down > 0.01 {
                let (cx, cy) = (l + mw / 2.0, oy + vt + vh - 22.0 + (1.0 - self.down) * 8.0);
                let on = hover == Some(Hit::Down);
                k.circle(g, cx, cy, 16.0, if on { hex(0x3A3A44, 1.0) } else { theme::SEL_BG }, a * self.down);
                k.stroke_round(g, cx - 16.0, cy - 16.0, 32.0, 32.0, 16.0, theme::CARD_BORDER, a * self.down);
                k.icon(g, &self.i.down, cx - 7.0, cy - 7.0, 14.0, 1.9, theme::FG, a * self.down);
            }
        }
        self.draw_chip(g, k, ox, oy, hover, a);
        if self.fold > 0.01 {
            // список спрятан — его кнопки переезжают в шапку
            let a = a * self.fold;
            for (n, (icon, h)) in [(&self.i.list, Hit::Fold), (&self.i.plus, Hit::New)].into_iter().enumerate() {
                self.knob(g, k, icon, (l + 8.0 + n as f32 * 32.0, oy + 6.0), hover == Some(h), a);
            }
        }
        self.draw_composer(g, k, cx0, oy, hover, a);
        if self.over {
            let (t, h) = (oy + 6.0, H - 12.0);
            k.fill_round(g, l + 6.0, t, mw - 12.0, h, 14.0, hex(0x18181C, 0.95), a);
            k.stroke_round(g, l + 6.0, t, mw - 12.0, h, 14.0, theme::accent(), a);
            let m = oy + H / 2.0;
            k.icon(g, &self.i.drop, l + mw / 2.0 - 14.0, m - 32.0, 28.0, 1.75, theme::FG, a);
            let r = gfx::rect(l, m + 6.0, l + mw, m + 26.0);
            k.text(g, "Отпусти, чтобы прикрепить", &self.f.btn, r, theme::FG, a);
        }
    }

    /// Какой сервис и модель отвечают.
    fn draw_chip(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        if self.chip_w <= 0.0 {
            return;
        }
        let (w, r) = (self.chip_w, ox + CONTENT_W - 14.0);
        let (l, t) = (r - w, oy + 9.0);
        let on = hover == Some(Hit::Model);
        k.fill_round(g, l, t, w, 24.0, 12.0, if on { theme::CHIP_HOVER } else { theme::CHIP_BG }, a);
        let dot = if self.ready { theme::status::SUCCESS } else { theme::status::WARNING };
        k.circle(g, l + 13.0, t + 12.0, 3.0, dot, a);
        let c = if on { theme::FG } else { theme::MUTED };
        k.text(g, &self.line, &self.f.small, gfx::rect(l + 22.0, t, r - 8.0, t + 24.0), c, a);
    }

    /// Кнопка-значок 30×30.
    fn knob(&self, g: &Gfx, k: &Kit, icon: &ID2D1PathGeometry, (x, y): (f32, f32), hover: bool, a: f32) {
        let p = k.glow([x, y, 30.0, 31.0], hover);
        if p > 0.0 {
            k.fill_round(g, x, y, 30.0, 30.0, 10.0, theme::CHIP_HOVER, a * p);
        }
        k.icon(g, icon, x + 7.0, y + 7.0, 16.0, 1.75, theme::mix(theme::MUTED, theme::FG, p), a);
    }

    fn draw_side(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let on = hover == Some(Hit::New);
        let w = SIDE - NEW_H - 6.0;
        k.fill_round(g, ox, oy, w, NEW_H, 12.0, if on { CARD_HOVER } else { theme::CARD }, a);
        k.stroke_round(g, ox, oy, w, NEW_H, 12.0, theme::CARD_BORDER, a);
        self.knob(g, k, &self.i.list, (ox + SIDE - 34.0, oy + 4.0), hover == Some(Hit::Fold), a);
        k.icon(g, &self.i.plus, ox + 12.0, oy + 12.0, 14.0, 2.0, theme::accent(), a);
        k.text(
            g,
            "Новый разговор",
            &self.f.left,
            gfx::rect(ox + 34.0, oy, ox + w - 4.0, oy + NEW_H),
            theme::FG,
            a,
        );
        self.search.draw(g, k, ox, oy + SEEK_Y, a);
        let (t, h) = (oy + LIST_Y, self.list_h());
        if self.lines.is_empty() {
            let s = if self.history.chats.is_empty() {
                "Здесь будут разговоры"
            } else {
                "Ничего не нашлось"
            };
            let r = gfx::rect(ox + 12.0, t, ox + SIDE, t + 24.0);
            return k.text(g, s, &self.f.small, r, theme::MUTED, a);
        }
        let view = ui::view(g, gfx::rect(ox, t, ox + SIDE, t + h), self.side, self.side_max());
        let t = t - self.side;
        let row = |y: f32, c: Rgba, a: f32| k.fill_round(g, ox, t + y, SIDE - 8.0, CHAT_H - 2.0, 10.0, c, a);
        row(self.mark.0, theme::SEL_BG, a * self.mark.1);
        // новая строка до первого шага движения ещё не видна
        let fresh = if self.spots.is_empty() { 1.0 } else { 0.0 };
        for (l, y) in &self.lines {
            let (y, seen) = self.line_id(l).and_then(|id| self.spots.get(id)).copied().unwrap_or((*y, fresh));
            let a = a * seen * seen;
            if t + y + CHAT_H < oy + LIST_Y || t + y > oy + LIST_Y + h {
                continue;
            }
            let i = match l {
                Line::Day(d) => {
                    let r = gfx::rect(ox + 12.0, t + y, ox + SIDE, t + y + DAY_H);
                    k.text(g, d, &self.f.day, r, theme::MUTED, a * 0.8);
                    continue;
                }
                Line::Chat(i) => *i,
            };
            let Some(c) = self.history.chats.get(i) else { continue };
            if self.is_named(i) {
                self.name.draw(g, k, ox, t + y, a);
                continue;
            }
            let now = c.id == self.session.id && !self.welcome();
            let on = matches!(hover, Some(Hit::Chat(j) | Hit::ChatX(j)) if j == i);
            let p = k.glow([ox, t + y, SIDE, CHAT_H], on && !now);
            if p > 0.0 {
                row(y, theme::CHIP_HOVER, a * p);
            }
            let fg = if now { theme::FG } else { theme::mix(theme::CHIP_FG, theme::FG, p) };
            let r = ox + SIDE - if on { 34.0 } else { 16.0 };
            k.text(g, &c.title, &self.f.left, gfx::rect(ox + 12.0, t + y, r, t + y + CHAT_H - 2.0), fg, a);
            if on {
                let c = if hover == Some(Hit::ChatX(i)) { theme::FG } else { theme::MUTED };
                k.icon(g, &self.i.close, ox + SIDE - 27.0, t + y + 9.0, 12.0, 1.75, c, a);
            }
        }
        drop(view);
        let max = self.side_max();
        if max > 0.0 {
            edit::bar(g, k, ox + SIDE - 5.0, oy + LIST_Y, h, self.side.min(max), max, a);
        }
        if !self.history.chats.is_empty() {
            let c = if hover == Some(Hit::Clear) || self.sure { DANGER } else { theme::MUTED };
            let s = if self.sure {
                "Точно стереть всё?"
            } else {
                "Очистить историю"
            };
            k.text(g, s, &self.f.small, gfx::rect(ox + 12.0, oy + H - FOOT + 4.0, ox + SIDE, oy + H), c, a);
        }
    }

    fn draw_composer(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let h = self.composer_h();
        let (l, b) = (ox + CX, oy + H - EDGE);
        let t = b - h;
        k.fill_round(g, l, t, CW, h, 22.0, theme::CHIP_BG, a);
        let border = if self.recording() {
            (DANGER.0, DANGER.1, DANGER.2, 0.4)
        } else if self.edit.focused {
            hex(0xFFFFFF, 0.16)
        } else {
            theme::CARD_BORDER
        };
        k.stroke_round(g, l, t, CW, h, 22.0, border, a);
        if let Some(s) = self.hint() {
            k.text(
                g,
                s,
                &self.f.small,
                gfx::rect(l + 16.0, t + 6.0, l + CW - 16.0, t + 24.0),
                theme::MUTED,
                a * ((h - EDIT_MIN) / 22.0).clamp(0.0, 1.0),
            );
        }
        // рамка ещё растёт — всё, что внутри, за её край не выходит
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(l, t, l + CW, b), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        self.draw_inside(g, k, ox, oy, hover, a);
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    /// Вложения, текст и кнопки поля ввода.
    fn draw_inside(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (l, b) = (ox + CX, oy + H - EDGE);
        // карточки не заходят на ряд кнопок, пока рамка не выросла
        let low = b - EDIT_MIN + 4.0;
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(l, oy, l + CW, low), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let cy = oy + self.cards_y();
        for (i, (f, (cx, w))) in self.files.iter().zip(self.cards()).enumerate() {
            self.draw_card(g, k, i, f, ox + cx, cy, w, hover, a);
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        let by = b - EDIT_MIN + 6.0;
        if self.rec != Rec::Off {
            return self.draw_rec(g, k, l, by, hover, a);
        }
        self.ghost(g, k, &self.i.plus, l + 6.0, by, hover == Some(Hit::Add), a);
        self.ghost(g, k, &self.i.mic, l + CW - 76.0, by, hover == Some(Hit::Mic), a);
        let (ex, ey) = self.edit_at();
        self.edit.draw_bare(g, k, ox + ex, oy + ey, a);
        // отправить; пока ИИ отвечает — остановить
        let (cx, cy) = (l + CW - 22.0, by + KEY / 2.0);
        let can = self.busy || !(self.edit.buf.is_empty() && self.files.is_empty());
        let on = hover == Some(Hit::Send) && can;
        let c = if on { hex(0xFFFFFF, 1.0) } else { theme::accent() };
        k.circle(g, cx, cy, KEY / 2.0, if can { c } else { theme::SEL_BG }, a);
        if self.busy {
            k.fill_round(g, cx - 5.0, cy - 5.0, 10.0, 10.0, 2.5, INK, a);
        } else {
            k.icon(g, &self.i.send, cx - 8.0, cy - 8.0, 16.0, 2.0, if can { INK } else { theme::MUTED }, a);
        }
    }

    fn ghost(&self, g: &Gfx, k: &Kit, icon: &ID2D1PathGeometry, x: f32, y: f32, hover: bool, a: f32) {
        let p = k.glow([x, y, KEY, KEY], hover);
        if p > 0.0 {
            k.circle(g, x + 16.0, y + 16.0, 16.0, theme::SEL_BG, a * p);
        }
        let c = theme::mix(theme::CHIP_FG, theme::FG, p);
        k.icon(g, icon, x + 8.0, y + 8.0, 16.0, 1.75, c, a);
    }

    /// Запись вместо поля: ✕, красная точка, время, волна, ✓.
    fn draw_rec(&self, g: &Gfx, k: &Kit, l: f32, by: f32, hover: Option<Hit>, a: f32) {
        self.ghost(g, k, &self.i.close, l + 6.0, by, hover == Some(Hit::RecCancel), a);
        let my = by + 16.0;
        let Rec::On(t0) = self.rec else {
            let r = gfx::rect(l + 48.0, by, l + CW - 48.0, by + 32.0);
            return k.text(g, "Распознаю…", &self.f.left, r, theme::MUTED, a);
        };
        let secs = t0.elapsed();
        let pulse = 0.675 + 0.325 * (secs.as_secs_f32() * 7.0).cos();
        k.circle(g, l + 50.0, my, 4.0, DANGER, a * pulse);
        let time = crate::timer::format(secs.as_secs());
        k.text(g, &time, &self.f.left, gfx::rect(l + 62.0, by, l + 110.0, by + 32.0), theme::MUTED, a);
        if let Ok(w) = self.wave.lock() {
            let x = l + 108.0;
            for (bx, bw, bh, o) in w.bars(CW - 108.0 - 50.0, 26.0) {
                k.fill_round(g, x + bx, my - bh / 2.0, bw, bh, bw / 2.0, theme::accent(), a * o);
            }
        }
        let on = hover == Some(Hit::RecDone);
        let c = if on { hex(0xFFFFFF, 1.0) } else { theme::accent() };
        k.circle(g, l + CW - 22.0, my, 16.0, c, a);
        k.icon(g, &self.i.check, l + CW - 29.0, my - 7.0, 14.0, 2.2, INK, a);
    }

    fn draw_card(&self, g: &Gfx, k: &Kit, i: usize, f: &str, x: f32, y: f32, w: f32, hover: Option<Hit>, a: f32) {
        k.fill_round(g, x, y, w, CARD, 12.0, theme::SEL_BG, a);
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
    fn draw_pic(&self, g: &Gfx, key: &str, r: D2D_RECT_F, fill: bool, a: f32) {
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
        let first = r.come(0);
        let (bx, by) = self.bubble(r);
        let (x, y) = (ox + bx, oy + by);
        if r.user {
            let (a, y) = (a * first, y + (1.0 - first) * 12.0);
            k.fill_round(g, x, y, r.w, r.h, 17.0, theme::SEL_BG, a);
            for (p, px, w, h) in self.pics_of(r) {
                let (l, t) = (x + BUBBLE_X + px, y + BUBBLE_Y);
                self.draw_pic(g, &p, gfx::rect(l, t, l + w, t + h), false, a);
            }
            let (tx, ty) = self.text_at(r);
            return self.draw_pieces(g, k, i, r, (x + tx, y + ty), hover, a);
        }
        // Клоди — у первой реплики подряд
        if i == 0 || self.rows[i - 1].user {
            if self.host() == Some(i) {
                let b = self.big;
                self.clawd(g, k, &self.thinker, ox + FACE_X, y + 1.0 + 13.0 * b, 2.0 + 0.6 * b, a * first);
            } else {
                self.clawd(g, k, &self.face, ox + FACE_X, y + 1.0, 2.0, a * first);
            }
        }
        if let Some(t0) = r.wait {
            let s = if t0.elapsed().as_secs() >= 10 { "Ещё думаю" } else { self.deed.say };
            let glow = 0.75 + 0.25 * (self.t as f32 * 3.0).sin();
            let (x, y) = (x + 16.0, y + 17.0);
            k.text(g, s, &self.f.left, gfx::rect(x, y, x + 200.0, y + 20.0), theme::MUTED, a * first * glow);
            let l = x + self.wide(s) + 9.0;
            for n in 0..3 {
                let p = (self.t as f32 * 5.0 - n as f32 * 0.8).sin() * 0.5 + 0.5;
                let (cx, cy) = (l + n as f32 * 7.0, y + 12.5 - p * 2.5);
                k.circle(g, cx, cy, 1.9, theme::MUTED, a * first * (0.4 + 0.6 * p));
            }
            return;
        }
        let boxed = r.bad || r.ask.is_some();
        if boxed {
            let a = a * first;
            let c = if r.bad { DANGER } else { theme::status::WARNING };
            k.fill_round(g, x, y, r.w, r.h, 14.0, theme::CARD, a);
            k.stroke_round(g, x, y, r.w, r.h, 14.0, (c.0, c.1, c.2, 0.45), a);
        }
        let (tx, ty) = self.text_at(r);
        self.draw_pieces(g, k, i, r, (x + tx, y + ty), hover, a);
        let foot = y + r.h - BOX - 30.0;
        if r.ask.is_some() {
            let a = a * first;
            let head = gfx::rect(x + BOX, y + BOX - 2.0, x + r.w - BOX, y + BOX + 18.0);
            k.text(g, "Выполнить на компьютере?", &self.f.bold, head, theme::FG, a);
            let c = if hover == Some(Hit::Run(i)) { hex(0xFFFFFF, 1.0) } else { theme::accent() };
            k.fill_round(g, x + BOX, foot, 100.0, 30.0, 12.0, c, a);
            let r = gfx::rect(x + BOX, foot, x + BOX + 100.0, foot + 30.0);
            k.text(g, "Выполнить", &self.f.btn, r, INK, a);
            textview::flat(g, k, "Отмена", &self.f.btn, x + BOX + 108.0, foot, 80.0, 30.0, hover == Some(Hit::Skip(i)), a);
        } else if self.can_retry(i) {
            textview::flat(
                g,
                k,
                "Повторить",
                &self.f.btn,
                x + BOX,
                foot,
                RETRY_W,
                30.0,
                hover == Some(Hit::Retry),
                a * first,
            );
        } else if !boxed {
            // кнопки под последним ответом видны всегда, под остальными — под курсором
            let here = match hover {
                Some(Hit::Row(j) | Hit::Text(j) | Hit::Copy(j) | Hit::Code(j, _) | Hit::Link(j, ..)) => j == i,
                Some(Hit::Again) => i + 1 == self.rows.len(),
                _ => false,
            };
            if !here && i + 1 != self.rows.len() {
                return;
            }
            let a = a * r.come(r.pieces.len());
            let t = y + r.th + 3.0;
            let key = |n: f32, icon: &ID2D1PathGeometry, on: bool| {
                let l = x - 6.0 + n * 28.0;
                if on {
                    k.fill_round(g, l, t, 26.0, 24.0, 8.0, theme::CHIP_HOVER, a);
                }
                k.icon(g, icon, l + 6.0, t + 5.0, 14.0, 1.75, if on { theme::FG } else { theme::MUTED }, a);
            };
            let ok = self.copied.is_some_and(|c| (c.0, c.1) == (i, None));
            key(0.0, if ok { &self.i.check } else { &self.i.copy }, hover == Some(Hit::Copy(i)));
            if self.can_again(i) {
                key(1.0, &self.i.again, hover == Some(Hit::Again));
            }
        }
    }

    /// Текст реплики: абзацы, списки, код. (x, y) — место первого куска.
    fn draw_pieces(&self, g: &Gfx, k: &Kit, i: usize, r: &Row, (x, y): (f32, f32), hover: Option<Hit>, a: f32) {
        let link = theme::accent();
        for (n, p) in r.pieces.iter().enumerate() {
            let t = if r.user { 1.0 } else { r.come(n) };
            let (a, y) = (a * t, y + (1.0 - t) * 8.0);
            // длинный ответ: чего не видно, то не рисуем
            if a <= 0.01 || y + p.y > g.height as f32 || y + p.y + p.h < 0.0 {
                continue;
            }
            let (l, top) = (x + p.x, y + p.y);
            match p.b.kind {
                Kind::Item => {
                    let s = gfx::rect(l - 30.0, top, l - 7.0, top + 20.0);
                    if p.b.sign == "•" {
                        k.circle(g, l - 11.0, top + 10.5, 2.4, theme::CHIP_FG, a);
                    } else {
                        k.text(g, &p.b.sign, &self.f.sign, s, theme::CHIP_FG, a);
                    }
                }
                Kind::Quote => k.fill_round(g, l - 14.0, top, 3.0, p.h, 1.5, theme::TRACK, a),
                Kind::Done | Kind::Fail => {
                    let ok = p.b.kind == Kind::Done;
                    let c = if ok { theme::status::SUCCESS } else { DANGER };
                    k.circle(g, l - 17.0, top + 10.0, 9.0, (c.0, c.1, c.2, 0.18), a);
                    let icon = if ok { &self.i.check } else { &self.i.close };
                    k.icon(g, icon, l - 22.0, top + 5.0, 10.0, 2.0, c, a);
                }
                Kind::Rule => k.fill_round(g, l, top, p.w, 1.0, 0.0, theme::CARD_BORDER, a),
                Kind::Final => {
                    let c = theme::status::SUCCESS;
                    k.fill_round(g, l, top, p.w, p.h, 14.0, (c.0, c.1, c.2, 0.13), a);
                    k.stroke_round(g, l, top, p.w, p.h, 14.0, (c.0, c.1, c.2, 0.45), a);
                    k.circle(g, l + 21.0, top + FINAL.1 + 11.5, 9.0, c, a);
                    k.icon(g, &self.i.check, l + 15.5, top + FINAL.1 + 6.0, 11.0, 2.4, INK, a);
                }
                Kind::Code => {
                    k.fill_round(g, l, top, p.w, p.h, 12.0, theme::CARD, a);
                    k.stroke_round(g, l, top, p.w, p.h, 12.0, theme::CARD_BORDER, a);
                    let sign = if p.b.sign.is_empty() { "код" } else { &p.b.sign };
                    let r = gfx::rect(l + CODE_PAD, top + 1.0, l + 200.0, top + CODE_TOP);
                    k.text(g, sign, &self.f.small, r, theme::MUTED, a);
                    let on = hover == Some(Hit::Code(i, n));
                    let ok = self.copied.is_some_and(|c| (c.0, c.1) == (i, Some(n)));
                    let r = gfx::rect(l + p.w - 110.0, top + 1.0, l + p.w - CODE_PAD, top + CODE_TOP);
                    let c = if on { theme::FG } else { theme::MUTED };
                    k.text(g, if ok { "Скопировано" } else { "Копировать" }, &self.f.right, r, c, a);
                    k.fill_round(g, l + 1.0, top + CODE_TOP, p.w - 2.0, 1.0, 0.0, theme::CARD_BORDER, a);
                }
                _ => {}
            }
            let Some(lay) = &p.lay else { continue };
            let (dx, dy) = p.text();
            let (tx, ty) = (x + dx, y + dy);
            for c in &p.chips {
                k.fill_round(
                    g,
                    tx + c.left - 1.5,
                    ty + c.top + 1.0,
                    c.right - c.left + 3.0,
                    c.bottom - c.top - 2.0,
                    5.0,
                    theme::SEL_BG,
                    a,
                );
            }
            if let Some((j, s, e)) = self.sel
                && j == i
            {
                let (s, e) = (s.min(e).max(p.start) - p.start, s.max(e).min(p.start + p.len).saturating_sub(p.start));
                if s < e {
                    edit::highlight(g, k, lay, s, e, tx, ty, a);
                }
            }
            let fg = match p.b.kind {
                Kind::Quote => theme::CHIP_FG,
                Kind::Final => GREEN,
                _ => theme::FG,
            };
            unsafe {
                self.ink.SetColor(&g.srgb(link.0, link.1, link.2, a));
                // цветные смайлики
                let opt = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
                g.ctx.DrawTextLayout(gfx::pt(tx, ty), lay, k.color(g, fg, a), opt);
            }
        }
    }

    fn draw_welcome(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (t, low) = self.welcome_y();
        let t = oy + t;
        let mid = ox + MX + MW / 2.0;
        self.clawd(g, k, &self.buddy.borrow(), mid - 39.0, t, 6.0, a);
        let line = |y: f32, h: f32| gfx::rect(ox + MX + 20.0, y, ox + CONTENT_W - 20.0, y + h);
        let (hi, sub) = if self.ready {
            (
                match crate::caldata::now().hm().0 {
                    5..12 => "Доброе утро!",
                    12..18 => "Добрый день!",
                    18..23 => "Добрый вечер!",
                    _ => "Не спится?",
                },
                "О чём поговорим? Можно ещё файл или картинку",
            )
        } else {
            ("Здесь живёт ИИ", "Подключи Groq — это бесплатно и занимает минуту")
        };
        k.text(g, hi, &self.f.title, line(t + 68.0, 28.0), theme::FG, a);
        k.text(g, sub, &self.f.muted, line(t + 98.0, 18.0), theme::MUTED, a);
        if !self.ready {
            let y = oy + low;
            let c = if hover == Some(Hit::Connect) { hex(0xFFFFFF, 1.0) } else { theme::accent() };
            k.fill_round(g, mid - 80.0, y, 160.0, 34.0, 14.0, c, a);
            return k.text(g, "Подключить ИИ", &self.f.btn, line(y, 34.0), INK, a);
        }
        for (i, pick) in self.picks.iter().enumerate() {
            let (l, y) = Self::idea_at(i, low);
            let (l, y) = (ox + l, oy + y);
            let on = hover == Some(Hit::Idea(i));
            k.fill_round(g, l, y, IDEA.0, IDEA.1, 14.0, if on { CARD_HOVER } else { theme::CARD }, a);
            k.stroke_round(g, l, y, IDEA.0, IDEA.1, 14.0, theme::CARD_BORDER, a);
            k.fill_round(g, l + 11.0, y + 11.0, 32.0, 32.0, 10.0, theme::SEL_BG, a);
            let c = if on { theme::accent() } else { theme::CHIP_FG };
            k.icon(g, &self.i.ideas[pick.0], l + 18.0, y + 18.0, 18.0, 1.7, c, a);
            let r = |t: f32| gfx::rect(l + 54.0, y + t, l + IDEA.0 - 12.0, y + t + 18.0);
            k.text(g, chatlife::TOPICS[pick.0].name, &self.f.bold, r(9.0), theme::FG, a);
            k.text(g, chatlife::ask(*pick), &self.f.small, r(27.0), theme::MUTED, a);
        }
    }

    // ---------- для снимков ----------

    #[cfg(test)]
    fn ask_fake(&mut self, q: &str) {
        self.session.ai_title = true;
        self.edit.set_text("");
        self.fit_edit();
        let r = self.row(true, q.into(), vec![]);
        self.push(r);
        self.busy = true;
        self.ponder();
        let mut wait = self.row(false, String::new(), vec![]);
        wait.wait = Some(Instant::now());
        self.push(wait);
    }

    #[cfg(test)]
    pub fn fake(&mut self, what: &str) {
        let mk = |t: &str, d: i64| Session {
            title: t.into(),
            updated: crate::caldata::Dt(crate::caldata::now().0 - d * 86_400),
            ..Session::new()
        };
        match what {
            "recent" => {
                self.ready = true;
                self.line = "Groq · llama-3.3-70b-versatile".into();
                self.fit_chip();
                self.history.chats = vec![
                    mk("Столицы стран Европы", 0),
                    mk("Рецепт блинов на кефире", 1),
                    mk("Как выбрать монитор", 3),
                    mk("Письмо о переносе встречи", 5),
                    mk("Чем заняться в выходные", 12),
                    mk("Как работает VPN", 13),
                    mk("Подарок сестре", 40),
                ];
                self.find();
            }
            "talk" => {
                self.session = self.history.chats[0].clone();
                for (u, t) in [
                    (true, "Столица Италии?"),
                    (false, "Рим."),
                    (true, "А Германия? И что посмотреть за один день, если я люблю музеи и спокойные прогулки?"),
                    (
                        false,
                        "Столица — **Берлин**. На день хватит трёх мест:\n\n- **Музейный остров** — Пергамский и Новый музей стоят рядом\n- **Тиргартен** — парк, до него полчаса пешком по *Унтер-ден-Линден*\n- **Набережная Шпрее** — вечером\n\nБилеты лучше взять заранее на [сайте музеев](https://www.smb.museum).\n\n✓ Напомню завтра в 09:00",
                    ),
                ] {
                    let r = self.row(u, t.into(), vec![]);
                    self.push(r);
                }
                self.sel = Some((3, 47, 90));
            }
            "code" => {
                for (u, t) in [
                    (true, "Как посмотреть, какая программа заняла порт 3000?"),
                    (
                        false,
                        "Открой PowerShell и набери:\n\n```powershell\n$p = Get-NetTCPConnection -LocalPort 3000\nGet-Process -Id $p.OwningProcess\n```\n\n1. Первая строка находит соединение на порту `3000`.\n2. Вторая показывает программу.\n\n> Закрыть её можно командой `Stop-Process`.",
                    ),
                ] {
                    let r = self.row(u, t.into(), vec![]);
                    self.push(r);
                }
            }
            // для видео: вопрос ушёл, ИИ думает — без сети
            "asked" => self.ask_fake("Напомни завтра в 9 позвонить маме"),
            "retry" => {
                self.rows.clear();
                self.sel = None;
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
                self.fit_edit();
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
            "find" => {
                self.rec = Rec::Off;
                self.enter_search();
                self.search.set_text("как");
                self.find();
            }
            "rename" => {
                self.leave_search();
                self.history.chats[3].pinned = true;
                self.find();
                let c = self.history.chats[1].clone();
                self.rename(c.id, &c.title);
            }
            "folded" => {
                self.renamed(false);
                self.toggle_list();
                self.rows.clear();
                self.sel = None;
                self.fake("code");
            }
            "folded-new" => self.rows.clear(),
            // итог зелёной плашкой, рядом живой Клоди
            "final" => {
                self.toggle_list();
                self.rows.clear();
                self.busy = false;
                for (u, t) in [
                    (true, "Сколько будет 17 % от 4300?"),
                    (false, "==17 % от 4300 = 731==\n\nСчитаем так: 4300 × 0,17."),
                    (true, "Столица Италии?"),
                    (false, "==Рим=="),
                ] {
                    let r = self.row(u, t.into(), vec![]);
                    self.push(r);
                }
                self.react("Рим", false, false);
                (0..30).for_each(|_| self.live(1.0 / 60.0));
            }
            // ждём ответа: Клоди занят темой вопроса
            q if q.starts_with("think:") => {
                self.busy = false;
                self.rows.clear();
                self.ask_fake(&q[6..]);
                (0..200).for_each(|_| self.live(1.0 / 60.0));
            }
            _ => {}
        }
    }
}
