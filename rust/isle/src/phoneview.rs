//! Вкладка «Телефон» — как `PhoneView.xaml` C#-версии: слева QR-код странички, справа — что пришло с телефона и его
//! уведомления, внизу — что ждёт отправки. Клик по фото раскрывает его на всю вкладку.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::caldata::{self, Dt};
use crate::clipimg::{Out as Loaded, Worker};
use crate::cliptab::measure;
use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::media::Cover;
use crate::menu::popup;
use crate::panel::CONTENT_W;
use crate::phonelink::{self, Out};
use crate::spring::Spring;
use crate::sysctl::{self, Device, Kind};
use crate::textview::CARD_HOVER;
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use crate::{edit, motion, qr, remind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS;
use windows::core::Result;
use windows_numerics::Matrix3x2;

const FILE: &str = "phone-history.json";
const KEEP: usize = 200;
const H: f32 = 400.0;
const CARD_W: f32 = 254.0;
/// карточка с кодом и промежуток
const LEFT: f32 = 268.0;
const QR: f32 = 184.0;
const HEAD: f32 = 36.0;
const PANE_T: f32 = 44.0;
const PAD: f32 = 10.0;
const ROW: f32 = 56.0;
const STEP: f32 = ROW + 6.0;
const CHIP: f32 = 28.0;
const GREEN: Rgba = theme::status::SUCCESS;
const ORANGE: Rgba = hex(0xFB923C, 1.0);
const DARK: Rgba = hex(0x05210F, 1.0);
const DIM: Rgba = hex(0x6F6F79, 1.0);
const WELL: Rgba = hex(0x0A0A0C, 1.0);
const SNAKE: f32 = 3.0;

pub const PHONE: &str = "M8 3.5h8A1.5 1.5 0 0 1 17.5 5v14a1.5 1.5 0 0 1-1.5 1.5H8A1.5 1.5 0 0 1 6.5 19V5A1.5 1.5 0 0 1 8 3.5zM11 17.5h2";
pub const LINK: &str = "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1";

#[derive(Clone, Copy)]
enum Ic {
    Phone,
    Link,
    Info,
    Qr,
    Restart,
    Image,
    Bell,
    Bluetooth,
    Send,
    File,
    Clipboard,
    Text,
    External,
    Folder,
    Close,
    Copy,
    Check,
}

const ICONS: [&str; 17] = [
    PHONE,
    LINK,
    "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 11v5M12 8h.01",
    "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h2.5v2.5H14zM17.5 17.5H20V20h-2.5zM7 7h.01M17 7h.01M7 17h.01",
    "M19.5 12a7.5 7.5 0 1 1-2.2-5.3L19.5 9M19.5 4.5V9H15",
    "M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5zM3.5 16l5-5 4 4 2.5-2.5 5.5 5.5M15.5 8.5h.01",
    "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4",
    "M7 7.5l10 9-5 4v-17l5 4-10 9",
    "M12 19V5M6 11l6-6 6 6",
    "M6.5 3.5h7l4 4v12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1v-15a1 1 0 0 1 1-1zM13.5 3.5v4h4",
    "M9 3.5h6a1 1 0 0 1 1 1V6H8V4.5a1 1 0 0 1 1-1zM8 5H6.5A1.5 1.5 0 0 0 5 6.5v12A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-12A1.5 1.5 0 0 0 17.5 5H16M9 11h6M9 15h4",
    "M5 7.5V5h14v2.5M12 5v14M9.5 19h5",
    "M14 4.5h5.5V10M19.5 4.5L11 13M17 14v4.5a1 1 0 0 1-1 1H5.5a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1H10",
    crate::pill::FOLDER,
    crate::notesview::CLOSE,
    crate::textview::COPY,
    "M5 12.5l4.5 4.5L19 7.5",
];

/// Пришедшее с телефона; файл и поля — те же, что у C#-версии.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Item {
    pub name: Option<String>,
    pub path: Option<String>,
    pub text: Option<String>,
    pub size: u64,
    pub time: String,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Item {
    pub fn is_photo(&self) -> bool {
        self.path.as_deref().is_some_and(|p| phonelink::is_photo(Path::new(p)))
    }
}

pub struct Notice {
    pub title: String,
    pub body: String,
    pub logo: Option<Arc<Cover>>,
    pub at: Dt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Net(u8),
    CopyLink,
    Help,
    Https,
    Pane(bool),
    ShowQr,
    Repair,
    Row(u16),
    Thumb(u16),
    Open(u16),
    Folder(u16),
    Connect,
    Pick,
    Clip,
    DropText,
    Unoffer(u8),
    /// просмотр: фон, само фото, копировать, открыть, в папке, закрыть
    View(u8),
    /// место без действия (под окошком)
    Nothing,
}

/// Что сделать снаружи.
pub enum Act {
    None,
    CopyLink(Option<String>),
    Copy(Item),
    Open(String),
    Folder(String),
    Https,
    Repair,
    Connect,
    Pick,
    Clip,
}

/// Фото во всю вкладку.
struct View {
    item: Item,
    key: String,
    /// 0 — миниатюра на месте, 1 — раскрыто
    t: f32,
    closing: bool,
    from: [f32; 4],
    zoom: f32,
    pan: (f32, f32),
    hold: Option<(f32, f32)>,
}

pub struct PhoneView {
    pub items: Vec<Item>,
    pub notices: Vec<Notice>,
    unseen: usize,
    /// открыта вкладка «Уведомления»
    notes_on: bool,
    pub paired: Option<String>,
    pub https: bool,
    pub h24: bool,
    /// над вкладкой держат файлы
    pub over: bool,
    running: bool,
    nets: Vec<(String, String)>,
    ip: Option<String>,
    url: Option<String>,
    code: Option<qr::Code>,
    out: Vec<Out>,
    out_text: bool,
    bt: Arc<Mutex<Option<Device>>>,
    bt_at: Option<Instant>,
    /// код показан привязанному телефону
    forced: bool,
    /// когда спрятать карточку: дать доиграть змейке
    hide_at: Option<Instant>,
    /// 1 — карточка с кодом на месте, 0 — уехала
    card: f32,
    help: bool,
    help_t: f32,
    snake: Option<f32>,
    online: bool,
    born: Instant,
    /// въезд новой строки
    fresh: f32,
    scroll: [Spring; 2],
    down: Option<(usize, f32, f32)>,
    view: Option<View>,
    worker: Option<Worker>,
    /// картинки: None — читается или не читается
    pics: RefCell<HashMap<String, Option<ID2D1Bitmap1>>>,
    logos: RefCell<HashMap<usize, ID2D1Bitmap1>>,
    badges: crate::badge::Badges,
    /// что где нарисовано в последнем кадре: по этому и попадают мышью
    zones: RefCell<Vec<(Hit, [f32; 4])>>,
    widths: RefCell<HashMap<String, f32>>,
    icons: Vec<ID2D1PathGeometry>,
    f_10: IDWriteTextFormat,
    f_11: IDWriteTextFormat,
    f_11b: IDWriteTextFormat,
    f_13: IDWriteTextFormat,
    f_13b: IDWriteTextFormat,
    f_15: IDWriteTextFormat,
    f_mid: IDWriteTextFormat,
    f_wrap: IDWriteTextFormat,
    f_help: IDWriteTextFormat,
}

pub fn size(b: u64) -> String {
    if b > 1_048_576 {
        format!("{:.1} МБ", b as f64 / 1_048_576.0).replace('.', ",")
    } else {
        format!("{} КБ", (b / 1024).max(1))
    }
}

/// Прямоугольник, в который `w`×`h` вписывается целиком.
fn fit(w: f32, h: f32) -> [f32; 4] {
    let (bw, bh) = (CONTENT_W - 24.0, H - 60.0); // снизу — кнопки
    let k = (bw / w.max(1.0)).min(bh / h.max(1.0));
    [(CONTENT_W - w * k) / 2.0, 12.0 + (bh - h * k) / 2.0, w * k, h * k]
}

/// Приблизить, оставив точку под курсором на месте. Возвращает новые масштаб и сдвиг.
fn zoomed(zoom: f32, pan: (f32, f32), base: [f32; 4], (x, y): (f32, f32), closer: bool) -> (f32, (f32, f32)) {
    let next = (zoom * if closer { 1.2 } else { 1.0 / 1.2 }).clamp(1.0, 8.0);
    if next <= 1.001 {
        return (1.0, (0.0, 0.0));
    }
    let f = next / zoom;
    let to = |m: f32, b: f32, p: f32| m - (m - b - p) * f - b;
    (next, (to(x, base[0], pan.0), to(y, base[1], pan.1)))
}

/// Точка на контуре квадрата со стороной `s`, `d` — путь по часовой от левого верхнего угла.
fn around(d: f32, s: f32) -> (f32, f32) {
    let d = d.rem_euclid(4.0 * s);
    match (d / s) as u8 {
        0 => (d, 0.0),
        1 => (s, d - s),
        2 => (3.0 * s - d, s),
        _ => (0.0, 4.0 * s - d),
    }
}

/// Высота текста с переносами в колонке ширины `w`.
fn text_h(g: &Gfx, s: &str, f: &IDWriteTextFormat, w: f32) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        if let Ok(l) = g.dwrite.CreateTextLayout(&wide, f, w, 1000.0) {
            let _ = l.GetMetrics(&mut m);
        }
    }
    m.height.ceil()
}

