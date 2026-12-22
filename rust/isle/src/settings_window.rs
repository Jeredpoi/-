//! Окно настроек: своё окно на той же отрисовке (DirectComposition + Direct2D), что и остров.
//! Слева разделы, справа строки-переключатели. Каждое изменение сразу пишется в `settings.json`
//! (свежее чтение → правка одного поля → запись: неизвестные Rust-версии поля не теряются),
//! а главному окну уходит `WM_SETTINGS` — оно перечитывает настройки и применяет их.

use std::cell::RefCell;
use std::sync::Once;

use serde_json::{Map, Value};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::aisettings::{self, Pick, Press, Ready};
use crate::cliptab::popup;
use crate::edit::{Edit, Field};
use crate::gfx::{self, Gfx};
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use crate::{hotkeys, journal, panel, settings, storage};

/// Главному окну: настройки изменились — перечитать и применить.
pub const WM_SETTINGS: u32 = WM_APP + 40;

// размеры в DIP
const W: f32 = 760.0;
const H: f32 = 560.0;
const TITLE_H: f32 = 48.0;
const SIDE_X: f32 = 12.0;
const SIDE_W: f32 = 184.0;
const SIDE_ITEM_H: f32 = 36.0;
const CONTENT_X: f32 = 212.0;
const CONTENT_R: f32 = W - 20.0;
const HEAD_H: f32 = 40.0;
const ROW_H: f32 = 60.0;
const ROW_GAP: f32 = 6.0;
const SWITCH_W: f32 = 40.0;
const SWITCH_H: f32 = 22.0;
const KEY_W: f32 = 170.0;
const PICK_W: f32 = 210.0;
const BTN_W: f32 = 120.0;
const FIELD_W: f32 = 260.0;
const FIELD_H: f32 = 34.0;
/// мигание курсора в поле
const TIMER_CARET: usize = 1;

/// фон окна чуть светлее чистого чёрного острова
const WIN_BG: Rgba = (0x0C as f32 / 255.0, 0x0C as f32 / 255.0, 0x0F as f32 / 255.0, 1.0);

/// WM_MOUSELEAVE лежит в Win32_UI_Controls — ради одной константы фичу не тянем
const WM_MOUSELEAVE: u32 = 0x02A3;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Isle");

