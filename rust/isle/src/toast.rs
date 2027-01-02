//! Плашка уведомления в чёлке: очередь, размер по тексту, отрисовка, что делать по клику.
//! Раскладка — от `ToastRow` C#-версии: значок, заголовок, «+N», источник справа, под ними текст.
//! Смена плашек — движением: прежняя уходит вверх, новая появляется по частям; под курсором длинный текст раскрывается целиком.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::character::{Character, Input, Mood};
use crate::edit::{Edit, Field};
use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::media::Cover;
use crate::motion::{self, placed, span};
use crate::noteacts::{Acts, Slot, What};
use crate::noteopen::Launch;
use crate::notify::{self, Note};
use crate::theme::{self, Rgba};
use crate::tiny::{self, Live};
use crate::ui::{self, Kit};
use crate::voice::SharedWave;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;
use windows_numerics::Matrix3x2;

const PAD: f32 = 16.0;
const TILE: f32 = 36.0;
const TILE_R: f32 = 12.0;
const GAP: f32 = 12.0;
/// самая узкая и самая широкая плашка
const MIN_W: f32 = 300.0;
const MAX_W: f32 = 480.0;
/// поля сверху и снизу
const PAD_Y: f32 = 13.0;
const HEAD_H: f32 = 20.0;
const SRC_MAX: f32 = 170.0;
/// кнопка справа: код и снимок
const CODE_W: f32 = 94.0;
const EDIT_W: f32 = 74.0;
const SIDE_H: f32 = 26.0;
/// строк текста: обычно и под курсором
const LINES: u32 = 2;
const LINES_OPEN: u32 = 8;
/// Столько последних сообщений одного отправителя помним для списка.
const PAST: usize = 6;
/// крестик в углу
const CLOSE: f32 = 22.0;
const CROSS: &str = "M7 7l10 10M17 7L7 17";
/// повторы от того же отправителя ближе этого — одна плашка со счётчиком
const GROUP: Duration = Duration::from_secs(25);
/// ждали дольше (была открыта панель) — уже не новость
const STALE: Duration = Duration::from_secs(120);
/// Больше стольких не копим.
const QUEUE: usize = 6;
/// прежняя плашка гаснет за столько секунд
const LEAVE: f32 = 0.16;
/// всё появление целиком
const ENTER: f32 = crate::tiny::TIME;
const TILE_BG: Rgba = (0x0E as f32 / 255.0, 0x0E as f32 / 255.0, 0x10 as f32 / 255.0, 1.0);
const SUB: Rgba = (0x8B as f32 / 255.0, 0x8B as f32 / 255.0, 0x95 as f32 / 255.0, 1.0);
/// текст на красном фоне звонка
const SUB_ALARM: Rgba = theme::hex(0xE9C6C8, 1.0);
/// новая плашка появляется, когда прежняя уже почти погасла, — тексты не накладываются
const AFTER_OLD: f32 = 0.05;
const BELL: &str = "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4";
/// звенящий колокольчик по частям: купол, язычок и волны звука слева и справа
const DOME: &str = "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15z";
const CLAPPER: &str = "M10 20.5h4";
const WAVES: [&str; 2] = ["M2.6 5.5a9 9 0 0 0 0 8", "M21.4 5.5a9 9 0 0 1 0 8"];

pub const DONE: &str = CHECK;
const CHECK: &str = "M5 12.5l4.5 4.5L19 7.5";
const ALARM: Rgba = theme::status::ERROR;
/// кнопка «Ещё раз», зазор и круглая ✓
const AGAIN_W: f32 = 80.0;
const BTN: f32 = 32.0;
const BTN_GAP: f32 = 6.0;

/// Кнопки программы под текстом: высота, зазоры, поля внутри, самая широкая.
const ACT_H: f32 = 30.0;
const ACT_GAP: f32 = 6.0;
const ACT_PAD: f32 = 14.0;
const ACT_MAX: f32 = 260.0;
/// от текста до кнопок
const ACT_TOP: f32 = 9.0;
/// поле ответа: растёт вместе с текстом
const REPLY_W: f32 = MAX_W - PAD * 2.0 - TILE - GAP - ACT_GAP - SEND;
const REPLY_MAX: f32 = 92.0;
const SEND: f32 = 34.0;
/// стрелка «Отправить»
const UP: &str = "M12 19V5.5M6 11l6-6 6 6";
/// с кнопками плашка висит дольше: надо успеть прочитать и решить
const ACT_TIME: Duration = Duration::from_secs(10);
/// вопрос Claude не ждёт под открытой панелью дольше этого
const ASK_WAIT: Duration = Duration::from_secs(60);

/// Что сделать по клику на плашку.
#[derive(Clone, Debug)]
pub enum Action {
    /// открыть ссылку
    Url(String),
    /// раскрыть остров на этой вкладке
    Tab(usize),
    /// вернуть отменённый таймер: всего, осталось, время конца (как `Timer::park`)
    Timer(u64, u64, u64),
    /// вернуть удалённые напоминания
    Reminders(Vec<crate::remind::Reminder>),
    /// вернуть удалённые события своего календаря
    Events(Vec<crate::caldata::Event>),
    /// открыть уведомление приложения (AUMID и имя): нужный чат, а не нашлось — само приложение
    App(String, String),
    /// открыть папку
    Folder(String),
    /// показать файл в Проводнике
    Reveal(String),
    /// вернуть на полку убранные файлы
    Shelf(Vec<String>),
    /// вернуть удалённую заметку на её место
    Note(usize, Box<crate::notedata::Note>),
    /// вернуть удалённый разговор с ИИ
    Chat(Box<crate::chatdata::Session>),
    /// скачать и поставить новую версию
    Update,
    None,
}

impl Action {
    /// Вернуть только что удалённое.
    pub fn undoes(&self) -> bool {
        use Action::*;
        matches!(self, Shelf(_) | Note(..) | Chat(_) | Timer(..) | Reminders(_) | Events(_))
    }
}

#[derive(Clone)]
pub struct Shown {
    key: String,
    /// номер у Windows — чтобы убрать из центра уведомлений, когда плашку действительно показали
    pub id: Option<u32>,
    pub launch: Launch,
    /// кнопки: ищутся в фоне, найденные — уже на плашке
    slot: Slot,
    pub acts: Acts,
    /// где стоят кнопки: слева от текста, от верха ряда, ширина
    spots: Vec<(f32, f32, f32)>,
    /// плашка «кто слушает микрофон»: выключен ли он сейчас
    pub mic: Option<bool>,
    /// сколько места заняли кнопки или поле ответа
    acts_h: f32,
    pub title: String,
    pub sub: String,
    sub_placeholder: bool,
    /// последние сообщения того же отправителя и показаны ли они списком
    past: Vec<String>,
    listed: bool,
    source: String,
    /// сколько раз подряд писал этот отправитель
    count: u32,
    pub code: Option<String>,
    /// ссылка из текста: у неё своя кнопка, клик по плашке открывает программу
    pub url: Option<String>,
    /// буква и цвет плитки, если значка у программы нет
    mono: Option<(String, Rgba)>,
    /// человек видел: когда плашка уйдёт, уведомление можно убрать и у Windows («только в острове»)
    pub read: bool,
    /// снимок и его файл: кнопка «Пометки»
    pub edit: Option<(Arc<crate::shots::Shot>, Option<std::path::PathBuf>)>,
    pub action: Action,
    /// звонок: выключается кликом; со временем — ещё и кнопки «Ещё раз» и ✓
    pub alarm: Option<Option<Duration>>,
    /// напоминание: его текст (для «+10 мин») и во сколько прозвенело
    pub later: Option<(String, String)>,
    /// звонок замолчал сам: плашка остаётся, пока её не закроют
    pub missed: bool,
    /// значок вместо колокольчика (плашки самого Isle) и его цвет
    glyph: Option<(ID2D1PathGeometry, Rgba)>,
    /// как значок оживает при появлении
    live: Live,
    /// плитка целиком этого цвета (пипетка)
    swatch: Option<Rgba>,
    /// вместо значка — Клоди: слушает, думает, радуется
    buddy: Option<Mood>,
    /// волна голоса под текстом, пока идёт запись
    wave: Option<SharedWave>,
    /// полоска громкости 0…1 под заголовком
    level: Option<f32>,
    /// кольцо скачивания 0…1 вокруг значка
    ring: Option<f32>,
    logo: Option<Arc<Cover>>,
    /// значок почти чёрный: на тёмной плитке его не видно, ему светлая
    pale: bool,
    icon: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    pub w: f64,
    pub h: f64,
    /// высота со всем текстом (под курсором) и показан ли он сейчас
    full_h: f64,
    open: bool,
    dur: Duration,
    at: Instant,
}

impl Shown {
    /// Взять найденные в фоне кнопки. `true` — появились.
    fn learn(&mut self) -> bool {
        let Some(a) = self.slot.get().filter(|a| !a.buttons.is_empty()) else {
            return false;
        };
        self.acts = a.clone().with_open();
        self.slot = Slot::default();
        self.dur = self.dur.max(ACT_TIME);
        true
    }

    /// Ждёт ли эту плашку Claude Code.
    fn asked(&self) -> bool {
        matches!(self.acts.reply, Some(crate::noteacts::Reply::Claude(_)))
    }

    /// Показать последние сообщения отправителя строками.
    fn list(&mut self) {
        self.listed = true;
        self.sub_placeholder = false;
        self.sub = self
            .past
            .iter()
            .map(|t| format!("•  {}", if t.is_empty() { "без текста" } else { t }))
            .collect::<Vec<_>>()
            .join("\n");
        self.dur = Duration::from_secs(12);
    }

    /// Кнопка справа и её ширина: код — скопировать, снимок — нарисовать пометки.
    fn side_btn(&self) -> Option<(Btn, &'static str, f32)> {
        if self.mic.is_some() {
            Some((Btn::Mic, "", MIC_W))
        } else if self.code.is_some() {
            Some((Btn::Code, "Копировать", CODE_W))
        } else if self.edit.is_some() {
            Some((Btn::Edit, "Пометки", EDIT_W))
        } else {
            self.url.as_ref().map(|_| (Btn::Link, "Открыть ссылку", LINK_W))
        }
    }

    /// Кнопка рядом с ✓: у таймера — завести заново, у напоминания — отложить.
    fn repeat_btn(&self) -> Option<(Btn, &'static str)> {
        match self.alarm {
            Some(Some(total)) => Some((Btn::Again(total), "Ещё раз")),
            _ => self.later.as_ref().map(|_| (Btn::Later, "+10 мин")),
        }
    }

