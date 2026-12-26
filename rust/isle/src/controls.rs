//! Вкладка «Управление» — как `ControlsView` C#-версии: сеть, Bluetooth, тема, нагрузка ПК, звук и питание;
//! списки Wi-Fi и Bluetooth раскрываются поверх плиток.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Instant;

use crate::audio::Audio;
use crate::cliptab::measure;
use crate::edit::{self, Edit, Field};
use crate::gfx::{self, Gfx};
use crate::motion;
use crate::panel::CONTENT_W;
use crate::sysctl::{self, Device, Kind, Load, Meter, Net, WifiNet};
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

const H: f32 = 400.0;
const TILE_H: f32 = 198.0;
const LOAD_T: f32 = TILE_H + 10.0;
const LOAD_H: f32 = 56.0;
const VOL_T: f32 = LOAD_T + LOAD_H + 10.0;
const VOL_H: f32 = 60.0;
const POWER_T: f32 = VOL_T + VOL_H + 10.0;
const POWER_H: f32 = 56.0;
/// (x, ширина) четырёх столбцов: между плитками 10, крайние — по краям
const COLS: [(f32, f32); 4] = [(0.0, 212.0), (222.0, 207.0), (439.0, 207.0), (656.0, 212.0)];
const IN: f32 = 19.0;
const DOT: f32 = 48.0;
const PILL_H: f32 = 26.0;
const PILL_T: f32 = TILE_H - IN - 18.0 - PILL_H;

const MIC_X: f32 = CONTENT_W - 12.0 - 38.0;
const COMBO_W: f32 = 240.0;
const COMBO_X: f32 = MIC_X - 8.0 - COMBO_W;
/// Кнопка «Куда выводить звук» от угла вкладки: x, y, ширина, высота.
pub const OUTPUT_AT: (f32, f32, f32, f32) = (COMBO_X, VOL_CY - 19.0, COMBO_W, 38.0);
const VOLTXT_X: f32 = COMBO_X - 12.0 - 30.0;
const SL_L: f32 = 55.0;
const SL_R: f32 = VOLTXT_X - 8.0;
const VOL_CY: f32 = VOL_T + VOL_H / 2.0;

const LIST_L: f32 = 15.0;
const LIST_R: f32 = CONTENT_W - 15.0;
const LIST_T: f32 = 51.0;
const ROW_H: f32 = 50.0;
const ROW_GAP: f32 = 6.0;
const PWD_W: f32 = 300.0;
/// сколько ждём второе нажатие кнопки питания, с
const CONFIRM: f32 = 3.0;
const BT_EVERY: f32 = 8.0;

const HOVER: Rgba = hex(0x1B1B20, 1.0);
const ON_BORDER: Rgba = hex(0x4A4A52, 1.0);
const DANGER: Rgba = hex(0xF87171, 1.0);
const DANGER_BG: Rgba = hex(0x3A1214, 1.0);
const COMBO_FG: Rgba = hex(0xECECF1, 1.0);

const ICONS: [&str; COUNT] = [
    "M3.5 9.5a12 12 0 0 1 17 0M6.5 12.8a7.5 7.5 0 0 1 11 0M9.5 16a3 3 0 0 1 5 0M12 19.5h.01",
    "M7 7.5l10 9-5 4v-17l5 4-10 9",
    "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 3.5v17M13.4 4v16M14.8 4.5v15M16.2 5v14M17.6 6.2v11.6M19 8v8",
    "M3 12.5h4l2.5-7 4.5 13 2.5-6H21",
    "M9 5.5l6.5 6.5-6.5 6.5",
    "M19.5 12a7.5 7.5 0 1 1-2.2-5.3L19.5 9M19.5 4.5V9H15",
    "M6.5 10.5h11A1.5 1.5 0 0 1 19 12v6.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 5 18.5V12a1.5 1.5 0 0 1 1.5-1.5zM8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2",
    "M19.5 14.5A8 8 0 0 1 9.5 4.5a8 8 0 1 0 10 10z",
    "M12 3.5V11M7 6.2a7.5 7.5 0 1 0 10 0",
    "M4 9.5h3l4.5-4v13L7 14.5H4zM15 9a4 4 0 0 1 0 6M17.8 6.5a7.5 7.5 0 0 1 0 11",
    "M4 9.5h3l4.5-4v13L7 14.5H4zM16 10l4 4M20 10l-4 4",
    "M12 3.5a3 3 0 0 0-3 3V12a3 3 0 0 0 6 0V6.5a3 3 0 0 0-3-3M18 11.5a6 6 0 0 1-12 0M12 17.5v3",
    "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2zM12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6",
    "M14 4.5h5.5V10M19.5 4.5L11 13M17 14v4.5a1 1 0 0 1-1 1H5.5a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1H10",
    "M4 15.5V13a8 8 0 0 1 16 0v2.5M4 15.5A1.5 1.5 0 0 1 5.5 14H7a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5.5A1.5 1.5 0 0 1 4 18.5v-3zM20 15.5A1.5 1.5 0 0 0 18.5 14H17a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h1.5a1.5 1.5 0 0 0 1.5-1.5v-3z",
    "M12 3a6 6 0 0 1 6 6v6a6 6 0 0 1-12 0V9a6 6 0 0 1 6-6zM12 7v3.5",
    "M4.5 6h15A1.5 1.5 0 0 1 21 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 16.5v-9A1.5 1.5 0 0 1 4.5 6zM7 10h.01M10 10h.01M13 10h.01M16 10h.01M8 14.5h8",
    "M8 3.5h8A1.5 1.5 0 0 1 17.5 5v14a1.5 1.5 0 0 1-1.5 1.5H8A1.5 1.5 0 0 1 6.5 19V5A1.5 1.5 0 0 1 8 3.5zM11 17.5h2",
    "M4.5 4.5h15A1.5 1.5 0 0 1 21 6v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 15V6a1.5 1.5 0 0 1 1.5-1.5zM9 20h6M12 16.5V20",
    "M7.5 8h9a4.5 4.5 0 0 1 4.4 5.5l-.8 3.6a2 2 0 0 1-3.5.8L15 16H9l-1.6 1.9a2 2 0 0 1-3.5-.8l-.8-3.6A4.5 4.5 0 0 1 7.5 8zM8 11v3M6.5 12.5h3M15.5 12h.01M17.5 13.5h.01",
    "M4.5 7.5h13A1.5 1.5 0 0 1 19 9v6a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 3 15V9a1.5 1.5 0 0 1 1.5-1.5zM21 10.5v3M6.5 10.5v3",
    // назад: та же стрелка, но влево
    "M15 5.5L8.5 12l6.5 6.5",
    // дуги Wi-Fi по отдельности и точка
    "M9.5 16a3 3 0 0 1 5 0",
    "M6.5 12.8a7.5 7.5 0 0 1 11 0",
    "M3.5 9.5a12 12 0 0 1 17 0",
    "M12 19.5h.01",
];
const I_WIFI: usize = 0;
const I_BLUETOOTH: usize = 1;
const I_CONTRAST: usize = 2;
const I_PULSE: usize = 3;
const I_CHEVRIGHT: usize = 4;
const I_RESTART: usize = 5;
const I_LOCK: usize = 6;
const I_MOON: usize = 7;
const I_POWER: usize = 8;
const I_VOLUME: usize = 9;
const I_MUTE: usize = 10;
const I_MIC: usize = 11;
const I_GEAR: usize = 12;
const I_EXTERNAL: usize = 13;
const I_HEADPHONES: usize = 14;
const I_MOUSE: usize = 15;
const I_KEYBOARD: usize = 16;
const I_PHONE: usize = 17;
const I_MONITOR: usize = 18;
const I_GAMEPAD: usize = 19;
const I_BATTERY: usize = 20;
const I_BACK: usize = 21;
const I_ARC: usize = 22;
const COUNT: usize = 26;