enum Item {
    /// логическое поле `settings.json`; `dep` — поле, без которого строка неактивна
    Flag {
        key: &'static str,
        def: bool,
        title: &'static str,
        hint: &'static str,
        dep: Option<&'static str>,
    },
    /// показывать вкладку (обратное к `HiddenTabs`)
    Tab(usize),
    /// сочетание клавиш: поле настроек, номер у Windows, сочетание по умолчанию
    Hotkey {
        key: &'static str,
        id: i32,
        def: &'static str,
        title: &'static str,
        hint: &'static str,
    },
    Pick(Pick),
    Press(Press),
    /// поле ввода; `secret` — ключ: хранится зашифрованным и обратно не показывается
    Text {
        key: &'static str,
        title: &'static str,
        hint: &'static str,
        secret: bool,
        place: &'static str,
    },
    Autostart,
    Note {
        title: &'static str,
        hint: &'static str,
    },
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

fn flag(key: &'static str, def: bool, title: &'static str, hint: &'static str, dep: Option<&'static str>) -> Item {
    Item::Flag { key, def, title, hint, dep }
}

fn field(key: &'static str, title: &'static str, hint: &'static str, place: &'static str) -> Item {
    Item::Text {
        key,
        title,
        hint,
        place,
        secret: key.ends_with("Protected"),
    }
}

fn sections() -> Vec<Section> {
    vec![
        Section {
            title: "Общие",
            items: vec![
                flag(
                    "ExpandOnHover",
                    true,
                    "Раскрывать при наведении",
                    "Остров открывается, если задержать курсор на чёлке",
                    None,
                ),
                Item::Hotkey {
                    key: "Hotkey",
                    id: hotkeys::HK_TOGGLE,
                    def: "",
                    title: "Горячая клавиша острова",
                    hint: "Открыть или свернуть остров",
                },
                flag(
                    "HideInFullscreen",
                    true,
                    "Прятать на полном экране",
                    "Подведи курсор к верху — остров выглянет",
                    None,
                ),
                flag("LoadInGames", true, "Нагрузка в играх", "Процессор, видеокарта, память и сеть в чёлке", None),
                Item::Autostart,
                flag("DebugLog", true, "Подробный журнал", "Больше технических записей для диагностики", None),
            ],
        },
        Section {
            title: "Вкладки",
            // «Главная» есть всегда
            items: (1..panel::TABS.len()).map(Item::Tab).collect(),
        },
        Section {
            title: "Уведомления",
            items: vec![
                flag(
                    "NotificationToasts",
                    true,
                    "Уведомления приложений в чёлке",
                    "Мессенджеры, почта и другие программы",
                    None,
                ),
                flag(
                    "NotificationsOnlyInIsland",
                    false,
                    "Только в острове",
                    "Убирать показанное уведомление из центра уведомлений Windows",
                    Some("NotificationToasts"),
                ),
                flag("LayoutToasts", true, "Раскладка", "Плашка с языком после переключения", None),
                flag("CapsToasts", true, "Caps Lock", "Плашка, когда включился или выключился", None),
                flag("BatteryToasts", true, "Заряд батареи", "Зарядка подключена, батарея садится", None),
                flag("DoNotDisturb", false, "Не беспокоить", "Не показывать уведомления, пока включено", None),
            ],
        },
        Section {
            title: "Плеер",
            items: vec![
                flag("MediaEnabled", true, "Плеер", "Музыка и видео из системных медиа-сессий", None),
                flag(
                    "CoverTint",
                    true,
                    "Свечение от обложки",
                    "Подсветка плеера цветом обложки",
                    Some("MediaEnabled"),
                ),
            ],
        },
        Section {
            title: "Календарь",
            items: vec![
                flag(
                    "CalendarReminders",
                    true,
                    "Напоминания о событиях",
                    "Плашка в чёлке перед началом события",
                    None,
                ),
                flag("CalendarSound", true, "Звук напоминаний", "", Some("CalendarReminders")),
            ],
        },
        Section {
            title: "ИИ",
            items: vec![
                Item::Pick(Pick::Service),
                field("AiKeyProtected", "Ключ", "Вставь и нажми Enter", "Вставь ключ"),
                Item::Press(Press::Test),
                field("AiModel", "Модель", "Имя, как у сервиса", "модель"),
                Item::Press(Press::Models),
                Item::Press(Press::GetKey),
                field("AiBaseUrl", "Адрес сервиса", "Нужен только своему", "https://…/v1"),
                Item::Press(Press::DropKey),
            ],
        },
        Section {
            title: "Диктовка",
            items: vec![
                Item::Hotkey {
                    key: "HotkeyVoice",
                    id: hotkeys::HK_VOICE,
                    def: "Ctrl+Alt+D",
                    title: "Горячая клавиша",
                    hint: "Скажи — и текст в буфере",
                },
                Item::Hotkey {
                    key: "HotkeyVoiceCommand",
                    id: hotkeys::HK_COMMAND,
                    def: "Ctrl+Alt+A",
                    title: "Голосовая команда",
                    hint: "Зажми и скажи: «открой телеграм»",
                },
                flag("VoiceAutoPaste", true, "Сразу вставлять текст", "Туда, где стоит курсор", None),
                flag("VoicePunctuate", true, "Знаки препинания", "Расставляет ИИ, слова не меняет", None),
                Item::Pick(Pick::Lang),
                Item::Pick(Pick::Voice),
                field("VoiceKeyProtected", "Свой ключ", "Пусто — берётся из «ИИ»", "Вставь ключ"),
                Item::Press(Press::VoiceTest),
                field("VoiceModel", "Модель", "Имя, как у сервиса", "модель"),
                Item::Press(Press::VoiceModels),
                field("VoiceBaseUrl", "Адрес сервиса", "Нужен только своему", "https://…/v1"),
                Item::Press(Press::VoiceDropKey),
            ],
        },
        Section {
            title: "Запись экрана",
            items: vec![
                Item::Hotkey {
                    key: "HotkeyRecord",
                    id: hotkeys::HK_RECORD,
                    def: "Ctrl+Alt+R",
                    title: "Горячая клавиша",
                    hint: "Начать запись, потом — пауза и стоп",
                },
                flag("RecordSystemAudio", true, "Звук компьютера", "Музыка, игры, видео", None),
                flag("RecordMic", false, "Микрофон", "Можно включить и во время записи", None),
                flag("ObsStatus", true, "Запись OBS в чёлке", "«REC» и «LIVE», пока OBS пишет", None),
                field("ObsPort", "Порт OBS", "Инструменты → Настройки сервера WebSocket", "4455"),
                field("ObsPasswordProtected", "Пароль OBS", "Если он включён в OBS", "Вставь пароль"),
                field("ObsRecordFolder", "Папка записей OBS", "Пусто — как настроено в OBS", "D:\\Видео"),
                Item::Press(Press::ObsTest),
            ],
        },
        Section {
            title: "Обновления",
            items: vec![
                Item::Note {
                    title: concat!("Isle на Rust ", env!("CARGO_PKG_VERSION")),
                    hint: "Версия в разработке",
                },
                // заглушка: «Что нового» перенесём позже
                Item::Note {
                    title: "Что нового",
                    hint: "Список изменений появится здесь позже",
                },
            ],
        },
    ]
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Close,
    Section(usize),
    Row(usize),
}

struct Fonts {
    title: IDWriteTextFormat,
    side: IDWriteTextFormat,
    head: IDWriteTextFormat,
    row: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    key: IDWriteTextFormat,
}

struct Win {
    hwnd: HWND,
    owner: HWND,
    gfx: Gfx,
    kit: Kit,
    fonts: Fonts,
    close_icon: ID2D1PathGeometry,
    dpi: u32,
    sections: Vec<Section>,
    current: usize,
    scroll: f32,
    hover: Option<Hit>,
    tracking: bool,
    /// записываем новое сочетание: поле настроек и номер у Windows
    recording: Option<(&'static str, i32)>,
    /// поля ввода: ключ настройки и само поле
    edits: Vec<(&'static str, Edit)>,
    /// ответы проверок
    said: Vec<(Press, String)>,
    data: Map<String, Value>,
    autostart: bool,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
}

/// Открыть настройки сразу на разделе.
pub fn open_at(owner: HWND, title: &str) {
    open(owner);
    WIN.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut()
            && let Some(i) = w.sections.iter().position(|s| s.title == title)
        {
            (w.current, w.scroll) = (i, 0.0);
            w.draw();
        }
    });
}

/// Открыть окно настроек (или поднять уже открытое). `owner` — главное окно, ему уходит `WM_SETTINGS`.
pub fn open(owner: HWND) {
    let existing = WIN.with(|w| w.borrow().as_ref().map(|w| w.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }
    if let Err(e) = create(owner) {
        journal::error("settings", &format!("окно настроек не открылось: {e}"));
    }
}

fn create(owner: HWND) -> Result<()> {
    static CLASS: Once = Once::new();
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleRustSettings");
        CLASS.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: crate::tray::icon(32).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
        });