impl PhoneView {
    pub fn new(g: &Gfx) -> Result<Self> {
        let (l, c) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let (norm, semi) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let wrap = |size: f32, align| -> Result<IDWriteTextFormat> {
            let f = g.text_format(size, norm)?;
            unsafe { f.SetTextAlignment(align)? };
            Ok(f)
        };
        Ok(Self {
            items: crate::storage::load(FILE),
            notices: Vec::new(),
            unseen: 0,
            notes_on: false,
            paired: None,
            https: true,
            h24: true,
            over: false,
            running: false,
            nets: Vec::new(),
            ip: None,
            url: None,
            code: None,
            out: Vec::new(),
            out_text: false,
            bt: Default::default(),
            bt_at: None,
            forced: false,
            hide_at: None,
            card: 1.0,
            help: false,
            help_t: 0.0,
            snake: None,
            online: false,
            born: Instant::now(),
            fresh: 1.0,
            scroll: [Spring::new(0.0), Spring::new(0.0)],
            down: None,
            view: None,
            worker: None,
            pics: Default::default(),
            logos: Default::default(),
            badges: crate::badge::Badges::new(g)?,
            zones: Default::default(),
            widths: Default::default(),
            icons: ICONS.iter().map(|i| ui::geo(g, i)).collect::<Result<_>>()?,
            f_10: ui::one_line(g, 10.0, norm, l)?,
            f_11: ui::one_line(g, 11.0, norm, l)?,
            f_11b: ui::one_line(g, 11.0, semi, l)?,
            f_13: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_MEDIUM, l)?,
            f_13b: ui::one_line(g, 13.0, semi, l)?,
            f_15: ui::one_line(g, 15.0, semi, c)?,
            f_mid: ui::one_line(g, 11.0, norm, c)?,
            f_wrap: wrap(11.0, c)?,
            f_help: wrap(12.0, l)?,
        })
    }

    /// Фоновое чтение картинок; о готовой приходит `msg`.
    pub fn attach(&mut self, hwnd: HWND, msg: u32) {
        self.worker = Some(Worker::start(hwnd, msg));
    }

    // ---------- данные ----------

    /// Перечитать состояние сервера: адреса, код, что ждёт отправки.
    pub fn refresh(&mut self) {
        self.running = phonelink::running();
        self.nets = phonelink::nets();
        if !self.nets.iter().any(|n| Some(&n.0) == self.ip.as_ref()) {
            self.ip = self.nets.first().map(|n| n.0.clone());
        }
        let url = self.ip.as_ref().filter(|_| self.running).map(|ip| phonelink::url(ip, self.https));
        if url != self.url {
            self.code = url.as_deref().and_then(qr::encode);
            self.url = url;
        }
        (self.out, self.out_text) = phonelink::waiting();
        if self.paired.is_none() {
            (self.forced, self.hide_at) = (false, None);
        }
    }

    /// Вкладку открыли.
    pub fn shown(&mut self) {
        self.refresh();
        self.card = self.card_to();
        self.born = Instant::now();
        self.bt_at = None;
        if self.notes_on {
            self.unseen = 0;
        }
    }

    /// Вкладку закрыли: полное фото в памяти не держим.
    pub fn hidden(&mut self) {
        self.close_now();
        self.over = false;
    }

    pub fn add(&mut self, it: Item) {
        self.items.insert(0, it);
        self.items.truncate(KEEP);
        crate::storage::save(FILE, &self.items);
        self.keep_place(0);
    }

    pub fn add_notice(&mut self, n: Notice) {
        self.notices.insert(0, n);
        self.notices.truncate(100);
        self.logos.borrow_mut().clear(); // номера строк сдвинулись
        if !self.notes_on {
            self.unseen = (self.unseen + 1).min(100);
        }
        self.keep_place(1);
    }

    /// Новая строка сверху: въезжает, а прокрученный список остаётся на месте.
    fn keep_place(&mut self, pane: usize) {
        if self.scroll[pane].target > 1.0 {
            self.scroll[pane] = Spring::new((self.scroll[pane].target + STEP as f64).min(self.max_scroll(pane) as f64));
        } else if pane == self.notes_on as usize {
            self.fresh = 0.0;
        }
    }

    /// Телефон открыл страничку. `new` — его только что привязали.
    pub fn connected(&mut self, new: bool) {
        if self.snake.is_none() {
            self.snake = Some(0.0);
        }
        // код показывали привязанному (потерял закладку) — открыл, снова прячем
        if new || self.forced {
            self.hide_at = Some(Instant::now() + Duration::from_millis(2600));
        }
    }

    fn card_to(&self) -> f32 {
        (self.paired.is_none() || self.forced || self.hide_at.is_some()) as u8 as f32
    }

    /// Раз в 33 мс, пока вкладка открыта. `true` — перерисовать.
    pub fn tick(&mut self) -> bool {
        let mut redraw = false;
        if self.hide_at.is_some_and(|t| Instant::now() >= t) {
            (self.hide_at, self.forced) = (None, false);
            redraw = true;
        }
        let online = phonelink::online();
        redraw |= std::mem::replace(&mut self.online, online) != online;
        if self.bt_at.is_none_or(|t| t.elapsed().as_secs() >= 30) {
            self.bt_at = Some(Instant::now());
            let bt = self.bt.clone();
            std::thread::spawn(move || {
                let phone = |d: &Device| d.kind == Kind::Phone || d.name.to_lowercase().contains("iphone");
                // подключённые в списке первые
                let found = sysctl::bt_paired().into_iter().find(phone);
                if let Ok(mut b) = bt.lock() {
                    *b = found;
                }
            });
        }
        // рамка кода «дышит», точка связи — тоже
        redraw || online || (self.card > 0.0 && self.code.is_some())
    }

    /// Фон прочитал картинку.
    pub fn on_worker(&mut self, g: &Gfx) {
        let Some(w) = &self.worker else { return };
        for o in w.take() {
            let Loaded::Loaded(d) = o else { continue };
            let bmp = d.cover.and_then(|c| cover_bitmap(g, &c).ok());
            // просмотр уже закрыли — большое фото не нужно
            if d.key.starts_with("view:") && self.view.as_ref().is_none_or(|v| v.key != d.key) {
                continue;
            }
            self.pics.borrow_mut().insert(d.key, bmp);
        }
    }

    /// Сменилась яркость белого — картинки пересобрать.
    pub fn rebuild(&mut self) {
        self.pics.borrow_mut().clear();
        self.logos.borrow_mut().clear();
    }

    // ---------- движение ----------

    pub fn animating(&self) -> bool {
        self.card != self.card_to()
            || self.help_t != self.help as u8 as f32
            || self.snake.is_some()
            || self.fresh < 1.0
            || self.scroll.iter().any(|s| !s.settled())
            || self.view.as_ref().is_some_and(|v| v.closing || v.t < 1.0)
    }

    pub fn step(&mut self, dt: f64) {
        let d = dt as f32;
        let to = |x: &mut f32, goal: f32, by: f32| *x = if *x < goal { (*x + by).min(goal) } else { (*x - by).max(goal) };
        let card = self.card_to();
        to(&mut self.card, card, d / 0.42);
        to(&mut self.help_t, self.help as u8 as f32, d / 0.16);
        to(&mut self.fresh, 1.0, d / 0.32);
        self.snake = self.snake.map(|t| t + d).filter(|t| *t < SNAKE);
        for s in &mut self.scroll {
            s.step(dt);
            if s.settled() {
                s.snap();
            }
        }
        if let Some(v) = &mut self.view {
            if v.closing {
                v.t -= d / 0.24;
            } else {
                v.t = (v.t + d / 0.32).min(1.0);
            }
            if v.t <= 0.0 {
                self.close_now();
            }
        }
    }

    // ---------- мышь ----------

    fn drop_h(&self) -> f32 {
        if self.out.is_empty() && !self.out_text { 54.0 } else { 54.0 + CHIP + 8.0 }
    }

    /// Окно списка: верх и высота.
    fn list_box(&self) -> (f32, f32) {
        (PANE_T + PAD, H - self.drop_h() - 10.0 - PANE_T - 2.0 * PAD)
    }

    fn max_scroll(&self, pane: usize) -> f32 {
        let n = if pane == 0 { self.items.len() } else { self.notices.len() };
        (n as f32 * STEP - 6.0 - self.list_box().1).max(0.0)
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        if let Some(v) = &mut self.view {
            if v.t < 1.0 || v.closing {
                return false;
            }
            let base = base_of(&self.pics.borrow(), v);
            (v.zoom, v.pan) = zoomed(v.zoom, v.pan, base, (x, y), delta > 0);
            return true;
        }
        let p = self.notes_on as usize;
        let to = (self.scroll[p].target - delta as f64).clamp(0.0, self.max_scroll(p) as f64);
        if to == self.scroll[p].target {
            return false;
        }
        self.scroll[p].retarget(to, 600.0, 1.0, 1.0);
        true
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let z = self.zones.borrow();
        let inside = |r: &[f32; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
        z.iter().rev().find(|(_, r)| inside(r)).map(|z| z.0).filter(|h| *h != Hit::Nothing)
    }

    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::Net(i) => self.nets.get(i as usize).map(|n| format!("{} · {}", n.1, n.0)).unwrap_or_default(),
            Hit::CopyLink => "Скопировать адрес странички".into(),
            Hit::Clip => "Фото, файлы или текст из буфера — на страничку телефона (Ctrl+V)".into(),
            Hit::ShowQr => "Показать QR-код ещё раз — например, если закладка на телефоне потерялась".into(),
            Hit::Repair => "Новый ключ: старая ссылка перестанет открываться — отсканируй новый QR-код".into(),
            Hit::Thumb(_) => "Увеличить".into(),
            Hit::Open(_) => "Открыть".into(),
            Hit::Folder(_) => "Показать в папке".into(),
            Hit::DropText | Hit::Unoffer(_) => "Убрать".into(),
            Hit::Row(i) if self.items.get(i as usize).is_some_and(|i| i.text.is_some()) => "Клик — скопировать снова".into(),
            Hit::Row(_) => "Клик — скопировать".into(),
            _ => String::new(),
        }
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32) -> Act {
        self.down = None;
        let item = |i: u16| self.items.get(i as usize).cloned().unwrap_or_default();
        match h {
            Hit::Net(i) => {
                self.ip = self.nets.get(i as usize).map(|n| n.0.clone());
                self.refresh();
            }
            Hit::CopyLink => return Act::CopyLink(self.url.clone()),
            Hit::Help => self.help = !self.help,
            Hit::Https => return Act::Https,
            Hit::Pane(notes) => {
                self.notes_on = notes;
                if notes {
                    self.unseen = 0;
                }
            }
            Hit::ShowQr => {
                self.forced = !self.forced;
                self.hide_at = None;
            }
            Hit::Repair => return Act::Repair,
            // копируется при отпускании: может, файл хотят утащить
            Hit::Row(i) => self.down = Some((i as usize, x, y)),
            Hit::Thumb(i) => self.open_view(i as usize),
            Hit::Open(i) => return item(i).path.map_or(Act::None, Act::Open),
            Hit::Folder(i) => return item(i).path.map_or(Act::None, Act::Folder),
            Hit::Connect => return Act::Connect,
            Hit::Pick => return Act::Pick,
            Hit::Clip => return Act::Clip,
            Hit::DropText => {
                phonelink::offer_text("");
                self.refresh();
            }
            Hit::Unoffer(i) => {
                if let Some(o) = self.out.get(i as usize) {
                    phonelink::unoffer(&o.id);
                }
                self.refresh();
            }
            Hit::View(c) => {
                let Some(v) = &mut self.view else { return Act::None };
                let path = v.item.path.clone().unwrap_or_default();
                match c {
                    1 if v.zoom > 1.0 => v.hold = Some((x, y)),
                    1 => {}
                    2 => return Act::Copy(v.item.clone()),
                    3 => return Act::Open(path),
                    4 => return Act::Folder(path),
                    _ => self.close_view(),
                }
            }
            Hit::Nothing => {}
        }
        Act::None
    }

    /// Мышь с нажатой кнопкой: сдвиг увеличенного фото или файл тащат наружу.
    pub fn drag(&mut self, x: f32, y: f32) -> (bool, Option<String>) {
        if let Some(v) = &mut self.view
            && let Some((hx, hy)) = v.hold
        {
            v.pan = (v.pan.0 + x - hx, v.pan.1 + y - hy);
            v.hold = Some((x, y));
            return (true, None);
        }
        let Some((i, dx, dy)) = self.down else { return (false, None) };
        if (x - dx).abs() < 8.0 && (y - dy).abs() < 8.0 {
            return (false, None);
        }
        self.down = None;
        (false, self.items.get(i).and_then(|i| i.path.clone()))
    }

    /// Отпустили кнопку: клик по строке — скопировать.
    pub fn up(&mut self) -> Act {
        if let Some(v) = &mut self.view {
            v.hold = None;
        }
        let row = self.down.take().and_then(|d| self.items.get(d.0));
        row.map_or(Act::None, |i| Act::Copy(i.clone()))
    }

    pub fn right(&mut self, h: Hit, hwnd: HWND) -> Act {
        let (Hit::Row(i) | Hit::Thumb(i) | Hit::Open(i) | Hit::Folder(i)) = h else {
            return Act::None;
        };
        let Some(it) = self.items.get(i as usize).cloned() else { return Act::None };
        let no = MENU_ITEM_FLAGS(0);
        let mut menu = vec![(
            1,
            if it.text.is_some() {
                "Скопировать текст"
            } else {
                "Скопировать"
            }
            .to_string(),
            no,
        )];
        if it.path.is_some() {
            menu.extend([(2, "Открыть".into(), no), (3, "Показать в папке".into(), no)]);
        }
        let path = it.path.clone().unwrap_or_default();
        match popup(hwnd, &menu) {
            1 => Act::Copy(it),
            2 => Act::Open(path),
            3 => Act::Folder(path),
            _ => Act::None,
        }
    }

    /// Esc: закрыть фото или подсказку. `true` — было что закрывать.
    pub fn escape(&mut self) -> bool {
        if self.view.is_some() {
            self.close_view();
            return true;
        }
        std::mem::take(&mut self.help)
    }

    fn open_view(&mut self, i: usize) {
        let Some(it) = self.items.get(i).cloned() else { return };
        let Some(path) = it.path.clone().filter(|p| Path::new(p).is_file()) else {
            return;
        };
        let from = self.zones.borrow().iter().find(|z| z.0 == Hit::Thumb(i as u16)).map(|z| z.1);
        let key = format!("view:{path}");
        if let Some(w) = &self.worker {
            w.load(key.clone(), PathBuf::from(path), 2400, 2400, false);
        }
        self.view = Some(View {
            item: it,
            key,
            t: 0.0,
            closing: false,
            from: from.unwrap_or([CONTENT_W / 2.0 - 28.0, H / 2.0 - 20.0, 56.0, 40.0]),
            zoom: 1.0,
            pan: (0.0, 0.0),
            hold: None,
        });
    }

    fn close_view(&mut self) {
        if let Some(v) = &mut self.view {
            (v.closing, v.hold, v.zoom, v.pan) = (true, None, 1.0, (0.0, 0.0));
        }
    }

    fn close_now(&mut self) {
        if let Some(v) = self.view.take() {
            self.pics.borrow_mut().remove(&v.key);
        }
    }

    // ---------- отрисовка ----------

    fn width(&self, g: &Gfx, s: &str, f: &IDWriteTextFormat, tag: char) -> f32 {
        let mut w = self.widths.borrow_mut();
        if w.len() > 300 {
            w.clear();
        }
        *w.entry(format!("{tag}{s}")).or_insert_with(|| measure(g, s, f).ceil() + 1.0)
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        self.zones.borrow_mut().clear();
        let p = Pen {
            v: self,
            g,
            k,
            ox,
            oy,
            hover,
            a,
        };
        unsafe {
            g.ctx.PushAxisAlignedClip(&p.r([0.0, 0.0, CONTENT_W, H]), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let c = motion::both(self.card);
        self.side(&p, LEFT * c);
        if c > 0.0 {
            let slide = Pen {
                ox: ox - 300.0 * (1.0 - c),
                a: a * c,
                ..p
            };
            self.code_card(&slide);
        }
        self.photo(&p);
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    fn code_card(&self, p: &Pen) {
        p.box_([0.0, 0.0, CARD_W, H], 16.0, theme::CARD, theme::CARD_BORDER);
        // снизу: кнопки, над ними — сети
        let mut bottom = H - 14.0 - 27.0;
        let (w1, w2) = (p.ghost_w("Ссылка"), p.ghost_w("Не открывается?"));
        let x = (CARD_W - w1 - w2) / 2.0;
        p.ghost(Hit::CopyLink, Ic::Link, "Ссылка", x, bottom, w1);
        p.ghost(Hit::Help, Ic::Info, "Не открывается?", x + w1, bottom, w2);
        if self.nets.len() > 1 {
            bottom -= 30.0;
            let names: Vec<(&str, f32)> = self
                .nets
                .iter()
                .map(|n| n.1.split(" ·").next().unwrap_or(""))
                .map(|s| (s, self.width(p.g, s, &self.f_11, 'a') + 20.0))
                .collect();
            let room = CARD_W - 24.0;
            let mut n = names.len();
            let total = |n: usize| names[..n].iter().map(|x| x.1 + 4.0).sum::<f32>() - 4.0;
            while n > 1 && total(n) > room {
                n -= 1;
            }
            let mut x = (CARD_W - total(n)) / 2.0;
            for (i, (s, w)) in names[..n].iter().enumerate() {
                let on = self.ip.as_ref() == Some(&self.nets[i].0);
                let hov = p.zone(Hit::Net(i as u8), [x, bottom, *w, 26.0]);
                let bg = match () {
                    _ if on => theme::SEL_BG,
                    _ if hov => theme::CHIP_HOVER,
                    _ => theme::CHIP_BG,
                };
                p.k.fill_round(p.g, p.ox + x, p.oy + bottom, *w, 26.0, 10.0, bg, p.a);
                p.text(s, &self.f_11, [x + 10.0, bottom, w - 18.0, 26.0], if on { theme::FG } else { theme::MUTED });
                x += w + 4.0;
            }
        }

        let bt = self.bt.lock().ok().and_then(|b| b.clone());
        let tall = 262.0 + if bt.is_some() { 43.0 } else { 0.0 };
        let top = ((bottom - tall) / 2.0 + 4.0).max(12.0);
        self.code(p, (CARD_W - QR) / 2.0, top);

        let (title, sub) = if self.snake.is_some() {
            ("Телефон подключён", "Страничка открыта — можно отправлять")
        } else {
            ("Наведи камеру телефона", "Откроется страничка — без приложений")
        };
        let y = top + QR + 14.0;
        p.text(title, &self.f_15, [6.0, y, CARD_W - 12.0, 20.0], theme::FG);
        p.text(sub, &self.f_mid, [6.0, y + 22.0, CARD_W - 12.0, 15.0], theme::MUTED);

        let (state, fg) = match () {
            _ if !self.running => ("QR-передача не запущена", theme::MUTED),
            _ if self.ip.is_none() => ("Нет сети для QR", theme::MUTED),
            _ if self.online => ("QR-страница активна", GREEN),
            _ => ("Ждёт QR-страницу", theme::MUTED),
        };
        let y = y + 47.0;
        let w = self.width(p.g, state, &self.f_11b, 'b') + 35.0;
        let x = (CARD_W - w) / 2.0;
        let bg = if self.online { hex(0x0F2418, 1.0) } else { theme::PLATE };
        p.k.fill_round(p.g, p.ox + x, p.oy + y, w, 23.0, 10.0, bg, p.a);
        self.dot(p, x + 14.0, y + 11.5);
        p.text(state, &self.f_11b, [x + 25.0, y, w - 33.0, 23.0], fg);

        // отдельно от странички: подключение телефона к Windows и его заряд
        if let Some(d) = bt {
            let state = match (d.connected, d.battery) {
                (true, Some(b)) => format!("Bluetooth подключён · {b}\u{A0}%"),
                (true, None) => "Bluetooth подключён".into(),
                (false, _) => "Bluetooth не подключён".into(),
            };
            let w = self.width(p.g, &d.name, &self.f_11b, 'b').max(self.width(p.g, &state, &self.f_10, 'c'));
            let w = (w + 40.0).min(CARD_W - 24.0);
            let (x, y) = ((CARD_W - w) / 2.0, y + 30.0);
            p.k.fill_round(p.g, p.ox + x, p.oy + y, w, 36.0, 10.0, theme::PLATE, p.a);
            p.icon(Ic::Bluetooth, x + 10.0, y + 11.5, 13.0, theme::MUTED);
            p.text(&d.name, &self.f_11b, [x + 30.0, y + 4.0, w - 38.0, 14.0], theme::FG);
            p.text(&state, &self.f_10, [x + 30.0, y + 18.0, w - 38.0, 13.0], theme::MUTED);
        }
        if self.help_t > 0.0 {
            self.help_card(&Pen { a: p.a * self.help_t, ..*p });
        }
    }

    /// Точка связи: на связи от неё расходится волна.
    fn dot(&self, p: &Pen, x: f32, y: f32) {
        if self.online {
            let t = self.born.elapsed().as_secs_f32() / 1.6 % 1.0;
            p.k.circle(p.g, p.ox + x, p.oy + y, 4.0 * (1.0 + 1.6 * t), GREEN, p.a * 0.6 * (1.0 - t));
        }
        p.k.circle(p.g, p.ox + x, p.oy + y, 4.0, if self.online { GREEN } else { DIM }, p.a);
    }

    fn code(&self, p: &Pen, x: f32, y: f32) {
        let (l, t) = (p.ox + x, p.oy + y);
        let brush = |c, a| p.k.color(p.g, c, a);
        unsafe {
            p.g.ctx.FillRectangle(&p.r([x, y, QR, QR]), brush(theme::BG, p.a));
        }
        if let Some(c) = &self.code {
            // клетка — ровно целое число пикселей экрана, иначе одни выйдут толще других и код «поплывёт»
            let mut m = Matrix3x2::default();
            unsafe { p.g.ctx.GetTransform(&mut m) };
            let mut dpi = (96.0, 96.0);
            unsafe { p.g.ctx.GetDpi(&mut dpi.0, &mut dpi.1) };
            let s = (m.m11 * dpi.0 / 96.0).max(0.01);
            let cell = ((QR - 32.0) * s / c.size as f32).floor().max(1.0) / s;
            let off = (QR - cell * c.size as f32) / 2.0;
            let snap = |v: f32, shift: f32| (((v * m.m11 + shift) * dpi.0 / 96.0).round() * 96.0 / dpi.0 - shift) / m.m11;
            let (x0, y0) = (snap(l + off, m.m31), snap(t + off, m.m32));
            unsafe {
                let old = p.g.ctx.GetAntialiasMode();
                p.g.ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                let light = brush(hex(0xECECEC, 1.0), p.a);
                for row in 0..c.size {
                    // светлые клетки на чёрном, соседние — одной полосой
                    let line = &c.dark[row * c.size..(row + 1) * c.size];
                    let mut i = 0;
                    while i < c.size {
                        let run = line[i..].iter().take_while(|d| **d == line[i]).count();
                        if line[i] {
                            let r = (x0 + i as f32 * cell, y0 + row as f32 * cell);
                            p.g.ctx.FillRectangle(&gfx::rect(r.0, r.1, r.0 + run as f32 * cell, r.1 + cell), light);
                        }
                        i += run;
                    }
                }
                p.g.ctx.SetAntialiasMode(old);
            }
        } else {
            let s = if self.ip.is_none() {
                "Нет сети"
            } else {
                "Не запустилось"
            };
            p.text(s, &self.f_mid, [x, y, QR, QR], theme::MUTED);
        }

        let glow = |c: Rgba, width: f32, a: f32| {
            for (grow, part) in [(0.0, 1.0), (2.5, 0.28), (5.0, 0.16), (8.0, 0.08)] {
                let r = [x - grow / 2.0, y - grow / 2.0, QR + grow, QR + grow];
                unsafe { p.g.ctx.DrawRectangle(&p.r(r), brush(c, p.a * a * part), width + grow, None) };
            }
        };
        if let Some(t) = self.snake {
            // хвост в четверть круга бежит, растёт и замыкается в рамку; потом выпрыгивает галочка
            let e = motion::out((t / 1.1).min(1.0));
            let perim = 4.0 * QR;
            let fade = 1.0 - motion::span(t, 2.6, 0.4) * if self.online { 0.55 } else { 1.0 };
            if e >= 1.0 {
                glow(GREEN, 3.0, fade);
            } else {
                let (from, len) = (perim * 1.25 * e, perim * (0.18 + 0.82 * e));
                let mut d = from;
                while d < from + len {
                    // до ближайшего угла
                    let next = (((d + 0.01) / QR).floor() * QR + QR).min(from + len);
                    let corner = |d: f32| {
                        let q = around(d, QR);
                        (l + q.0, p.oy + y + q.1)
                    };
                    for (w, a) in [(3.0, 1.0), (8.0, 0.2)] {
                        p.k.line(p.g, corner(d), corner(next - 0.02), w, GREEN, p.a * a);
                    }
                    d = next;
                }
            }
            let c = ((t - 0.85) / 0.35).clamp(0.0, 1.0);
            let ok = (c * 1.5).min(1.0) * (1.0 - motion::span(t, 2.4, 0.4));
            if ok > 0.0 {
                let s = 0.5 + 0.5 * motion::back(c);
                let (cx, cy) = (x + QR / 2.0, y + QR / 2.0);
                p.k.circle(p.g, p.ox + cx, p.oy + cy, 38.0 * s, theme::BG, p.a * ok * 0.5);
                p.k.circle(p.g, p.ox + cx, p.oy + cy, 32.0 * s, GREEN, p.a * ok);
                let i = 30.0 * s;
                let at = (p.ox + cx - i / 2.0, p.oy + cy - i / 2.0);
                p.k.icon(p.g, &self.icons[Ic::Check as usize], at.0, at.1, i, 3.0, DARK, p.a * ok);
            }
        } else if self.online {
            glow(GREEN, 3.0, 0.45);
        } else if self.code.is_some() {
            // ждёт телефон: рамка разгорается и гаснет
            let t = self.born.elapsed().as_secs_f32() / 1.4 * std::f32::consts::PI;
            glow(ORANGE, 2.0, 0.15 + 0.85 * (0.5 - 0.5 * t.cos()));
        }
    }

    /// «Не открывается?» — прямо в карточке.
    fn help_card(&self, p: &Pen) {
        self.zones.borrow_mut().retain(|z| z.1[0] >= CARD_W);
        let b = [8.0, 8.0, CARD_W - 16.0, H - 16.0];
        p.zone(Hit::Nothing, b);
        p.box_(b, 14.0, theme::CHIP_BG, theme::CARD_BORDER);
        p.text("Не открывается?", &self.f_13b, [24.0, 20.0, 200.0, 20.0], theme::FG);
        let ready = phonelink::https_ready();
        let last = match () {
            _ if !ready => {
                "5. Ссылка по http: сертификат для https не скачался (нет интернета?). «Небезопасно» в браузере не страшно — данные не выходят из твоей сети."
            }
            _ if self.https => "5. Ссылка по https (…local-ip.sh) — телефону нужен интернет, чтобы найти адрес. Нет интернета — перейди на http.",
            _ => "5. Ссылка по http — браузер напишет «Небезопасно». Есть интернет на телефоне — верни https.",
        };
        let mut y = 48.0;
        // высоту меряем: число строк зависит от шрифта системы
        for s in [
            "1. Одна сеть: общий Wi-Fi или интернет с телефона (точка доступа, USB).",
            "2. Разреши Isle в брандмауэре Windows для частных сетей.",
            "3. Несколько сетей — выбери другую над «Ссылкой» и отсканируй заново.",
            "4. VPN на телефоне — выключи на время.",
            last,
        ] {
            let w = CARD_W - 46.0;
            let h = text_h(p.g, s, &self.f_help, w);
            p.text(s, &self.f_help, [24.0, y, w, h + 2.0], theme::MUTED);
            y += h + 7.0;
        }
        if ready {
            let s = if self.https { "Перейти на http" } else { "Вернуть https" };
            p.flat(Hit::Https, None, s, 24.0, y + 2.0);
        }
        let w = p.flat_w(None, "Понятно");
        p.flat(Hit::Help, None, "Понятно", (CARD_W - w) / 2.0, H - 48.0);
    }

    /// Правая часть: что пришло, уведомления и отправка.
    fn side(&self, p: &Pen, x0: f32) {
        let w = CONTENT_W - x0;
        // вкладки
        let mut x = x0;
        for (notes, ic, s) in [(false, Ic::Image, "С телефона"), (true, Ic::Bell, "Уведомления")] {
            let badge = notes && self.unseen > 0;
            let n = if self.unseen > 99 { "99+".into() } else { self.unseen.to_string() };
            let bw = (self.width(p.g, &n, &self.f_10, 'c') + 8.0).max(16.0);
            let sw = self.width(p.g, s, &self.f_13, 'd') + 44.0 + if badge { bw + 7.0 } else { 0.0 };
            let on = notes == self.notes_on;
            let hov = p.zone(Hit::Pane(notes), [x, 2.0, sw, 32.0]);
            if on || hov {
                let c = if on { theme::TAB_INDICATOR } else { theme::TAB_HOVER };
                p.k.fill_round(p.g, p.ox + x, p.oy + 2.0, sw, 32.0, 12.0, c, p.a);
            }
            let fg = if on || hov { theme::FG } else { theme::MUTED };
            p.icon(ic, x + 12.0, 11.5, 13.0, fg);
            p.text(s, &self.f_13, [x + 32.0, 2.0, sw - 32.0, 32.0], fg);
            if badge {
                let bx = x + sw - bw - 12.0;
                p.k.fill_round(p.g, p.ox + bx, p.oy + 10.0, bw, 16.0, 8.0, GREEN, p.a);
                let tw = self.width(p.g, &n, &self.f_10, 'c');
                p.text(&n, &self.f_10, [bx + (bw - tw) / 2.0, 10.0, tw + 2.0, 16.0], DARK);
            }
            x += sw + 4.0;
        }
        if let Some(name) = &self.paired {
            self.paired_box(p, x, name);
        }

        let dh = self.drop_h();
        let pane = [x0, PANE_T, w, H - dh - 10.0 - PANE_T];
        p.box_(pane, 16.0, WELL, theme::CARD_BORDER);
        let (lt, lh) = self.list_box();
        let which = self.notes_on as usize;
        let n = if self.notes_on { self.notices.len() } else { self.items.len() };
        if n == 0 {
            self.empty(p, x0, w, lt, lh);
        } else {
            let scroll = self.scroll[which].x as f32;
            let max = self.max_scroll(which);
            let view = ui::view(p.g, p.r([x0 + PAD, lt, w - 2.0 * PAD, lh]), scroll, max);
            let rw = w - 2.0 * PAD - if max > 0.0 { 10.0 } else { 0.0 };
            for i in 0..n {
                let id = if self.notes_on {
                    let n = &self.notices[i];
                    motion::key((&n.title, &n.body, n.at.0))
                } else {
                    let it = &self.items[i];
                    motion::key((&it.path, &it.text, &it.time))
                };
                let (_, y, seen) = p.k.flow.at(2 + which as u64, id, (0.0, i as f32 * STEP), 2.5 * STEP);
                let y = lt + y - scroll;
                if y + ROW < lt || y > lt + lh {
                    continue;
                }
                let e = if i == 0 { motion::out(self.fresh) } else { 1.0 };
                let row = Pen {
                    oy: p.oy - 14.0 * (1.0 - e),
                    a: p.a * e * seen,
                    ..*p
                };
                if self.notes_on {
                    self.notice(&row, i, x0 + PAD, y, rw);
                } else {
                    self.row(&row, i, x0 + PAD, y, rw, (lt, lh));
                }
            }
            drop(view);
            if max > 0.0 {
                edit::bar(p.g, p.k, p.ox + x0 + w - PAD - 4.0, p.oy + lt, lh, scroll, max, p.a);
            }
        }
        self.outgoing(p, x0, H - dh, w, dh);
    }

    /// Привязанный телефон: имя, связь, код ещё раз и новая привязка.
    fn paired_box(&self, p: &Pen, from: f32, name: &str) {
        let state = if self.online {
            "страница открыта"
        } else {
            "страница закрыта"
        };
        let repair = p.ghost_w("Привязать заново");
        let room = CONTENT_W - from - repair - 29.0 - 44.0;
        let tw = self.width(p.g, name, &self.f_11b, 'b').min(180.0);
        let tw = tw.max(self.width(p.g, state, &self.f_10, 'c')).min(room);
        let w = 26.0 + tw + 10.0 + 29.0 + repair + 4.0;
        let x = CONTENT_W - w;
        p.k.fill_round(p.g, p.ox + x, p.oy, w, HEAD, 12.0, theme::PLATE, p.a);
        self.dot(p, x + 14.0, HEAD / 2.0);
        p.text(name, &self.f_11b, [x + 26.0, 3.0, tw + 2.0, 16.0], theme::FG);
        p.text(state, &self.f_10, [x + 26.0, 18.0, tw + 2.0, 13.0], theme::MUTED);
        let bx = x + 36.0 + tw;
        p.square(Hit::ShowQr, Ic::Qr, bx, 4.5, 27.0, 13.0);
        p.ghost(Hit::Repair, Ic::Restart, "Привязать заново", bx + 29.0, 4.5, repair);
    }

    fn empty(&self, p: &Pen, x0: f32, w: f32, lt: f32, lh: f32) {
        let mid = x0 + w / 2.0;
        let (ic, title, text, lines, more) = if self.notes_on {
            (
                Ic::Bluetooth,
                "Уведомления телефона в чёлке",
                "Свяжи телефон в приложении «Связь с телефоном» — обычного подключения по Bluetooth в параметрах Windows мало. На iPhone потом включи «Показывать уведомления» для этого компьютера: Настройки → Bluetooth → (i).",
                62.0,
                40.0,
            )
        } else {
            (
                Ic::Phone,
                "Пришли что-нибудь с телефона",
                "Фото, видео, файлы и текст появятся здесь и в «Буфере». Файлы сохраняются в «Загрузки\\Isle с телефона».",
                32.0,
                0.0,
            )
        };
        let y = lt + (lh - 80.0 - lines - more) / 2.0;
        p.k.fill_round(p.g, p.ox + mid - 23.0, p.oy + y, 46.0, 46.0, 14.0, theme::PLATE, p.a);
        p.icon(ic, mid - 10.0, y + 13.0, 20.0, theme::MUTED);
        let tw = self.width(p.g, title, &self.f_13b, 'e');
        p.text(title, &self.f_13b, [mid - tw / 2.0, y + 56.0, tw + 2.0, 18.0], theme::FG);
        p.text(text, &self.f_wrap, [mid - 180.0, y + 79.0, 360.0, lines], theme::MUTED);
        if self.notes_on {
            let (i, s) = (Some(Ic::Bluetooth), "Подключить телефон");
            p.flat(Hit::Connect, i, s, mid - p.flat_w(i, s) / 2.0, y + 86.0 + lines);
        }
    }

    fn clock(&self, t: Option<Dt>) -> String {
        let Some(t) = t else { return String::new() };
        let time = remind::time(t, self.h24);
        if t.date() == caldata::now().date() {
            return time;
        }
        let (_, m, d) = t.ymd_parts();
        format!("{d:02}.{m:02} {time}")
    }

    fn row(&self, p: &Pen, i: usize, x: f32, y: f32, w: f32, (lt, lh): (f32, f32)) {
        let it = &self.items[i];
        // за край списка мышь не попадает
        let cut = |r: [f32; 4]| {
            let (t, b) = (r[1].max(lt), (r[1] + r[3]).min(lt + lh));
            [r[0], t, r[2], b - t]
        };
        let n = i as u16;
        let mut hov = p.zone(Hit::Row(n), cut([x, y, w, ROW]));
        hov |= matches!(p.hover, Some(Hit::Thumb(j) | Hit::Open(j) | Hit::Folder(j)) if j == n);
        p.k.fill_round(p.g, p.ox + x, p.oy + y, w, ROW, 12.0, if hov { CARD_HOVER } else { theme::CARD }, p.a);
        let mut tx = x + 54.0;
        let path = it.path.as_deref().unwrap_or("");
        let pic = it.is_photo().then(|| self.thumb(path)).flatten();
        if let Some(b) = pic {
            p.zone(Hit::Thumb(n), cut([x + 8.0, y + 8.0, 56.0, 40.0]));
            p.picture(&b, [x + 8.0, y + 8.0, 56.0, 40.0], 8.0, p.a);
            tx = x + 76.0;
        } else {
            p.k.fill_round(p.g, p.ox + x + 10.0, p.oy + y + 12.0, 32.0, 32.0, 8.0, theme::PLATE, p.a);
            if it.text.is_some() {
                p.icon(Ic::Text, x + 18.5, y + 20.5, 15.0, theme::MUTED);
            } else {
                // как на Полке: лист с расширением
                let name = it.name.as_deref().unwrap_or(path);
                self.badges.draw(p.g, p.k, name, p.ox + x + 14.0, p.oy + y + 16.0, 24.0, p.a);
            }
        }
        let mut right = x + w - 10.0;
        if it.path.is_some() {
            right -= 66.0;
            for (j, (h, ic)) in [(Hit::Open(n), Ic::External), (Hit::Folder(n), Ic::Folder)].into_iter().enumerate() {
                let r = cut([right + 6.0 + j as f32 * 30.0, y + 13.0, 30.0, 30.0]);
                if r[3] > 0.0 {
                    p.square_in(h, ic, [r[0], y + 13.0, 30.0, 30.0], r, 14.0);
                }
            }
        }
        // первая строка: длинный текст целиком строить незачем
        let title: String = match &it.text {
            Some(t) => t.chars().take(200).map(|c| if c.is_control() { ' ' } else { c }).collect(),
            None => it.name.clone().unwrap_or_default(),
        };
        let what = if it.text.is_some() {
            "текст · в буфере".into()
        } else {
            size(it.size)
        };
        let sub = format!("{what} · {}", self.clock(caldata::parse_json_dt(&it.time)));
        p.text(&title, &self.f_13, [tx, y + 10.0, right - tx, 19.0], theme::FG);
        p.text(&sub, &self.f_11, [tx, y + 29.0, right - tx, 16.0], theme::MUTED);
    }

    fn notice(&self, p: &Pen, i: usize, x: f32, y: f32, w: f32) {
        let n = &self.notices[i];
        p.k.fill_round(p.g, p.ox + x, p.oy + y, w, ROW, 12.0, theme::CARD, p.a);
        let at = [x + 10.0, y + 12.0, 32.0, 32.0];
        let mut logos = self.logos.borrow_mut();
        if !logos.contains_key(&i)
            && let Some(b) = n.logo.as_ref().and_then(|c| cover_bitmap(p.g, c).ok())
        {
            logos.insert(i, b);
        }
        if let Some(b) = logos.get(&i) {
            p.picture(b, at, 10.0, p.a);
        } else {
            p.k.fill_round(p.g, p.ox + at[0], p.oy + at[1], 32.0, 32.0, 10.0, theme::PLATE, p.a);
            p.icon(Ic::Phone, at[0] + 8.5, at[1] + 8.5, 15.0, theme::MUTED);
        }
        let time = self.clock(Some(n.at));
        let tw = self.width(p.g, &time, &self.f_11, 'a');
        p.text(&time, &self.f_11, [x + w - tw - 12.0, y + 10.0, tw + 2.0, 16.0], theme::MUTED);
        let right = x + w - 12.0;
        let body = n.body.replace(['\r', '\n'], " ");
        let ty = if body.is_empty() { y + 18.5 } else { y + 10.0 };
        p.text(&n.title, &self.f_13b, [x + 54.0, ty, right - tw - 8.0 - x - 54.0, 19.0], theme::FG);
        p.text(&body, &self.f_11, [x + 54.0, y + 29.0, right - x - 54.0, 16.0], theme::MUTED);
    }

    /// Миниатюра: уже есть или заказана.
    fn thumb(&self, path: &str) -> Option<ID2D1Bitmap1> {
        let mut pics = self.pics.borrow_mut();
        if let Some(b) = pics.get(path) {
            return b.clone();
        }
        if pics.len() > 80 {
            pics.retain(|k, _| k.starts_with("view:")); // остальные перечитаются
        }
        if let Some(w) = &self.worker {
            pics.insert(path.into(), None);
            w.load(path.into(), path.into(), 160, 160, false);
        }
        None
    }

    /// «На телефон»: сюда бросают файлы.
    fn outgoing(&self, p: &Pen, x: f32, y: f32, w: f32, h: f32) {
        p.box_([x, y, w, h], 14.0, theme::CARD, if self.over { GREEN } else { theme::CARD_BORDER });
        if self.over {
            p.k.fill_round(p.g, p.ox + x, p.oy + y, w, h, 14.0, GREEN, p.a * 0.11);
        }
        p.k.fill_round(p.g, p.ox + x + 14.0, p.oy + y + 11.0, 32.0, 32.0, 10.0, theme::PLATE, p.a);
        p.icon(Ic::Send, x + 23.0, y + 20.0, 14.0, theme::MUTED);
        let (fi, ci) = (Some(Ic::File), Some(Ic::Clipboard));
        let clip = x + w - 14.0 - p.flat_w(ci, "Буфер");
        let files = clip - 6.0 - p.flat_w(fi, "Файлы…");
        p.flat(Hit::Pick, fi, "Файлы…", files, y + 12.0);
        p.flat(Hit::Clip, ci, "Буфер", clip, y + 12.0);
        let waits = self.out_text || !self.out.is_empty();
        let (hint, c) = match () {
            _ if self.over => ("Отпусти — файлы появятся на странице телефона", GREEN),
            _ if waits => ("Ждут на странице телефона:", theme::MUTED),
            _ => ("Перетащи сюда файлы — на странице телефона появится «Скачать»", theme::MUTED),
        };
        let tx = x + 56.0;
        p.text("На телефон", &self.f_13b, [tx, y + 9.0, files - tx - 8.0, 18.0], theme::FG);
        p.text(hint, &self.f_11, [tx, y + 27.0, files - tx - 8.0, 16.0], c);

        // в одну строку: не поместились — «ещё N»
        let text = self.out_text.then(|| (Hit::DropText, Ic::Text, "Текст из буфера".to_string()));
        let all = text
            .into_iter()
            .chain(self.out.iter().enumerate().map(|(i, o)| (Hit::Unoffer(i as u8), Ic::File, o.name())));
        let all: Vec<_> = all.take(255).collect();
        let (mut cx, cy) = (x + 14.0, y + 52.0);
        for (i, (hit, ic, name)) in all.iter().enumerate() {
            let tw = self.width(p.g, name, &self.f_11, 'a').min(200.0);
            let cw = tw + 54.0;
            let last = i + 1 == all.len();
            if cx + cw + if last { 0.0 } else { 60.0 } > x + w - 14.0 {
                p.text(&format!("ещё {}", all.len() - i), &self.f_11, [cx + 2.0, cy, 70.0, CHIP], theme::MUTED);
                break;
            }
            p.k.fill_round(p.g, p.ox + cx, p.oy + cy, cw, CHIP, 10.0, theme::CHIP_BG, p.a);
            p.icon(*ic, cx + 10.0, cy + 8.0, 12.0, theme::MUTED);
            p.text(name, &self.f_11, [cx + 28.0, cy, tw + 1.0, CHIP], theme::FG);
            p.square(*hit, Ic::Close, cx + cw - 25.0, cy + 3.5, 21.0, 11.0);
            cx += cw + 6.0;
        }
    }

    fn photo(&self, p: &Pen) {
        let Some(v) = &self.view else { return };
        self.zones.borrow_mut().clear();
        p.zone(Hit::View(0), [0.0, 0.0, CONTENT_W, H]);
        let t = v.t.clamp(0.0, 1.0);
        p.k.fill_round(p.g, p.ox, p.oy, CONTENT_W, H, 14.0, theme::BG, p.a * 0.92 * t);
        let pics = self.pics.borrow();
        let to = base_of(&pics, v);
        let e = if v.closing { motion::both(t) } else { 1.0 - (1.0 - t).powi(4) };
        let mix = |i: usize| v.from[i] + (to[i] - v.from[i]) * e;
        let r = [mix(0) + v.pan.0, mix(1) + v.pan.1, mix(2) * v.zoom, mix(3) * v.zoom];
        let path = v.item.path.as_deref().unwrap_or("");
        let bmp = pics.get(&v.key).cloned().flatten().or_else(|| pics.get(path).cloned().flatten());
        if let Some(b) = bmp {
            p.picture(&b, r, 10.0, p.a);
        }
        p.zone(Hit::View(1), r);
        let p = Pen { a: p.a * t, ..*p };
        let btn = [(Ic::Copy, "Копировать"), (Ic::External, "Открыть"), (Ic::Folder, "В папке"), (Ic::Close, "Esc")];
        let total: f32 = btn.iter().map(|b| p.ghost_w(b.1) + 6.0).sum::<f32>() - 6.0;
        let (mut x, y) = ((CONTENT_W - total) / 2.0, H - 37.0);
        // увеличенное фото заходит под кнопки — им нужна подложка
        p.k.fill_round(p.g, p.ox + x - 4.0, p.oy + y - 4.0, total + 8.0, 35.0, 14.0, theme::CHIP_BG, p.a);
        p.zone(Hit::Nothing, [x - 4.0, y - 4.0, total + 8.0, 35.0]);
        for (i, (ic, s)) in btn.into_iter().enumerate() {
            let w = p.ghost_w(s);
            p.ghost(Hit::View(i as u8 + 2), ic, s, x, y, w);
            x += w + 6.0;
        }
    }
}

/// Где лежит раскрытое фото без увеличения.
fn base_of(pics: &HashMap<String, Option<ID2D1Bitmap1>>, v: &View) -> [f32; 4] {
    let path = v.item.path.as_deref().unwrap_or("");
    let b = pics.get(&v.key).cloned().flatten().or_else(|| pics.get(path).cloned().flatten());
    let s = b.map(|b| unsafe { b.GetSize() });
    s.map_or(fit(4.0, 3.0), |s| fit(s.width, s.height))
}

/// Чем и где рисуем: координаты — от угла вкладки.
#[derive(Clone, Copy)]
struct Pen<'a> {
    v: &'a PhoneView,
    g: &'a Gfx,
    k: &'a Kit,
    ox: f32,
    oy: f32,
    hover: Option<Hit>,
    a: f32,
}

impl Pen<'_> {
    fn r(&self, [x, y, w, h]: [f32; 4]) -> D2D_RECT_F {
        gfx::rect(self.ox + x, self.oy + y, self.ox + x + w, self.oy + y + h)
    }

    /// Запомнить место для мыши. `true` — курсор сейчас на нём.
    fn zone(&self, h: Hit, r: [f32; 4]) -> bool {
        self.v.zones.borrow_mut().push((h, r));
        self.hover == Some(h)
    }

    fn box_(&self, [x, y, w, h]: [f32; 4], radius: f32, fill: Rgba, line: Rgba) {
        self.k.fill_round(self.g, self.ox + x, self.oy + y, w, h, radius, fill, self.a);
        self.k.stroke_round(self.g, self.ox + x, self.oy + y, w, h, radius, line, self.a);
    }

    fn text(&self, s: &str, f: &IDWriteTextFormat, r: [f32; 4], c: Rgba) {
        self.k.text(self.g, s, f, self.r(r), c, self.a);
    }

    fn icon(&self, i: Ic, x: f32, y: f32, size: f32, c: Rgba) {
        self.k.icon(self.g, &self.v.icons[i as usize], self.ox + x, self.oy + y, size, 1.75, c, self.a);
    }

    fn ghost_w(&self, s: &str) -> f32 {
        self.v.width(self.g, s, &self.v.f_11, 'a') + 38.0
    }

    /// Кнопка без подложки: значок и мелкая подпись.
    fn ghost(&self, h: Hit, i: Ic, s: &str, x: f32, y: f32, w: f32) {
        if self.zone(h, [x, y, w, 27.0]) {
            self.k.fill_round(self.g, self.ox + x, self.oy + y, w, 27.0, 10.0, theme::CHIP_HOVER, self.a);
        }
        self.icon(i, x + 10.0, y + 7.5, 12.0, theme::FG);
        self.text(s, &self.v.f_11, [x + 28.0, y, w - 28.0, 27.0], theme::FG);
    }

    fn square(&self, h: Hit, i: Ic, x: f32, y: f32, side: f32, size: f32) {
        self.square_in(h, i, [x, y, side, side], [x, y, side, side], size);
    }

    /// Квадратная кнопка-значок; `zone` — видимая её часть.
    fn square_in(&self, h: Hit, i: Ic, [x, y, w, _]: [f32; 4], zone: [f32; 4], size: f32) {
        if self.zone(h, zone) {
            self.k.fill_round(self.g, self.ox + x, self.oy + y, w, w, w / 3.0, theme::TAB_INDICATOR, self.a);
        }
        let o = (w - size) / 2.0;
        self.icon(i, x + o, y + o, size, theme::FG);
    }

    fn flat_w(&self, i: Option<Ic>, s: &str) -> f32 {
        self.v.width(self.g, s, &self.v.f_11b, 'b') + if i.is_some() { 43.0 } else { 24.0 }
    }

    /// Кнопка `Flat`: подложка с рамкой.
    fn flat(&self, h: Hit, i: Option<Ic>, s: &str, x: f32, y: f32) {
        let w = self.flat_w(i, s);
        let hov = self.zone(h, [x, y, w, 30.0]);
        self.box_([x, y, w, 30.0], 12.0, if hov { theme::CHIP_HOVER } else { theme::CHIP_BG }, theme::CARD_BORDER);
        let mut tx = x + 12.0;
        if let Some(i) = i {
            self.icon(i, tx, y + 8.5, 13.0, theme::FG);
            tx += 19.0;
        }
        self.text(s, &self.v.f_11b, [tx, y, x + w - tx, 30.0], theme::FG);
    }

    /// Картинка со скруглёнными углами: заполняет место, лишнее по краям обрезано.
    fn picture(&self, b: &ID2D1Bitmap1, [x, y, w, h]: [f32; 4], radius: f32, a: f32) {
        unsafe {
            let s = b.GetSize();
            let k = (w / s.width.max(1.0)).max(h / s.height.max(1.0));
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let Ok(br) = self.g.ctx.CreateBitmapBrush(b, Some(&props), None) else {
                return;
            };
            br.SetOpacity(a);
            br.SetTransform(&Matrix3x2 {
                m11: k,
                m12: 0.0,
                m21: 0.0,
                m22: k,
                m31: self.ox + x + (w - s.width * k) / 2.0,
                m32: self.oy + y + (h - s.height * k) / 2.0,
            });
            let r = D2D1_ROUNDED_RECT {
                rect: self.r([x, y, w, h]),
                radiusX: radius,
                radiusY: radius,
            };
            self.g.ctx.FillRoundedRectangle(&r, &br);
        }
    }
}