/// значок плашки раскладки
pub const KEYBOARD: &str = ICONS[I_KEYBOARD];
/// значок строки «Мышь и наушники садятся»
pub const MOUSE: &str = ICONS[I_MOUSE];
/// значки плашки громкости
pub const VOLUME: &str = ICONS[I_VOLUME];
pub const MUTE: &str = ICONS[I_MUTE];
/// значок плашки «Подключено»
pub const WIFI: &str = ICONS[I_WIFI];

const POWER: [(&str, usize); 4] = [("Блокировка", I_LOCK), ("Сон", I_MOON), ("Перезагрузка", I_RESTART), ("Выключение", I_POWER)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Net,
    Nets,
    Bt,
    Devices,
    Theme,
    Task,
    Mute,
    Volume,
    Output,
    Mic,
    Power(u8),
    Back,
    Rescan,
    BtSettings,
    BtOn,
    Row(u8),
    Join(u8),
    Password,
    Login,
}

pub enum Act {
    None,
    /// выбрать устройство вывода
    Output,
    /// плашка: заголовок и значок
    Say(&'static str, &'static str),
    /// свернуть остров и выполнить (0 — блокировка, 1 — сон, 2 — перезагрузка, 3 — выключение)
    Power(u8),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Wifi,
    Bt,
}

enum Msg {
    Net(u32, Net),
    Radio(u32, Option<bool>),
    Names(u32, Vec<String>),
    Nets(std::result::Result<(Vec<WifiNet>, String), String>),
    Paired(Option<bool>, Vec<Device>),
    /// знакомая сеть: подключилась ли
    Joined(WifiNet, bool),
    Login(WifiNet, std::result::Result<(), String>),
}

struct Login {
    ssid: String,
    edit: Edit,
}

struct Fonts {
    name: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    pill: IDWriteTextFormat,
    val: IDWriteTextFormat,
    label: IDWriteTextFormat,
    vol: IDWriteTextFormat,
    btn: IDWriteTextFormat,
    row: IDWriteTextFormat,
    chip: IDWriteTextFormat,
}

pub struct Controls {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    turn: u32,
    net: Net,
    /// `None` — ещё не узнали
    radio: Option<Option<bool>>,
    toggling: bool,
    names: Vec<String>,
    pub dark: bool,
    mic_off: bool,
    audio_at: Instant,

    meter: Meter,
    load: Load,
    /// то, что показано сейчас: доли процессора, видеокарты и памяти, скорость и полоска сети
    bars: [f32; 5],
    peak: f64,

    /// открытый список и насколько он раскрылся
    list: Option<List>,
    last: List,
    open: f32,
    /// секунд с показа вкладки и с появления строк — для каскадов
    since: f32,
    rows_at: f32,
    scroll: f32,
    /// где список сейчас: плавно едет к `scroll`
    slid: f32,
    spin: f32,
    wifi_busy: bool,
    bt_busy: bool,
    bt_at: Instant,
    nets: Option<std::result::Result<Vec<WifiNet>, String>>,
    current: String,
    paired: Option<(Option<bool>, Vec<Device>)>,
    login: Option<Login>,
    joining: Option<String>,
    /// под строкой сети: (сеть, текст, ошибка)
    note: Option<(String, String, bool)>,
    shake: f32,
    /// плашка, которую надо показать: сеть подключилась
    pub said: Option<(String, String)>,

    armed: Option<(u8, f32)>,
    drag: bool,
    icons: Vec<ID2D1PathGeometry>,
    f: Fonts,
    pill_w: [f32; 2],
    login_fmt: Option<Edit>,
}

fn plural(n: usize, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    let (a, b) = (n % 10, n % 100);
    if a == 1 && b != 11 {
        one
    } else if (2..=4).contains(&a) && !(12..=14).contains(&b) {
        few
    } else {
        many
    }
}

fn strength(s: u32) -> &'static str {
    match s {
        70.. => "сильный сигнал",
        40.. => "средний сигнал",
        _ => "слабый сигнал",
    }
}

fn kind_icon(k: Kind) -> (usize, &'static str) {
    match k {
        Kind::Audio => (I_HEADPHONES, " · звук"),
        Kind::Mouse => (I_MOUSE, " · мышь"),
        Kind::Keyboard => (I_KEYBOARD, " · клавиатура"),
        Kind::Phone => (I_PHONE, " · телефон"),
        Kind::Computer => (I_MONITOR, " · компьютер"),
        Kind::Gamepad => (I_GAMEPAD, " · геймпад"),
        Kind::Other => (I_BLUETOOTH, ""),
    }
}

/// Значок устройства для плашки «садится».
pub fn kind_path(k: Kind) -> &'static str {
    ICONS[if k == Kind::Other { I_BATTERY } else { kind_icon(k).0 }]
}

fn inside(x: f32, y: f32, l: f32, t: f32, w: f32, h: f32) -> bool {
    x >= l && x < l + w && y >= t && y < t + h
}

fn password_field(g: &Gfx) -> Result<Edit> {
    let mut e = Edit::new(g, false, 13.0, PWD_W, 34.0, (12.0, 6.0), "Пароль сети")?;
    e.secret = true;
    Ok(e)
}