        // по центру монитора, где сейчас курсор
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let s = dx.max(96) as f32 / 96.0;
        let (pw, ph) = ((W * s).round() as i32, (H * s).round() as i32);
        let wa = mi.rcWork;
        let x = wa.left + ((wa.right - wa.left) - pw) / 2;
        let y = wa.top + ((wa.bottom - wa.top) - ph) / 2;

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            class,
            w!("Настройки Isle"),
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            pw,
            ph,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        // скруглённые углы Windows 11
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let mut g = Gfx::new(hwnd, (rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32, dpi as f32)?;
        g.white = crate::hdr::sdr_white(mon);
        let kit = Kit::new(&g)?;
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        let fonts = Fonts {
            title: ui::one_line(&g, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            side: ui::one_line(&g, 13.5, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            head: ui::one_line(&g, 20.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            row: ui::one_line(&g, 13.5, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            hint: ui::one_line(&g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            key: ui::one_line(&g, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        };
        let close_icon = ui::geo(&g, "M7 7l10 10M17 7L7 17")?;
        let sections = sections();
        let mut edits = Vec::new();
        for it in sections.iter().flat_map(|s| &s.items) {
            if let Item::Text { key, secret, place, .. } = *it {
                let mut e = Edit::new(&g, false, 13.0, FIELD_W, FIELD_H, (10.0, 0.0), place)?;
                e.secret = secret;
                edits.push((key, e));
            }
        }
        let mut win = Win {
            hwnd,
            owner,
            gfx: g,
            kit,
            fonts,
            close_icon,
            dpi,
            sections,
            current: 0,
            scroll: 0.0,
            hover: None,
            tracking: false,
            recording: None,
            edits,
            said: Vec::new(),
            data: fresh(),
            autostart: autostart_on(),
        };
        win.fill();
        win.draw();
        SetTimer(Some(hwnd), TIMER_CARET, 265, None);
        WIN.with(|w| *w.borrow_mut() = Some(win));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        journal::debug("settings", "окно настроек открыто");
    }
    Ok(())
}

/// Что сделать после обработки сообщения, когда состояние окна уже отпущено
/// (такие вызовы сами шлют сообщения в оконную процедуру).
enum After {
    Nothing,
    Close,
    /// меню выбора у курсора
    Pick(Pick),
    Models(Press, Vec<String>),
    /// меню правой кнопки у поля
    Edit(&'static str),
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_DPICHANGED {
        unsafe {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WIN.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut()
                && let Some(w) = g.as_mut()
            {
                w.dpi = (wp.0 & 0xFFFF) as u32;
                w.resize();
            }
        });
        return LRESULT(0);
    }
    let mut res = None;
    let after = WIN.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return After::Nothing };
        let Some(w) = guard.as_mut().filter(|w| w.hwnd == hwnd) else {
            return After::Nothing;
        };
        let (r, a) = w.on(msg, wp, lp);
        res = r;
        a
    });
    match after {
        After::Pick(p) => pick(hwnd, p),
        After::Models(p, list) => pick_model(hwnd, p, list),
        After::Edit(key) => edit_menu(hwnd, key),
        After::Nothing => {}
        After::Close => {
            // сначала забираем состояние (без заимствования во время DestroyWindow), потом рушим окно
            let w = WIN.with(|w| w.borrow_mut().take());
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            drop(w);
            journal::debug("settings", "окно настроек закрыто");
        }
    }
    match res {
        Some(r) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn with(f: impl FnOnce(&mut Win)) {
    WIN.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            f(w);
            w.draw();
        }
    });
}

fn mark(on: bool) -> MENU_ITEM_FLAGS {
    if on { MF_CHECKED } else { MENU_ITEM_FLAGS(0) }
}

/// Меню системное и само крутит сообщения, поэтому окно в это время не занято.
fn pick(hwnd: HWND, p: Pick) {
    let list = p.options();
    let mut now = String::new();
    with(|w| now = p.value(&w.data).to_string());
    let items: Vec<_> = (1..).zip(&list).map(|(i, o)| (i, o.1.to_string(), mark(o.0 == now))).collect();
    let n = popup(hwnd, &items) as usize;
    let Some(o) = n.checked_sub(1).and_then(|i| list.get(i)) else { return };
    with(|w| {
        w.change(|m| p.set(m, o.0));
        w.said.clear();
        w.fill();
    });
}

fn pick_model(hwnd: HWND, p: Press, list: Vec<String>) {
    let key = if p == Press::Models { "AiModel" } else { "VoiceModel" };
    let mut now = String::new();
    with(|w| now = w.data.get(key).and_then(Value::as_str).unwrap_or("").into());
    let items: Vec<_> = (1..).zip(&list).map(|(i, o)| (i, o.replace('&', "&&"), mark(*o == now))).collect();
    let n = popup(hwnd, &items) as usize;
    let Some(o) = n.checked_sub(1).and_then(|i| list.get(i)).cloned() else {
        return;
    };
    with(|w| {
        w.change(|m| {
            m.insert(key.into(), Value::String(o));
        });
        w.fill();
    });
}

fn edit_menu(hwnd: HWND, key: &'static str) {
    // меню поля держит его занятым, поэтому на это время забираем поле из окна
    let mut taken = None;
    with(|w| taken = w.edits.iter().position(|e| e.0 == key).map(|i| (i, w.edits.remove(i))));
    let Some((i, mut e)) = taken else { return };
    e.1.menu(hwnd);
    with(|w| w.edits.insert(i, e));
}

/// Текущие настройки с диска как JSON-объект (вместе с полями, которых Rust-версия не знает).
fn fresh() -> Map<String, Value> {
    match serde_json::to_value(settings::load()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn bool_of(m: &Map<String, Value>, key: &str, def: bool) -> bool {
    m.get(key).and_then(Value::as_bool).unwrap_or(def)
}

fn tab_hidden(m: &Map<String, Value>, id: &str) -> bool {
    m.get("HiddenTabs")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id)))
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as u16 as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32)
}