    /// Прозвеневшее напоминание, на которое никто не ответил.
    fn miss(&mut self) {
        let Some((_, at)) = self.later.as_ref().filter(|_| self.alarm.is_some()) else {
            return;
        };
        self.source = format!("было в {at}");
        (self.alarm, self.missed) = (None, true);
        self.dur = Duration::from_secs(4);
    }
}

/// Кнопка на плашке.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    Close,
    Code,
    Edit,
    Link,
    /// выключить или включить микрофон
    Mic,
    Again(Duration),
    /// напомнить ещё раз через десять минут
    Later,
    /// кнопка программы под текстом
    Act(usize),
    /// поле ответа и стрелка «Отправить»
    Field,
    Send,
}

/// круглая кнопка микрофона
const MIC_W: f32 = 38.0;
const MIC_ON: &str = "M12 3.5a3 3 0 0 0-3 3V12a3 3 0 0 0 6 0V6.5a3 3 0 0 0-3-3M18 11.5a6 6 0 0 1-12 0M12 17.5v3";
const MIC_OFF: &str = "M9 9.5V12a3 3 0 0 0 4.8 2.4M15 11.5v-5a3 3 0 0 0-5.7-1.3M6 11.5a6 6 0 0 0 9.6 4.8M17.6 13.6a6 6 0 0 0 .4-2.1M12 17.5v3M4.5 4.5l15 15";
const MIC_C: Rgba = theme::hex(0xFF9F0A, 1.0);
const MIC_KEY: &str = "mic";
/// Поле ответа вырастает из кнопки столько секунд.
const GROW: f32 = 0.46;

/// ширина кнопки ссылки
const LINK_W: f32 = 116.0;

/// ответ из плашки: дальше в ключе — его номер
const ANSWER: &str = "answer|";
/// Чем кончилась отправка ответа.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sending {
    Going,
    Done,
    Failed,
}

const VOICE: &str = "voice";
/// скачивание обновления
const LOAD: &str = "update";
/// плашка голоса, которая висит так долго, — ожидание, мс
const WAITS: u64 = 45_000;
/// клетка Клоди на плашке голоса
const CELL: f32 = 2.7;
/// раскладка и Caps Lock
const BRIEF: &str = "brief";
const WAVE_H: f32 = 34.0;
const WAVE_W: f32 = 380.0;
/// плашка громкости и её полоска
const LEVEL_W: f32 = 290.0;
const LEVEL_H: f32 = 5.0;

/// Плашка самого Isle: «Скопировано», «Положено на полку»…
pub struct Status {
    pub title: String,
    pub sub: String,
    /// путь значка 24×24; пусто — плитка цвета `accent`
    pub icon: &'static str,
    pub accent: Rgba,
    pub action: Action,
    pub ms: u64,
    /// показать, даже если открыта панель (когда она свернётся)
    pub important: bool,
}