impl Controls {
    pub fn new(g: &Gfx) -> Result<Self> {
        let (left, mid) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let (semi, normal) = (DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_WEIGHT_NORMAL);
        let f = Fonts {
            name: ui::one_line(g, 17.0, semi, left)?,
            sub: ui::one_line(g, 13.0, normal, left)?,
            badge: ui::one_line(g, 11.0, semi, mid)?,
            pill: ui::one_line(g, 12.0, semi, left)?,
            val: ui::one_line(g, 16.0, semi, left)?,
            label: ui::one_line(g, 12.0, normal, left)?,
            vol: ui::one_line(g, 14.0, semi, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            btn: ui::one_line(g, 13.0, semi, left)?,
            row: ui::one_line(g, 14.0, semi, left)?,
            chip: ui::one_line(g, 12.5, semi, mid)?,
        };
        let (tx, rx) = channel();
        let pill = |s| 2.0 + 20.0 + measure(g, s, &f.pill).ceil() + 12.0;
        Ok(Self {
            tx,
            rx,
            turn: 0,
            net: Net {
                name: "Сеть".into(),
                status: "—".into(),
                up: false,
            },
            radio: None,
            toggling: false,
            names: Vec::new(),
            dark: true,
            mic_off: false,
            audio_at: Instant::now(),
            meter: Meter::new(),
            load: Load::default(),
            bars: [0.0; 5],
            peak: 0.0,
            list: None,
            last: List::Wifi,
            open: 0.0,
            since: 9.0,
            rows_at: 9.0,
            scroll: 0.0,
            slid: 0.0,
            spin: 0.0,
            wifi_busy: false,
            bt_busy: false,
            bt_at: Instant::now(),
            nets: None,
            current: String::new(),
            paired: None,
            login: None,
            joining: None,
            note: None,
            shake: 9.0,
            said: None,
            armed: None,
            drag: false,
            icons: ICONS.iter().map(|d| ui::geo(g, d)).collect::<Result<_>>()?,
            pill_w: [pill("Сети"), pill("Список")],
            f,
            login_fmt: Some(password_field(g)?),
        })
    }

    // ---------- данные ----------

    /// Вкладку показали: всегда открывается с плитками, данные перечитываются.
    pub fn shown(&mut self) {
        self.close_list();
        self.open = 0.0;
        self.since = 0.0;
        self.armed = None;
        self.load.seq = 0; // первый замер ставим сразу, без прокрутки от старого
        self.refresh();
    }

    fn close_list(&mut self) {
        self.list = None;
        self.drop_login();
        self.note = None;
    }

    /// Поле пароля закрылось — пароль в памяти не держим.
    fn drop_login(&mut self) {
        if let Some(mut l) = self.login.take() {
            l.edit.focus(false);
            l.edit.wipe();
            self.login_fmt = Some(l.edit);
        }
    }

    fn ask(&self, f: impl FnOnce(&Sender<Msg>) + Send + 'static) {
        let tx = self.tx.clone();
        thread::spawn(move || f(&tx));
    }

    fn refresh(&mut self) {
        self.turn += 1;
        let turn = self.turn;
        self.dark = sysctl::dark();
        self.ask(move |tx| {
            let _ = tx.send(Msg::Net(turn, sysctl::network()));
        });
        self.ask(move |tx| {
            let on = sysctl::bluetooth();
            let _ = tx.send(Msg::Radio(turn, on));
            if on == Some(true) {
                let _ = tx.send(Msg::Names(turn, sysctl::bt_connected()));
            }
        });
    }

    fn scan_wifi(&mut self) {
        if !self.wifi_busy {
            self.wifi_busy = true;
            self.ask(|tx| {
                let _ = tx.send(Msg::Nets(sysctl::wifi_scan()));
            });
        }
    }

    fn scan_bt(&mut self) {
        self.bt_at = Instant::now();
        if !self.bt_busy {
            self.bt_busy = true;
            self.ask(|tx| {
                let on = sysctl::bluetooth();
                // мышь и наушники с радиоприёмником видит G HUB — им Bluetooth не нужен
                let paired = if on == Some(true) { sysctl::bt_paired() } else { Vec::new() };
                let list = crate::devbat::with_ghub(paired);
                let _ = tx.send(Msg::Paired(on, list));
            });
        }
    }

    fn show_list(&mut self, l: List) {
        self.list = Some(l);
        self.last = l;
        self.scroll = 0.0;
        self.slid = 0.0;
        self.rows_at = 0.0;
        self.armed = None;
        match l {
            List::Wifi => {
                self.nets = None;
                self.scan_wifi();
            }
            List::Bt => {
                self.paired = None;
                self.scan_bt();
            }
        }
    }

    fn back(&mut self) {
        self.close_list();
        self.refresh();
    }

    /// Esc: сначала поле пароля, потом список. `false` — закрывать нечего.
    pub fn escape(&mut self) -> bool {
        if self.login.is_some() {
            self.drop_login();
            return true;
        }
        let open = self.list.is_some();
        if open {
            self.back();
        }
        open
    }

    fn take(&mut self, m: Msg) {
        match m {
            Msg::Net(t, n) if t == self.turn => self.net = n,
            Msg::Radio(t, r) if t == self.turn => {
                self.radio = Some(r);
                self.toggling = false;
                if r != Some(true) {
                    self.names.clear();
                }
            }
            Msg::Names(t, n) if t == self.turn => self.names = n,
            Msg::Nets(r) => {
                self.wifi_busy = false;
                if self.nets.is_none() {
                    self.rows_at = 0.0;
                }
                self.nets = Some(r.map(|(nets, cur)| {
                    self.current = cur;
                    nets
                }));
                // сеть, у которой открыт пароль, пропала из списка — поле закрываем
                if self.login.as_ref().is_some_and(|l| !self.list_nets().iter().any(|n| n.ssid == l.ssid)) {
                    self.drop_login();
                }
                self.clamp();
            }
            Msg::Paired(on, list) => {
                self.bt_busy = false;
                if self.paired.is_none() {
                    self.rows_at = 0.0;
                }
                self.paired = Some((on, list));
                self.clamp();
            }
            Msg::Joined(n, true) | Msg::Login(n, Ok(())) => {
                self.joining = None;
                self.note = None;
                self.drop_login();
                self.said = Some((n.ssid, format!("Подключено · {}", strength(n.signal))));
                self.refresh();
                self.scan_wifi();
            }
            Msg::Joined(n, false) => {
                self.joining = None;
                self.note = None;
                if self.list != Some(List::Wifi) {
                    return;
                }
                if n.secured {
                    self.ask_password(n.ssid);
                } else {
                    self.note = Some((n.ssid, "Не удалось подключиться".into(), true));
                }
            }
            Msg::Login(n, Err(e)) => {
                self.joining = None;
                self.fail(n.ssid, e);
            }
            _ => {}
        }
    }

    fn ask_password(&mut self, ssid: String) {
        self.drop_login();
        if let Some(mut edit) = self.login_fmt.take() {
            edit.focus(true);
            self.login = Some(Login { ssid, edit });
        }
    }

    fn fail(&mut self, ssid: String, e: String) {
        self.note = Some((ssid, e, true));
        self.shake = 0.0;
        if let Some(l) = &mut self.login {
            l.edit.focus(true);
            l.edit.buf.select_all();
        }
    }

    fn try_login(&mut self) {
        let Some(l) = &self.login else { return };
        let (ssid, pwd) = (l.ssid.clone(), l.edit.text());
        if self.joining.is_some() {
            return;
        }
        if pwd.chars().count() < 8 {
            return self.fail(ssid, "Пароль Wi-Fi — от 8 символов".into());
        }
        let Some(n) = self.list_nets().iter().find(|n| n.ssid == ssid).cloned() else {
            return;
        };
        self.joining = Some(ssid.clone());
        self.note = Some((ssid, "Подключаюсь…".into(), false));
        self.ask(move |tx| {
            let r = sysctl::wifi_login(&n, &pwd);
            let _ = tx.send(Msg::Login(n, r));
        });
    }

    fn join(&mut self, i: usize) {
        let Some(n) = self.list_nets().get(i).cloned() else { return };
        if self.joining.is_some() {
            return;
        }
        self.drop_login();
        if !n.password_ok() {
            sysctl::open("ms-settings:network-wifi");
            self.note = Some((n.ssid, "Корпоративная сеть — вход через Параметры Windows".into(), false));
            return;
        }
        self.joining = Some(n.ssid.clone());
        self.note = Some((n.ssid.clone(), "Подключаюсь…".into(), false));
        self.ask(move |tx| {
            let ok = sysctl::wifi_join(&n);
            let _ = tx.send(Msg::Joined(n, ok));
        });
    }

    fn list_nets(&self) -> &[WifiNet] {
        match &self.nets {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    /// Таймер, пока вкладка открыта. `true` — надо перерисовать.
    pub fn tick(&mut self, audio: &mut Audio) -> bool {
        let mut dirty = false;
        while let Ok(m) = self.rx.try_recv() {
            self.take(m);
            dirty = true;
        }
        let l = self.meter.get();
        if l.seq != 0 && l.seq != self.load.seq {
            let first = self.load.seq == 0;
            self.set_load(l);
            if first {
                self.bars = self.targets();
            }
            dirty = true;
        }
        if self.audio_at.elapsed().as_millis() >= 400 {
            self.audio_at = Instant::now();
            // ползунок тянут — не двигаем его под рукой
            dirty |= !self.drag && audio.refresh();
            let mic = audio.mic_muted();
            dirty |= mic != self.mic_off;
            self.mic_off = mic;
        }
        if self.list == Some(List::Bt) && self.bt_at.elapsed().as_secs_f32() > BT_EVERY {
            self.scan_bt();
        }
        dirty | self.login.as_ref().is_some_and(|l| l.edit.tick())
    }

    fn set_load(&mut self, l: Load) {
        self.load = l;
        // шкала полоски сети — недавний максимум, но не меньше 1 МБ/с
        self.peak = (self.peak * 0.97).max(l.down).max(l.up).max(1024.0 * 1024.0);
    }

    fn targets(&self) -> [f32; 5] {
        let l = &self.load;
        let pc = |v: u32| v as f32 / 100.0;
        let net = if self.peak > 0.0 { l.down.max(l.up) / self.peak } else { 0.0 };
        [pc(l.cpu), pc(l.gpu.unwrap_or(0)), pc(l.ram), net.min(1.0) as f32, l.down as f32]
    }

    // ---------- движение ----------

    pub fn animating(&self) -> bool {
        let to = self.targets();
        self.since < 1.0
            || self.open != self.list.is_some() as u8 as f32
            || (self.list.is_some() && (self.rows_at < 1.0 || self.wifi_busy || self.bt_busy))
            || self.shake < 0.4
            || self.armed.is_some()
            || self.slid != self.scroll
            || (0..5).any(|i| self.bars[i] != to[i])
    }

    pub fn step(&mut self, dt: f64) {
        let dt = (dt as f32).clamp(0.0, 0.1);
        self.since += dt;
        self.rows_at += dt;
        self.shake += dt;
        self.spin = if self.busy() { (self.spin + dt * 450.0) % 360.0 } else { 0.0 };
        let to = self.targets();
        for (i, b) in self.bars.iter_mut().enumerate() {
            // скорость — в байтах, её «почти доехало» меряем от величины
            if i == 4 && (*b - to[i]).abs() < to[i] * 0.01 + 1.0 {
                *b = to[i];
            }
            motion::toward(b, to[i], 7.0, dt);
        }
        let mut left = self.slid - self.scroll;
        motion::toward(&mut left, 0.0, 18.0, dt);
        self.slid = if left.abs() < 0.3 { self.scroll } else { self.scroll + left };
        let on = self.list.is_some() as u8 as f32;
        let k = dt / if self.list.is_some() { 0.18 } else { 0.13 };
        self.open = if self.open < on { (self.open + k).min(on) } else { (self.open - k).max(on) };
        if let Some((_, t)) = &mut self.armed {
            *t += dt;
            if *t >= CONFIRM {
                self.armed = None;
            }
        }
    }

    fn busy(&self) -> bool {
        match self.last {
            List::Wifi => self.wifi_busy,
            List::Bt => self.bt_busy,
        }
    }

    // ---------- строки списка ----------

    fn count(&self) -> usize {
        match self.last {
            List::Wifi => self.list_nets().len(),
            List::Bt => self.paired.as_ref().map_or(0, |p| p.1.len()),
        }
    }

    /// Сколько добавляют к строке поле пароля и сообщение.
    fn extra(&self, i: usize) -> (f32, f32) {
        let Some(n) = (self.last == List::Wifi).then(|| self.list_nets().get(i)).flatten() else {
            return (0.0, 0.0);
        };
        let pwd = self.login.as_ref().is_some_and(|l| l.ssid == n.ssid);
        let note = self.note.as_ref().is_some_and(|x| x.0 == n.ssid);
        (if pwd { 40.0 } else { 0.0 }, if note { 20.0 } else { 0.0 })
    }

    /// Верх строки `i` относительно начала списка.
    fn row_y(&self, i: usize) -> f32 {
        (0..i)
            .map(|k| {
                let (a, b) = self.extra(k);
                ROW_H + ROW_GAP + a + b
            })
            .sum()
    }

    fn list_b(&self) -> f32 {
        if self.last == List::Bt { H - 13.0 - 24.0 } else { H - 13.0 }
    }

    fn max_scroll(&self) -> f32 {
        (self.row_y(self.count()) - ROW_GAP - (self.list_b() - LIST_T)).max(0.0)
    }

    fn clamp(&mut self) {
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    /// Поле пароля: левый верхний угол и строка.
    fn pwd_at(&self) -> Option<(f32, f32)> {
        let l = self.login.as_ref()?;
        let i = self.list_nets().iter().position(|n| n.ssid == l.ssid)?;
        Some((LIST_L + 44.0, LIST_T - self.slid + self.row_y(i) + ROW_H + 6.0))
    }

    // ---------- мышь и клавиши ----------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.list.is_some() {
            return self.hit_list(x, y);
        }
        for (i, (l, w)) in COLS.iter().enumerate() {
            if !(*l..l + w).contains(&x) {
                continue;
            }
            if (0.0..TILE_H).contains(&y) {
                if i < 2 {
                    let pw = self.pill_w[i];
                    if inside(x, y, l + w - IN - pw, PILL_T, pw, PILL_H) {
                        return Some([Hit::Nets, Hit::Devices][i]);
                    }
                }
                return Some([Hit::Net, Hit::Bt, Hit::Theme, Hit::Task][i]);
            }
            if inside(x, y, *l, POWER_T, *w, POWER_H) {
                return Some(Hit::Power(i as u8));
            }
        }
        if !(VOL_T..VOL_T + VOL_H).contains(&y) {
            return None;
        }
        let row = |l: f32, w: f32, h: f32| inside(x, y, l, VOL_CY - h / 2.0, w, h);
        if row(13.0, 34.0, 34.0) {
            Some(Hit::Mute)
        } else if row(SL_L - 6.0, SL_R - SL_L + 12.0, 30.0) {
            Some(Hit::Volume)
        } else if row(COMBO_X, COMBO_W, 38.0) {
            Some(Hit::Output)
        } else if row(MIC_X, 38.0, 38.0) {
            Some(Hit::Mic)
        } else {
            None
        }
    }

    fn hit_list(&self, x: f32, y: f32) -> Option<Hit> {
        if inside(x, y, LIST_L, 13.0, 30.0, 30.0) {
            return Some(Hit::Back);
        }
        if inside(x, y, LIST_R - 30.0, 13.0, 30.0, 30.0) {
            return Some(Hit::Rescan);
        }
        let bt = self.list == Some(List::Bt);
        if bt && inside(x, y, LIST_L + 4.0, H - 13.0 - 18.0, 170.0, 20.0) {
            return Some(Hit::BtSettings);
        }
        if self.bt_off() && inside(x, y, LIST_L + 4.0, LIST_T + 36.0, 160.0, 30.0) {
            return Some(Hit::BtOn);
        }
        if !inside(x, y, LIST_L, LIST_T, LIST_R - LIST_L, self.list_b() - LIST_T) {
            return None;
        }
        if let Some((px, py)) = self.pwd_at() {
            if inside(x, y, px, py, PWD_W, 34.0) {
                return Some(Hit::Password);
            }
            if inside(x, y, px + PWD_W + 8.0, py + 2.0, 70.0, 30.0) {
                return Some(Hit::Login);
            }
        }
        let i = (0..self.count()).find(|i| inside(x, y, LIST_L, LIST_T - self.slid + self.row_y(*i), LIST_R - LIST_L, ROW_H))?;
        if bt {
            return Some(Hit::Row(i as u8));
        }
        let n = &self.list_nets()[i];
        (n.ssid != self.current && x >= LIST_R - 8.0 - 110.0).then_some(Hit::Join(i as u8))
    }

    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::Net => "Параметры сети",
            Hit::Nets => "Сети Wi-Fi рядом",
            Hit::Bt if self.names.len() > 1 => return self.names.join(", "),
            Hit::Bt => "Включить / выключить Bluetooth",
            Hit::Devices => "Устройства Bluetooth",
            Hit::Theme => "Тёмная / светлая тема Windows",
            Hit::Task => "Диспетчер задач",
            Hit::Mute => "Выключить / включить звук",
            Hit::Volume => "Колёсико мыши — громче или тише",
            Hit::Mic if self.mic_off => "Микрофон выключен — нажми, чтобы включить",
            Hit::Mic => "Микрофон включён — нажми, чтобы выключить",
            Hit::Power(i) => return format!("{}: нажми дважды", POWER[i as usize].0),
            Hit::Back => "Назад",
            Hit::Rescan => "Обновить список",
            Hit::BtSettings => "Открыть параметры Bluetooth в Windows",
            Hit::Row(i) => match self.paired.as_ref().and_then(|p| p.1.get(i as usize)) {
                Some(d) if d.connected => "Отключить — в Параметрах Bluetooth",
                _ => "Подключить — в Параметрах Bluetooth",
            },
            _ => "",
        }
        .into()
    }