#[cfg(test)]
impl PhoneView {
    /// Для снимков: состояние без сервера и сети.
    pub fn fake(&mut self, what: &str, photo: &Path) {
        self.running = true;
        self.bt_at = Some(Instant::now());
        self.nets = vec![
            ("192.168.1.5".into(), "Wi-Fi · Дом".into()),
            ("192.168.42.7".into(), "USB-модем телефона · 2".into()),
        ];
        self.ip = Some("192.168.1.5".into());
        self.url = Some("https://192-168-1-5.local-ip.sh:47123/0123456789abcdef/".into());
        self.code = self.url.as_deref().and_then(qr::encode);
        // самый яркий миг «дыхания»
        self.born = Instant::now() - Duration::from_millis(1400);
        match what {
            "wait" => {
                self.nets.truncate(1);
                self.items.clear();
            }
            "snake" | "done" => {
                self.online = true;
                self.snake = Some(if what == "snake" { 0.35 } else { 1.8 });
                *self.bt.lock().unwrap() = Some(Device {
                    name: "iPhone Лены".into(),
                    connected: true,
                    battery: Some(76),
                    ..Default::default()
                });
            }
            "list" => {
                (self.snake, self.paired, self.card) = (None, Some("iPhone · Safari".into()), 0.0);
                let it = |name: &str, path: &str, size| Item {
                    name: Some(name.into()),
                    path: Some(path.into()),
                    size,
                    time: caldata::to_json_dt(caldata::now()),
                    ..Default::default()
                };
                let text = Item {
                    text: Some("Адрес: улица Садовая, 12\nподъезд 3".into()),
                    ..it("", "", 0)
                };
                self.items = vec![
                    it("IMG_2041.png", &photo.to_string_lossy(), 3_400_000),
                    Item { path: None, ..text },
                    it(
                        "Договор аренды с очень длинным названием, которое точно не помещается в одну строку.pdf",
                        "x.pdf",
                        210_000,
                    ),
                    it("Видео с дачи.mov", "v.mov", 81_000_000),
                    it("Билеты.pdf", "b.pdf", 90_000),
                ];
                self.out_text = true;
                self.out = [
                    "Презентация.pptx",
                    "Смета на ремонт.xlsx",
                    "Фото кухни до переделки, вид от окна.jpg",
                    "план.pdf",
                    "ещё.txt",
                ]
                .map(|n| Out {
                    id: "1".into(),
                    path: n.into(),
                })
                .into();
            }
            "help" => (self.forced, self.card, self.help, self.help_t) = (true, 1.0, true, 1.0),
            "notes-empty" => (self.forced, self.card, self.help, self.help_t, self.notes_on) = (false, 0.0, false, 0.0, true),
            "notes" => {
                for (t, b) in [
                    ("Мама", "Купи, пожалуйста, хлеб и молоко"),
                    ("Банк", ""),
                    ("Телеграм · Работа", "Созвон переносим на 15:00\nСсылка та же"),
                ] {
                    self.notices.push(Notice {
                        title: t.into(),
                        body: b.into(),
                        logo: None,
                        at: caldata::now(),
                    });
                }
                (self.notes_on, self.unseen) = (true, 0);
            }
            "photo" => {
                self.notes_on = false;
                self.open_view(0);
                self.view.as_mut().unwrap().t = 1.0;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn приближение_держит_точку_под_курсором() {
        let base = [100.0, 50.0, 400.0, 300.0];
        let at = (300.0, 120.0);
        let (z1, p1) = zoomed(1.0, (0.0, 0.0), base, at, true);
        let (z2, p2) = zoomed(z1, p1, base, at, true);
        // какая точка фото под курсором
        let under = |z: f32, p: (f32, f32)| ((at.0 - base[0] - p.0) / z, (at.1 - base[1] - p.1) / z);
        for (z, p) in [(z1, p1), (z2, p2)] {
            let u = under(z, p);
            assert!((u.0 - 200.0).abs() < 0.01 && (u.1 - 70.0).abs() < 0.01, "{u:?}");
        }
        assert_eq!(zoomed(1.1, (5.0, 5.0), base, at, false), (1.0, (0.0, 0.0)));
        assert_eq!(zoomed(8.0, (0.0, 0.0), base, at, true).0, 8.0);
    }

    #[test]
    fn контур_размеры_и_история() {
        assert_eq!(around(0.0, 10.0), (0.0, 0.0));
        assert_eq!(around(15.0, 10.0), (10.0, 5.0));
        assert_eq!(around(25.0, 10.0), (5.0, 10.0));
        assert_eq!(around(75.0, 10.0), (0.0, 5.0));
        assert_eq!((size(10), size(3_400_000)), ("1 КБ".into(), "3,2 МБ".into()));
        let tall = fit(1000.0, 4000.0);
        assert!(tall[3] <= H - 60.0 + 0.01 && (tall[2] * 4.0 - tall[3]).abs() < 0.1);
        let old = r#"[{"Name":"a.jpg","Path":"C:\\a.jpg","Text":null,"Size":5,"Time":"2026-01-02T03:04:05.123+03:00","IsPhoto":true}]"#;
        let v: Vec<Item> = serde_json::from_str(old).unwrap();
        assert!(v[0].is_photo() && v[0].text.is_none() && caldata::parse_json_dt(&v[0].time).is_some());
        assert_eq!(serde_json::to_value(&v).unwrap()[0]["IsPhoto"], true);
    }
}