pub struct Toasts {
    pub cur: Option<Shown>,
    /// картинка вместо значка у следующей плашки `status`
    pub face: Option<Arc<Cover>>,
    queue: VecDeque<Shown>,
    /// ушедшие с экрана: их пора убрать у Windows
    pub gone: Vec<(u32, Launch)>,
    /// поверх полноэкранного окна: пропущенные напоминания ждут
    pub quiet: bool,
    /// повторы от того же отправителя подряд — «3 новых», а не очередь одинаковых
    repeats: HashMap<String, (u32, Instant, Vec<String>)>,
    /// когда погасить текущую; None — не гасим (курсор над плашкой)
    until: Option<Instant>,
    kit: Kit,
    title_fmt: IDWriteTextFormat,
    src_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    sub_italic: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    side_fmt: IDWriteTextFormat,
    mono_fmt: IDWriteTextFormat,
    /// пояснение к варианту ответа
    note_fmt: IDWriteTextFormat,
    check: ID2D1PathGeometry,
    since: Instant,
    bell: ID2D1PathGeometry,
    ring: [ID2D1PathGeometry; 4],
    cross: ID2D1PathGeometry,
    badge_fmt: IDWriteTextFormat,
    /// прежняя плашка, пока гаснет, и сколько секунд уже гаснет
    old: Option<Shown>,
    old_t: f32,
    /// секунд с появления текущей; `calm` — тот же отправитель: значок на месте, меняется только текст
    t: f32,
    calm: bool,
    /// курсор над плашкой: показывает крестик (плавно)
    over: bool,
    cross_a: f32,
    /// где полоска громкости сейчас: доезжает плавно
    bar: f32,
    /// докуда дошло кольцо скачивания (плавно)
    arc: motion::Glide,
    /// сколько ещё ждёт: «стопка» под плашкой (плавно)
    stack: f32,
    pub hover: Option<Btn>,
    /// поле ответа текущей плашки
    pub typing: Option<Edit>,
    /// недописанный ответ, который перебила другая плашка: чей и что
    pub draft: Option<(String, String)>,
    /// кнопки проявляются, когда нашлись
    acts_a: f32,
    /// секунд с появления кнопок или поля ответа и откуда поле вырастает
    grow: f32,
    seed: (f32, f32, f32),
    mics: [ID2D1PathGeometry; 2],
    go: ID2D1PathGeometry,
    up: ID2D1PathGeometry,
    /// Клоди на плашке голоса и его погода с нарядом; None — Клоди в настройках выключен
    buddy: Character,
    pub world: Option<Input>,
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
            face: None,
            gone: Vec::new(),
            queue: VecDeque::new(),
            repeats: HashMap::new(),
            until: None,
            kit: Kit::new(g)?,
            title_fmt: ui::one_line(g, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, left)?,
            src_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            note_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, left)?,
            sub_fmt: sub(DWRITE_FONT_STYLE_NORMAL)?,
            sub_italic: sub(DWRITE_FONT_STYLE_ITALIC)?,
            btn_fmt: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            side_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            mono_fmt: ui::one_line(g, 18.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            check: ui::geo(g, CHECK)?,
            since: Instant::now(),
            bell: ui::geo(g, BELL)?,
            ring: [ui::geo(g, DOME)?, ui::geo(g, CLAPPER)?, ui::geo(g, WAVES[0])?, ui::geo(g, WAVES[1])?],
            cross: ui::geo(g, CROSS)?,
            badge_fmt: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            old: None,
            old_t: 0.0,
            t: ENTER,
            calm: false,
            over: false,
            quiet: false,
            cross_a: 0.0,
            bar: 0.0,
            arc: Default::default(),
            stack: 0.0,
            hover: None,
            typing: None,
            draft: None,
            acts_a: 0.0,
            grow: GROW,
            seed: (0.0, 0.0, REPLY_W),
            mics: [ui::geo(g, MIC_ON)?, ui::geo(g, MIC_OFF)?],
            go: ui::geo(g, "M8 16L16 8M9.5 8H16v6.5")?,
            up: ui::geo(g, UP)?,
            buddy: Character::new(9),
            world: None,
        })
    }

    /// Новое уведомление. Возвращает true, если плашку надо показать сейчас (до этого ничего не показывали).
    pub fn push(&mut self, g: &Gfx, n: Note) -> bool {
        self.push_with(g, n, |_| {})
    }

    /// Плашка снимка: кнопка «Пометки», клик — показать файл.
    pub fn push_shot(&mut self, g: &Gfx, o: crate::shots::Outcome) -> bool {
        let n = crate::shots::note(&o);
        self.push_with(g, n, |s| {
            if let Some(p) = &o.saved {
                s.action = Action::Reveal(p.to_string_lossy().into_owned());
            }
            // «Снимок скопирован» и так про последний: счётчик ни к чему
            s.count = 1;
            // подпись «Снимок» повторяла заголовок и пряталась под кнопкой
            s.source.clear();
            s.edit = Some((o.shot, o.saved));
        })
    }

    fn push_with(&mut self, g: &Gfx, n: Note, more: impl FnOnce(&mut Shown)) -> bool {
        let key = format!("{}|{}", if n.app_id.is_empty() { &n.app } else { &n.app_id }, n.title);
        let now = Instant::now();
        let past: Vec<String>;
        let app_note = !n.app_id.is_empty();
        let count = {
            let e = self.repeats.entry(key.clone()).or_insert((0, now, Vec::new()));
            if !n.updated {
                let again = now.duration_since(e.1) < GROUP;
                e.0 = if again { e.0 + 1 } else { 1 };
                if !again {
                    e.2.clear();
                }
            } else {
                e.2.pop();
            }
            e.2.push(truncate(&n.body.split_whitespace().collect::<Vec<_>>().join(" "), 90));
            if e.2.len() > PAST {
                e.2.remove(0);
            }
            e.1 = now;
            past = e.2.clone();
            e.0.max(1)
        };
        self.repeats.retain(|_, (_, t, _)| now.duration_since(*t) < Duration::from_secs(120));
        let mut s = build(n, key, count);
        // у плашек самого Isle (снимок, VPN) клик делает своё дело, списка у них нет
        if app_note {
            s.past = past;
        }
        more(&mut s);
        // от того же отправителя: пока ищем кнопки нового сообщения, остаются прежние
        if !s.learn()
            && let Some(c) = self.cur.as_ref().filter(|c| c.key == s.key)
        {
            s.acts = c.acts.clone();
            s.dur = s.dur.max(c.dur);
        }
        // список уже раскрыт — новое сообщение встаёт в него
        if let Some(c) = self.cur.as_ref().filter(|c| c.key == s.key && c.listed) {
            s.list();
            s.dur = c.dur;
        }
        let open = s.listed;
        self.measure(g, &mut s, open);
        if let Some(cur) = &self.cur
            && cur.key == s.key
        {
            // тот же отправитель — меняем текст на месте, значок не мигает
            let same = match (&s.logo, &cur.logo) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if same {
                s.icon = cur.icon.clone();
            }
            self.change(Some(s), same);
            self.load_icon(g);
            return false;
        }
        self.queue.retain(|q| q.key != s.key);
        self.queue.push_back(s);
        // ждёт слишком много (долго открыта панель) — самые старые остаются в центре уведомлений Windows
        while self.queue.len() > QUEUE
            && let Some(i) = self.queue.iter().position(|q| q.id.is_some())
        {
            self.queue.remove(i);
        }
        self.cur.is_none()
    }

    /// Вопрос Claude Code: у каждого своя плашка, вместо значка — Клоди.
    pub fn push_ask(&mut self, g: &Gfx, q: crate::claude::Question) -> bool {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let mut s = Shown {
            key: format!("claude|{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
            title: q.title,
            sub: q.text,
            source: if q.place.is_empty() { "Claude Code".into() } else { truncate(&q.place, 24) },
            acts: q.acts,
            buddy: self.world.is_some().then_some(Mood::Attention),
            mono: Some(("C".into(), theme::hex(0xD97757, 1.0))),
            dur: Duration::from_secs(q.secs),
            ..blank()
        };
        self.measure(g, &mut s, false);
        self.queue.push_back(s);
        self.cur.is_none()
    }

    /// Панель открыта слишком долго — вопросы Claude отпускаем: он спросит у себя.
    pub fn let_go(&mut self) {
        self.queue.retain(|q| !q.asked() || q.at.elapsed() < ASK_WAIT);
    }

    /// Нашлись кнопки текущей плашки — вернуть её новый размер.
    pub fn arrived(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        let mut c = self.cur.take()?;
        let had = !c.acts.buttons.is_empty();
        let new = c.learn();
        let size = new.then(|| {
            let open = c.open;
            self.measure(g, &mut c, open);
            (c.w, c.h)
        });
        self.cur = Some(c);
        if new {
            if !had {
                (self.acts_a, self.grow) = (0.0, 0.0);
            }
            if self.until.is_some() {
                self.restart();
            }
        }
        size
    }

    /// Открыть поле ответа.
    pub fn write(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        let mut e = Edit::new(g, true, 13.0, REPLY_W, SEND, (11.0, 8.0), "Ответ…").ok()?;
        e.focus(true);
        // начатый ответ этому же человеку
        if let Some((_, t)) = self.draft.take_if(|d| self.cur.as_ref().is_some_and(|c| c.key == d.0)) {
            e.insert(&t, false);
        }
        self.typing = Some(e);
        (self.acts_a, self.grow) = (0.0, 0.0);
        if let Some(c) = &self.cur {
            let at = c.acts.buttons.iter().position(|b| b.what == What::Write);
            self.seed = at.and_then(|i| c.spots.get(i).copied()).unwrap_or((0.0, 0.0, REPLY_W));
        }
        self.until = None;
        self.refit(g)
    }

    /// Вернуться от поля ответа к кнопкам.
    pub fn unwrite(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        self.typing.take()?;
        (self.acts_a, self.grow) = (0.0, 0.0);
        self.restart();
        self.refit(g)
    }

    /// Клавиатура ушла другому окну: текст остаётся, плашка ждёт ещё немного.
    pub fn blur(&mut self) {
        if let Some(e) = &mut self.typing {
            e.focus(false);
            let wait = if e.text().trim().is_empty() { 8 } else { 45 };
            self.until = Some(Instant::now() + Duration::from_secs(wait));
        }
    }

    /// Поле ответа открыто и в нём клавиатура.
    pub fn writes(&self) -> bool {
        self.typing.as_ref().is_some_and(|e| e.focused)
    }

    pub fn char(&mut self, g: &Gfx, c: char) -> Option<(f64, f64)> {
        self.typing.as_mut()?.char(c);
        self.refit(g)
    }

    pub fn key(&mut self, g: &Gfx, vk: u16, ctrl: bool, shift: bool, hwnd: windows::Win32::Foundation::HWND) -> Option<(f64, f64)> {
        self.typing.as_mut()?.key(vk, ctrl, shift, hwnd);
        self.refit(g)
    }

    /// Мышь в поле ответа: координаты — как у `btn_at`.
    pub fn field_down(&mut self, x: f32, y: f32, shift: bool) {
        let Some(c) = &self.cur else { return };
        let (l, t) = (c.w as f32 / 2.0 + x - PAD - TILE - GAP, y - acts_top(c));
        if let Some(e) = &mut self.typing {
            e.focus(true);
            e.down(l, t, shift);
            self.until = None;
        }
    }

    /// Мышь тянет выделение в поле ответа.
    pub fn field_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(c) = &self.cur else { return false };
        let (l, t) = (c.w as f32 / 2.0 + x - PAD - TILE - GAP, y - acts_top(c));
        self.typing.as_mut().is_some_and(|e| e.dragging() && e.drag(l, t))
    }

    fn refit(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        if let Some(e) = &mut self.typing {
            e.fit(SEND, REPLY_MAX);
        }
        let mut c = self.cur.take()?;
        let open = c.open;
        self.measure(g, &mut c, open);
        let size = (c.w, c.h);
        self.cur = Some(c);
        Some(size)
    }

    /// Сменить плашку: прежняя начинает гаснуть, новая — появляться.
    fn change(&mut self, s: Option<Shown>, calm: bool) {
        if s.as_ref().map(|s| &s.key) != self.cur.as_ref().map(|c| &c.key) {
            if let (Some(e), Some(c)) = (self.typing.take(), &self.cur) {
                let t = e.text();
                if !t.trim().is_empty() {
                    self.draft = Some((c.key.clone(), t));
                }
            }
            (self.acts_a, self.grow) = (1.0, GROW);
        }
        self.old = std::mem::replace(&mut self.cur, s);
        if let Some(o) = self.old.as_ref().filter(|o| o.read)
            && let Some(id) = o.id.filter(|id| self.cur.as_ref().is_none_or(|c| c.id != Some(*id)))
        {
            self.gone.push((id, o.launch.clone()));
        }
        self.old_t = 0.0;
        self.t = if self.old.is_some() && !calm { -AFTER_OLD } else { 0.0 };
        self.calm = calm;
        self.hover = None;
        self.restart();
        // курсор уже стоит на плашке — не гасим и новую
        if self.writes() || self.over && self.cur.is_some() && !self.ringing() {
            self.until = None;
        }
    }

    /// Такт движения.
    pub fn step(&mut self, dt: f32) {
        self.t = (self.t + dt).min(ENTER);
        if self.old.is_some() {
            self.old_t += dt;
            if self.old_t >= LEAVE {
                self.old = None;
            }
        }
        if let (Some(mood), Some(world)) = (self.cur.as_ref().and_then(|c| c.buddy), self.world) {
            let wave = self.cur.as_ref().and_then(|c| c.wave.as_ref());
            let voice = wave.and_then(|w| w.lock().ok()).map_or(0.0, |w| w.now());
            self.buddy.step(dt as f64, &Input { mood, voice, ..world });
        }
        motion::toward(&mut self.acts_a, 1.0, 13.0, dt);
        self.grow = (self.grow + dt).min(GROW);
        let (cross, stack, bar) = (self.cross_to(), self.stack_to(), self.bar_to());
        motion::toward(&mut self.cross_a, cross, 16.0, dt);
        motion::toward(&mut self.stack, stack, 11.0, dt);
        motion::toward(&mut self.bar, bar, 22.0, dt);
        if let Some(p) = self.cur.as_ref().and_then(|c| c.ring) {
            self.arc.step(p, dt);
        }
    }

    fn bar_to(&self) -> f32 {
        self.cur.as_ref().and_then(|c| c.level).unwrap_or(self.bar)
    }

    fn cross_to(&self) -> f32 {
        (self.over && self.cur.is_some() && !self.ringing() && !self.missed()) as u8 as f32
    }

    fn stack_to(&self) -> f32 {
        if self.cur.is_some() { self.queue.len().min(2) as f32 } else { 0.0 }
    }

    pub fn animating(&self) -> bool {
        self.old.is_some()
            || self.ringing()
            || self.cur.as_ref().is_some_and(|c| c.wave.is_some() || c.buddy.is_some() || c.ring.is_some())
            || (self.cur.is_some() && self.t < ENTER)
            || (self.cur.is_some() && (self.acts_a != 1.0 || self.grow < GROW))
            || self.cross_a != self.cross_to()
            || self.stack != self.stack_to()
            || self.bar != self.bar_to()
    }

    /// На острове ещё есть что рисовать.
    pub fn visible(&self) -> bool {
        self.cur.is_some() || self.old.is_some()
    }

    /// «Стопка» под плашкой: 0…2.
    pub fn stack(&self) -> f32 {
        self.stack
    }

    /// Плашка самого Isle — в очередь. `true` — сейчас ничего не показывается.
    pub fn status(&mut self, g: &Gfx, s: Status) -> bool {
        let swatch = s.icon.is_empty().then_some(s.accent);
        let mut n = Shown {
            key: format!("isle|{}", s.title),
            title: s.title,
            sub: s.sub,
            action: s.action,
            glyph: ui::geo(g, s.icon).ok().map(|i| (i, s.accent)),
            live: lively(s.icon),
            swatch,
            logo: self.face.take(),
            dur: Duration::from_millis(s.ms),
            ..blank()
        };
        self.measure(g, &mut n, false);
        // та же плашка ещё ждёт — вторая такая же не нужна
        self.queue.retain(|q| q.key != n.key);
        self.queue.push_back(n);
        self.cur.is_none()
    }

    /// Плашка скачивания обновления с кольцом. `true` — сейчас ничего не показывается.
    pub fn load_start(&mut self, g: &Gfx, title: String, icon: &str) -> bool {
        self.load_end();
        self.arc = Default::default();
        let mut n = Shown {
            key: LOAD.into(),
            title,
            // меряем по самой длинной подписи: ширина потом не прыгает
            sub: crate::update::INSTALLING.into(),
            glyph: ui::geo(g, icon).ok().map(|i| (i, theme::FG)),
            ring: Some(0.0),
            dur: Duration::from_secs(600),
            ..blank()
        };
        self.measure(g, &mut n, false);
        n.sub = "Скачиваю…".into();
        self.queue.push_back(n);
        self.cur.is_none()
    }

    /// Скачалось ещё. `true` — плашка на экране, нужен кадр. Закрыли её — заново не показываем.
    pub fn load_step(&mut self, p: f32, sub: String) -> bool {
        let on = self.cur.as_ref().is_some_and(|c| c.key == LOAD);
        if let Some(c) = self.cur.iter_mut().chain(&mut self.queue).find(|c| c.key == LOAD) {
            (c.ring, c.sub) = (Some(p), sub);
        }
        on
    }

    /// Скачивание кончилось. `true` — его плашка на экране: пора показать следующую.
    pub fn load_end(&mut self) -> bool {
        self.queue.retain(|q| q.key != LOAD);
        self.cur.as_ref().is_some_and(|c| c.key == LOAD)
    }

    /// Мгновенная плашка (раскладка, Caps Lock): сменяет такую же на месте (`true`), иначе встаёт первой,
    /// а нынешняя покажется снова после неё. Диктовку не перебивает.
    pub fn brief(&mut self, g: &Gfx, s: Status) -> bool {
        let n = Shown {
            key: BRIEF.into(),
            title: s.title,
            sub: s.sub,
            glyph: ui::geo(g, s.icon).ok().map(|i| (i, s.accent)),
            dur: Duration::from_millis(s.ms),
            ..blank()
        };
        self.put_brief(g, n)
    }

    /// Громкость поменяли не из Isle: полоска, пока крутят — та же плашка.
    pub fn volume(&mut self, g: &Gfx, level: f32, muted: bool) -> bool {
        let level = if muted { 0.0 } else { level.clamp(0.0, 1.0) };
        let (title, icon) = if muted {
            ("Звук выключен", crate::controls::MUTE)
        } else {
            ("Громкость", crate::controls::VOLUME)
        };
        let source = if muted {
            String::new()
        } else {
            format!("{}\u{a0}%", (level * 100.0).round())
        };
        let glyph = ui::geo(g, icon).ok().map(|i| (i, if muted { theme::MUTED } else { theme::FG }));
        if let Some(c) = self.cur.as_mut().filter(|c| c.level.is_some()) {
            (c.title, c.source, c.glyph, c.level) = (title.into(), source, glyph, Some(level));
            self.restart();
            return true;
        }
        self.bar = level;
        let n = Shown {
            key: BRIEF.into(),
            title: title.into(),
            source,
            glyph,
            level: Some(level),
            dur: Duration::from_millis(1300),
            ..blank()
        };
        self.put_brief(g, n)
    }

    fn put_brief(&mut self, g: &Gfx, mut n: Shown) -> bool {
        // пишут ответ: переключили раскладку или громкость — поле не закрываем
        if self.typing.is_some() {
            return true;
        }
        self.measure(g, &mut n, false);
        self.queue.retain(|q| q.key != BRIEF);
        match self.cur.as_ref().map(|c| c.key.as_str()) {
            Some(BRIEF) => {
                self.change(Some(n), true);
                return true;
            }
            Some(VOICE) => return true,
            // итог ответа важнее раскладки, а «Отправляю…» из очереди вернулось бы уже неправдой
            Some(k) if k.starts_with(ANSWER) => return true,
            // вопрос Claude ждёт ответа недолго — не отодвигаем
            Some(_) if self.cur.as_ref().is_some_and(Shown::asked) => return true,
            // пропущенное напоминание вернёт в очередь `next`
            Some(_) => {
                self.queue.extend(self.cur.clone().filter(|c| !c.missed));
                // плашка ещё вернётся — из центра уведомлений Windows её не убираем
                if let Some(c) = self.cur.as_mut().filter(|c| !c.missed) {
                    c.read = false;
                }
            }
            None => {}
        }
        self.queue.push_front(n);
        false
    }

    /// Кто слушает микрофон; справа — круглая кнопка, которая его выключает. `true` — плашка уже на экране.
    pub fn mic(&mut self, g: &Gfx, names: &str, off: bool) -> bool {
        let title = if names.is_empty() {
            "Микрофон".into()
        } else {
            format!("Микрофон: {names}")
        };
        let mut n = Shown {
            key: MIC_KEY.into(),
            title: truncate(&title, 60),
            sub: if off {
                "Выключен. Кнопка справа включит обратно"
            } else {
                "Кнопка справа выключит его во всей системе"
            }
            .into(),
            glyph: ui::geo(g, if off { MIC_OFF } else { MIC_ON })
                .ok()
                .map(|i| (i, if off { theme::status::ERROR } else { MIC_C })),
            mic: Some(off),
            dur: Duration::from_secs(5),
            ..blank()
        };
        self.measure(g, &mut n, false);
        self.queue.retain(|q| q.key != MIC_KEY);
        if self.cur.as_ref().is_some_and(|c| c.key == MIC_KEY) {
            self.change(Some(n), true);
            return true;
        }
        self.queue.push_back(n);
        false
    }

    /// Микрофон отпустили — плашка о нём, если ещё ждёт, уже не нужна.
    pub fn mic_done(&mut self) {
        self.queue.retain(|q| q.key != MIC_KEY);
    }

    /// Плашка диктовки: одна на всё, сменяется на месте («Слушаю…» → «Распознаю…» → текст).
    /// `true` — показывается уже она, острову пора под новый размер.
    pub fn voice(&mut self, g: &Gfx, s: Status, wave: Option<SharedWave>) -> bool {
        let buddy = match () {
            _ if wave.is_some() => Some(Mood::Listening),
            // столько ждут только ответа: «Распознаю…», «Думаю…»
            _ if s.ms >= WAITS => Some(Mood::Thinking),
            _ if s.icon == DONE => Some(Mood::Done),
            _ => None,
        };
        let mut n = Shown {
            key: VOICE.into(),
            buddy: buddy.filter(|_| self.world.is_some()),
            title: s.title,
            sub: s.sub,
            action: s.action,
            glyph: ui::geo(g, s.icon).ok().map(|i| (i, s.accent)),
            dur: Duration::from_millis(s.ms),
            wave,
            ..blank()
        };
        self.measure(g, &mut n, false);
        self.queue.retain(|q| q.key != VOICE);
        if self.cur.as_ref().is_some_and(|c| c.key == VOICE) {
            self.change(Some(n), true);
            return true;
        }
        self.queue.push_front(n);
        false
    }

    /// Плашка диктовки больше не нужна: дальше разговор идёт на панели.
    pub fn drop_voice(&mut self) {
        self.queue.retain(|q| q.key != VOICE);
        if self.cur.as_ref().is_some_and(|c| c.key == VOICE) {
            self.change(None, false);
        }
    }

    /// На экране плашка диктовки с идущей записью.
    pub fn listening(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.wave.is_some())
    }

    /// Звонок таймера или напоминания: впереди всей очереди. `repeat` — длительность таймера для кнопки «Ещё раз»,
    /// `at` — который час, для пропущенного напоминания.
    pub fn alarm(&mut self, g: &Gfx, title: &str, sub: &str, repeat: Option<Duration>, at: &str) {
        // прежнее напоминание ещё звенит — новое его не затирает
        self.miss(g);
        self.queue.retain(|q| q.alarm.is_none());
        let mut n = Shown {
            key: "alarm".into(),
            title: title.into(),
            sub: truncate(sub, 160),
            later: repeat.is_none().then(|| (sub.to_string(), at.to_string())),
            alarm: Some(repeat),
            glyph: ui::geo(g, BELL).ok().map(|i| (i, ALARM)),
            live: Live::Bell,
            dur: crate::alarm::MAX,
            ..blank()
        };
        self.measure(g, &mut n, false);
        self.queue.push_front(n);
        self.since = Instant::now();
    }

    /// Для снимков: звонок и появление начались `s` секунд назад.
    #[cfg(test)]
    pub fn rewind(&mut self, s: f32) {
        self.since = Instant::now() - Duration::from_secs_f32(s);
        self.t = s.min(ENTER);
    }

    pub fn ringing(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.alarm.is_some())
    }

    /// Звонок замолчал сам: напоминания остаются тихими плашками. Новый размер той, что на экране.
    pub fn miss(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        for i in 0..self.queue.len() {
            let mut q = self.queue[i].clone();
            q.miss();
            self.measure(g, &mut q, false);
            self.queue[i] = q;
        }
        let mut c = self.cur.take_if(|c| c.alarm.is_some() && c.later.is_some())?;
        c.miss();
        self.measure(g, &mut c, false);
        let size = (c.w, c.h);
        self.cur = Some(c);
        self.restart();
        Some(size)
    }

    /// На экране пропущенное напоминание.
    pub fn missed(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.missed)
    }

    /// Пропущенное увидели: больше не возвращать.
    pub fn seen(&mut self) {
        if let Some(c) = &mut self.cur {
            c.missed = false;
        }
    }

    /// Чёлка свободна, а пропущенное ждёт показа.
    pub fn owes(&self) -> bool {
        !self.quiet && self.cur.is_none() && self.queue.iter().any(|q| q.missed)
    }

    /// Звонок выключили раньше, чем до него дошла очередь.
    pub fn drop_alarms(&mut self) {
        self.queue.retain(|q| q.alarm.is_none());
    }

    /// Несколько сообщений от одного отправителя — раскрыть их списком. Возвращает новый размер;
    /// раскрывать нечего или уже раскрыто — `None`.
    pub fn unfold(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        let mut c = self.cur.take_if(|c| c.past.len() > 1 && !c.listed && c.alarm.is_none())?;
        c.list();
        self.measure(g, &mut c, true);
        let size = (c.w, c.h);
        self.cur = Some(c);
        // строки проявляются заново, значок остаётся на месте
        (self.t, self.calm) = (0.0, true);
        self.until = None;
        Some(size)
    }

    /// Кнопка под точкой. Координаты — от верхнего края и от середины плашки: она всегда по центру острова.
    pub fn btn_at(&self, x: f32, y: f32) -> Option<Btn> {
        let c = self.cur.as_ref()?;
        let (w, h) = (c.w as f32, c.h as f32);
        let x = x + w / 2.0;
        let mid = (y - h / 2.0).abs() <= BTN / 2.0;
        if let Some((btn, _)) = c.repeat_btn() {
            let l = w - PAD - BTN - BTN_GAP - AGAIN_W;
            return ((l..l + AGAIN_W).contains(&x) && mid).then_some(btn);
        }
        if c.alarm.is_none() && c.mic.is_none() && x >= w - CLOSE - 12.0 && y <= CLOSE + 10.0 {
            return Some(Btn::Close);
        }
        // между кнопками и чуть мимо них — не клик по плашке: промах открыл бы программу
        let (ax, ay) = (x - PAD - TILE - GAP, y - acts_top(c));
        if c.acts_h > 0.0 && ay >= -4.0 {
            if let Some(e) = &self.typing {
                return Some(if ax > REPLY_W && ay >= e.height() - SEND - 3.0 {
                    Btn::Send
                } else {
                    Btn::Field
                });
            }
            let i = c
                .spots
                .iter()
                .position(|&(l, t, bw)| (l - 2.0..l + bw + 3.0).contains(&ax) && (t - 3.0..t + ACT_H + 3.0).contains(&ay));
            if i.is_some() {
                return i.map(Btn::Act);
            }
        }
        let (btn, _, bw) = c.side_btn()?;
        let l = w - PAD - bw;
        if btn == Btn::Mic {
            return (x >= l - 6.0).then_some(btn);
        }
        ((l - 2.0..l + bw + 2.0).contains(&x) && (y - code_y(c) - SIDE_H / 2.0).abs() <= SIDE_H / 2.0 + 3.0).then_some(btn)
    }

    /// Доля красного в фоне звенящей чёлки: 1 → 0 → 1 за секунду.
    pub fn pulse(&self) -> f32 {
        wave(self.since, 1.04)
    }

    /// Следующая из очереди. None — очередь пуста, чёлка возвращается.
    pub fn next(&mut self, g: &Gfx) -> Option<(f64, f64)> {
        self.queue.retain(|q| q.id.is_none() || q.at.elapsed() < STALE);
        // пропущенное напоминание уступает новым плашкам и возвращается после них
        if self.missed() {
            self.queue.extend(self.cur.clone());
        }
        let i = self.queue.iter().position(|q| !q.missed).or((!self.quiet).then_some(0));
        let mut n = i.and_then(|i| self.queue.remove(i));
        // пока ждала очереди, кнопки уже нашлись
        if let Some(s) = &mut n
            && s.learn()
        {
            self.measure(g, s, false);
        }
        self.change(n, false);
        self.load_icon(g);
        self.cur.as_ref().map(|c| (c.w, c.h))
    }

    /// Плашка уходит (кончились или открыли панель). Что ждёт в очереди — остаётся и покажется, когда панель свернётся.
    pub fn hide(&mut self) {
        // напоминание, которое ещё не закрыли, покажется снова
        if let Some(c) = self.cur.clone().filter(|c| c.missed || c.alarm.is_some() && c.later.is_some()) {
            self.queue.push_front(c);
        }
        if self.cur.is_some() {
            self.change(None, false);
        }
        self.over = false;
        self.until = None;
    }

    pub fn waiting(&self) -> usize {
        self.queue.iter().filter(|q| !(self.quiet && q.missed)).count()
    }

    fn restart(&mut self) {
        // когда ждёт много — не задерживаем
        let hurry = self.queue.len() >= 3;
        self.until = self.cur.as_ref().map(|c| {
            Instant::now()
                + if hurry && c.alarm.is_none() && !c.asked() && !c.key.starts_with(ANSWER) {
                    c.dur.min(Duration::from_secs(3))
                } else {
                    c.dur
                }
        });
    }

    /// Курсор над плашкой — не гасим и раскрываем весь текст; ушёл — ещё 2,5 с на дочитать.
    /// Возвращает новый размер, если он поменялся.
    pub fn hold(&mut self, g: &Gfx, on: bool) -> Option<(f64, f64)> {
        self.over = on;
        // звонок гаснет только сам или по клику
        if self.cur.is_none() || self.ringing() || self.listening() || self.answering() {
            return None;
        }
        if on {
            self.until = None;
        } else if self.until.is_none() && !self.writes() {
            // вопрос Claude с курсора не торопим: пока ответа нет, он стоит
            let ms = if self.cur.as_ref().is_some_and(|c| c.asked()) { 15_000 } else { 2500 };
            self.until = Some(Instant::now() + Duration::from_millis(ms));
        }
        let c = self.cur.as_ref()?;
        if c.listed || c.open == on || (on && c.full_h <= c.h + 1.0) {
            return None;
        }
        let mut c = self.cur.take()?;
        self.measure(g, &mut c, on);
        let size = (c.w, c.h);
        self.cur = Some(c);
        Some(size)
    }

    /// Размер плашки по настоящей ширине текста; `open` — со всеми строками.
    fn measure(&self, g: &Gfx, c: &mut Shown, open: bool) {
        let side = match (c.repeat_btn(), c.side_btn()) {
            (Some(_), _) => BTN + BTN_GAP + AGAIN_W + 12.0,
            (_, Some((_, _, bw))) => bw + 12.0,
            _ => 0.0,
        };
        let source = if c.source.is_empty() {
            0.0
        } else {
            measure(g, &c.source, &self.src_fmt).min(SRC_MAX) + 14.0
        };
        let head = measure(g, &c.title, &self.title_fmt) + self.badge_w(g, c) + source;
        let fixed = PAD * 2.0 + TILE + GAP + 4.0;
        let room = MAX_W - fixed - side;
        let body = measure(g, &c.sub, &self.sub_fmt).min(room);
        // короткая плашка самого Isle — без лишней ширины
        let min = if c.wave.is_some() {
            WAVE_W
        } else if c.level.is_some() {
            LEVEL_W
        } else if c.id.is_none() && c.source.is_empty() {
            220.0
        } else {
            MIN_W
        };
        // вверх: на полпикселя уже — и последнее слово ушло бы на вторую строку
        let mut w = (fixed + head.max(body) + side).ceil().clamp(min, MAX_W);
        let typing = self.typing.as_ref().filter(|_| self.cur.as_ref().is_none_or(|n| n.key == c.key));
        c.spots.clear();
        c.acts_h = 0.0;
        if let Some(e) = typing {
            w = MAX_W;
            c.acts_h = ACT_TOP + e.height();
        } else if !c.acts.buttons.is_empty() {
            let room = MAX_W - PAD * 2.0 - TILE - GAP;
            let wide: Vec<f32> = c
                .acts
                .buttons
                .iter()
                .map(|b| {
                    let extra = if b.what == What::Open { 12.0 } else { 0.0 };
                    match b.row {
                        Some(_) => room,
                        None => (measure(g, &b.label, &self.side_fmt).ceil() + ACT_PAD * 2.0 + extra).clamp(46.0, ACT_MAX),
                    }
                })
                .collect();
            let (mut spots, used, h) = flow(&wide, room);
            w = w.max((used + PAD * 2.0 + TILE + GAP).ceil()).min(MAX_W);
            justify(&mut spots, w - PAD * 2.0 - TILE - GAP);
            c.spots = spots;
            c.acts_h = ACT_TOP + h;
        }
        let line = |max: u32| sub_h(g, &c.sub, &self.sub_fmt, w - fixed - side, max);
        let h = |sub: f32| {
            if sub > 0.0 {
                (PAD_Y * 2.0 + HEAD_H + sub).max(TILE + 24.0)
            } else {
                TILE + 18.0
            }
        };
        let wave = if c.wave.is_some() { WAVE_H + 6.0 } else { 0.0 };
        let wave = wave + c.acts_h;
        c.full_h = (h(line(LINES_OPEN)) + wave).ceil() as f64;
        c.w = w as f64;
        c.h = if open { c.full_h } else { (h(line(LINES)) + wave).ceil() as f64 };
        c.open = open;
    }

    fn badge_w(&self, g: &Gfx, c: &Shown) -> f32 {
        if c.count < 2 {
            0.0
        } else {
            measure(g, &badge(c), &self.badge_fmt).max(8.0) + 12.0 + 8.0
        }
    }

    /// Ответ `n` отправляется: плашка остаётся на месте с его текстом, а потом говорит, чем кончилось.
    /// `n` = 0 — итог известен сразу, без «Отправляю…».
    /// None — её уже закрыли: про итог скажет обычная плашка.
    pub fn answer(&mut self, g: &Gfx, n: usize, state: Sending, title: &str, sub: Option<&str>) -> Option<(f64, f64)> {
        let key = format!("{ANSWER}{n}");
        let cur = self.cur.as_ref()?;
        let same = cur.key == key;
        if state != Sending::Going && n != 0 && !same {
            return None;
        }
        let (icon, color, secs) = match state {
            // дольше минуты ни один путь не ждёт
            Sending::Going => (UP, theme::FG, 60),
            Sending::Done => (CHECK, theme::status::SUCCESS, 3),
            Sending::Failed => (crate::INFO, theme::status::ERROR, 6),
        };
        let mut s = Shown {
            key,
            title: title.into(),
            sub: sub.map_or_else(|| cur.sub.clone(), String::from),
            glyph: ui::geo(g, icon).ok().map(|i| (i, color)),
            live: lively(icon),
            ring: (state == Sending::Going).then_some(0.0),
            dur: Duration::from_secs(secs),
            ..blank()
        };
        self.measure(g, &mut s, false);
        if state == Sending::Going {
            self.arc = Default::default();
        }
        let size = (s.w, s.h);
        // сообщение сперва гаснет, а итог сменяет «Отправляю…» на месте
        self.change(Some(s), same);
        // курсор остался на месте кнопки — итог всё равно погаснет сам
        self.restart();
        Some(size)
    }

    /// На экране — отправка ответа или её итог.
    fn answering(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| c.key.starts_with(ANSWER))
    }

    /// Время текущей вышло?
    pub fn expired(&self) -> bool {
        if self.missed() && !self.quiet && self.queue.iter().all(|q| q.missed) {
            return false;
        }
        // долгое скачивание не держит за собой чужие уведомления
        let loads = self.cur.as_ref().is_some_and(|c| c.key == LOAD && c.at.elapsed() > Duration::from_secs(8));
        if loads && self.until.is_some() && !self.queue.is_empty() {
            return true;
        }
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
        self.old = None;
        if let Some(c) = &mut self.cur {
            c.icon = None;
        }
        self.load_icon(g);
    }

    /// Нарисовать плашки: уходящую и текущую. `cx` — середина острова, `y` — его верх.
    /// `width` — ширина острова сейчас: пока он уже плашки, содержимое уменьшено вместе с ним и край его не режет.
    pub fn draw(&self, g: &Gfx, cx: f32, y: f32, width: f32, alpha: f32) {
        let fit = |c: &Shown| (width / c.w.max(1.0) as f32).clamp(0.5, 1.0);
        let swap = self.old.is_some() && self.cur.is_some();
        if let Some(o) = &self.old {
            let p = motion::out(span(self.old_t, 0.0, LEAVE));
            // без замены — гаснет на месте и чуть сжимается вместе с островом
            let (dy, s) = if swap { (-12.0 * p, 1.0) } else { (0.0, 1.0 - 0.05 * p) };
            placed(g, s * fit(o), 0.0, (cx, y), (0.0, dy), || {
                self.one(g, o, cx, y, alpha * (1.0 - p), ENTER, false)
            });
        }
        if let Some(c) = &self.cur {
            placed(g, fit(c), 0.0, (cx, y), (0.0, 0.0), || self.one(g, c, cx, y, alpha, self.t, true));
        }
    }

    /// Одна плашка; `t` — сколько секунд назад появилась, `live` — текущая (с кнопками под курсором).
    fn one(&self, g: &Gfx, c: &Shown, cx: f32, y: f32, alpha: f32, t: f32, live: bool) {
        if alpha <= 0.01 {
            return;
        }
        let k = &self.kit;
        // выше — всё как у плашки без кнопок, они отдельной полосой снизу
        let (w, h) = (c.w as f32, c.h as f32 - c.acts_h);
        let x = cx - w / 2.0;
        let calm = live && self.calm;
        // части появляются одна за другой: значок, заголовок, текст
        let part = |delay: f32| {
            let p = motion::out(span(t, delay, 0.34));
            (alpha * p, 10.0 * (1.0 - p))
        };
        let tl = x + PAD;
        // у раскрытой длинной плашки значок остаётся у верхних строк
        let tt = y + ((h - TILE) / 2.0).min(PAD_Y + 9.0);
        let (ia, is) = if calm {
            (alpha, 1.0)
        } else {
            (alpha * span(t, 0.03, 0.16), 0.55 + 0.45 * motion::back(span(t, 0.03, 0.42)))
        };
        placed(g, is, 0.0, (tl + TILE / 2.0, tt + TILE / 2.0), (0.0, 0.0), || self.tile(g, c, tl, tt, ia, t));

        let left = tl + TILE + GAP;
        let mut right = x + w - PAD;
        if let Some((_, label)) = c.repeat_btn() {
            let (a, _) = part(0.2);
            let (dl, bt) = (right - BTN, y + (h - BTN) / 2.0);
            k.fill_round(g, dl, bt, BTN, BTN, BTN / 2.0, theme::FG, a);
            k.icon(g, &self.check, dl + 8.0, bt + 8.0, 16.0, 2.4, theme::hex(0x08080A, 1.0), a);
            let al = dl - BTN_GAP - AGAIN_W;
            k.fill_round(g, al, bt, AGAIN_W, BTN, BTN / 2.0, theme::hex(0x2C2C33, 1.0), a);
            k.text(g, label, &self.btn_fmt, gfx::rect(al, bt, al + AGAIN_W, bt + BTN), theme::FG, a);
            right = al - 10.0;
        }
        let sub_right = c.side_btn().map_or(right, |b| right - b.2 - 12.0);
        let block = if c.level.is_some() {
            HEAD_H + 7.0 + LEVEL_H
        } else if c.sub.is_empty() {
            HEAD_H
        } else {
            h - PAD_Y * 2.0
        };
        let top = y + (h - block) / 2.0;

        // заголовок, «+N», источник
        let (ta, td) = part(0.07);
        let src_w = if c.source.is_empty() {
            0.0
        } else {
            measure(g, &c.source, &self.src_fmt).min(SRC_MAX) + 14.0
        };
        let cross = if live && !c.missed && c.mic.is_none() { self.cross_a } else { 0.0 };
        let badge_w = self.badge_w(g, c);
        // крестику под курсором уступает место источник, а если его нет — конец заголовка
        let spare = src_w.max(if c.alarm.is_none() { (CLOSE - 6.0) * cross } else { 0.0 });
        let title_w = measure(g, &c.title, &self.title_fmt).min(right - left - spare - badge_w).max(0.0);
        k.text(
            g,
            &c.title,
            &self.title_fmt,
            gfx::rect(left, top + td, left + title_w + 1.0, top + td + HEAD_H),
            theme::FG,
            ta,
        );
        if badge_w > 0.0 {
            let (bl, bt, bw) = (left + title_w + 8.0, top + td + 2.0, badge_w - 8.0);
            // счётчик подпрыгивает при каждом новом сообщении
            let pop = if calm {
                1.0 + 0.35 * (span(t, 0.0, 0.4) * std::f32::consts::PI).sin()
            } else {
                1.0
            };
            placed(g, pop, 0.0, (bl + bw / 2.0, bt + 8.5), (0.0, 0.0), || {
                k.fill_round(g, bl, bt, bw, 17.0, 8.5, theme::accent(), ta);
                k.text(
                    g,
                    &badge(c),
                    &self.badge_fmt,
                    gfx::rect(bl, bt, bl + bw, bt + 17.0),
                    theme::hex(0x08080A, 1.0),
                    ta,
                );
            });
        }
        if src_w > 0.0 {
            // точка запаса: ровно по мерке текст порой обрезается многоточием
            let r = gfx::rect(right - src_w + 13.0, top + td, right, top + td + HEAD_H);
            k.text(g, &c.source, &self.src_fmt, r, theme::MUTED, ta * (1.0 - cross * 1.6).max(0.0));
        }
        if cross > 0.01 && c.alarm.is_none() {
            let (l, t) = (x + w - CLOSE - 10.0, y + 9.0);
            let on = self.hover == Some(Btn::Close);
            k.circle(
                g,
                l + CLOSE / 2.0,
                t + CLOSE / 2.0,
                CLOSE / 2.0,
                theme::hex(if on { 0x3A3A43 } else { 0x26262C }, 1.0),
                alpha * cross,
            );
            k.icon(
                g,
                &self.cross,
                l + 4.0,
                t + 4.0,
                14.0,
                2.0,
                if on { theme::FG } else { theme::CHIP_FG },
                alpha * cross,
            );
        }

        // текст
        let (sa, sd) = part(if calm { 0.05 } else { 0.13 });
        if !c.sub.is_empty() {
            let fmt = if c.sub_placeholder { &self.sub_italic } else { &self.sub_fmt };
            let wide: Vec<u16> = c.sub.encode_utf16().collect();
            // под курсором текст белеет: плашка живая, по клику откроется (как `SetToastHover` в C#)
            let sub = if c.alarm.is_some() {
                SUB_ALARM
            } else if !matches!(c.action, Action::None) {
                let m = |v: f32| v + (1.0 - v) * cross;
                (m(SUB.0), m(SUB.1), m(SUB.2), 1.0)
            } else {
                SUB
            };
            let r = gfx::rect(left, top + HEAD_H + sd, sub_right, top + block + sd + 1.0);
            unsafe {
                g.ctx.DrawText(
                    &wide,
                    fmt,
                    &r,
                    k.color(g, sub, sa),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        if let Some(w) = &c.wave
            && let Ok(w) = w.lock()
        {
            let mid = y + h - PAD_Y - WAVE_H / 2.0 + sd;
            for (bx, bw, bh, o) in w.bars(right - left, WAVE_H) {
                k.fill_round(g, left + bx, mid - bh / 2.0, bw, bh, bw / 2.0, theme::FG, sa * o);
            }
        }
        if let Some(v) = c.level {
            let (w, t) = (right - left, top + td + HEAD_H + 7.0);
            k.fill_round(g, left, t, w, LEVEL_H, LEVEL_H / 2.0, theme::hex(0x2C2C33, 1.0), ta);
            let on = w * if live { self.bar } else { v };
            if on >= 1.0 {
                k.fill_round(g, left, t, on.max(LEVEL_H), LEVEL_H, LEVEL_H / 2.0, theme::FG, ta);
            }
        }
        if let Some((btn, text, bw)) = c.side_btn() {
            let (l, t) = (right - bw, y + code_y(c) + sd);
            if let Some(off) = c.mic {
                // оранжевая — слушают, красная — выключен
                let (cx, cy) = (l + MIC_W / 2.0, y + h / 2.0);
                let hot = live && self.hover == Some(btn);
                let bg = if off { theme::status::ERROR } else { MIC_C };
                k.circle(g, cx, cy, MIC_W / 2.0 + 3.0, bg, sa * if hot { 0.35 } else { 0.0 });
                k.circle(g, cx, cy, MIC_W / 2.0, bg, sa);
                return k.icon(g, &self.mics[off as usize ^ 1], cx - 9.0, cy - 9.0, 18.0, 2.0, theme::hex(0x0A0A0C, 1.0), sa);
            }
            // светлая, с тёмными буквами: небольшая, но на чёрном её видно сразу
            let bg = theme::hex(if live && self.hover == Some(btn) { 0xFFFFFF } else { 0xD9D9E0 }, 1.0);
            k.fill_round(g, l, t, bw, SIDE_H, SIDE_H / 2.0, bg, sa);
            k.text(g, text, &self.side_fmt, gfx::rect(l, t, l + bw, t + SIDE_H), theme::hex(0x101014, 1.0), sa);
        }
        if c.acts_h > 0.0 {
            let (a, d) = part(if calm { 0.0 } else { 0.18 });
            let a = if calm { alpha } else { a } * if live { self.acts_a } else { 1.0 };
            self.buttons(g, c, left, y + acts_top(c) + if calm { 0.0 } else { d }, a, live);
        }
    }

    /// Кнопки программы или поле ответа.
    fn buttons(&self, g: &Gfx, c: &Shown, x: f32, y: f32, a: f32, live: bool) {
        let k = &self.kit;
        let dark = theme::hex(0x101014, 1.0);
        let brand = brand(c);
        // главная кнопка и «отправить»: перелив цвета программы, под ним мягкое свечение
        let bright = |l: f32, t: f32, w: f32, h: f32, hot: bool, a: f32| {
            let r = h / 2.0;
            let (from, to) = brand.unwrap_or((0xFFFFFF, 0xCFCFD8));
            if brand.is_some() {
                for (grow, o) in [(5.0, 0.05), (3.0, 0.09), (1.5, 0.16)] {
                    let o = if hot { o * 2.0 } else { o };
                    k.fill_round(
                        g,
                        l - grow,
                        t - grow + 1.0,
                        w + grow * 2.0,
                        h + grow * 2.0,
                        r + grow,
                        theme::hex(to, 1.0),
                        a * o,
                    );
                }
            }
            let (from, to) = if hot { (light(from, 0.18), light(to, 0.18)) } else { (from, to) };
            let fill = |list: &[(f32, Rgba, f32)], p: (f32, f32), q: (f32, f32), a: f32| {
                if let Ok(b) = crate::weather_view::linear(g, list, p, q) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: gfx::rect(l, t, l + w, t + h),
                        radiusX: r,
                        radiusY: r,
                    };
                    unsafe {
                        b.SetOpacity(a);
                        g.ctx.FillRoundedRectangle(&rr, &b);
                    }
                }
            };
            fill(
                &[(0.0, theme::hex(from, 1.0), 1.0), (1.0, theme::hex(to, 1.0), 1.0)],
                (l, t),
                (l + w * 0.6, t + h),
                a,
            );
            // рядом с живым Клоди по кнопке пробегает блик
            if live && c.buddy.is_some() {
                let p = (self.since.elapsed().as_secs_f32() % 3.4) / 1.1;
                if p < 1.0 {
                    let m = l - 30.0 + (w + 60.0) * p;
                    let white = theme::hex(0xFFFFFF, 1.0);
                    let list = [(0.0, white, 0.0), (0.5, white, 0.38), (1.0, white, 0.0)];
                    fill(&list, (m - 22.0, t), (m + 22.0, t + 12.0), a);
                }
            }
        };
        let on_bright = if brand.is_some() { theme::hex(0xFFFFFF, 1.0) } else { dark };
        if let Some(e) = self.typing.as_ref().filter(|_| live) {
            // поле вырастает из нажатой кнопки, следом выпрыгивает стрелка
            let p = motion::out(span(self.grow, 0.0, 0.3));
            let mix = |from: f32, to: f32| from + (to - from) * p;
            if p < 1.0 {
                let (sl, st, sw) = self.seed;
                let (l, t, w, h) = (x + mix(sl, 0.0), y + mix(st, 0.0), mix(sw, REPLY_W), mix(ACT_H, e.height()));
                k.fill_round(g, l, t, w, h, mix(ACT_H / 2.0, 12.0), theme::CARD, alpha_of(a, self.acts_a));
                let c = brand.map_or(theme::SEL_BG, |b| theme::hex(b.1, 1.0));
                k.fill_round(g, l, t, w, h, mix(ACT_H / 2.0, 12.0), c, alpha_of(a, self.acts_a) * (1.0 - p));
            }
            e.draw(g, k, x, y, alpha_of(a, self.acts_a) * span(self.grow, 0.14, 0.18));
            let (l, t) = (x + REPLY_W + ACT_GAP, y + e.height() - SEND);
            let ready = !e.text().trim().is_empty();
            let q = span(self.grow, 0.16, 0.3);
            let a = alpha_of(a, self.acts_a) * q.min(0.4) / 0.4;
            return placed(g, 0.4 + 0.6 * motion::back(q), 0.0, (l + SEND / 2.0, t + SEND / 2.0), (0.0, 0.0), || {
                if ready {
                    bright(l, t, SEND, SEND, self.hover == Some(Btn::Send), a);
                } else {
                    k.circle(g, l + SEND / 2.0, t + SEND / 2.0, SEND / 2.0, theme::hex(0x2C2C33, 1.0), a);
                }
                let ink = if ready { on_bright } else { theme::MUTED };
                k.icon(g, &self.up, l + 9.0, t + 9.0, 16.0, 2.2, ink, a);
            });
        }
        for (i, (b, &(l, t, bw))) in c.acts.buttons.iter().zip(&c.spots).enumerate() {
            let on = live && self.hover == Some(Btn::Act(i));
            // нашлись, когда плашка уже на экране, — встают одна за другой
            let q = if live { motion::out(span(self.grow, i as f32 * 0.04, 0.26)) } else { 1.0 };
            let a = a * q;
            let (l, t) = (x + l, y + t + 7.0 * (1.0 - q));
            if let Some(note) = &b.row {
                let tint = brand.map_or(theme::hex(0xFFFFFF, 1.0), |b| theme::hex(b.0, 1.0));
                k.fill_round(g, l, t, bw, ACT_H, 10.0, theme::hex(0x19191D, 1.0), a);
                k.fill_round(g, l, t, bw, ACT_H, 10.0, tint, a * if on { 0.30 } else { 0.05 });
                k.stroke_round(g, l, t, bw, ACT_H, 10.0, tint, a * if on { 0.55 } else { 0.12 });
                let name = measure(g, &b.label, &self.title_fmt).min(bw - 24.0);
                k.text(
                    g,
                    &b.label,
                    &self.title_fmt,
                    gfx::rect(l + 12.0, t + 5.0, l + 13.0 + name, t + 25.0),
                    theme::FG,
                    a,
                );
                let from = l + 12.0 + name + 9.0;
                if l + bw - 12.0 - from > 30.0 {
                    let r = gfx::rect(from, t + 5.0, l + bw - 12.0, t + 25.0);
                    k.text(g, note, &self.note_fmt, r, theme::MUTED, a);
                }
                continue;
            }
            let mut r = gfx::rect(l + 8.0, t, l + bw - 8.0, t + ACT_H);
            if b.what == What::Open {
                // светлая рамка: видно, что кнопка, но с ответом не спорит
                let white = theme::hex(0xFFFFFF, 1.0);
                k.fill_round(g, l, t, bw, ACT_H, ACT_H / 2.0, white, a * if on { 0.20 } else { 0.08 });
                k.stroke_round(g, l, t, bw, ACT_H, ACT_H / 2.0, white, a * if on { 0.6 } else { 0.32 });
                r.right -= 14.0;
                k.text(g, &b.label, &self.side_fmt, r, theme::FG, a);
                k.icon(g, &self.go, l + bw - 27.0, t + 7.0, 16.0, 1.8, theme::FG, a);
            } else if b.main {
                bright(l, t, bw, ACT_H, on, a);
                k.text(g, &b.label, &self.side_fmt, r, on_bright, a);
            } else {
                k.fill_round(g, l, t, bw, ACT_H, ACT_H / 2.0, theme::hex(if on { 0x3E3E48 } else { 0x26262C }, 1.0), a);
                if let Some((from, _)) = brand {
                    let c = theme::hex(from, 1.0);
                    k.fill_round(g, l, t, bw, ACT_H, ACT_H / 2.0, c, a * if on { 0.28 } else { 0.14 });
                    k.stroke_round(g, l, t, bw, ACT_H, ACT_H / 2.0, c, a * if on { 0.6 } else { 0.32 });
                }
                k.text(g, &b.label, &self.side_fmt, r, theme::FG, a);
            }
        }
    }

    /// Плитка со значком приложения, рисунком или цветом.
    fn tile(&self, g: &Gfx, c: &Shown, tl: f32, tt: f32, alpha: f32, t: f32) {
        let k = &self.kit;
        if c.buddy.is_some() {
            // справа от Клоди — дужки звука: отодвигаем его от текста
            let side = if c.wave.is_some() { 4.0 } else { 0.0 };
            let (x, y) = (tl - side + (TILE - 13.0 * CELL) / 2.0, tt + TILE / 2.0 - 4.5 * CELL + 1.0);
            let mut ink = crate::ink::Ink::new([CELL, 0.0, 0.0, CELL, x, y]);
            self.buddy.draw(&mut ink);
            return crate::pill::paint(g, k, &ink.shapes, alpha);
        }
        if let Some((letter, color)) = c.mono.as_ref().filter(|_| c.icon.is_none()) {
            k.fill_round(g, tl, tt, TILE, TILE, TILE_R, *color, alpha);
            let r = gfx::rect(tl, tt, tl + TILE, tt + TILE);
            return k.text(g, letter, &self.mono_fmt, r, theme::hex(0xFFFFFF, 1.0), alpha);
        }
        if let (Some(p), Some((geo, col))) = (c.ring, &c.glyph) {
            let (cx, cy) = (tl + TILE / 2.0, tt + TILE / 2.0);
            let secs = self.since.elapsed().as_secs_f32() % 3600.0;
            // байт ещё нет или уже идёт установка — дуга бежит по кругу; качается — кольцо растёт, стрелка «дышит»
            let runs = p <= 0.0 || p >= 1.0 && self.arc.at > 0.995;
            let (turn, part) = if runs { (secs * 300.0 % 360.0, 0.28) } else { (0.0, self.arc.at.max(0.02)) };
            placed(g, 1.0, turn, (cx, cy), (0.0, 0.0), || {
                k.ring(g, cx, cy, TILE / 2.0 - 1.5, 2.5, part, theme::CHIP_BG, theme::status::SUCCESS, alpha);
            });
            let dy = 1.2 * (secs * 3.9).sin();
            return k.icon(g, geo, cx - 7.5, cy - 7.5 + dy, 15.0, 1.8, *col, alpha);
        }
        if let Some((geo, col)) = c.glyph.as_ref().filter(|_| c.key.starts_with(ANSWER)) {
            // ответ ушёл или нет: кольцо замыкается, внутри рисуется значок
            let part = 0.28 + 0.72 * motion::out(span(t, 0.0, 0.35));
            k.ring(g, tl + TILE / 2.0, tt + TILE / 2.0, TILE / 2.0 - 1.5, 2.5, part, theme::CHIP_BG, *col, alpha);
            return tiny::icon(k, g, geo, c.live, t, tl + TILE / 2.0 - 8.0, tt + TILE / 2.0 - 8.0, 16.0, 2.0, *col, alpha);
        }
        k.fill_round(
            g,
            tl,
            tt,
            TILE,
            TILE,
            TILE_R,
            c.swatch.unwrap_or(if c.pale { theme::hex(0xE4E4EA, 1.0) } else { TILE_BG }),
            alpha,
        );
        if c.swatch.is_some() {
            return k.stroke_round(g, tl, tt, TILE, TILE, TILE_R, theme::CARD_BORDER, alpha);
        }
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
                let (geo, col) = c.glyph.as_ref().map_or((&self.bell, theme::accent()), |i| (&i.0, i.1));
                let (ix, iy) = (tl + (TILE - 18.0) / 2.0, tt + (TILE - 18.0) / 2.0);
                if c.alarm.is_some() {
                    // звенит в такт звуку: купол качается, язычок отстаёт, по бокам расходятся волны
                    let (ang, tongue, wave) = tiny::ringing(self.since.elapsed().as_secs_f32());
                    let [dome, clapper, waves @ ..] = &self.ring;
                    placed(g, 1.0, ang, (ix + 9.0, iy + 2.5), (0.0, 0.0), || {
                        k.icon(g, clapper, ix - 2.2 * tongue, iy, 18.0, 1.7, col, alpha);
                        k.icon(g, dome, ix, iy, 18.0, 1.7, col, alpha);
                    });
                    for (geo, side) in waves.iter().zip([-1.0, 1.0]) {
                        let dx = side * (0.5 + 3.0 * (1.0 - wave));
                        k.icon(g, geo, ix + dx, iy, 18.0, 1.5, col, alpha * wave * 0.9);
                    }
                } else {
                    // значок разок оживает: «смотри сюда»
                    let live = if c.glyph.is_none() { Live::Bell } else { c.live };
                    tiny::icon(k, g, geo, live, t, ix, iy, 18.0, 1.7, col, alpha);
                }
            }
        }
    }
}