    pub fn press(&mut self, h: Hit, (x, y): (f32, f32), shift: bool, audio: &mut Audio) -> Act {
        if let (Some(l), false) = (&mut self.login, h == Hit::Password) {
            l.edit.focus(false);
        }
        if !matches!(h, Hit::Power(_)) {
            self.armed = None;
        }
        match h {
            Hit::Net => sysctl::open("ms-settings:network"),
            Hit::Nets => self.show_list(List::Wifi),
            Hit::Devices => self.show_list(List::Bt),
            Hit::Bt | Hit::BtOn if !self.toggling => {
                self.turn += 1; // опрос, начатый до нажатия, уже не нужен
                self.toggling = true;
                let turn = self.turn;
                let list = h == Hit::BtOn;
                self.ask(move |tx| {
                    if sysctl::toggle_bluetooth().is_none() {
                        sysctl::open("ms-settings:bluetooth");
                    }
                    let on = sysctl::bluetooth();
                    let _ = tx.send(Msg::Radio(turn, on));
                    if on == Some(true) {
                        let _ = tx.send(Msg::Names(turn, sysctl::bt_connected()));
                    }
                    if list {
                        let paired = if on == Some(true) { sysctl::bt_paired() } else { Vec::new() };
                        let all = crate::devbat::with_ghub(paired);
                        let _ = tx.send(Msg::Paired(on, all));
                    }
                });
            }
            Hit::Theme => {
                self.dark = !self.dark;
                sysctl::set_dark(self.dark);
            }
            Hit::Task => sysctl::open("taskmgr"),
            Hit::Mute => audio.toggle_mute(),
            Hit::Volume => {
                self.drag = true;
                self.drag(x, y, audio);
            }
            Hit::Output => return Act::Output,
            Hit::Mic => {
                let want = !self.mic_off;
                audio.set_mic_muted(want);
                self.mic_off = audio.mic_muted();
                return Act::Say(
                    if self.mic_off != want {
                        "Не получилось переключить микрофон"
                    } else if want {
                        "Микрофон выключен"
                    } else {
                        "Микрофон включён"
                    },
                    ICONS[I_MIC],
                );
            }
            Hit::Power(i) => {
                if self.armed.take().is_some_and(|a| a.0 == i) {
                    return Act::Power(i);
                }
                self.armed = Some((i, 0.0));
            }
            Hit::Back => self.back(),
            Hit::Rescan if self.list == Some(List::Bt) => self.scan_bt(),
            Hit::Rescan => self.scan_wifi(),
            Hit::BtSettings | Hit::Row(_) => sysctl::open("ms-settings:bluetooth"),
            Hit::Join(i) => self.join(i as usize),
            Hit::Login => self.try_login(),
            Hit::Password => {
                if let (Some((px, py)), Some(l)) = (self.pwd_at(), &mut self.login) {
                    l.edit.down(x - px, y - py, shift);
                }
            }
            _ => {}
        }
        Act::None
    }