impl Win {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn dip(&self, lp: LPARAM) -> (f32, f32) {
        let (x, y) = lparam_xy(lp);
        (x as f32 / self.scale(), y as f32 / self.scale())
    }

    fn resize(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (pw, ph) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
        if let Err(e) = self.gfx.resize(pw, ph, self.dpi as f32) {
            journal::error("settings", &format!("смена размера: {e}"));
        }
        self.draw();
    }

    fn on(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, After) {
        let done = (Some(LRESULT(0)), After::Nothing);
        match msg {
            WM_NCHITTEST => {
                let (x, y) = lparam_xy(lp);
                let mut p = POINT { x, y };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut p);
                }
                let (x, y) = (p.x as f32 / self.scale(), p.y as f32 / self.scale());
                // верхняя полоса — за неё окно тянут мышью
                let r = if y < TITLE_H && self.hit(x, y) != Some(Hit::Close) {
                    HTCAPTION
                } else {
                    HTCLIENT
                };
                (Some(LRESULT(r as isize)), After::Nothing)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.tracking = true;
                }
                let (x, y) = self.dip(lp);
                if let Some(key) = self.edits.iter().find(|e| e.1.dragging()).map(|e| e.0) {
                    let (fx, fy) = self.field_xy(key).unwrap_or_default();
                    if self.edit(key).is_some_and(|e| e.drag(x - fx, y - fy)) {
                        self.draw();
                    }
                    return done;
                }
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.draw();
                }
                done
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    self.draw();
                }
                done
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.dip(lp);
                let h = self.hit(x, y);
                let on = self.field_at(h, x, y);
                self.commit(on.map(|f| f.0));
                if let Some((key, fx, fy)) = on {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    if let Some(e) = self.edit(key) {
                        e.down(fx, fy, shift);
                    }
                    unsafe { SetCapture(self.hwnd) };
                }
                let a = self.press(h);
                if matches!(a, After::Nothing) {
                    self.draw();
                }
                (Some(LRESULT(0)), a)
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.edits.iter_mut().for_each(|e| e.1.up());
                done
            }
            WM_RBUTTONUP => {
                let (x, y) = self.dip(lp);
                let on = self.field_at(self.hit(x, y), x, y);
                (Some(LRESULT(0)), on.map_or(After::Nothing, |f| After::Edit(f.0)))
            }
            WM_TIMER => {
                if self.edits.iter().any(|e| e.1.tick()) {
                    self.draw();
                }
                done
            }
            WM_CHAR => {
                let c = char::from_u32(wp.0 as u32).unwrap_or('\0');
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0 };
                if !ctrl && self.edits.iter_mut().any(|e| e.1.char(c)) {
                    self.draw();
                }
                done
            }
            aisettings::WM_READY => {
                let mut after = After::Nothing;
                for r in aisettings::take() {
                    match r {
                        Ready::Said(p, t) => self.tell(p, t),
                        Ready::Models(p, list) => {
                            self.said.retain(|s| s.0 != p);
                            after = After::Models(p, list);
                        }
                    }
                }
                self.draw();
                (Some(LRESULT(0)), after)
            }
            WM_MOUSEWHEEL => {
                let d = (wp.0 >> 16) as u16 as i16 as f32;
                let max = (self.content_h() - (H - self.rows_top() - 12.0)).max(0.0);
                self.scroll = (self.scroll - d / 120.0 * 48.0).clamp(0.0, max);
                self.draw();
                done
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u16;
                if self.recording.is_some() {
                    self.record_key(vk);
                    self.draw();
                    return done;
                }
                if let Some(i) = self.edits.iter().position(|e| e.1.focused) {
                    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                    if vk == VK_RETURN.0 {
                        self.commit(None);
                    } else if vk == VK_ESCAPE.0 {
                        // Esc в поле — вернуть как было
                        self.edits[i].1.focus(false);
                        self.fill();
                    } else {
                        let (ctrl, shift, hwnd) = (down(VK_CONTROL) && !down(VK_MENU), down(VK_SHIFT), self.hwnd);
                        if !self.edits[i].1.key(vk, ctrl, shift, hwnd) {
                            return (None, After::Nothing);
                        }
                    }
                    self.draw();
                    return done;
                }
                if vk == VK_ESCAPE.0 {
                    return (Some(LRESULT(0)), After::Close);
                }
                (None, After::Nothing)
            }
            // во время записи Alt+клавиша не должна открывать системное меню
            WM_SYSCHAR | WM_SYSKEYUP if self.recording.is_some() => done,
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    self.commit(None);
                    if self.recording.is_some() {
                        self.stop_recording();
                    }
                    self.draw();
                } else {
                    // настройки могли поменяться в другом месте (чип «Не беспокоить», C#-версия)
                    self.data = fresh();
                    if !self.edits.iter().any(|e| e.1.focused) {
                        self.fill();
                    }
                    self.draw();
                }
                (None, After::Nothing)
            }
            WM_CLOSE => {
                self.commit(None);
                (Some(LRESULT(0)), After::Close)
            }
            _ => (None, After::Nothing),
        }
    }

    fn edit(&mut self, key: &str) -> Option<&mut Edit> {
        self.edits.iter_mut().find(|e| e.0 == key).map(|e| &mut e.1)
    }

    /// Левый верхний угол поля ввода этой настройки, если она в открытом разделе.
    fn field_xy(&self, key: &str) -> Option<(f32, f32)> {
        let items = &self.sections[self.current].items;
        let i = items.iter().position(|it| matches!(it, Item::Text { key: k, .. } if *k == key))?;
        let y = self.rows_top() + i as f32 * (ROW_H + ROW_GAP) - self.scroll;
        Some((CONTENT_R - 16.0 - FIELD_W, y + (ROW_H - FIELD_H) / 2.0))
    }

    /// Поле под курсором и точка внутри него.
    fn field_at(&self, h: Option<Hit>, x: f32, y: f32) -> Option<(&'static str, f32, f32)> {
        let Some(Hit::Row(i)) = h else { return None };
        let Item::Text { key, .. } = self.sections[self.current].items[i] else {
            return None;
        };
        let (fx, fy) = self.field_xy(key)?;
        (x >= fx).then_some((key, x - fx, y - fy))
    }

    /// Поля — из настроек; ключи не показываем.
    fn fill(&mut self) {
        for (key, e) in &mut self.edits {
            if e.secret {
                e.wipe();
            } else {
                let v = match self.data.get(*key) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                e.set_text(if v.is_empty() { aisettings::default_of(key) } else { &v });
            }
        }
    }

    /// Уйти из поля (кроме `keep`) и записать, что в нём набрано.
    fn commit(&mut self, keep: Option<&str>) {
        let Some(i) = self.edits.iter().position(|e| e.1.focused && Some(e.0) != keep) else {
            return;
        };
        let (key, e) = &mut self.edits[i];
        let (key, text, secret) = (*key, e.text().trim().to_string(), e.secret);
        e.focus(false);
        if secret {
            e.wipe();
            if text.is_empty() {
                return;
            }
        }
        let value = if secret { crate::ai::protect(&text) } else { Some(text.clone()) };
        // порт — число: строку на его месте C#-версия не прочитает
        if key == "ObsPort" {
            let port = text.parse::<u16>().ok().filter(|p| *p > 0).unwrap_or(4455);
            self.change(|m| {
                m.insert(key.into(), port.into());
            });
            self.fill();
            return;
        }
        let Some(v) = value else {
            journal::warn("settings", "ключ не удалось зашифровать");
            return;
        };
        if self.data.get(key).and_then(Value::as_str) == Some(&v) {
            return;
        }
        self.change(|m| {
            m.insert(key.into(), Value::String(v));
        });
        self.said.clear();
        journal::debug("settings", &format!("{key} изменено"));
    }

    fn tell(&mut self, p: Press, t: String) {
        self.said.retain(|s| s.0 != p);
        self.said.push((p, t));
    }

    fn content_h(&self) -> f32 {
        self.sections[self.current].items.len() as f32 * (ROW_H + ROW_GAP)
    }

    fn rows_top(&self) -> f32 {
        TITLE_H + HEAD_H + 8.0
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if (W - 52.0..W - 12.0).contains(&x) && (8.0..40.0).contains(&y) {
            return Some(Hit::Close);
        }
        if (SIDE_X..SIDE_X + SIDE_W).contains(&x) {
            let i = ((y - TITLE_H) / SIDE_ITEM_H).floor();
            return (i >= 0.0 && (i as usize) < self.sections.len()).then_some(Hit::Section(i as usize));
        }
        if (CONTENT_X..CONTENT_R).contains(&x) && y >= self.rows_top() {
            let yy = y - self.rows_top() + self.scroll;
            let i = (yy / (ROW_H + ROW_GAP)).floor() as usize;
            let inside = yy - i as f32 * (ROW_H + ROW_GAP) < ROW_H;
            if inside && i < self.sections[self.current].items.len() {
                return Some(Hit::Row(i));
            }
        }
        None
    }

    fn enabled(&self, it: &Item) -> bool {
        match it {
            Item::Flag { dep: Some(d), .. } => bool_of(&self.data, d, true),
            Item::Note { .. } => false,
            _ => true,
        }
    }

    fn press(&mut self, h: Option<Hit>) -> After {
        let on_hotkey = matches!(h, Some(Hit::Row(i)) if matches!(self.sections[self.current].items[i], Item::Hotkey { .. }));
        if self.recording.is_some() && !on_hotkey {
            self.stop_recording();
        }
        match h {
            Some(Hit::Close) => {
                self.commit(None);
                return After::Close;
            }
            Some(Hit::Section(i)) => {
                self.current = i;
                self.scroll = 0.0;
            }
            Some(Hit::Row(i)) => {
                let it = &self.sections[self.current].items[i];
                if !self.enabled(it) {
                    return After::Nothing;
                }
                match *it {
                    Item::Flag { key, def, .. } => {
                        let v = !bool_of(&self.data, key, def);
                        self.change(|m| {
                            m.insert(key.into(), Value::Bool(v));
                        });
                        journal::debug("settings", &format!("{key} = {v}"));
                    }
                    Item::Tab(t) => {
                        let id = panel::TABS[t].id;
                        self.change(|m| {
                            let mut list: Vec<Value> = m.get("HiddenTabs").and_then(Value::as_array).cloned().unwrap_or_default();
                            if list.iter().any(|v| v.as_str() == Some(id)) {
                                list.retain(|v| v.as_str() != Some(id));
                            } else {
                                list.push(Value::String(id.into()));
                            }
                            m.insert("HiddenTabs".into(), Value::Array(list));
                        });
                        journal::debug("settings", &format!("вкладка {id}: скрыта = {}", tab_hidden(&self.data, id)));
                    }
                    Item::Pick(p) => return After::Pick(p),
                    Item::Text { .. } => {}
                    Item::Press(p) => match p {
                        Press::GetKey => {
                            crate::cliptab::shell(Press::site(&self.data), None);
                        }
                        Press::DropKey | Press::VoiceDropKey => {
                            let key = if p == Press::DropKey { "AiKeyProtected" } else { "VoiceKeyProtected" };
                            self.change(|m| {
                                m.insert(key.into(), Value::String(String::new()));
                            });
                            self.said.clear();
                        }
                        _ => {
                            self.tell(p, "Проверяю…".into());
                            aisettings::run(p, self.hwnd);
                        }
                    },
                    Item::Hotkey { key, id, .. } => {
                        if self.recording.is_some() {
                            self.stop_recording();
                        } else {
                            self.recording = Some((key, id));
                            // пока записываем, старое сочетание не должно срабатывать
                            unsafe {
                                let _ = UnregisterHotKey(Some(self.owner), id);
                            }
                        }
                    }
                    Item::Autostart => {
                        // shortcut: до выхода 0.4 запись «Isle» в автозапуске принадлежит C#-версии — Rust её не трогает
                        journal::debug("settings", "автозапуск меняется только в C#-версии до 0.4");
                        journal::info("settings", &format!("автозапуск: {}", self.autostart));
                    }
                    Item::Note { .. } => {}
                }
            }
            None => {}
        }
        After::Nothing
    }

    /// Свежее чтение → правка → запись → главное окно применяет.
    fn change(&mut self, f: impl FnOnce(&mut Map<String, Value>)) {
        let mut m = fresh();
        f(&mut m);
        match serde_json::from_value::<settings::Settings>(Value::Object(m)) {
            Ok(s) => {
                storage::save("settings.json", &s);
                self.data = fresh();
                self.notify_owner();
            }
            Err(e) => journal::error("settings", &format!("настройки не собрались: {e}")),
        }
    }

    fn notify_owner(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.owner), WM_SETTINGS, WPARAM(0), LPARAM(0));
        }
    }

    fn stop_recording(&mut self) {
        self.recording = None;
        // главное окно заново зарегистрирует сочетание из файла
        self.notify_owner();
    }

    fn record_key(&mut self, vk: u16) {
        let k = VIRTUAL_KEY(vk);
        let mods = [
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LWIN,
            VK_RWIN,
        ];
        if mods.contains(&k) {
            return; // ждём основную клавишу
        }
        if k == VK_ESCAPE {
            self.stop_recording();
            return;
        }
        let down = |v: VIRTUAL_KEY| unsafe { GetKeyState(v.0 as i32) } < 0;
        let (ctrl, alt, shift, win) = (down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT), down(VK_LWIN) || down(VK_RWIN));
        if (k == VK_BACK || k == VK_DELETE) && !(ctrl || alt || shift || win) {
            // стереть — горячая клавиша выключена
            self.set_hotkey(String::new());
            return;
        }
        let Some(name) = key_name(vk) else { return };
        let mut parts: Vec<&str> = Vec::new();
        for (on, m) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (win, "Win")] {
            if on {
                parts.push(m);
            }
        }
        parts.push(&name);
        let gesture = parts.join("+");
        // без модификатора сочетание мешало бы печатать — ждём дальше
        if hotkeys::parse(&gesture, false).is_some() {
            self.set_hotkey(gesture);
        }
    }

    fn set_hotkey(&mut self, gesture: String) {
        let Some((key, _)) = self.recording.take() else { return };
        journal::debug("settings", &format!("{key}: сочетание изменено"));
        self.change(|m| {
            m.insert(key.into(), Value::String(gesture));
        }); // change() уже попросил главное окно перерегистрировать
    }

    fn draw(&self) {
        if let Err(e) = self.paint() {
            journal::error("settings", &format!("отрисовка: {e}"));
        }
    }

    fn paint(&self) -> Result<()> {
        self.frame(&self.gfx)?;
        self.gfx.present()
    }

    /// Содержимое окна в текущую цель рисования.
    fn frame(&self, g: &Gfx) -> Result<()> {
        let k = &self.kit;
        let f = &self.fonts;
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&g.srgb(WIN_BG.0, WIN_BG.1, WIN_BG.2, 1.0)));
        }
        // заголовок и крестик
        k.text(g, "Настройки", &f.title, gfx::rect(20.0, 0.0, 300.0, TITLE_H), theme::FG, 1.0);
        let close_hover = self.hover == Some(Hit::Close);
        if close_hover {
            k.fill_round(g, W - 52.0, 8.0, 40.0, 32.0, 8.0, theme::CHIP_HOVER, 1.0);
        }
        let cc = if close_hover { theme::FG } else { theme::MUTED };
        k.icon(g, &self.close_icon, W - 42.0, 14.0, 20.0, 1.6, cc, 1.0);

        // разделы
        for (i, s) in self.sections.iter().enumerate() {
            let y = TITLE_H + i as f32 * SIDE_ITEM_H;
            if i == self.current {
                k.fill_round(g, SIDE_X, y + 2.0, SIDE_W, SIDE_ITEM_H - 4.0, 8.0, theme::SEL_BG, 1.0);
            } else if self.hover == Some(Hit::Section(i)) {
                k.fill_round(g, SIDE_X, y + 2.0, SIDE_W, SIDE_ITEM_H - 4.0, 8.0, theme::TAB_HOVER, 1.0);
            }
            let c = if i == self.current { theme::FG } else { theme::CHIP_FG };
            k.text(g, s.title, &f.side, gfx::rect(SIDE_X + 14.0, y, SIDE_X + SIDE_W - 8.0, y + SIDE_ITEM_H), c, 1.0);
        }

        // содержимое раздела
        let sec = &self.sections[self.current];
        k.text(
            g,
            sec.title,
            &f.head,
            gfx::rect(CONTENT_X + 4.0, TITLE_H, CONTENT_R, TITLE_H + HEAD_H),
            theme::FG,
            1.0,
        );
        let top = self.rows_top();
        unsafe {
            g.ctx.PushAxisAlignedClip(&gfx::rect(CONTENT_X, top, CONTENT_R, H), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        for (i, it) in sec.items.iter().enumerate() {
            let y = top + i as f32 * (ROW_H + ROW_GAP) - self.scroll;
            if y < H && y + ROW_H > top {
                self.draw_row(it, i, y);
            }
        }
        unsafe {
            g.ctx.PopAxisAlignedClip();
            g.ctx.EndDraw(None, None)
        }
    }

    fn draw_row(&self, it: &Item, i: usize, y: f32) {
        let g = &self.gfx;
        let k = &self.kit;
        let f = &self.fonts;
        let enabled = self.enabled(it);
        let is_note = matches!(it, Item::Note { .. });
        let hover = self.hover == Some(Hit::Row(i)) && enabled;
        let alpha = if enabled || is_note { 1.0 } else { 0.4 };
        let w = CONTENT_R - CONTENT_X;
        k.fill_round(g, CONTENT_X, y, w, ROW_H, 10.0, if hover { theme::CHIP_BG } else { theme::CARD }, 1.0);
        k.stroke_round(g, CONTENT_X, y, w, ROW_H, 10.0, theme::CARD_BORDER, 1.0);

        let rec = matches!((it, self.recording), (Item::Hotkey { key, .. }, Some((k, _))) if *key == k);
        let (title, hint) = match *it {
            Item::Flag { title, hint, .. } | Item::Note { title, hint } => (title, hint),
            Item::Tab(t) => (panel::TABS[t].title, "Показывать вкладку в острове"),
            Item::Text { title, hint, .. } => (title, hint),
            Item::Pick(p) => (p.title(), p.hint(&self.data)),
            Item::Press(p) => {
                let said = self.said.iter().find(|s| s.0 == p);
                (p.title(), said.map_or(p.hint(&self.data), |s| s.1.as_str()))
            }
            Item::Hotkey { title, hint, .. } => (
                title,
                if rec {
                    "Нажмите сочетание. Esc — отмена, Backspace — выключить"
                } else {
                    hint
                },
            ),
            Item::Autostart => ("Запускать вместе с Windows", "Isle стартует при входе в систему"),
        };
        let ctl = match *it {
            Item::Hotkey { .. } => KEY_W,
            Item::Pick(_) => PICK_W,
            Item::Press(_) => BTN_W,
            Item::Text { .. } => FIELD_W,
            _ => SWITCH_W,
        };
        let right = CONTENT_R - 28.0 - ctl;
        let tx = CONTENT_X + 16.0;
        if hint.is_empty() {
            k.text(g, title, &f.row, gfx::rect(tx, y, right, y + ROW_H), theme::FG, alpha);
        } else {
            k.text(g, title, &f.row, gfx::rect(tx, y + 10.0, right, y + 32.0), theme::FG, alpha);
            k.text(g, hint, &f.hint, gfx::rect(tx, y + 31.0, right, y + 50.0), theme::MUTED, alpha);
        }

        let cy = y + ROW_H / 2.0;
        match *it {
            Item::Flag { key, def, .. } => self.switch(bool_of(&self.data, key, def), cy, alpha),
            Item::Tab(t) => self.switch(!tab_hidden(&self.data, panel::TABS[t].id), cy, alpha),
            Item::Autostart => self.switch(self.autostart, cy, alpha),
            Item::Pick(p) => {
                let x = CONTENT_R - 16.0 - PICK_W;
                self.button(p.label(&self.data), x, cy, PICK_W, hover);
            }
            Item::Press(p) => self.button(p.label(), CONTENT_R - 16.0 - BTN_W, cy, BTN_W, hover),
            Item::Text { key, .. } => {
                if let Some(e) = self.edits.iter().find(|e| e.0 == key) {
                    e.1.draw(g, k, CONTENT_R - 16.0 - FIELD_W, cy - FIELD_H / 2.0, 1.0);
                }
            }
            Item::Hotkey { key, def, .. } => {
                let x = CONTENT_R - 16.0 - KEY_W;
                let (bg, text) = if rec {
                    (theme::SEL_BG, "Жду сочетание…".to_string())
                } else {
                    let hk = self.data.get(key).and_then(Value::as_str).unwrap_or(def);
                    (theme::PLATE, if hk.trim().is_empty() { "Выключена".to_string() } else { pretty(hk) })
                };
                k.fill_round(g, x, cy - 15.0, KEY_W, 30.0, 8.0, bg, 1.0);
                if rec {
                    k.stroke_round(g, x, cy - 15.0, KEY_W, 30.0, 8.0, theme::ACCENT, 0.6);
                }
                k.text(g, &text, &f.key, gfx::rect(x + 6.0, cy - 15.0, x + KEY_W - 6.0, cy + 15.0), theme::FG, 1.0);
            }
            Item::Note { .. } => {}
        }
    }

    fn button(&self, text: &str, x: f32, cy: f32, w: f32, hover: bool) {
        let (g, k) = (&self.gfx, &self.kit);
        k.fill_round(g, x, cy - 16.0, w, 32.0, 10.0, if hover { theme::SEL_BG } else { theme::PLATE }, 1.0);
        k.stroke_round(g, x, cy - 16.0, w, 32.0, 10.0, theme::CARD_BORDER, 1.0);
        k.text(g, text, &self.fonts.key, gfx::rect(x + 8.0, cy - 16.0, x + w - 8.0, cy + 16.0), theme::FG, 1.0);
    }

    /// Переключатель-«таблетка» справа в строке.
    fn switch(&self, on: bool, cy: f32, alpha: f32) {
        let g = &self.gfx;
        let k = &self.kit;
        let x = CONTENT_R - 16.0 - SWITCH_W;
        let y = cy - SWITCH_H / 2.0;
        let r = SWITCH_H / 2.0;
        if on {
            k.fill_round(g, x, y, SWITCH_W, SWITCH_H, r, theme::ACCENT, alpha);
            k.circle(g, x + SWITCH_W - r, cy, r - 4.0, theme::BG, alpha);
        } else {
            k.fill_round(g, x, y, SWITCH_W, SWITCH_H, r, theme::TRACK, alpha);
            k.stroke_round(g, x, y, SWITCH_W, SWITCH_H, r, theme::CARD_BORDER, alpha);
            k.circle(g, x + r, cy, r - 5.0, theme::MUTED, alpha);
        }
    }
}