/// Чем оживает значок плашки.
fn lively(icon: &str) -> Live {
    match icon {
        CHECK => Live::Draw,
        BELL => Live::Bell,
        crate::DOWNLOAD | crate::shelf::TRAY => Live::Drop,
        crate::CLOCK => Live::Buzz,
        crate::keys::BOLT => Live::Flash,
        crate::calendar::CAL | crate::textview::COPY => Live::Hop,
        _ => Live::Rock,
    }
}

/// Верх кнопки кода: посередине, а под крестиком — чуть ниже.
fn code_y(c: &Shown) -> f32 {
    let h = c.h as f32 - c.acts_h;
    (h - SIDE_H - 10.0).min(h / 2.0 - 3.0)
}

/// Верх полосы кнопок от верха плашки.
fn acts_top(c: &Shown) -> f32 {
    c.h as f32 - c.acts_h - PAD_Y + ACT_TOP
}

/// Поле и кнопки сменяют друг друга сами: общее проявление им не нужно.
fn alpha_of(a: f32, acts: f32) -> f32 {
    if acts > 0.01 { (a / acts).min(1.0) } else { 0.0 }
}

/// Цвет светлее на долю `p`.
fn light(c: u32, p: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, s| {
        let v = (c >> s & 0xFF) as f32;
        out | ((v + (255.0 - v) * p) as u32) << s
    })
}