    pub fn dragging(&self) -> bool {
        self.drag || self.login.as_ref().is_some_and(|l| l.edit.dragging())
    }

    pub fn drag(&mut self, x: f32, y: f32, audio: &mut Audio) -> bool {
        if self.drag {
            self.set_volume((x - SL_L) / (SL_R - SL_L), audio);
            return true;
        }
        let Some((px, py)) = self.pwd_at() else { return false };
        self.login.as_mut().is_some_and(|l| l.edit.drag(x - px, y - py))
    }

    pub fn up(&mut self) {
        self.drag = false;
        if let Some(l) = &mut self.login {
            l.edit.up();
        }
    }

    /// Подняли громкость — звук включается, как на «Главной».
    fn set_volume(&self, v: f32, audio: &mut Audio) {
        audio.set_level(v);
        if audio.muted && v > 0.0 {
            audio.toggle_mute();
        }
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32, audio: &mut Audio) -> bool {
        if self.list.is_some() {
            let was = self.scroll;
            self.scroll -= delta as f32 / 120.0 * 56.0;
            self.clamp();
            return self.scroll != was;
        }
        if self.hit(x, y) != Some(Hit::Volume) {
            return false;
        }
        self.set_volume(audio.level + if delta > 0 { 0.02 } else { -0.02 }, audio);
        true
    }

    pub fn char(&mut self, c: char) -> bool {
        self.login.as_mut().is_some_and(|l| l.edit.char(c))
    }