/// Снимки разделов для проверки вида.
#[cfg(test)]
pub fn shoot(dir: &std::path::Path) -> Result<()> {
    WIN.with(|w| {
        let mut w = w.borrow_mut();
        let w = w.as_mut().expect("окно настроек не открылось");
        for (i, name) in [(0, "settings"), (5, "settings-ai"), (6, "settings-voice"), (7, "settings-record")] {
            (w.current, w.hover) = (i, Some(Hit::Row(0)));
            crate::snap::picture(&w.gfx, dir, name, |g| w.frame(g))?;
        }
        Ok(())
    })
}

/// Имя клавиши в формате WPF `Key` (как пишет C#-версия), которое понимает `hotkeys::parse`.
fn key_name(vk: u16) -> Option<String> {
    if vk < 0x80 {
        let c = vk as u8;
        if c.is_ascii_uppercase() {
            return Some((c as char).to_string());
        }
        if c.is_ascii_digit() {
            return Some(format!("D{}", c as char));
        }
    }
    if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&vk) {
        return Some(format!("NumPad{}", vk - VK_NUMPAD0.0));
    }
    if (VK_F1.0..=VK_F24.0).contains(&vk) {
        return Some(format!("F{}", vk - VK_F1.0 + 1));
    }
    let s = match VIRTUAL_KEY(vk) {
        VK_SPACE => "Space",
        VK_RETURN => "Enter",
        VK_TAB => "Tab",
        VK_INSERT => "Insert",
        VK_HOME => "Home",
        VK_END => "End",
        VK_PRIOR => "PageUp",
        VK_NEXT => "PageDown",
        VK_LEFT => "Left",
        VK_UP => "Up",
        VK_RIGHT => "Right",
        VK_DOWN => "Down",
        VK_OEM_3 => "OemTilde",
        VK_OEM_MINUS => "OemMinus",
        VK_OEM_PLUS => "OemPlus",
        VK_OEM_COMMA => "OemComma",
        VK_OEM_PERIOD => "OemPeriod",
        _ => return None,
    };
    Some(s.into())
}