/// Цвета программы для её кнопок; незнакомая — кнопки светлые.
fn brand(c: &Shown) -> Option<(u32, u32)> {
    let app = match &c.action {
        Action::App(id, app) => format!("{id} {app}"),
        _ if c.asked() => "claude".into(),
        _ => c.source.clone(),
    };
    let app = app.to_lowercase();
    [
        ("claude", (0xEE9A72, 0xC4552F)),
        ("chatgpt", (0x35C9A0, 0x0B8465)),
        ("openai", (0x35C9A0, 0x0B8465)),
        ("telegram", (0x58BDF7, 0x1C86D8)),
        ("whatsapp", (0x45D97E, 0x12934A)),
        ("discord", (0x8791FF, 0x4752D6)),
        ("viber", (0x9A86F5, 0x6545D0)),
        ("slack", (0xB45FC0, 0x6B2A78)),
        ("vk", (0x5AA2FF, 0x1F66E0)),
    ]
    .into_iter()
    .find(|b| app.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(b.0)))
    .map(|b| b.1)
}

/// Прижать ряды вправо.
fn justify(spots: &mut [(f32, f32, f32)], room: f32) {
    for line in spots.chunk_by_mut(|a, b| a.1 == b.1) {
        let end = line.last().map_or(room, |s| s.0 + s.2);
        line.iter_mut().for_each(|s| s.0 += room - end);
    }
}