    /// Клавиша полю пароля; Enter — войти.
    pub fn type_key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        let Some(l) = &mut self.login else { return false };
        if l.edit.focused && vk == VK_RETURN.0 {
            self.try_login();
            return true;
        }
        l.edit.key(vk, ctrl, shift, hwnd)
    }

    /// ↑/↓ — громкость на 5 %, M — звук.
    pub fn key(&mut self, vk: u16, audio: &mut Audio) -> bool {
        if self.list.is_some() {
            return false;
        }
        match VIRTUAL_KEY(vk) {
            VK_UP => self.set_volume(audio.level + 0.05, audio),
            VK_DOWN => self.set_volume(audio.level - 0.05, audio),
            VK_M => audio.toggle_mute(),
            _ => return false,
        }
        true
    }

    // ---------- рисование ----------

    fn icon(&self, g: &Gfx, k: &Kit, i: usize, x: f32, y: f32, size: f32, c: Rgba, a: f32) {
        k.icon(g, &self.icons[i], x, y, size, 1.75, c, a);
    }

    /// Плитки, громкость и питание появляются каскадом: сдвиг 12 снизу, шаг 70 мс.
    fn step_in(&self, g: &Gfx, i: usize, a: f32, draw: impl FnOnce(f32)) {
        let at = i as f32 * 0.07;
        let p = motion::out(motion::span(self.since, at, 0.45));
        let o = a * motion::span(self.since, at, 0.35);
        if o > 0.005 {
            motion::placed(g, 1.0, 0.0, (0.0, 0.0), (0.0, 12.0 * (1.0 - p)), || draw(o));
        }
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32, audio: &Audio) {
        if self.open < 1.0 {
            let hov = hover.filter(|_| self.list.is_none());
            for i in 0..4 {
                self.step_in(g, i, a, |a| self.draw_tile(g, k, i, ox, oy, hov, a));
            }
            self.step_in(g, 3, a, |a| self.draw_load(g, k, ox, oy + LOAD_T, a));
            self.step_in(g, 4, a, |a| self.draw_volume(g, k, ox, oy, hov, a, audio));
            self.step_in(g, 5, a, |a| self.draw_power(g, k, ox, oy + POWER_T, hov, a));
        }
        if self.open > 0.0 {
            let p = motion::out(self.open);
            let from = [0.15, 0.4][(self.last == List::Bt) as usize];
            motion::placed(g, 0.94 + 0.06 * p, 0.0, (ox + CONTENT_W * from, oy + H * 0.1), (0.0, 0.0), || {
                self.draw_list(g, k, ox, oy, hover, a * p)
            });
        }
    }

    fn draw_tile(&self, g: &Gfx, k: &Kit, i: usize, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        let (l, w) = COLS[i];
        let x = ox + l;
        let yes = |on: bool| if on { "Вкл" } else { "Выкл" };
        let load = format!("ЦП {}\u{a0}% · ОЗУ {}\u{a0}%", self.load.cpu, self.load.ram);
        let bt = self.radio.flatten();
        let bt_text = match (self.toggling, self.radio) {
            (true, _) => "…".to_string(),
            (_, None) => "—".into(),
            (_, Some(None)) => "Нет адаптера".into(),
            (_, Some(Some(false))) => "Выключен".into(),
            _ => match self.names.as_slice() {
                [] => "Включён".into(),
                [one] => one.clone(),
                all => format!("{} {}", all.len(), plural(all.len(), "устройство", "устройства", "устройств")),
            },
        };
        let (icon, on, badge, name, sub, hit) = match i {
            0 => {
                let badge = if self.net.up { "Вкл" } else { "Нет сети" };
                (I_WIFI, self.net.up, badge, self.net.name.as_str(), self.net.status.as_str(), Hit::Net)
            }
            1 => {
                let badge = match self.radio {
                    None => "",
                    Some(r) => r.map_or("Нет", yes),
                };
                (I_BLUETOOTH, bt == Some(true), badge, "Bluetooth", bt_text.as_str(), Hit::Bt)
            }
            2 => {
                let sub = if self.dark { "Включена" } else { "Выключена" };
                (I_CONTRAST, self.dark, yes(self.dark), "Тёмная тема", sub, Hit::Theme)
            }
            _ => {
                let sub = if self.load.seq == 0 { "задач" } else { load.as_str() };
                (I_PULSE, false, "Задачи", "Диспетчер", sub, Hit::Task)
            }
        };
        // плитка загорается и гаснет, а не щёлкает
        let lit = k.flow.ease(("tile", i), on as u8 as f32);
        let bg = if hover == Some(hit) { HOVER } else { theme::CARD };
        k.fill_round(g, x, oy, w, TILE_H, 18.0, bg, a);
        k.stroke_round(g, x, oy, w, TILE_H, 18.0, theme::mix(theme::CARD_BORDER, ON_BORDER, lit), a);
        k.fill_round(g, x + IN, oy + IN, DOT, DOT, 14.0, theme::mix(theme::PLATE, theme::accent(), lit), a);
        let ink = theme::mix(theme::accent(), theme::BG, lit);
        self.icon(g, k, icon, x + IN + 13.0, oy + IN + 13.0, 22.0, ink, a);
        if !badge.is_empty() {
            let bw = measure(g, badge, &self.f.badge).ceil() + 20.0;
            let (bx, by) = (x + w - IN - bw, oy + IN + (DOT - 22.0) / 2.0);
            k.stroke_round(g, bx, by, bw, 22.0, 11.0, theme::CARD_BORDER, a);
            k.text(g, badge, &self.f.badge, gfx::rect(bx, by, bx + bw, by + 21.0), theme::MUTED, a);
        }
        let b = oy + TILE_H - IN;
        let r = x + w - IN;
        // справа от названия — пилюля «Сети ›»
        let nr = if i < 2 { r - self.pill_w[i] - 6.0 } else { r };
        k.text(g, name, &self.f.name, gfx::rect(x + IN, b - 42.0, nr, b - 19.0), theme::FG, a);
        k.text(g, sub, &self.f.sub, gfx::rect(x + IN, b - 18.0, r, b), theme::MUTED, a);
        if i < 2 {
            let (pw, h) = (self.pill_w[i], [Hit::Nets, Hit::Devices][i]);
            let (px, py) = (r - pw, oy + PILL_T);
            let bg = if hover == Some(h) { theme::CHIP_HOVER } else { theme::CHIP_BG };
            k.fill_round(g, px, py, pw, PILL_H, 13.0, bg, a);
            k.stroke_round(g, px, py, pw, PILL_H, 13.0, theme::CARD_BORDER, a);
            let t = ["Сети", "Список"][i];
            k.text(g, t, &self.f.pill, gfx::rect(px + 11.0, py, px + pw, py + 25.0), theme::FG, a);
            k.icon(g, &self.icons[I_CHEVRIGHT], px + pw - 20.0, py + 7.5, 11.0, 2.0, theme::FG, a);
        }
    }

    fn draw_load(&self, g: &Gfx, k: &Kit, ox: f32, y: f32, a: f32) {
        k.fill_round(g, ox, y, CONTENT_W, LOAD_H, 18.0, theme::CARD, a);
        k.stroke_round(g, ox, y, CONTENT_W, LOAD_H, 18.0, theme::CARD_BORDER, a);
        let pc = |v: f32| format!("{}\u{a0}%", (v * 100.0).round() as i32);
        let b = &self.bars;
        let cells = [
            (pc(b[0]), "Процессор", b[0], true),
            (pc(b[1]), "Видеокарта", b[1], self.load.gpu.is_some()),
            (pc(b[2]), "Память", b[2], true),
            (format!("↓{}", sysctl::speed(b[4] as f64)), "Сеть", b[3], true),
        ];
        // нет счётчиков видеокарты — остальные делят место
        let n = cells.iter().filter(|c| c.3).count() as f32;
        let w = (CONTENT_W - 2.0 * IN + 16.0) / n - 16.0;
        for (i, (val, label, f, _)) in cells.iter().filter(|c| c.3).enumerate() {
            let x = ox + IN + i as f32 * (w + 16.0);
            let vw = measure(g, val, &self.f.val).ceil();
            k.text(g, val, &self.f.val, gfx::rect(x, y + 11.0, x + vw + 4.0, y + 33.0), theme::FG, a);
            k.text(g, label, &self.f.label, gfx::rect(x + vw + 7.0, y + 14.0, x + w, y + 33.0), theme::MUTED, a);
            k.fill_round(g, x, y + 41.0, w, 3.0, 1.5, theme::PLATE, a);
            if *f > 0.004 {
                k.fill_round(g, x, y + 41.0, (w * f).max(3.0), 3.0, 1.5, theme::FG, a);
            }
        }
    }

    fn draw_volume(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32, audio: &Audio) {
        let (y, cy) = (oy + VOL_T, oy + VOL_CY);
        k.fill_round(g, ox, y, CONTENT_W, VOL_H, 18.0, theme::CARD, a);
        k.stroke_round(g, ox, y, CONTENT_W, VOL_H, 18.0, theme::CARD_BORDER, a);
        if hover == Some(Hit::Mute) {
            k.fill_round(g, ox + 13.0, cy - 17.0, 34.0, 34.0, 12.0, HOVER, a);
        }
        let ic = if audio.muted || audio.level < 0.005 { I_MUTE } else { I_VOLUME };
        self.icon(g, k, ic, ox + 21.0, cy - 9.0, 18.0, theme::FG, a);
        let (l, w) = (ox + SL_L, SL_R - SL_L);
        k.fill_round(g, l, cy - 2.0, w, 4.0, 2.0, theme::TRACK, a);
        if audio.level > 0.0 {
            k.fill_round(g, l, cy - 2.0, w * audio.level, 4.0, 2.0, theme::accent(), a);
        }
        if hover == Some(Hit::Volume) || self.drag {
            k.circle(g, l + w * audio.level, cy, 6.5, theme::FG, a);
        }
        let t = ((audio.level * 100.0).round() as i32).to_string();
        let r = gfx::rect(ox + VOLTXT_X, cy - 15.0, ox + VOLTXT_X + 30.0, cy + 14.0);
        k.text(g, &t, &self.f.vol, r, COMBO_FG, a);
        // устройство вывода
        let x = ox + COMBO_X;
        let bg = if hover == Some(Hit::Output) { theme::CHIP_HOVER } else { theme::CHIP_BG };
        k.fill_round(g, x, cy - 19.0, COMBO_W, 38.0, 10.0, bg, a);
        k.stroke_round(g, x, cy - 19.0, COMBO_W, 38.0, 10.0, theme::CARD_BORDER, a);
        let name = if audio.name.is_empty() {
            "Устройство вывода"
        } else {
            &audio.name
        };
        let r = gfx::rect(x + 12.0, cy - 19.0, x + COMBO_W - 28.0, cy + 18.0);
        k.text(g, name, &self.f.sub, r, COMBO_FG, a);
        let (vx, vy) = (x + COMBO_W - 18.0, cy - 2.0);
        let br = k.color(g, theme::MUTED, a);
        unsafe {
            g.ctx.DrawLine(gfx::pt(vx, vy), gfx::pt(vx + 4.0, vy + 4.0), br, 1.5, None);
            g.ctx.DrawLine(gfx::pt(vx + 4.0, vy + 4.0), gfx::pt(vx + 8.0, vy), br, 1.5, None);
        }
        // подсвечено — микрофон работает
        let x = ox + MIC_X;
        let bg = match (self.mic_off, hover == Some(Hit::Mic)) {
            (false, _) => theme::SEL_BG,
            (_, true) => theme::CHIP_HOVER,
            _ => theme::CHIP_BG,
        };
        k.fill_round(g, x, cy - 19.0, 38.0, 38.0, 14.0, bg, a);
        self.icon(
            g,
            k,
            I_MIC,
            x + 12.0,
            cy - 7.0,
            14.0,
            if self.mic_off { theme::CHIP_FG } else { theme::accent() },
            a,
        );
        if self.mic_off {
            let br = k.color(g, theme::CHIP_FG, a);
            unsafe { g.ctx.DrawLine(gfx::pt(x + 12.5, cy - 6.5), gfx::pt(x + 25.5, cy + 6.5), br, 1.5, None) };
        }
    }

    fn draw_power(&self, g: &Gfx, k: &Kit, ox: f32, y: f32, hover: Option<Hit>, a: f32) {
        for (i, (l, w)) in COLS.iter().enumerate() {
            let (label, icon) = POWER[i];
            let x = ox + l;
            let armed = self.armed.filter(|t| t.0 as usize == i).map(|t| t.1);
            let (bg, border, ink) = match armed {
                Some(_) => (DANGER_BG, DANGER, DANGER),
                None if hover == Some(Hit::Power(i as u8)) => (HOVER, theme::CARD_BORDER, theme::FG),
                None => (theme::CARD, theme::CARD_BORDER, theme::FG),
            };
            k.fill_round(g, x, y, *w, POWER_H, 12.0, bg, a);
            k.stroke_round(g, x, y, *w, POWER_H, 12.0, border, a);
            let text = if armed.is_some() { "Нажми ещё раз" } else { label };
            let tw = measure(g, text, &self.f.btn).ceil();
            let tx = x + (w - tw - 25.0) / 2.0;
            self.icon(g, k, icon, tx, y + 19.5, 17.0, ink, a);
            k.text(g, text, &self.f.btn, gfx::rect(tx + 25.0, y, tx + 29.0 + tw, y + POWER_H - 1.0), ink, a);
            if let Some(t) = armed {
                let bw = (w - 30.0) * (1.0 - t / CONFIRM).max(0.0);
                k.fill_round(g, x + 15.0, y + POWER_H - 10.0, bw, 3.0, 1.5, DANGER, a);
            }
        }
    }

    fn draw_list(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        k.fill_round(g, ox, oy, CONTENT_W, H, 18.0, theme::CARD, a);
        k.stroke_round(g, ox, oy, CONTENT_W, H, 18.0, theme::CARD_BORDER, a);
        let bt = self.last == List::Bt;
        let (l, r, y) = (ox + LIST_L, ox + LIST_R, oy + 13.0);
        for (h, x) in [(Hit::Back, l), (Hit::Rescan, r - 30.0)] {
            if hover == Some(h) {
                k.fill_round(g, x, y, 30.0, 30.0, 12.0, HOVER, a);
            }
        }
        self.icon(g, k, I_BACK, l + 8.0, y + 8.0, 14.0, theme::FG, a);
        motion::placed(g, 1.0, self.spin.to_radians(), (r - 15.0, y + 15.0), (0.0, 0.0), || {
            self.icon(g, k, I_RESTART, r - 22.0, y + 8.0, 14.0, theme::FG, a)
        });
        let title = if bt { "Bluetooth" } else { "Wi-Fi" };
        let tw = measure(g, title, &self.f.val).ceil();
        k.text(g, title, &self.f.val, gfx::rect(l + 36.0, y, l + 40.0 + tw, y + 28.0), theme::FG, a);
        let hr = gfx::rect(l + 46.0 + tw, y + 1.0, r - 40.0, y + 30.0);
        k.text(g, &self.hint(), &self.f.label, hr, theme::MUTED, a);
        if bt {
            let ink = if hover == Some(Hit::BtSettings) { theme::FG } else { theme::MUTED };
            let fy = oy + H - 13.0 - 16.0;
            self.icon(g, k, I_GEAR, l + 4.0, fy + 1.5, 13.0, ink, a);
            let t = "Настройки Bluetooth";
            let w = measure(g, t, &self.f.pill).ceil();
            k.text(g, t, &self.f.pill, gfx::rect(l + 23.0, fy, l + 27.0 + w, fy + 16.0), ink, a);
            self.icon(g, k, I_EXTERNAL, l + 28.0 + w, fy + 2.5, 11.0, ink, a);
        }
        if let Some(s) = self.empty() {
            k.text(g, s, &self.f.sub, gfx::rect(l + 4.0, oy + LIST_T + 6.0, r, oy + LIST_T + 26.0), theme::MUTED, a);
        }
        if self.bt_off() {
            let t = if self.toggling { "Включаю…" } else { "Включить Bluetooth" };
            self.chip(g, k, t, (l + 4.0, oy + LIST_T + 36.0, 160.0), true, hover == Some(Hit::BtOn), a);
        }
        let (top, bottom) = (oy + LIST_T, oy + self.list_b());
        let view = ui::view(g, gfx::rect(l, top, r, bottom), self.slid, self.max_scroll());
        for i in 0..self.count() {
            let y = top - self.slid + self.row_y(i);
            if y > bottom || y + ROW_H + 70.0 < top {
                continue;
            }
            let at = i.min(10) as f32 * 0.035;
            let p = motion::out(motion::span(self.rows_at, at, 0.32));
            let o = a * motion::span(self.rows_at, at, 0.26);
            let y = y + 8.0 * (1.0 - p);
            if bt {
                self.draw_device(g, k, i, l, y, r, hover, o);
            } else {
                self.draw_net(g, k, i, l, y, r, hover, o);
            }
        }
        drop(view);
        let max = self.max_scroll();
        if max > 0.0 {
            edit::bar(g, k, r + 4.0, top, bottom - top, self.slid, max, a);
        }
    }

    fn hint(&self) -> String {
        if self.last == List::Wifi {
            return match &self.nets {
                None => "ищу сети…".into(),
                Some(Err(_)) => String::new(),
                Some(Ok(v)) if v.is_empty() => "сетей рядом не видно".into(),
                Some(Ok(v)) => format!("{} {}", v.len(), plural(v.len(), "сеть", "сети", "сетей")),
            };
        }
        match &self.paired {
            None => "ищу устройства…".into(),
            Some((None, v)) if v.is_empty() => "нет адаптера".into(),
            Some((Some(false), v)) if v.is_empty() => "выключен".into(),
            Some((_, v)) if v.is_empty() => "нет сопряжённых устройств".into(),
            Some((_, v)) => match v.iter().filter(|d| d.connected).count() {
                0 => format!("{} {}", v.len(), plural(v.len(), "устройство", "устройства", "устройств")),
                n => format!("{n} из {} подключено", v.len()),
            },
        }
    }

    /// Bluetooth выключен и показать нечего — тогда большая кнопка «Включить».
    fn bt_off(&self) -> bool {
        self.last == List::Bt && matches!(&self.paired, Some((Some(false), v)) if v.is_empty())
    }

    /// Текст вместо пустого списка.
    fn empty(&self) -> Option<&str> {
        match (self.last, &self.nets, &self.paired) {
            (List::Wifi, Some(Err(e)), _) => Some(e),
            (List::Bt, _, Some((_, v))) if !v.is_empty() => None,
            (List::Bt, _, Some((None, _))) => Some("Bluetooth-адаптер не найден"),
            (List::Bt, _, Some((Some(false), _))) => Some("Bluetooth выключен — включи, чтобы увидеть устройства"),
            (List::Bt, _, Some((_, v))) if v.is_empty() => Some("Сопряги устройство в Параметрах Windows — оно появится здесь"),
            _ => None,
        }
    }

    /// Кнопка-пилюля: светлая — главное действие.
    fn chip(&self, g: &Gfx, k: &Kit, t: &str, (x, y, w): (f32, f32, f32), main: bool, hover: bool, a: f32) {
        let (bg, ink) = match (main, hover) {
            (true, h) => (theme::accent(), if h { hex(0x000000, 0.75) } else { theme::BG }),
            (_, true) => (theme::SEL_BG, theme::FG),
            _ => (theme::CHIP_HOVER, theme::FG),
        };
        k.fill_round(g, x, y, w, 30.0, 15.0, bg, a);
        k.text(g, t, &self.f.chip, gfx::rect(x, y, x + w, y + 29.0), ink, a);
    }

    /// Подложка строки: значок, имя и вторая строка.
    fn draw_row(&self, g: &Gfx, k: &Kit, (l, y, r): (f32, f32, f32), on: bool, hover: bool, name: &str, sub: &str, right: f32, a: f32) {
        k.fill_round(g, l, y, r - l, ROW_H, 14.0, if hover { theme::CHIP_HOVER } else { theme::PLATE }, a);
        k.fill_round(g, l + 10.0, y + 8.0, 34.0, 34.0, 11.0, if on { theme::accent() } else { theme::CHIP_BG }, a);
        let x = l + 54.0;
        k.text(g, name, &self.f.row, gfx::rect(x, y + 6.0, right, y + 26.0), theme::FG, a);
        k.text(g, sub, &self.f.label, gfx::rect(x, y + 26.0, right, y + 43.0), theme::MUTED, a);
    }

    fn draw_net(&self, g: &Gfx, k: &Kit, i: usize, l: f32, y: f32, r: f32, hover: Option<Hit>, a: f32) {
        let n = &self.list_nets()[i];
        let on = n.ssid == self.current;
        let sub = if on {
            "Подключено".to_string()
        } else {
            let s = if n.secured { "Защищённая" } else { "Открытая" };
            format!("{s} · {}", strength(n.signal))
        };
        self.draw_row(g, k, (l, y, r), on, false, &n.ssid, &sub, r - 150.0, a);
        let ink = if on { theme::BG } else { theme::FG };
        let bars = match n.signal {
            70.. => 3,
            40.. => 2,
            1.. => 1,
            0 => 0,
        };
        for s in 0..3 {
            let o = if s < bars { 1.0 } else { 0.28 };
            k.icon(g, &self.icons[I_ARC + s], l + 18.0, y + 16.0, 18.0, 2.0, ink, a * o);
        }
        k.icon(g, &self.icons[I_ARC + 3], l + 18.0, y + 16.0, 18.0, 2.6, ink, a);
        if n.secured {
            let w = measure(g, &n.ssid, &self.f.row).min(r - 150.0 - l - 54.0);
            self.icon(g, k, I_LOCK, l + 60.0 + w, y + 10.5, 12.0, theme::MUTED, a);
        }
        if !on {
            let busy = self.joining.as_deref() == Some(&n.ssid);
            let t = if busy { "Жду…" } else { "Подключить" };
            self.chip(g, k, t, (r - 118.0, y + 10.0, 110.0), false, hover == Some(Hit::Join(i as u8)), a);
        }
        let (pwd, note) = self.extra(i);
        if let (true, Some(lg)) = (pwd > 0.0, &self.login) {
            // неверный пароль — поле качает головой
            let t = self.shake.min(0.36);
            let dx = -7.0 * (t / 0.36 * 6.0 * std::f32::consts::PI).sin() * (1.0 - t / 0.36);
            let (x, py) = (l + 44.0 + dx, y + ROW_H + 6.0);
            lg.edit.draw(g, k, x, py, a);
            self.chip(g, k, "Войти", (x + PWD_W + 8.0, py + 2.0, 70.0), true, hover == Some(Hit::Login), a);
        }
        if let (true, Some((_, s, bad))) = (note > 0.0, &self.note) {
            let ny = y + ROW_H + pwd + 3.0;
            let c = if *bad { DANGER } else { theme::MUTED };
            k.text(g, s, &self.f.label, gfx::rect(l + 46.0, ny, r, ny + 17.0), c, a);
        }
    }

    fn draw_device(&self, g: &Gfx, k: &Kit, i: usize, l: f32, y: f32, r: f32, hover: Option<Hit>, a: f32) {
        let Some(d) = self.paired.as_ref().and_then(|p| p.1.get(i)) else { return };
        let (icon, kind) = kind_icon(d.kind);
        let sub = format!("{}{kind}", if d.connected { "Подключено" } else { "Не подключено" });
        let hov = hover == Some(Hit::Row(i as u8));
        self.draw_row(g, k, (l, y, r), d.connected, hov, &d.name, &sub, r - 80.0, a);
        let ink = if d.connected { theme::BG } else { theme::FG };
        self.icon(g, k, icon, l + 18.5, y + 16.5, 17.0, ink, a);
        if let Some(b) = d.battery {
            let low = b <= 20;
            let t = format!("{b}\u{a0}%");
            let w = measure(g, &t, &self.f.pill).ceil();
            let x = r - 12.0 - w;
            let c = if low { DANGER } else { theme::FG };
            k.text(g, &t, &self.f.pill, gfx::rect(x, y, x + w + 4.0, y + ROW_H - 1.0), c, a);
            self.icon(g, k, I_BATTERY, x - 20.0, y + 17.0, 16.0, if low { DANGER } else { theme::MUTED }, a);
        }
    }

    /// Вымышленные данные для снимков.
    #[cfg(test)]
    pub fn fake(&mut self, list: &str) {
        self.net = Net {
            name: "Wi-Fi".into(),
            status: "Home-5G".into(),
            up: true,
        };
        self.radio = Some(Some(true));
        self.names = vec!["WH-1000XM4".into()];
        self.dark = true;
        self.set_load(Load {
            seq: 1,
            cpu: 18,
            ram: 61,
            gpu: Some(7),
            down: 3.0 * 1024.0 * 1024.0,
            up: 0.4 * 1024.0 * 1024.0,
        });
        self.bars = self.targets();
        (self.since, self.rows_at) = (9.0, 9.0);
        (self.wifi_busy, self.bt_busy) = (false, false);
        self.list = match list {
            "wifi" => Some(List::Wifi),
            "bt" => Some(List::Bt),
            _ => None,
        };
        self.last = self.list.unwrap_or(List::Wifi);
        self.open = self.list.is_some() as u8 as f32;
        self.current = "Home-5G".into();
        self.nets = Some(Ok(vec![
            WifiNet::fake("Home-5G", 92, true),
            WifiNet::fake("Cafe Free", 55, false),
            WifiNet::fake("Neighbors", 30, true),
        ]));
        let dev = |name: &str, kind, connected, battery| Device {
            name: name.into(),
            kind,
            connected,
            battery,
            ..Default::default()
        };
        let all = vec![
            dev("WH-1000XM4", Kind::Audio, true, Some(80)),
            dev("MX Master 3S", Kind::Mouse, true, Some(15)),
            dev("Keychron K2", Kind::Keyboard, false, None),
            dev("Pixel 8", Kind::Phone, false, None),
            dev("Xbox Wireless Controller", Kind::Gamepad, false, None),
        ];
        self.paired = Some((Some(true), all));
    }

    /// Для снимка: у третьей сети спросили пароль, и он не подошёл.
    #[cfg(test)]
    pub fn fake_password(&mut self) {
        self.ask_password("Neighbors".into());
        "секрет12".chars().for_each(|c| {
            self.char(c);
        });
        self.note = Some(("Neighbors".into(), "Не подключилось — проверь пароль".into(), true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn склонения() {
        let f = |n| plural(n, "сеть", "сети", "сетей");
        assert_eq!([f(1), f(3), f(5), f(11), f(21), f(112)], ["сеть", "сети", "сетей", "сетей", "сеть", "сетей"]);
    }

    #[test]
    fn столбцы_сходятся() {
        assert_eq!(COLS[3].0 + COLS[3].1, CONTENT_W);
        assert_eq!(POWER_T + POWER_H, H);
        assert!(COLS.windows(2).all(|c| c[1].0 - c[0].0 - c[0].1 == 10.0));
    }
}