/// Сочетание для показа: «Ctrl + Alt + Пробел».
fn pretty(gesture: &str) -> String {
    gesture
        .split('+')
        .map(str::trim)
        .map(|p| match p {
            "Space" => "Пробел".to_string(),
            "Escape" => "Esc".to_string(),
            d if d.len() == 2 && d.starts_with('D') && d.as_bytes()[1].is_ascii_digit() => d[1..].to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

// ── автозапуск: запись Run в реестре (запасной путь C#-версии) и задача планировщика «Isle» ──

fn run_entry_exists() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", "Isle"])
}

fn autostart_on() -> bool {
    run_entry_exists() || task_exists()
}

#[allow(dead_code)] // включится в 0.4, когда Rust заменит C#
fn set_autostart(on: bool) {
    if on {
        let Ok(exe) = std::env::current_exe() else { return };
        let cmd = HSTRING::from(format!("\"{}\"", exe.display()));
        let bytes = ((cmd.len() + 1) * 2) as u32;
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, Some(cmd.as_ptr() as *const _), bytes) };
        if r != ERROR_SUCCESS {
            journal::warn("settings", &format!("автозапуск не записался ({})", r.0));
        }
    } else {
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
        if task_exists() {
            schtasks(&["/Delete", "/TN", "Isle", "/F"]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn имена_клавиш_понимает_разбор() {
        for vk in [b'K' as u16, b'1' as u16, VK_SPACE.0, VK_F5.0, VK_NUMPAD3.0, VK_PRIOR.0, VK_OEM_3.0] {
            let name = key_name(vk).unwrap();
            let (_, back) = hotkeys::parse(&format!("Ctrl+{name}"), false).unwrap();
            assert_eq!(back, vk as u32, "{name}");
        }
    }

    #[test]
    fn сочетание_для_показа() {
        assert_eq!(pretty("Ctrl+Alt+Space"), "Ctrl + Alt + Пробел");
        assert_eq!(pretty("Ctrl+D1"), "Ctrl + 1");
    }

    #[test]
    fn скрытые_вкладки() {
        let m: Map<String, Value> = serde_json::from_str(r#"{"HiddenTabs":["phone"]}"#).unwrap();
        assert!(tab_hidden(&m, "phone"));
        assert!(!tab_hidden(&m, "home"));
    }
}