/// Расставить кнопки в ряды шириной до `room`: места, занятая ширина и высота.
fn flow(wide: &[f32], room: f32) -> (Vec<(f32, f32, f32)>, f32, f32) {
    let (mut l, mut t, mut used) = (0.0f32, 0.0f32, 0.0f32);
    let spots = wide
        .iter()
        .map(|&w| {
            if l > 0.0 && l + w > room {
                (l, t) = (0.0, t + ACT_H + ACT_GAP);
            }
            let at = (l, t, w);
            used = used.max(l + w);
            l += w + ACT_GAP;
            at
        })
        .collect();
    (spots, used, t + ACT_H)
}

fn badge(c: &Shown) -> String {
    if c.count > 99 { "99+".into() } else { c.count.to_string() }
}

fn blank() -> Shown {
    Shown {
        key: String::new(),
        id: None,
        launch: Launch::default(),
        slot: Slot::default(),
        acts: Acts::default(),
        spots: Vec::new(),
        mic: None,
        acts_h: 0.0,
        title: String::new(),
        sub: String::new(),
        sub_placeholder: false,
        past: Vec::new(),
        listed: false,
        source: String::new(),
        count: 1,
        code: None,
        url: None,
        mono: None,
        read: false,
        edit: None,
        action: Action::None,
        alarm: None,
        later: None,
        missed: false,
        glyph: None,
        live: Live::Still,
        swatch: None,
        buddy: None,
        wave: None,
        level: None,
        ring: None,
        logo: None,
        pale: false,
        icon: None,
        w: 0.0,
        h: 0.0,
        full_h: 0.0,
        open: false,
        dur: Duration::from_secs(5),
        at: Instant::now(),
    }
}

/// Высота текста при ширине `w`, не больше `max` строк. Пусто — 0.
fn sub_h(g: &Gfx, s: &str, fmt: &IDWriteTextFormat, w: f32, max: u32) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        g.dwrite
            .CreateTextLayout(&wide, fmt, w.max(40.0), 4000.0)
            .and_then(|l| {
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                let lines = m.lineCount.max(1);
                Ok(m.height / lines as f32 * lines.min(max) as f32)
            })
            .unwrap_or(18.0)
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

/// Первая буква названия и цвет, свой у каждой программы.
fn monogram(app: &str) -> Option<(String, Rgba)> {
    const COLORS: [u32; 6] = [0x3B6FD4, 0x8B5CF6, 0xC2497A, 0xB7612A, 0x2F8F5B, 0x2B8A99];
    let c = app.chars().find(|c| c.is_alphanumeric())?;
    let n = app.chars().fold(0u32, |n, c| n.wrapping_mul(31).wrapping_add(c as u32));
    Some((c.to_uppercase().collect(), theme::hex(COLORS[n as usize % COLORS.len()], 1.0)))
}

/// Плашка из уведомления — как `BuildToast` в C#.
fn build(n: Note, key: String, count: u32) -> Shown {
    let app = n.app.trim().to_string();
    let title = if n.title.trim().is_empty() { app.clone() } else { n.title.trim().to_string() };
    let raw = n.body.trim().to_string();
    let media = notify::placeholder(&raw);
    let placeholder = media.is_some();
    let body = media.map_or(raw, String::from);
    let all = format!("{title} {body}");
    let (code, url) = if placeholder {
        (None, None)
    } else {
        (notify::find_code(&all), notify::find_url(&format!("{body} {title}")))
    };
    let source = if app.eq_ignore_ascii_case(&title) { String::new() } else { app.clone() };
    // у плашек самого Isle номера нет; у чужих Windows иногда не говорит, чьи они, — тогда узнаём по имени
    let foreign = !n.app_id.is_empty() || n.id != 0 && !app.is_empty();
    // клик по плашке всегда ведёт в саму программу, ссылка и код — отдельной кнопкой
    let action = match &url {
        None if code.is_none() && (notify::is_download(&title) || n.app_id.is_empty() && notify::is_download(&all)) => {
            Action::Folder(std::env::var("USERPROFILE").map(|p| p + "\\Downloads").unwrap_or_default())
        }
        _ if !n.app_id.is_empty() => Action::App(n.app_id.clone(), app.clone()),
        Some(u) => Action::Url(u.clone()),
        None if foreign => Action::App(String::new(), app.clone()),
        None => Action::None,
    };
    let mono = (n.logo.is_none() && foreign).then(|| monogram(&app)).flatten();
    let sub = truncate(&body, 400);
    let secs = if count > 1 { 6 } else { 5 } + (body.chars().count() / 60).min(4) as u64;
    Shown {
        key,
        id: (n.id != 0).then_some(n.id),
        launch: n.launch,
        slot: n.acts,
        title,
        sub,
        sub_placeholder: placeholder,
        source,
        count,
        code,
        url,
        mono,
        action,
        pale: n.logo.as_ref().is_some_and(|c| crate::appicon::dark(c)),
        logo: n.logo,
        dur: Duration::from_secs(secs),
        ..blank()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn куда_ведёт_клик() {
        let note = |app_id: &str, body: &str| Note {
            id: 1,
            app: "Почта".into(),
            app_id: app_id.into(),
            title: "Анна".into(),
            body: body.into(),
            updated: false,
            logo: None,
            launch: Default::default(),
            acts: Default::default(),
        };
        let b = |id: &str, t: &str| build(note(id, t), String::new(), 1);
        let s = b("mail", "Смотри https://ya.ru/x");
        assert!(matches!(&s.action, Action::App(a, _) if a == "mail"), "со ссылкой — всё равно программа");
        assert_eq!(s.side_btn().map(|b| b.0), Some(Btn::Link));
        let s = b("mail", "Ваш код 482913");
        assert!(matches!(s.action, Action::App(..)));
        assert_eq!(s.side_btn().map(|b| b.0), Some(Btn::Code));
        assert!(matches!(b("", "https://ya.ru").action, Action::Url(_)));
        assert!(
            matches!(&b("", "Привет").action, Action::App(a, n) if a.is_empty() && n == "Почта"),
            "хозяин неизвестен — ищем по имени"
        );
        assert!(
            matches!(b("mail", "I downloaded it, ok?").action, Action::App(..)),
            "слово в переписке — не загрузка"
        );
        assert!(matches!(b("", "Загрузка завершена").action, Action::Folder(_)));
        assert_eq!(b("mail", "Привет").mono.map(|m| m.0).as_deref(), Some("П"));
    }

    #[test]
    #[ignore = "нужна видеокарта"]
    fn snapshots_ответ_остаётся_на_плашке_до_итога() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        // окно невидимое: нужно только для холста
        let h = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,
                windows::core::w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                400,
                200,
                None,
                None,
                None,
                None,
            )
        };
        let g = Gfx::new(h.unwrap(), 400, 200, 96.0).unwrap();
        let mut t = Toasts::new(&g).unwrap();
        let status = |title: &str, ms| Status {
            title: title.into(),
            sub: String::new(),
            icon: CHECK,
            accent: theme::FG,
            action: Action::None,
            ms,
            important: true,
        };
        t.status(&g, status("вопрос", 5000));
        t.next(&g);
        for i in 0..3 {
            t.status(&g, status(&format!("ждёт {i}"), 5000));
        }
        assert!(t.answer(&g, 7, Sending::Going, "Отправляю…", Some("да")).is_some());
        // чужие уведомления и раскладка отправку не вытесняют
        t.cur.as_mut().unwrap().at -= Duration::from_secs(20);
        assert!(t.until.unwrap() > Instant::now() + Duration::from_secs(50) && !t.expired());
        assert!(t.brief(&g, status("EN", 900)));
        assert_eq!(t.cur.as_ref().unwrap().title, "Отправляю…");
        // итог другого ответа — не сюда
        assert!(t.answer(&g, 6, Sending::Done, "Дошло", None).is_none());
        assert!(t.answer(&g, 7, Sending::Done, "Дошло", None).is_some());
        let c = t.cur.as_ref().unwrap();
        assert_eq!((c.title.as_str(), c.sub.as_str()), ("Дошло", "да"));
        // плашку закрыли — итог скажет обычная
        t.next(&g);
        assert!(t.answer(&g, 7, Sending::Failed, "Нет", None).is_none());
    }

    #[test]
    fn кнопки_встают_рядами() {
        let (s, used, h) = flow(&[100.0, 100.0, 60.0], 220.0);
        assert_eq!(s, [(0.0, 0.0, 100.0), (106.0, 0.0, 100.0), (0.0, 36.0, 60.0)]);
        assert_eq!((used, h), (206.0, 66.0));
    }

    #[test]
    fn кнопки_у_правого_края() {
        let (mut s, _, _) = flow(&[50.0, 60.0], 400.0);
        justify(&mut s, 400.0);
        assert_eq!(s, [(400.0 - 116.0, 0.0, 50.0), (400.0 - 60.0, 0.0, 60.0)]);
        // не поместилась — в своём ряду, тоже справа
        let (mut s, _, _) = flow(&[200.0, 80.0], 200.0);
        justify(&mut s, 200.0);
        assert_eq!(s, [(0.0, 0.0, 200.0), (120.0, ACT_H + ACT_GAP, 80.0)]);
        assert_eq!(light(0x000000, 0.5), 0x7F7F7F);
    }

    #[test]
    fn обрезка() {
        assert_eq!(truncate("абвгд", 10), "абвгд");
        assert_eq!(truncate("абвгд", 3), "аб…");
    }
}
