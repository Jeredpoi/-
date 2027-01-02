//! Isle на Rust — каркас: окно-остров сверху по центру, клик раскрывает панель, Esc или клик мимо — сворачивает.
#![windows_subsystem = "windows"]
// рисование естественно принимает много чисел (координаты, размеры, цвет) — не дробим ради правила
#![allow(clippy::too_many_arguments)]

mod agenda;
mod ai;
mod aiacts;
mod aicmds;
mod aisettings;
mod alarm;
mod appcatalog;
mod appicon;
mod audio;
mod aurora;
mod badge;
mod banners;
mod caldata;
mod calendar;
mod calform;
mod calsync;
mod capture;
mod character;
mod chatacts;
mod chatdata;
mod chatlife;
mod chatmd;
mod chatview;
mod claude;
mod clip;
mod clipimg;
mod cliptab;
mod cloud;
mod controls;
mod convert;
mod devbat;
mod dnd;
mod downloads;
mod dragdrop;
mod edge;
mod edit;
mod feel;
mod fileindex;
mod flight;
mod games;
mod gfx;
mod hdr;
mod hdrshot;
mod home;
mod homeacts;
mod hotkeys;
mod http;
mod icons;
mod ink;
mod island;
mod journal;
mod keys;
mod lastwave;
mod launcher;
mod loadacts;
mod look;
mod lyrics;
mod markup;
mod media;
mod menu;
mod micwatch;
mod migrate;
mod motion;
mod notch;
mod noteacts;
mod notedata;
mod noteopen;
mod notesview;
mod notify;
mod obs;
mod ocr;
mod oled;
mod panel;
mod phoneacts;
mod phonelink;
mod phonetls;
mod phoneview;
mod pill;
mod qr;
mod quiet;
mod recacts;
mod recorder;
mod recpick;
mod remind;
mod rich;
mod richedit;
mod running;
mod screentools;
mod settings;
mod settings_list;
mod settings_window;
mod shelf;
mod shots;
#[cfg(test)]
mod snap;
#[cfg(test)]
mod snap_pill;
#[cfg(test)]
mod snap_promo;
#[cfg(test)]
mod snap_reel;
mod spectrum;
mod spicy;
mod spotify;
mod spring;
mod steamlive;
mod storage;
mod svgpath;
mod sysctl;
mod textbuf;
mod texttools;
mod textview;
mod theme;
mod timer;
mod tiny;
mod toast;
mod translate;
mod tray;
mod ui;
mod update;
mod voice;
mod voiceacts;
mod voicecmd;
mod volume;
mod vpn;
mod wardrobe;
mod watch;
mod weather;
mod weather_view;
mod welcome;
mod winter;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::Instant;

use island::{FULL_H, FULL_W, Island, State};
use pill::PillHit;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateMutexW, CreateWaitableTimerExW, GetCurrentProcess, INFINITE, SetWaitableTimer, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// Что произошло в оконной процедуре. Обрабатывается в главном цикле, а не внутри неё:
/// так нет повторного входа (SetForegroundWindow сам шлёт WM_ACTIVATE).
enum Ev {
    /// новости обновления; `true` — нажали «Установить»
    Update(bool),
    Click,
    Press,
    Release,
    /// над окном держат файлы / унесли
    DragOver(bool),
    /// файлы бросили на остров
    Dropped(Vec<String>),
    Mouse,
    CtrlKey(u16),
    Quit,
    /// Claude Code что-то спросил
    Claude,
    /// ушёл ли программе ответ из плашки; номер ответа
    Said(bool, usize),
    Deactivated,
    Escape,
    Dpi(u32),
    Display,
    Tick,
    Leaving,
    /// приветствие: показать заново или уже долетело до чёлки
    Welcome(bool),
    Hotkey(i32),
    TrayClick,
    TrayMenu,
    Media,
    /// индикатор VPN: состояние или плашки
    Vpn,
    /// сменились слушающие микрофон
    Mic,
    /// правая кнопка мыши над окном
    Right,
    Weather,
    Calendar,
    Key(u16),
    Wheel(i16),
    Notify,
    Middle,
    Clipboard,
    Settings,
    /// ползунок в настройках тянут
    Live,
    /// напечатанный символ (поиск в буфере, имя папки)
    Char(char),
    ClipImg,
    /// чем кончился ответ в чат (`PUT_…`); номер ответа, 0 — вставка не из плашки
    Pasted(usize, usize),
    /// диктовка: есть новости
    Voice,
    /// новости чата: ответ ИИ, картинка, вложение
    Chat,
    /// запись экрана: новости
    Rec,
    /// загрузки: новости
    Loads,
    /// новости от телефона
    Phone,
    /// раскладка или Caps Lock
    Keys,
    Devices,
    /// действие из командной строки
    Bar,
    /// снимок экрана готов
    Shot,
}

/// Медиа-поток сообщает: состояние плеера изменилось.
const WM_MEDIA: u32 = WM_APP + 2;
/// Поток погоды сообщает: прогноз обновился.
const WM_WEATHER: u32 = WM_APP + 7;
/// Поток календарей закончил: подключил, перенёс файл или обновил.
const WM_CALENDAR: u32 = WM_APP + 8;
/// Поток уведомлений сообщает: пришли новые.
const WM_NOTIFY: u32 = WM_APP + 3;
/// Поток VPN сообщает: состояние поменялось или есть плашка.
const WM_VPN: u32 = WM_APP + 0x40;
/// поток диктовки что-то сказал
const WM_VOICE: u32 = WM_APP + 0x41;
const WM_CHAT: u32 = WM_APP + 0x42;
/// фоновый поток картинок буфера закончил работу
const WM_CLIPIMG: u32 = WM_APP + 0x60;
/// вставить не вышло: окно не стало активным
const WM_PASTED: u32 = WM_APP + 0x61;
/// Чем кончился ответ в чат — в `WPARAM` у `WM_PASTED`.
const PUT_NO: usize = 0;
const PUT_YES: usize = 1;
const PUT_SHOWN: usize = 2;
const PUT_UNSURE: usize = 3;
/// Ответ из плашки ушёл программе (1) или она его не приняла (0).
const WM_SAID: u32 = WM_APP + 0x64;

thread_local! {
    /// вид курсора над островом
    static CURSOR: Cell<windows::core::PCWSTR> = const { Cell::new(IDC_ARROW) };
    /// первая половина эмодзи из WM_CHAR
    static HIGH: Cell<u16> = const { Cell::new(0) };
    /// панель раскрыта
    static PANEL_OPEN: Cell<bool> = const { Cell::new(false) };
    static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
}

fn push(e: Ev) {
    EVENTS.with(|q| q.borrow_mut().push_back(e));
}

const INFO: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 11v5M12 8h.01";
const CLOCK: &str = "M12 7.5a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M12 11v3l2 1.5M10 3.5h4M18.5 7l1-1";
const DOWNLOAD: &str = "M12 4v11M7.5 10.5L12 15l4.5-4.5M5 19.5h14";

const TIMER_CLOCK: usize = 1;
/// Как часто смотреть, где курсор, мс: рядом с островом, вдалеке и когда мышь давно лежит.
const HIT_FAST: u32 = 33;
const HIT_FAR: u32 = 60;
const HIT_REST: u32 = 150;
const TIMER_HIT: usize = 2;

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => push(Ev::Press),
        WM_LBUTTONUP => push(Ev::Release),
        WM_MOUSEMOVE => push(Ev::Mouse),
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let id = CURSOR.get();
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    SetCursor(Some(c));
                }
            }
            return LRESULT(1);
        }
        WM_KEYDOWN if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => push(Ev::CtrlKey(wp.0 as u16)),
        WM_HOTKEY => push(Ev::Hotkey(wp.0 as i32)),
        WM_MEDIA => push(Ev::Media),
        WM_WEATHER => push(Ev::Weather),
        WM_CALENDAR => push(Ev::Calendar),
        WM_NOTIFY => push(Ev::Notify),
        WM_VPN => push(Ev::Vpn),
        claude::WM_CLAUDE => push(Ev::Claude),
        micwatch::WM_MIC => push(Ev::Mic),
        WM_SAID => push(Ev::Said(wp.0 == 1, lp.0 as usize)),
        settings_window::WM_EXIT => push(Ev::Quit),
        WM_VOICE => push(Ev::Voice),
        WM_CHAT => push(Ev::Chat),
        recorder::WM_REC => push(Ev::Rec),
        downloads::WM_LOADS => push(Ev::Loads),
        keys::WM_KEYS => push(Ev::Keys),
        devbat::WM_DEVBAT => push(Ev::Devices),
        launcher::WM_BAR => push(Ev::Bar),
        phonelink::WM_PHONE => push(Ev::Phone),
        WM_RBUTTONUP => push(Ev::Right),
        WM_MBUTTONUP => push(Ev::Middle),
        WM_CLIPBOARDUPDATE => push(Ev::Clipboard),
        WM_CLIPIMG => push(Ev::ClipImg),
        WM_PASTED => push(Ev::Pasted(wp.0, lp.0 as usize)),
        WM_CHAR => {
            // эмодзи приходит двумя половинками
            let u = wp.0 as u16;
            let pair = [HIGH.replace(0), u];
            if (0xD800..0xDC00).contains(&u) {
                HIGH.set(u);
            } else if let Some(Ok(c)) = char::decode_utf16(pair.into_iter().skip_while(|&x| x == 0)).next() {
                push(Ev::Char(c));
            }
        }
        settings_window::WM_SETTINGS => push(Ev::Settings),
        settings_window::WM_LIVE => push(Ev::Live),
        update::WM_UPDATE => push(Ev::Update(wp.0 == 1)),
        welcome::WM_WELCOME => push(Ev::Welcome(wp.0 == 1)),
        shots::WM_SHOT => push(Ev::Shot),
        tray::WM_TRAY => match (lp.0 & 0xFFFF) as u32 {
            WM_LBUTTONUP => push(Ev::TrayClick),
            WM_RBUTTONUP | WM_CONTEXTMENU => push(Ev::TrayMenu),
            _ => {}
        },
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => push(Ev::Escape),
        // Alt+F4 на открытой панели сворачивает её, а не закрывает Isle без сохранения
        WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_CLOSE as usize => push(Ev::Escape),
        WM_KEYDOWN => push(Ev::Key(wp.0 as u16)),
        WM_MOUSEWHEEL => push(Ev::Wheel((wp.0 >> 16) as u16 as i16)),
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => push(Ev::Deactivated),
        WM_TIMER => push(Ev::Tick),
        WM_DPICHANGED => push(Ev::Dpi((wp.0 & 0xFFFF) as u32)),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => push(Ev::Display),
        WM_QUERYENDSESSION => {
            push(Ev::Leaving);
            return LRESULT(1);
        }
        // после этого сообщения процесс могут снять сразу — баннеры Windows возвращаем прямо здесь
        WM_ENDSESSION if wp.0 != 0 => {
            recorder::finish(std::time::Duration::from_secs(3));
            banners::restore();
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        // клик по чёлке и плашке не отбирает клавиатуру у игры или браузера; панели она нужна
        WM_MOUSEACTIVATE => return LRESULT(if PANEL_OPEN.get() { MA_ACTIVATE } else { MA_NOACTIVATE } as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

struct App {
    hwnd: HWND,
    oled: oled::Oled,
    /// сдвиг картинки, который уже стоит
    settings: settings::Settings,
    gfx: gfx::Gfx,
    island: Island,
    /// точек на дюйм с учётом размера острова из настроек
    dpi: u32,
    /// как у Windows
    real_dpi: u32,
    origin: (i32, i32),
    click_through: bool,
    last: Instant,
    /// прошлый кадр чёлки: у неё свой темп
    pill_last: Instant,
    dirty: bool,
    // замер плавности последней анимации
    anim_frames: u32,
    anim_start: Option<Instant>,
    left_at: Option<Instant>,    // когда курсор ушёл с вытянутой чёлки
    push_since: Option<Instant>, // с какого момента курсор упирается в верхний край над островом
    push_block: bool,
    away_since: Option<Instant>, // курсор ушёл с раскрытой панели (для автозакрытия)            // остров только что свернули — новый толчок засчитаем, когда курсор уйдёт от края
    last_fps: f64,
    media: Option<media::Media>,
    weather: Option<weather::Weather>,
    calsync: calsync::Sync,
    notify: Option<notify::Notify>,
    vpn: Option<vpn::Vpn>,
    voice: voice::Voice,
    wave: voice::SharedWave,
    /// последние голосовые команды и ответы
    said_before: Vec<(Instant, chatdata::Msg)>,
    /// идёт своя запись экрана, рамка вокруг неё, открыт выбор области
    rec: Option<std::sync::Arc<recorder::Rec>>,
    rec_frame: Option<recpick::Frame>,
    rec_picking: bool,
    loads: loadacts::Loads,
    /// вкладка «Телефон» открыта; когда телефон был нужен в последний раз
    phone_open: bool,
    phone_used: Instant,
    power: keys::Power,
    last_tick_draw: Instant,
    /// когда спрашивали то, что меняется редко
    slow_at: Instant,
    /// где мышь стояла, с каких пор и как часто её сейчас опрашивают
    mouse_was: (i32, i32),
    mouse_at: Instant,
    hit_ms: u32,
    /// открыто меню или окно выбора файла
    modal: bool,
    agenda: agenda::Agenda,
    /// о каком явлении уже предупредили: вид и час
    weather_told: Option<(&'static str, i64)>,
    /// когда нажали на плашку и был ли это крестик: второй щелчок подряд — не новая просьба
    toast_press: Option<(Instant, bool)>,
    /// ИИ только что поставил таймер: «и напомни» без времени — на то же время
    ai_timer: Option<(Instant, std::time::Duration)>,
    /// окно, где работали до острова: туда вставляется запись из буфера
    prev_fg: HWND,
    /// последнее замеченное активное окно (чтобы не узнавать о нём каждый раз заново)
    seen_fg: HWND,
    /// баннеры Windows сейчас выключены нами (None — ещё не решали)
    banners: Option<bool>,
}

fn scale(dpi: u32) -> f64 {
    dpi as f64 / 96.0
}

/// DPI острова: системный × размер из настроек (`Scale`, 70–200 %), но так, чтобы окно влезло в монитор.
fn sized(hwnd: HWND, dpi: u32, s: &settings::Settings) -> u32 {
    let k = s.rest.get("Scale").and_then(|v| v.as_f64()).unwrap_or(1.0).clamp(0.7, 2.0);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut mi);
    }
    let m = mi.rcMonitor;
    let fit = ((m.right - m.left) as f64 / FULL_W).min((m.bottom - m.top) as f64 / FULL_H) * 96.0;
    // без увеличения — как раньше, даже если монитор совсем мал
    let max = if fit > 0.0 { fit.max(dpi as f64) } else { f64::MAX };
    (dpi as f64 * k).min(max).round() as u32
}

/// Место окна: сверху по центру монитора, на котором оно сейчас (или основного).
fn placement(hwnd: Option<HWND>, dpi: u32) -> (i32, i32, i32, i32) {
    unsafe {
        let mon = match hwnd {
            Some(h) => MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY),
            None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let w = (FULL_W * scale(dpi)).round() as i32;
        let h = (FULL_H * scale(dpi)).round() as i32;
        let m = mi.rcMonitor;
        (m.left + (m.right - m.left - w) / 2, m.top, w, h)
    }
}

fn memory_mb() -> f64 {
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let _ = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
        c.WorkingSetSize as f64 / (1024.0 * 1024.0)
    }
}

/// Часы 24-часовые (`Use24h` в settings.json)?
fn h24(s: &settings::Settings) -> bool {
    s.rest.get("Use24h").and_then(|v| v.as_bool()).unwrap_or(true)
}

/// Сочетание диктовки (`HotkeyVoice`): пустая строка — выключено.
fn voice_key(s: &settings::Settings) -> String {
    let k = s.rest.get("HotkeyVoice").and_then(|v| v.as_str());
    k.unwrap_or("Ctrl+Alt+D").into()
}

impl App {
    fn handle(&mut self, e: Ev) {
        match e {
            Ev::Press => {
                let again = self.toast_press.take().filter(|t| t.0.elapsed().as_millis() < 400);
                if again.is_some_and(|(_, close)| !close || self.island.state != State::Toast) {
                    // вторая половина двойного щелчка по плашке: открывать следующую или панель никто не просил
                } else if let Some(s) = self.island.undo_hit(self.cursor_dip()) {
                    self.toast_act(s.action, Default::default());
                    self.dirty = true;
                } else if alarm::ringing() && self.island.state != State::Expanded {
                    self.toast_press = Some((Instant::now(), false));
                    self.alarm_click();
                } else if let Some(h) = self.pill_hit() {
                    self.pill_press(h);
                } else if self.island.state == State::Toast {
                    self.toast_press = Some((Instant::now(), self.toast_btn() == Some(toast::Btn::Close)));
                    self.toast_click();
                } else if self.island.state == State::Expanded {
                    let t = self.panel_target();
                    self.island.panel.tapped();
                    self.press(t);
                } else {
                    self.handle(Ev::Click);
                }
            }
            Ev::Mouse => {
                self.update_hit();
                self.mouse_drag();
            }
            Ev::Release => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.island.panel.mouse_up();
                if let Some(e) = &mut self.island.toasts.typing {
                    e.up();
                }
                if self.island.panel.clip.pressed() {
                    let act = self.island.panel.clip.up();
                    self.clip_act(act);
                    self.dirty = true;
                }
                let act = self.island.panel.phone.up();
                self.phone_act(act);
                if let Some(cmd) = self.island.panel.home.up() {
                    self.media_cmd(cmd);
                    self.dirty = true;
                }
            }
            Ev::DragOver(on) => {
                self.island.drop_hint = on;
                self.wake();
                self.island.set_grown(on);
                self.island.panel.shelf.over = on && self.island.panel.current == panel::SHELF;
                self.island.panel.phone.over = on && self.island.panel.current == panel::PHONE;
                self.island.panel.chat.over = on && self.island.panel.current == panel::CHAT;
                self.dirty = true;
            }
            Ev::Dropped(files) => self.dropped(files),
            Ev::CtrlKey(k) if self.toast_key(k, true) => {}
            Ev::Key(k) if self.toast_key(k, false) => {}
            Ev::Char(c) if self.toast_char(c) => {}
            Ev::CtrlKey(k) if self.edit_key(k, true) => {}
            // Ctrl+V на «Телефоне» — фото, файлы или текст из буфера уходят на телефон
            Ev::CtrlKey(k) if k == b'V' as u16 && self.island.state == State::Expanded && self.island.panel.current == panel::PHONE => self.phone_paste(),
            Ev::Key(k) if self.edit_key(k, false) => {}
            // Ctrl+I и подобные приходят управляющими символами — это не набор текста
            Ev::Char(c) if c.is_control() && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {}
            Ev::Char(c) if self.island.state == State::Expanded && self.island.panel.type_char(c) => self.dirty = true,
            Ev::CtrlKey(k) => {
                // Ctrl+1…9 — вкладка по номеру, Ctrl+Tab — следующая (Shift — предыдущая)
                let next = match k {
                    k if (b'1' as u16..=b'9' as u16).contains(&k) => self.island.panel.nth((k - b'1' as u16) as usize),
                    k if k == VK_TAB.0 => {
                        let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                        Some(self.island.panel.beside(back))
                    }
                    _ => None,
                };
                if let Some(i) = next {
                    self.wake();
                    self.island.panel.select(i);
                    self.dirty = true;
                }
            }
            Ev::Click => {
                if self.island.state != State::Expanded {
                    unsafe {
                        let _ = SetForegroundWindow(self.hwnd); // чтобы приходили Esc и потеря фокуса
                    }
                }
                self.island.toggle();
                self.begin_anim();
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::CLIP && self.island.panel.clip.escape() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::PHONE && self.island.panel.phone.escape() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == 0 && self.island.panel.home.close_mixer() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::CONTROLS && self.island.panel.controls.escape() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::CHAT && self.island.panel.chat.recording() => {
                self.chat_mic_cancel();
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::CHAT && self.island.panel.chat.escape() => {
                self.dirty = true;
            }
            Ev::Escape if alarm::ringing() => self.alarm_off(),
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::WEATHER && self.island.panel.weather.escape() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::CALENDAR && self.island.panel.calendar.escape() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Expanded && self.island.panel.current == panel::NOTES && self.island.panel.notes.escape() => {
                self.dirty = true;
            }
            Ev::Escape if self.island.state == State::Toast && self.island.toasts.typing.is_some() => {
                let size = self.island.toasts.unwrite(&self.gfx);
                self.toast_fit(size);
                self.focus_back();
            }
            Ev::Deactivated if self.island.state == State::Toast => {
                self.island.toasts.blur();
                self.dirty = true;
            }
            Ev::Claude => self.on_claude(),
            Ev::Said(true, n) => self.answered(n, toast::Sending::Done, "Отправлено", None),
            Ev::Said(false, n) => self.answered(n, toast::Sending::Failed, "Не отправилось", Some("Ответ в буфере обмена: Ctrl+V")),
            Ev::Escape | Ev::Deactivated => {
                self.island.panel.notes.flush();
                // закреплённую панель потеря фокуса не сворачивает, Esc — сворачивает (как в C#-версии)
                let pinned_skip = matches!(e, Ev::Deactivated) && self.island.panel.pinned;
                if self.island.state == State::Expanded && !pinned_skip {
                    self.island.collapse();
                    self.begin_anim();
                }
            }
            Ev::Hotkey(hotkeys::HK_TOGGLE) => {
                journal::info("island", "горячая клавиша: открыть/свернуть");
                if alarm::ringing() {
                    self.alarm_off(); // звонок выключается той же клавишей
                } else {
                    self.handle(Ev::Click);
                }
            }
            Ev::Hotkey(hotkeys::HK_BAR) => launcher::toggle(),
            Ev::Hotkey(hotkeys::HK_SHOT) => shots::start_tool(shots::Tool::Area(capture::Mode::Region), 0),
            Ev::Hotkey(hotkeys::HK_CLIPBOARD) => {
                // повторное нажатие на открытом буфере сворачивает
                if self.island.state == State::Expanded && self.island.panel.current == panel::CLIP {
                    self.island.collapse();
                    self.begin_anim();
                } else {
                    self.show_tab(panel::CLIP);
                }
            }
            Ev::Hotkey(hotkeys::HK_VOICE) => self.voice_toggle(),
            Ev::Hotkey(hotkeys::HK_COMMAND) => self.command_key(),
            Ev::Voice => self.on_voice(),
            Ev::Chat => self.on_chat(),
            Ev::Hotkey(hotkeys::HK_RECORD) => self.record(),
            Ev::Rec => self.on_rec(),
            Ev::Loads => self.on_loads(),
            Ev::Keys => self.on_keys(),
            Ev::Devices => self.on_devices(),
            Ev::Bar => self.on_bar(),
            Ev::Phone => self.on_phone(),
            Ev::Hotkey(_) => {}
            Ev::TrayClick => {
                if self.island.state == State::Collapsed {
                    self.handle(Ev::Click);
                }
            }
            Ev::TrayMenu => match self.with_menu(|a| tray::menu(a.hwnd)) {
                tray::CMD_OPEN => self.handle(Ev::TrayClick),
                tray::CMD_SETTINGS => settings_window::open(self.hwnd),
                tray::CMD_EXIT => self.handle(Ev::Quit),
                _ => {}
            },
            // Windows завершает работу: сохранить то, что ещё не на диске
            Ev::Leaving => {
                self.park_timer();
                self.island.panel.notes.flush();
                recorder::finish(std::time::Duration::from_secs(4));
            }
            Ev::Quit => unsafe {
                self.park_timer();
                self.island.panel.notes.flush();
                recorder::finish(std::time::Duration::from_secs(20));
                alarm::stop();
                tray::remove(self.hwnd);
                notch::apply(self.hwnd, false, self.dpi);
                let _ = DestroyWindow(self.hwnd);
            },
            Ev::Media => {
                for (k, v) in spotify::unsaved() {
                    self.put_setting(k, v.into());
                }
                if let Some(m) = &self.media {
                    let info = m.info();
                    self.island.look.set_media(info.playing, info.cover.as_ref());
                    self.island.pill.set_media(&self.gfx, info.clone());
                    self.island.panel.home.set(&self.gfx, info);
                    self.sync_pill();
                    self.dirty = true;
                }
            }
            Ev::Key(k) if self.island.state == State::Expanded && self.island.panel.current == panel::CLIP => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let (done, act) = self.island.panel.clip.key(k, shift, &self.settings);
                self.dirty |= done;
                self.clip_act(act);
            }
            Ev::Char(c) => {
                if self.island.state == State::Expanded && self.island.panel.current == panel::CLIP && self.island.panel.clip.char(c) {
                    self.dirty = true;
                }
            }
            Ev::ClipImg => {
                if let Some((c, path, only)) = self.island.panel.clip.on_worker(&self.gfx, &self.settings) {
                    let png = std::fs::read(&path).ok();
                    if clip::copy_image(self.hwnd, &c.bgra, c.w, c.h, png.as_deref()) {
                        self.after_put(only);
                    } else {
                        journal::debug("clipboard", "картинка не легла в буфер");
                        self.clip_busy();
                    }
                }
                self.dirty |= self.island.state == State::Expanded && [0, panel::CLIP].contains(&self.island.panel.current);
            }
            Ev::Pasted(_, 0) => self.status("Скопировано", "Окно не открылось — вставь сам: Ctrl+V", textview::COPY, 3000),
            Ev::Pasted(how, n) => {
                use toast::Sending::*;
                let (state, title, sub) = match how {
                    PUT_YES => (Done, "Дошло в чат", None),
                    PUT_SHOWN => (Failed, "Не отправлено", Some("Проверь поле в открытом окне. Ответ — в буфере: Ctrl+V")),
                    // повторять вслепую нельзя: мог и дойти
                    PUT_UNSURE => (Failed, "Не уверен, что дошло", Some("Загляни в чат, прежде чем отвечать ещё раз")),
                    _ => (Failed, "Не отправлено", Some("Окно не открылось. Ответ — в буфере: Ctrl+V")),
                };
                self.answered(n, state, title, sub)
            }
            Ev::Weather => {
                if let Some(w) = &self.weather {
                    let (snap, found) = (w.snap(), w.take_found());
                    let now = snap.primary();
                    self.island.pill.set_weather(now.clone());
                    self.island.panel.weather.set(snap);
                    if let Some(f) = found {
                        self.island.panel.weather.found(f);
                    }
                    self.weather_alert(now.as_deref());
                    self.sync_pill();
                    self.dirty = true;
                }
            }
            Ev::Calendar => {
                for d in self.calsync.take() {
                    self.island.panel.calendar.synced(d);
                }
                self.dirty = true;
            }
            Ev::Key(k) => {
                if self.island.state == State::Expanded && self.island.panel.key(k) {
                    self.keep_chat_list();
                    self.dirty = true;
                }
            }
            Ev::Wheel(d) => {
                if self.island.state == State::Expanded {
                    let (dx, dy) = self.cursor_dip();
                    let (ox, oy) = self.island.panel_origin();
                    self.wake();
                    if self.island.panel.wheel(dx as f32 - ox, dy as f32 - oy, d as i32) {
                        self.dirty = true;
                    }
                }
            }
            Ev::Notify => self.on_notes(),
            Ev::Clipboard => {
                if !shots::printed()
                    && let Some(p) = self.island.panel.clip.history.capture(self.hwnd, &self.settings)
                    && let Some(w) = self.island.panel.clip.worker()
                {
                    w.save(p.bgra, p.w, p.h, clip::images_dir(), p.source);
                }
                self.dirty |= self.island.state == State::Expanded && self.island.panel.current == panel::CLIP;
            }
            Ev::Vpn => self.on_vpn(),
            Ev::Mic => self.on_mic(),
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Clip(_))) => {
                if let Some(panel::Target::Clip(h)) = self.panel_target() {
                    self.with_menu(|a| a.island.panel.clip.right(h, a.hwnd, &a.settings));
                    self.dirty = true;
                }
            }
            Ev::Right if self.island.state == State::Expanded && self.panel_target() == Some(panel::Target::Text(textview::Hit::Edit)) => {
                self.with_menu(|a| a.island.panel.text.edit.menu(a.hwnd));
                self.dirty = true;
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Calendar(_))) => {
                if let Some(panel::Target::Calendar(h)) = self.panel_target() {
                    self.with_menu(|a| a.island.panel.calendar.right(h, a.hwnd));
                    self.dirty = true;
                }
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Weather(_))) => {
                if let Some(panel::Target::Weather(h)) = self.panel_target() {
                    self.with_menu(|a| a.island.panel.weather.right(h, a.hwnd));
                    self.dirty = true;
                }
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Shelf(_))) => {
                if let Some(panel::Target::Shelf(h)) = self.panel_target() {
                    let act = self.with_menu(|a| a.island.panel.shelf.right(h, a.hwnd));
                    self.shelf_act(act);
                }
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Phone(_))) => {
                if let Some(panel::Target::Phone(h)) = self.panel_target() {
                    let act = self.with_menu(|a| a.island.panel.phone.right(h, a.hwnd));
                    self.phone_act(act);
                }
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Chat(_))) => {
                if let Some(panel::Target::Chat(h)) = self.panel_target() {
                    let act = self.with_menu(|a| a.island.panel.chat.menu(h, a.hwnd));
                    self.chat_act(h, act);
                    self.dirty = true;
                }
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Notes(_))) => {
                if let Some(panel::Target::Notes(h)) = self.panel_target() {
                    self.with_menu(|a| a.island.panel.notes.menu(h, a.hwnd));
                    self.dirty = true;
                }
            }
            Ev::Right if self.island.state == State::Expanded && matches!(self.panel_target(), Some(panel::Target::Home(home::Hit::Shortcut(_)))) => {
                if let Some(panel::Target::Home(home::Hit::Shortcut(i))) = self.panel_target() {
                    self.remove_shortcut(i as usize);
                }
            }
            // пишут ответ — промах правой кнопкой его не выбрасывает
            Ev::Right if self.island.state == State::Toast && self.island.toasts.typing.is_some() => {}
            // правый клик по плашке — убрать её
            Ev::Right if self.island.toasts.listening() => self.voice_cancel(),
            Ev::Right if self.island.state == State::Toast && !self.island.toasts.ringing() => {
                self.island.toasts.seen();
                self.next_toast()
            }
            // правый клик по таймеру в чёлке — отменить
            Ev::Right if self.over_timer() => self.cancel_timer(),
            Ev::Right => {
                if self.island.state == State::Expanded
                    && self.panel_target() == Some(panel::Target::Vpn)
                    && let Some(v) = &self.vpn
                {
                    v.recheck();
                }
            }
            Ev::Settings => self.apply_settings(),
            Ev::Live => self.live_setting(),
            Ev::Shot => {
                for d in shots::take() {
                    let o = match d {
                        shots::Done::Shot(o) => {
                            self.island.pill.cheer();
                            o
                        }
                        shots::Done::Said(s) => {
                            match s.swatch {
                                Some((r, g, b)) => self.show_status(toast::Status {
                                    title: s.title,
                                    sub: s.sub,
                                    icon: "",
                                    accent: (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0),
                                    action: toast::Action::None,
                                    ms: 3500,
                                    important: true,
                                }),
                                None => self.said(&s.title, &s.sub, s.icon, s.ok),
                            }
                            continue;
                        }
                    };
                    self.wake();
                    // при открытой панели плашка ждёт в очереди и появится, когда панель свернётся
                    if self.island.toasts.push_shot(&self.gfx, o) && self.island.state == State::Collapsed {
                        self.next_toast();
                    }
                    self.dirty = true;
                }
            }
            Ev::Middle => {
                // средняя кнопка — скрыть плашку, к следующей
                if self.island.toasts.ringing() {
                    self.alarm_off();
                } else if self.island.state == State::Toast {
                    self.island.toasts.seen();
                    self.next_toast();
                } else if self.over_timer() {
                    // по таймеру в чёлке — пауза или дальше
                    let t = &mut self.island.panel.notes.timer;
                    if t.running() {
                        t.pause()
                    } else if t.paused() {
                        t.start()
                    }
                    self.dirty = true;
                }
            }
            Ev::Update(true) => self.update_install(),
            Ev::Update(false) => self.on_update(),
            Ev::Welcome(false) => welcome::open(self.hwnd, &self.settings.hotkey),
            Ev::Welcome(true) => {
                self.island.pill.cheer();
                self.warn_old();
                self.dirty = true;
            }
            Ev::Tick => {
                welcome::tick(self.hwnd, &self.settings.hotkey);
                // то, что меняется редко, спрашиваем у Windows дважды в секунду, а не каждый тик
                if self.slow_at.elapsed().as_millis() >= 500 {
                    self.slow_at = Instant::now();
                    // Windows иногда двигает окна уже после сообщения о смене разрешения
                    self.place();
                    self.winter_tick();
                }
                self.alarms();
                self.agenda_tick();
                self.rec_chip();
                self.loads_tick();
                self.power_tick();
                if let Some(s) = self.island.undo_tick() {
                    self.show_status(s);
                }
                self.phone_tick();
                // поверх полноэкранной игры пропущенное напоминание не висит — вернётся после неё
                self.island.toasts.quiet = self.island.hidden;
                self.island.toasts.let_go();
                if self.island.state == State::Toast && self.island.toasts.typing.as_ref().is_some_and(|e| e.tick()) {
                    self.dirty = true;
                }
                for (id, launch) in std::mem::take(&mut self.island.toasts.gone) {
                    if let Some(n) = &self.notify {
                        n.send(notify::Cmd::Remove(id, launch));
                    }
                }
                if match self.island.state {
                    State::Toast => self.island.toasts.expired(),
                    State::Collapsed => self.island.toasts.owes(),
                    State::Expanded => false,
                } {
                    self.next_toast();
                }
                if self.island.panel.shelf.tick() {
                    self.dirty |= self.island.state == State::Expanded;
                }
                if self.island.panel.clip.tick(&self.settings) {
                    self.dirty |= self.island.state == State::Expanded;
                }
                if self.island.state == State::Expanded && self.island.panel.tick() {
                    self.dirty = true;
                }
                if let Some((title, sub)) = self.island.panel.controls.said.take() {
                    self.status(&title, &sub, controls::WIFI, 3000);
                }
                // пока играет музыка, полоса и время бегут — 4 кадра в секунду хватает
                if self.island.state == State::Expanded
                    && self.island.panel.current == 0
                    && self.island.panel.home.ticking()
                    && self.last_tick_draw.elapsed().as_millis() >= 250
                {
                    self.last_tick_draw = Instant::now();
                    self.dirty = true;
                }
                let (w, h) = self.screen();
                let (cx, cy) = self.cursor_dip();
                if self.island.pill.poll((cx as f32, cy as f32), (w, h)) {
                    self.sync_pill();
                    self.dirty |= self.island.state == State::Collapsed;
                }
                self.update_hit();
                self.pace_hit();
            }
            Ev::Display => {
                // включили или выключили HDR, сдвинули яркость SDR, переставили мониторы
                self.place();
                self.gfx.white = hdr::sdr_white(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY) });
                journal::debug("display", &format!("белый SDR: {:.2}", self.gfx.white));
                self.island.panel.home.rebuild(&self.gfx);
                self.island.pill.rebuild(&self.gfx);
                self.island.pill.hz = refresh_rate(self.hwnd);
                self.island.toasts.rebuild(&self.gfx);
                self.island.panel.clip.rebuild();
                self.island.panel.shelf.rebuild();
                self.island.panel.phone.rebuild();
                self.island.panel.chat.rebuild();
                self.dirty = true;
            }
            Ev::Dpi(real) => {
                self.real_dpi = real;
                let dpi = sized(self.hwnd, real, &self.settings);
                self.dpi = dpi;
                island::DPI.store(dpi, std::sync::atomic::Ordering::Relaxed);
                let (x, y, w, h) = placement(Some(self.hwnd), dpi);
                self.origin = (x, y);
                unsafe {
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
                }
                if let Err(e) = self.gfx.resize(w as u32, h as u32, dpi as f32) {
                    eprintln!("смена DPI: {e}");
                }
                notch::apply(self.hwnd, ai::flag(&self.settings, "NotchMode", false), dpi);
                self.dirty = true;
            }
        }
    }

    /// Сменили разрешение или переставили мониторы — остров снова посередине верхнего края своего экрана.
    fn place(&mut self) {
        let (x, y, w, h) = placement(Some(self.hwnd), self.dpi);
        let mut r = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut r) }.is_err() || (r.left, r.top) == (x, y) {
            return;
        }
        journal::debug("display", "экран сменился — остров встал на место");
        self.origin = (x, y);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        }
        self.dirty = true;
    }

    /// Пришли уведомления: в очередь плашек (или мимо — «Не беспокоить», открыта панель, показ выключен).
    /// Окно настроек записало settings.json — перечитать и применить то, что уже перенесено.
    fn apply_settings(&mut self) {
        let s = settings::load();
        self.island.panel.dnd = s.do_not_disturb;
        notify::ONLY_IN_ISLAND.store(s.notifications_only_in_island, std::sync::atomic::Ordering::Relaxed);
        register_keys(self.hwnd, &s);
        claude::apply(self.hwnd, ai::flag(&s, "ClaudeCode", false));
        micwatch::apply(self.hwnd, ai::flag(&s, "MicToasts", true));
        notch::apply(self.hwnd, ai::flag(&s, "NotchMode", false), self.dpi);
        shots::apply(&s);
        keys::apply(&s);
        devbat::apply(&s);
        steamlive::apply(&s);
        games::apply(&s.rest);
        self.island.panel.notes.h24 = h24(&s);
        self.island.panel.home.set_shortcuts(homeacts::shortcuts_of(&s));
        self.island.pill.apply(&s);
        self.island.panel.chat.apply(&s);
        self.sync_pill();
        // другой город или формат часов — погоде надо пересчитаться
        self.island.panel.weather.set_cities(weather::cities(&s.rest));
        let place = ["City", "Latitude", "Longitude", "Cities", "Use24h"]
            .iter()
            .any(|k| s.rest.get(*k) != self.settings.rest.get(*k));
        let vpn = s.vpn_status != self.settings.vpn_status;
        let pill = ["Character", "BuddyOutfit", "MusicPill", "ShowClock", "ClockSeconds", "Use24h"]
            .iter()
            .any(|k| s.rest.get(*k) != self.settings.rest.get(*k));
        self.settings = s;
        launcher::apply(&self.settings);
        if !self.island.animating() {
            self.last = Instant::now();
        }
        if pill {
            self.island.refresh_pill();
        }
        self.look_apply();
        self.winter_tick();
        self.resize_island();
        if place && let Some(w) = &self.weather {
            w.send(weather::Cmd::Refresh);
        }
        if vpn && let Some(v) = &self.vpn {
            v.recheck();
        }
        self.phone_apply();
        self.sync_banners();
        self.dirty = true;
    }

    /// Ползунок в настройках ещё тянут: показать значение сразу, в файл оно ляжет, когда отпустят.
    fn live_setting(&mut self) {
        let Some((key, v)) = settings_window::live() else { return };
        self.settings.rest.insert(key.into(), (v as f64 / 100.0).into());
        if key == "IslandOpacity" {
            self.island.opacity_to = v as f32 / 100.0;
        } else {
            self.resize_island();
        }
        self.dirty = true;
    }

    /// Размер из настроек: окно сразу нового размера, а остров плавно дорастает до него с прежнего.
    fn resize_island(&mut self) {
        let old = self.dpi;
        if sized(self.hwnd, self.real_dpi, &self.settings) == old {
            return;
        }
        self.handle(Ev::Dpi(self.real_dpi));
        let z = self.island.zoom * old as f32 / self.dpi as f32;
        self.island.zoom = z.clamp(0.3, 3.0);
        self.last = Instant::now();
    }

    /// Вид и вкладки из настроек.
    /// Не пора ли снегу и гирлянде начаться или закончиться.
    fn winter_tick(&mut self) {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let mut moves = windows::core::BOOL(1);
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut moves).cast()), Default::default());
        }
        let outside = self.island.pill.snow_outside();
        if self.island.winter.check(t.wMonth, t.wDay, outside, !moves.as_bool()) {
            journal::debug("winter", &self.island.winter.state());
            self.dirty = true;
        }
    }

    fn look_apply(&mut self) {
        let s = &self.settings;
        let on = |k: &str| ai::flag(s, k, true);
        self.island.look.tint_on = on("CoverTint");
        theme::turn(&ai::text(s, "AccentHex", "#ECECF1"), ai::text(s, "Theme", "dark") == "sunset");
        self.island.opacity_to = s.rest.get("IslandOpacity").and_then(|v| v.as_f64()).unwrap_or(1.0).clamp(0.5, 1.0) as f32;
        self.island.panel.set_tabs(s);
        self.island.winter.apply(s);
        self.island.rim.dance = on("EdgeDance");
        let stay = s.rest.get("OledRevealSeconds").and_then(|v| v.as_f64()).unwrap_or(10.0);
        self.oled.apply(ai::flag(s, "OledMode", false), stay, Instant::now());
        self.island.panel.home.set_lyrics_on(on("LyricsEnabled") && on("LyricsOnHome"));
        // прежнее «Зеркало» по умолчанию C#-версия один раз меняет на «Свечение»
        let mode = ai::text(s, "HomePlayer", "glow");
        let old = mode == "mirror" && !ai::flag(s, "HomePlayerGlowMigrated", false);
        self.island.panel.home.set_player(if old { "glow" } else { &mode });
        self.island.panel.clip.history_on = clip::history_on(s);
        vpn::set_enabled(s.vpn_status);
    }

    fn on_notes(&mut self) {
        let Some(n) = &self.notify else { return };
        let notes = n.take();
        let dnd = self.island.panel.dnd;
        let only = self.settings.notifications_only_in_island;
        notify::ONLY_IN_ISLAND.store(only, std::sync::atomic::Ordering::Relaxed);
        for note in notes {
            self.phone_notice(&note);
            if !self.settings.notification_toasts || dnd {
                // не показали — оставляем уведомление Windows, чтобы не потерялось
                journal::debug("notify", "плашка не показана (выключено, «Не беспокоить»)");
                continue;
            }
            if only {
                // следующие от этого приложения — без баннера Windows
                banners::suppress(&note.app_id);
            }
            self.wake();
            self.island.pill.noticed();
            if self.island.toasts.push(&self.gfx, note) && self.island.state == State::Collapsed {
                self.next_toast();
            } else {
                self.toast_shown();
            }
        }
        // кнопки прежней плашки нашлись позже неё самой
        if self.island.state == State::Toast {
            let size = self.island.toasts.arrived(&self.gfx);
            self.toast_fit(size);
        }
        self.dirty = true;
    }

    /// Claude Code что-то спросил.
    fn on_claude(&mut self) {
        for q in claude::take() {
            // не увидят (не беспокоить, игра, отошли) — вопрос отпускаем, Claude задаст его у себя
            if self.island.panel.dnd || self.island.hidden || !watched() {
                journal::debug("claude", "плашка не показана");
                continue;
            }
            self.island.toasts.world = self.island.pill.has_clawd().then(|| self.island.pill.world());
            self.wake();
            self.island.pill.noticed();
            if self.island.toasts.push_ask(&self.gfx, q) && self.island.state == State::Collapsed {
                self.next_toast();
            }
        }
        self.dirty = true;
    }

    /// Плашка сменила размер — остров за ней.
    fn toast_fit(&mut self, size: Option<(f64, f64)>) {
        if let Some((w, h)) = size
            && self.island.state == State::Toast
        {
            self.wake();
            if (w, h) != self.island.size_to() {
                self.island.show_toast(w, h);
            }
            self.dirty = true;
        }
    }

    /// Точка под курсором от середины верхнего края плашки.
    fn toast_xy(&self) -> (f32, f32) {
        let ((cx, cy), (x, y, w, _)) = (self.cursor_dip(), self.island.bounds());
        ((cx - x - w / 2.0) as f32, (cy - y) as f32)
    }

    /// Клавиша — полю ответа. `true` — взяло.
    fn toast_key(&mut self, vk: u16, ctrl: bool) -> bool {
        if self.island.state != State::Toast || !self.island.toasts.writes() {
            return false;
        }
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let shift = down(VK_SHIFT);
        if vk == VK_RETURN.0 && !shift {
            self.toast_send();
            return true;
        }
        // Ctrl+Alt — это AltGr, им набирают символы
        if !(ctrl && down(VK_MENU)) {
            let size = self.island.toasts.key(&self.gfx, vk, ctrl, shift, self.hwnd);
            self.toast_fit(size);
        }
        true
    }

    fn toast_char(&mut self, c: char) -> bool {
        if self.island.state != State::Toast || !self.island.toasts.writes() {
            return false;
        }
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        // Enter отправляет, новая строка — Shift+Enter; Ctrl с буквой — не набор
        let skip = c.is_control() && (down(VK_CONTROL) || !(c == '\r' && down(VK_SHIFT)));
        if !skip {
            let size = self.island.toasts.char(&self.gfx, c);
            self.toast_fit(size);
        }
        true
    }

    /// Вернуть клавиатуру окну, в котором работали до ответа.
    fn focus_back(&self) {
        unsafe {
            if GetForegroundWindow() == self.hwnd && !self.prev_fg.is_invalid() {
                let _ = SetForegroundWindow(self.prev_fg);
            }
        }
    }

    /// Отправить набранное.
    fn toast_send(&mut self) {
        let text = self.island.toasts.typing.as_ref().map(|e| e.text().trim().to_string()).unwrap_or_default();
        if !text.is_empty() {
            self.toast_say(text);
            // отправленное — уже не черновик
            self.island.toasts.draft = None;
        }
    }

    /// Итог ответа `n`: на его же плашке, а если её закрыли — отдельной.
    fn answered(&mut self, n: usize, state: toast::Sending, title: &str, sub: Option<&str>) {
        let size = self.island.toasts.answer(&self.gfx, n, state, title, sub);
        if size.is_some() {
            self.toast_fit(size);
            self.begin_anim();
        } else {
            let icon = if state == toast::Sending::Done { toast::DONE } else { INFO };
            self.status(title, sub.unwrap_or(""), icon, 3000);
        }
    }

    /// Ответить на уведомление этим текстом.
    fn toast_say(&mut self, text: String) {
        use noteacts::Reply;
        let Some(c) = &mut self.island.toasts.cur else { return };
        let Some(reply) = c.acts.reply.clone() else { return };
        let app = match &c.action {
            toast::Action::App(id, app) => Some((id.clone(), app.clone())),
            _ => None,
        };
        let (launch, me) = (c.launch.clone(), self.hwnd.0 as isize);
        let note = quiet::Note {
            name: c.title.clone(),
            text: c.sub.clone(),
            id: None,
        };
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tell = move |m: u32, how: usize| unsafe {
            let _ = PostMessageW(Some(HWND(me as *mut _)), m, WPARAM(how), LPARAM(n as isize));
        };
        let shown = text.clone();
        match reply {
            Reply::Claude(ask) => {
                let ok = ask.say(&text);
                journal::debug("claude", if ok { "ответ из плашки" } else { "ответ опоздал" });
                if !ok {
                    clip::copy_text(self.hwnd, &text);
                }
                self.focus_back();
                // Claude ответ уже получил или уже не ждёт
                return self.handle(Ev::Said(ok, 0));
            }
            Reply::Native(field, args) => {
                let inputs = c.acts.filled(&field, &text);
                let forget = self.notify.as_ref().zip(c.id.take()).map(|(n, id)| n.later(id, launch));
                let aumid = app.map(|a| a.0).unwrap_or_default();
                noteopen::press_button(aumid, args, inputs, move |ok| {
                    if ok {
                        if let Some(f) = forget {
                            f();
                        }
                    } else {
                        // набранное не теряем
                        clip::copy_text(HWND(me as *mut _), &text);
                    }
                    tell(WM_SAID, ok as usize);
                });
                self.focus_back();
            }
            Reply::Paste => {
                let Some((id, name)) = app else { return };
                clip::ignore(1000); // ответ — не копия, в истории «Буфера» ему не место
                clip::copy_text(self.hwnd, &text);
                let forget = self.notify.as_ref().zip(c.id.take()).map(|(n, id)| n.later(id, launch.clone()));
                let front = unsafe { GetForegroundWindow() };
                let back = if front == self.hwnd { self.prev_fg } else { front };
                noteopen::answer(id, name, launch, note, text, back.0 as isize, move |sent| {
                    // не вышло — уведомление остаётся у Windows: по нему ещё можно открыть чат
                    if sent != quiet::Sent::No
                        && let Some(f) = forget
                    {
                        f();
                    }
                    match sent {
                        quiet::Sent::Yes => tell(WM_PASTED, PUT_YES),
                        quiet::Sent::Shown => tell(WM_PASTED, PUT_SHOWN),
                        quiet::Sent::No => tell(WM_PASTED, PUT_NO),
                        quiet::Sent::Unsure => tell(WM_PASTED, PUT_UNSURE),
                    }
                });
                self.focus_back();
            }
        }
        let size = self.island.toasts.answer(&self.gfx, n, toast::Sending::Going, "Отправляю…", Some(&shown));
        self.toast_fit(size);
        self.begin_anim();
    }

    /// Нажали кнопку программы на плашке.
    fn toast_press_act(&mut self, i: usize) {
        use noteacts::{Reply, What};
        let Some(c) = &mut self.island.toasts.cur else { return };
        let Some(b) = c.acts.buttons.get(i).cloned() else { return };
        match b.what {
            What::Write => {
                unsafe {
                    let _ = SetForegroundWindow(self.hwnd); // клавиатура нужна полю
                }
                let size = self.island.toasts.write(&self.gfx);
                return self.toast_fit(size);
            }
            What::Say(t) => return self.toast_say(t),
            What::Open => {
                // терминал с Claude или сам чат: дальше разберутся там
                if let Some(Reply::Claude(a)) = &c.acts.reply {
                    a.show();
                    journal::debug("claude", "вопрос отложен до терминала");
                    return self.next_toast();
                }
                return self.toast_open();
            }
            What::Allow(yes) => {
                if let Some(Reply::Claude(a)) = &c.acts.reply {
                    let ok = a.allow(yes);
                    journal::debug(
                        "claude",
                        if ok {
                            "решение из плашки"
                        } else {
                            "решение опоздало"
                        },
                    );
                    return if ok {
                        self.answered(0, toast::Sending::Done, if yes { "Разрешено" } else { "Отказано" }, None)
                    } else {
                        self.answered(0, toast::Sending::Failed, "Claude уже не ждёт", Some("Ответь в его окне"))
                    };
                }
            }
            What::Dismiss => self.toast_forget(),
            What::Link(u) => {
                noteopen::open_link(&u);
                self.toast_forget();
            }
            What::Press(args) => {
                let toast::Action::App(id, _) = c.action.clone() else { return };
                let (launch, inputs) = (c.launch.clone(), c.acts.inputs.clone());
                let forget = self.notify.as_ref().zip(c.id.take()).map(|(n, id)| n.later(id, launch));
                noteopen::press_button(id, args, inputs, move |_| {
                    if let Some(f) = forget {
                        f();
                    }
                });
            }
        }
        self.next_toast();
    }

    /// Следующая плашка из очереди, а если её нет — обратно в чёлку.
    fn next_toast(&mut self) {
        self.wake();
        match self.island.toasts.next(&self.gfx) {
            Some((w, h)) => {
                journal::debug("notify", &format!("плашка, в очереди ещё {}", self.island.toasts.waiting()));
                self.island.show_toast(w, h);
                self.toast_shown();
            }
            None => self.island.end_toast(),
        }
        self.begin_anim();
        self.dirty = true;
    }

    /// Плашка на экране. «Только в острове» — у Windows её можно убирать; непоказанные остаются там, чтобы не потерялись.
    /// Сменился текст от того же отправителя — остров подстраивается под новый размер.
    fn toast_shown(&mut self) {
        if self.island.state != State::Toast {
            return;
        }
        let only = self.settings.notifications_only_in_island;
        let Some(c) = &mut self.island.toasts.cur else { return };
        let (w, h) = (c.w, c.h);
        // никто не видел (экран заблокирован, отошли, игра на весь экран) — пусть дождётся в центре уведомлений
        // убираем, когда плашка уйдёт: пока она на экране, по ней могут кликнуть, а убранное программа уже не откроет
        c.read |= only && watched();
        self.island.show_toast(w, h);
    }

    /// Баннеры Windows выключены, только пока уведомления показывает один остров.
    fn sync_banners(&mut self) {
        let s = &self.settings;
        let want = s.notifications_only_in_island && s.notification_toasts && !self.island.panel.dnd;
        if self.banners != Some(want) {
            self.banners = Some(want);
            if want { banners::suppress_all() } else { banners::restore() }
        }
    }

    fn toast_btn(&self) -> Option<toast::Btn> {
        if self.island.state != State::Toast {
            return None;
        }
        let (x, y) = self.toast_xy();
        self.island.toasts.btn_at(x, y)
    }

    /// Клик по плашке: ссылка из текста или само приложение-источник.
    fn toast_click(&mut self) {
        if self.island.toasts.missed() {
            if self.toast_btn() == Some(toast::Btn::Later) {
                self.snooze();
            }
            self.island.toasts.seen();
            return self.next_toast();
        }
        if self.toast_btn() == Some(toast::Btn::Close) {
            if self.island.toasts.listening() {
                return self.voice_cancel();
            }
            if self.settings.notifications_only_in_island {
                self.toast_forget();
            }
            self.next_toast();
            return;
        }
        if self.toast_btn() == Some(toast::Btn::Edit)
            && let Some((shot, path)) = self.island.toasts.cur.as_ref().and_then(|c| c.edit.clone())
        {
            shots::edit(shot, path);
            self.next_toast();
            return;
        }
        match self.toast_btn() {
            Some(toast::Btn::Act(i)) => return self.toast_press_act(i),
            Some(toast::Btn::Send) => return self.toast_send(),
            Some(toast::Btn::Mic) => return self.mic_press(),
            Some(toast::Btn::Field) => {
                let (x, y) = self.toast_xy();
                unsafe {
                    let _ = SetForegroundWindow(self.hwnd);
                }
                self.island.toasts.field_down(x, y, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                self.dirty = true;
                return;
            }
            _ => {}
        }
        // пишут ответ или Claude ждёт — клик мимо кнопок ничего не закрывает
        if self.island.toasts.typing.is_some() || (self.island.toasts.cur.as_ref()).is_some_and(|c| matches!(c.acts.reply, Some(noteacts::Reply::Claude(_)))) {
            return;
        }
        // клик по «Слушаю…» — готово, распознаём
        if self.island.toasts.listening() {
            return self.voice_toggle();
        }
        // код подтверждения — в буфер, ссылка — в браузер: у них свои кнопки
        if self.toast_btn() == Some(toast::Btn::Code)
            && let Some(code) = self.island.toasts.cur.as_ref().and_then(|c| c.code.clone())
        {
            let ok = clip::copy_text(self.hwnd, &code);
            journal::debug(
                "notify",
                if ok {
                    "кнопка: код скопирован"
                } else {
                    "кнопка: код не скопировать"
                },
            );
            return self.next_toast();
        }
        if self.toast_btn() == Some(toast::Btn::Link)
            && let Some(url) = self.island.toasts.cur.as_ref().and_then(|c| c.url.clone())
        {
            self.toast_forget();
            self.toast_act(toast::Action::Url(url), Default::default());
            return self.next_toast();
        }
        // несколько сообщений подряд: первый клик показывает их списком, второй открывает
        if let Some((w, h)) = self.island.toasts.unfold(&self.gfx) {
            journal::debug("notify", "клик: сообщения списком");
            self.wake();
            self.island.show_toast(w, h);
            self.dirty = true;
            return;
        }
        self.toast_open();
    }

    /// Открыть то, о чём плашка: чат, программу, вкладку.
    fn toast_open(&mut self) {
        let launch = self.island.toasts.cur.as_ref().map(|c| c.launch.clone()).unwrap_or_default();
        let action = self.island.toasts.cur.as_ref().map_or(toast::Action::None, |c| c.action.clone());
        // программа должна получить нажатие раньше, чем уведомление исчезнет
        if let toast::Action::App(id, app) = action {
            let note = self.island.toasts.cur.as_mut().and_then(|c| c.id.take());
            let forget = self.notify.as_ref().zip(note).map(|(n, id)| n.later(id, launch.clone()));
            noteopen::open(id, app, launch, move || {
                if let Some(f) = forget {
                    f();
                }
            });
            return self.next_toast();
        }
        self.toast_forget();
        if matches!(action, toast::Action::Update) {
            return self.update_install();
        }
        let stays = !matches!(action, toast::Action::Tab(_));
        self.toast_act(action, launch);
        if stays {
            self.next_toast();
        }
    }

    /// Уведомление с плашки прочитано — из центра уведомлений Windows его тоже убираем.
    fn toast_forget(&mut self) {
        if let Some(c) = &mut self.island.toasts.cur
            && let Some(id) = c.id.take()
            && let Some(n) = &self.notify
        {
            n.send(notify::Cmd::Remove(id, c.launch.clone()));
        }
    }

    /// Сделать то, ради чего нажали на плашку.
    fn toast_act(&mut self, action: toast::Action, launch: noteopen::Launch) {
        use toast::Action;
        match action {
            Action::Url(u) => {
                journal::debug("notify", "клик: открыта ссылка");
                shell_open(&u, None);
            }
            Action::App(id, app) => noteopen::open(id, app, launch, || {}),
            Action::Folder(p) => shell_open(&p, None),
            Action::Reveal(p) => shell_open("explorer.exe", Some(&format!("/select,\"{p}\""))),
            Action::Tab(i) => {
                // показали — возвращать плашку незачем
                self.island.toasts.seen();
                self.show_tab(i);
            }
            Action::Shelf(paths) => {
                self.island.panel.shelf.add(paths);
            }
            Action::Chat(s) => self.island.panel.chat.restore(&s),
            Action::Note(i, n) => self.island.panel.notes.restore(i, *n),
            Action::Timer(total, left, end) => self.island.panel.notes.timer.unpark((total, left, end), epoch()),
            Action::Reminders(list) => self.island.panel.notes.reminders.restore(list),
            Action::Events(list) => {
                if list.into_iter().any(|e| calsync::save_event(e).is_err()) {
                    self.said("Не всё вернулось", "Календарь не записался на диск", INFO, false);
                }
                self.island.panel.calendar.reload();
            }
            Action::Update => self.update_install(),
            Action::None => {}
        }
    }

    /// Содержимое чёлки могло смениться: подогнать ширину, пружина стартует из покоя.
    fn sync_pill(&mut self) {
        if self.island.pill.wants_lines() {
            let lines = self.island.panel.home.song();
            self.island.pill.set_lines(lines);
        }
        let was = self.island.animating();
        if self.island.pill_tick() {
            self.dirty = true;
        }
        if !was && self.island.animating() {
            self.last = Instant::now();
        }
    }

    /// Размер экрана в DIP.
    fn screen(&self) -> (f32, f32) {
        let s = scale(self.dpi) as f32;
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        (w as f32 / s, h as f32 / s)
    }

    /// Нажали в чёлке: Клоди откликается, кнопки работают, клик по таймеру открывает «Заметки».
    fn pill_press(&mut self, h: PillHit) {
        match h {
            PillHit::Cancel => self.cancel_timer(),
            PillHit::Clawd => self.island.pill.clawd.poke(),
            PillHit::Prev => self.media_cmd(media::Cmd::Prev),
            PillHit::Play => self.media_cmd(media::Cmd::Toggle),
            PillHit::Next => self.media_cmd(media::Cmd::Next),
            PillHit::Timer => {
                self.island.panel.select(panel::NOTES);
                self.handle(Ev::Click);
            }
            PillHit::RecSys | PillHit::RecMic | PillHit::RecPause | PillHit::RecResume | PillHit::RecStop => self.rec_press(h),
            PillHit::Folder => self.load_folder(),
        }
        self.dirty = true;
    }

    /// Курсор над чёлкой с таймером: правый клик отменяет, средний — пауза.
    fn over_timer(&self) -> bool {
        matches!(self.pill_hit(), Some(PillHit::Timer | PillHit::Cancel))
    }

    /// Что под курсором в чёлке.
    fn pill_hit(&self) -> Option<PillHit> {
        let (x, y) = self.cursor_dip();
        self.island.pill_hit(x, y)
    }

    /// Таймер и напоминания: время вышло — звонок и плашка поверх всего, даже при «Не беспокоить».
    fn alarms(&mut self) {
        let total = self.island.panel.notes.timer.total;
        if self.island.panel.notes.timer.finished() {
            self.island.pill.timer_finished();
            let sub = format!("Таймер на {}", timer::format(total.as_secs()));
            self.ring("Время вышло", &sub, Some(total));
        }
        if let Some((title, text)) = self.island.panel.notes.reminders.due(caldata::now()) {
            self.ring(&title, &text, None);
        }
        // никто не подошёл: напоминание остаётся на экране, таймер уходит
        if alarm::tick()
            && let Some((w, h)) = self.island.toasts.miss(&self.gfx)
        {
            journal::info("alarm", "напоминание пропущено — плашка осталась");
            self.wake();
            self.island.show_toast(w, h);
            self.begin_anim();
            self.dirty = true;
        }
        // звонок замолчал (сам, кнопкой на вкладке) — плашка уходит вместе с ним
        if !alarm::ringing() {
            self.island.toasts.drop_alarms();
            if self.island.toasts.ringing() {
                self.next_toast();
            }
        }
        self.sync_pill();
        // на вкладке время идёт по секундам, кольцо — плавнее
        let open = self.island.state == State::Expanded && self.island.panel.current == panel::NOTES;
        if open && self.island.panel.notes.timer.running() && self.last_tick_draw.elapsed().as_millis() >= 100 {
            self.last_tick_draw = Instant::now();
            self.dirty = true;
        }
        if self.island.panel.notes.tick(open) {
            self.dirty |= open;
        }
    }

    fn ring(&mut self, title: &str, sub: &str, repeat: Option<std::time::Duration>) {
        journal::info(
            "alarm",
            if repeat.is_some() {
                "звонок: таймер"
            } else {
                "звонок: напоминание"
            },
        );
        let at = remind::time(caldata::now(), h24(&self.settings));
        self.island.toasts.alarm(&self.gfx, title, sub, repeat, &at);
        alarm::ring();
        // будильник важнее открытой панели; закреплённую не трогаем — звонок выключит Esc
        if self.island.state == State::Expanded && !self.island.panel.pinned {
            self.island.panel.notes.flush();
            self.island.collapse();
            self.begin_anim();
        }
        if self.island.state != State::Expanded {
            self.next_toast();
        }
    }

    fn alarm_off(&mut self) {
        alarm::stop();
        self.island.toasts.drop_alarms();
        if self.island.toasts.ringing() {
            self.next_toast();
        }
        self.dirty = true;
    }

    /// «+10 мин» на напоминании: то же самое ещё раз.
    fn snooze(&mut self) {
        let Some((text, _)) = self.island.toasts.cur.as_ref().and_then(|c| c.later.clone()) else {
            return;
        };
        let when = self.island.panel.notes.reminders.again(&text, 600);
        journal::info("alarm", "напоминание отложено на 10 минут");
        let sub = format!("Снова в {}", remind::time(when, h24(&self.settings)));
        self.status("Напомню через 10 минут", &sub, toast::DONE, 2500);
    }

    /// Клик по звенящей чёлке: «Ещё раз» заводит таймер заново, «+10 мин» откладывает, любое другое место выключает.
    fn alarm_click(&mut self) {
        let btn = self.toast_btn();
        if btn == Some(toast::Btn::Later) {
            self.snooze();
        }
        self.alarm_off();
        if let Some(toast::Btn::Again(t)) = btn {
            self.island.panel.notes.timer.start_new(t);
        }
    }

    /// Напоминания о событиях календаря: плашка, а в момент начала ещё и звук.
    fn agenda_tick(&mut self) {
        let on = |k: &str| self.settings.rest.get(k).and_then(|v| v.as_bool()).unwrap_or(true);
        let (show, sound) = (on("CalendarReminders"), on("CalendarSound"));
        for n in self.agenda.tick(show, h24(&self.settings)) {
            journal::info("calendar", &format!("напоминание ({:?})", n.kind));
            let start = n.kind == agenda::Kind::Start;
            // у встречи со ссылкой клик сразу заходит в неё, у остальных — открывает календарь
            let (sub, action) = match n.link {
                Some(u) => (format!("{} · нажми, чтобы войти", n.sub), toast::Action::Url(u)),
                None => (n.sub, toast::Action::Tab(panel::CALENDAR)),
            };
            self.show_status(toast::Status {
                title: n.title,
                sub,
                icon: calendar::CAL,
                accent: theme::accent(),
                action,
                ms: if start { 15_000 } else { 6_000 },
                important: true,
            });
            // звонок таймера важнее: второй звук его бы заглушил
            if start && sound && !alarm::ringing() {
                agenda::chime();
            }
        }
    }

    /// Предупредить о грозе, дожде, ветре, морозе заранее — один раз на явление.
    fn weather_alert(&mut self, d: Option<&weather::Data>) {
        let Some(a) = d.and_then(|d| d.alert.clone()).filter(weather::Alert::due) else {
            return;
        };
        let key = Some((a.kind, a.at));
        if std::mem::replace(&mut self.weather_told, key) == key {
            return;
        }
        journal::info("weather", &format!("предупреждение ({})", a.kind));
        let severe = a.severe();
        self.show_status(toast::Status {
            title: a.title,
            sub: weather::cities(&self.settings.rest)[0].name.clone(),
            icon: weather_view::alert_icon(a.kind),
            accent: theme::accent(),
            action: toast::Action::Tab(panel::WEATHER),
            ms: if severe { 7000 } else { 5000 },
            important: severe,
        });
    }

    /// Что попросил «Календарь»: подключить ссылку, выбрать файл, запомнить вид.
    fn calendar_acts(&mut self) {
        use calendar::Act;
        for act in self.island.panel.calendar.take_acts() {
            match act {
                Act::Mode(m) => self.put_setting("CalendarMode", serde_json::json!(m)),
                Act::Connect(url) => self.calsync.connect(url),
                Act::Import => {
                    let filter = "Календарь (*.ics)\0*.ics\0Все файлы\0*.*\0\0";
                    for f in self.dialog(move |hwnd| homeacts::pick_files(hwnd, filter, "Импорт календаря\0")) {
                        self.calsync.import(f);
                    }
                }
                Act::Collapse => {
                    self.island.collapse();
                    self.begin_anim();
                }
            }
        }
    }

    /// Что попросила вкладка «Погода»: сменить город, обновить, сохранить список.
    fn weather_acts(&mut self) {
        use weather_view::Act;
        for act in self.island.panel.weather.take_acts() {
            let send = |c| {
                if let Some(w) = &self.weather {
                    w.send(c);
                }
            };
            match act {
                Act::Show(c) => send(weather::Cmd::Show(c)),
                Act::Refresh => send(weather::Cmd::Refresh),
                Act::Find(name) => {
                    if let Some(w) = &self.weather {
                        w.find(name);
                    }
                }
                Act::Save(list) => {
                    // первый в списке — основной: его поля читает и C#-версия
                    let c = &list[0];
                    for (k, v) in [
                        ("City", serde_json::json!(c.name)),
                        ("Latitude", serde_json::json!(c.lat)),
                        ("Longitude", serde_json::json!(c.lon)),
                        ("Cities", weather::cities_json(&list)),
                    ] {
                        self.put_setting(k, v);
                    }
                }
                Act::OpenApp => {
                    // подробный прогноз — в системном приложении «Погода», если оно есть
                    let r = unsafe { ShellExecuteW(None, w!("open"), w!("bingweather:"), None, None, SW_SHOWNORMAL) };
                    if r.0 as isize > 32 {
                        self.island.collapse();
                        self.begin_anim();
                    } else {
                        journal::debug("weather", "приложение «Погода» не открылось");
                    }
                }
                Act::Settings => settings_window::open_at(self.hwnd, "Общее"),
            }
            self.dirty = true;
        }
    }

    fn cancel_timer(&mut self) {
        if let Some((total, left, end)) = self.island.panel.notes.timer.park(epoch()) {
            self.island.panel.notes.timer.reset();
            self.show_status(toast::Status {
                title: "Таймер отменён".into(),
                sub: "Нажми, чтобы вернуть".into(),
                icon: CLOCK,
                accent: theme::accent(),
                action: toast::Action::Timer(total, left, end),
                ms: 5000,
                important: true,
            });
            self.dirty = true;
        }
    }

    fn begin_anim(&mut self) {
        self.last = Instant::now();
        self.anim_start = Some(self.last);
        self.anim_frames = 0;
        if self.island.state == State::Collapsed {
            self.push_block = true;
        }
    }

    /// Элемент панели под курсором.
    fn panel_target(&self) -> Option<panel::Target> {
        let (dx, dy) = self.cursor_dip();
        let (ox, oy) = self.island.panel_origin();
        self.island.panel.hit(dx as f32 - ox, dy as f32 - oy)
    }

    fn cursor_dip(&self) -> (f64, f64) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let s = scale(self.dpi);
        ((p.x - self.origin.0) as f64 / s, (p.y - self.origin.1) as f64 / s)
    }

    fn press(&mut self, t: Option<panel::Target>) {
        use panel::{Chip, Target};
        match t {
            Some(Target::Tab(i)) => {
                self.wake();
                self.island.panel.select(i);
                journal::debug("panel", &format!("вкладка {}", panel::TABS[i].id));
            }
            Some(Target::Chip(Chip::Dnd)) => {
                dnd::toggle(&mut self.island.panel.dnd, &mut self.settings);
                self.sync_banners();
            }
            Some(Target::Chip(Chip::Pin)) => self.island.panel.pinned = !self.island.panel.pinned,
            Some(Target::Clip(h)) => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let at = self.body_xy();
                let press = |a: &mut Self| a.island.panel.clip.press(h, at, a.hwnd, shift, &mut a.settings);
                // повторять с ответом можно только нажатия, которые открывают меню
                let act = if h.opens_menu() { self.with_menu(press) } else { press(self) };
                if self.island.panel.clip.pressed() {
                    unsafe { SetCapture(self.hwnd) };
                }
                self.clip_act(act);
            }
            Some(Target::Shelf(h)) => {
                let (x, y) = self.body_xy();
                let act = self.island.panel.shelf.press(h, x, y);
                unsafe { SetCapture(self.hwnd) };
                self.shelf_act(act);
            }
            Some(Target::Phone(h)) => {
                let (x, y) = self.body_xy();
                let act = self.island.panel.phone.press(h, x, y);
                unsafe { SetCapture(self.hwnd) };
                self.phone_act(act);
            }
            Some(Target::Text(h)) => {
                let (x, y) = self.body_xy();
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                match self.island.panel.text.press(h, x, y, shift, self.hwnd) {
                    textview::Act::None => {}
                    textview::Act::Copied => self.status("Скопировано", "", textview::COPY, 1200),
                    textview::Act::Ask(t) => self.chat_ask(&t),
                }
                if self.island.panel.text.edit.dragging() {
                    unsafe { SetCapture(self.hwnd) };
                }
            }
            Some(Target::Chat(h)) => self.chat_press(h),
            Some(Target::Notes(h)) => {
                let (x, y) = self.body_xy();
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                match self.island.panel.notes.press(h, x, y, shift, self.hwnd) {
                    notesview::Act::None => {}
                    notesview::Act::Copied(n) => self.status("Заметка скопирована", &format!("{n} симв."), textview::COPY, 1600),
                    notesview::Act::Forgot(r) => self.show_status(toast::Status {
                        title: "Напоминание удалено".into(),
                        sub: "Нажми, чтобы вернуть".into(),
                        icon: INFO,
                        accent: theme::accent(),
                        action: toast::Action::Reminders(vec![r]),
                        ms: 6000,
                        important: true,
                    }),
                    notesview::Act::Deleted(i, n) => self.show_status(toast::Status {
                        title: "Заметка удалена".into(),
                        sub: "Нажми, чтобы вернуть".into(),
                        icon: INFO,
                        accent: theme::accent(),
                        action: toast::Action::Note(i, Box::new(n)),
                        ms: 6000,
                        important: true,
                    }),
                }
                if self.island.panel.notes.dragging() {
                    unsafe { SetCapture(self.hwnd) };
                }
            }
            Some(Target::Controls(h)) => {
                let at = self.body_xy();
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let p = &mut self.island.panel;
                let act = p.controls.press(h, at, shift, &mut p.home.audio);
                if p.controls.dragging() {
                    unsafe { SetCapture(self.hwnd) };
                }
                match act {
                    controls::Act::None => {}
                    controls::Act::Output => self.with_menu(Self::devices_menu),
                    controls::Act::Say(t, icon) => self.status(t, "", icon, 1600),
                    controls::Act::Power(i) => {
                        self.collapse();
                        sysctl::power(i);
                    }
                }
            }
            Some(Target::Chip(Chip::Settings)) => settings_window::open(self.hwnd),
            Some(Target::Calendar(h)) => {
                self.wake();
                let (x, y) = self.body_xy();
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                self.island.panel.calendar.press(h, x, y, shift);
                if self.island.panel.calendar.dragging() {
                    unsafe { SetCapture(self.hwnd) };
                }
            }
            Some(Target::Home(h)) => {
                let act = self.island.panel.home.press(h);
                if self.island.panel.home.dragging() {
                    unsafe { SetCapture(self.hwnd) };
                }
                self.home_act(act);
            }
            Some(Target::Vpn) => {
                if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
                    // Shift+клик — выключить VPN, итог придёт плашкой
                    if let Some(v) = &self.vpn {
                        v.disconnect();
                    }
                    self.island.panel.vpn.set_busy(&self.gfx);
                } else {
                    self.island.collapse();
                    self.begin_anim();
                    if let Some(e) = self.vpn.as_ref().and_then(|v| v.open_client()) {
                        self.vpn_toast(e.into(), String::new(), false);
                    }
                }
            }
            Some(Target::Weather(h)) => {
                let (x, y) = self.body_xy();
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                self.island.panel.weather.press(h, x, y, shift);
                if self.island.panel.weather.edit.dragging() {
                    unsafe { SetCapture(self.hwnd) };
                }
            }
            None => {}
        }
        self.dirty = true;
    }

    /// Курсор мыши в координатах содержимого вкладки.
    pub fn body_xy(&self) -> (f32, f32) {
        let (dx, dy) = self.cursor_dip();
        let (ox, oy) = self.island.panel_origin();
        panel::Panel::body(dx as f32 - ox, dy as f32 - oy)
    }

    /// Клавиша — полю ввода, если курсор в нём.
    fn edit_key(&mut self, vk: u16, ctrl: bool) -> bool {
        let hwnd = self.hwnd;
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        // Ctrl+Alt — это AltGr, им набирают символы
        let done = self.island.state == State::Expanded && !(ctrl && down(VK_MENU)) && self.island.panel.type_key(vk, ctrl, down(VK_SHIFT), hwnd);
        self.dirty |= done;
        done
    }

    /// Мышь двигается с нажатой кнопкой: выделение текста или вынос файла с полки.
    fn mouse_drag(&mut self) {
        if unsafe { GetKeyState(VK_LBUTTON.0 as i32) } >= 0 {
            return;
        }
        if self.island.state == State::Toast {
            let (x, y) = self.toast_xy();
            self.dirty |= self.island.toasts.field_drag(x, y);
        }
        if self.island.state != State::Expanded {
            return;
        }
        let (x, y) = self.body_xy();
        self.dirty |= self.island.panel.select_drag(x, y);
        self.dirty |= self.island.panel.home.drag(x);
        if self.island.panel.current == panel::CLIP {
            let (moved, out) = self.island.panel.clip.drag(x, y);
            self.dirty |= moved;
            if let Some((files, text)) = out {
                unsafe {
                    let _ = ReleaseCapture();
                }
                dragdrop::drag_clip(self.hwnd, &files, &text);
                self.after_drag();
            }
            return;
        }
        if self.island.panel.current == panel::PHONE {
            let (moved, file) = self.island.panel.phone.drag(x, y);
            self.dirty |= moved;
            if let Some(path) = file.filter(|p| std::path::Path::new(p).is_file()) {
                unsafe {
                    let _ = ReleaseCapture();
                }
                dragdrop::drag_clip(self.hwnd, &[path], "");
                self.after_drag();
            }
            return;
        }
        if self.island.panel.current != panel::SHELF {
            return;
        }
        if let Some(path) = self.island.panel.shelf.drag(x, y) {
            unsafe {
                let _ = ReleaseCapture();
            }
            dragdrop::drag_out(self.hwnd, &path);
            self.after_drag();
            self.island.panel.shelf.dragged(path);
            self.dirty = true;
        }
    }

    /// Пока тащили, остров терял фокус и копил таймеры — это не повод сворачиваться.
    pub fn after_drag(&mut self) {
        EVENTS.with(|q| {
            q.borrow_mut()
                .retain(|e| !matches!(e, Ev::Deactivated | Ev::Tick | Ev::Mouse | Ev::Press | Ev::Release | Ev::TrayMenu))
        });
        self.away_since = None;
        self.last = Instant::now();
        self.dirty = true;
    }

    /// Разобрать накопившиеся события по порядку.
    fn drain(&mut self) {
        while let Some(e) = EVENTS.with(|q| q.borrow_mut().pop_front()) {
            self.handle(e);
        }
    }

    /// Обработчик, внутри которого открывается меню: пока оно на экране, остров живёт (снег, отсчёт, музыка).
    fn with_menu<R>(&mut self, f: impl Fn(&mut Self) -> R) -> R {
        let was = std::mem::replace(&mut self.modal, true);
        let r = menu::host(self, f, Self::beat);
        self.modal = was;
        self.dirty = true;
        r
    }

    /// Окно Windows (выбор файла) — в своём потоке, а остров тем временем живёт.
    fn dialog(&mut self, f: impl FnOnce(HWND) -> Vec<String> + Send + 'static) -> Vec<String> {
        let owner = self.hwnd.0 as isize;
        let work = std::thread::spawn(move || {
            let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
            f(HWND(owner as *mut _))
        });
        let was = std::mem::replace(&mut self.modal, true);
        let mut msg = MSG::default();
        while !work.is_finished() {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        PostQuitMessage(msg.wParam.0 as i32);
                        return Vec::new();
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                for f in menu::take_later() {
                    self.with_menu(|_| f());
                }
                self.beat();
                MsgWaitForMultipleObjectsEx(None, 15, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
        self.modal = was;
        let files = work.join().unwrap_or_default();
        self.after_drag(); // пока выбирали, остров терял фокус
        files
    }

    /// Ход острова, пока открыто меню или окно выбора: только то, что движется само. Остальные события ждут закрытия —
    /// под открытым меню списки меняться не должны.
    fn beat(&mut self) {
        let ticks = EVENTS.with_borrow_mut(|q| {
            let was = q.len();
            q.retain(|e| !matches!(e, Ev::Tick | Ev::Mouse));
            was != q.len()
        });
        if ticks {
            self.winter_tick();
            // таймер и напоминания звонят и при открытом меню; раскрытую панель под ним не трогаем
            if self.island.state != State::Expanded {
                self.alarms();
            }
            if self.island.state == State::Expanded {
                // подсказка кнопки под меню не нужна
                self.island.panel.set_hover(None);
                // список с телефона под меню сдвинулся бы
                self.dirty |= self.island.panel.current != panel::PHONE && self.island.panel.tick();
                if self.island.panel.current == 0 && self.island.panel.home.ticking() && self.last_tick_draw.elapsed().as_millis() >= 250 {
                    self.last_tick_draw = Instant::now();
                    self.dirty = true;
                }
            }
        }
        settings_window::step();
        welcome::step();
        if let Err(e) = self.next_frame() {
            journal::warn("frame", &format!("кадр под меню: {}", e.code()));
        }
    }

    /// Кадр, если пора. Иначе — сколько секунд до следующего (None — рисовать нечего); `Err` — рисовать не вышло.
    fn next_frame(&mut self) -> Result<Next> {
        let left = self.island.pill_wait().map(|s| s - self.pill_last.elapsed().as_secs_f64());
        if self.island.animating() || self.dirty || left.is_some_and(|s| s < 0.0015) {
            self.dirty = false;
            self.frame()?;
            return Ok(Next::Drawn);
        }
        self.last = Instant::now();
        Ok(Next::Wait(left))
    }

    /// Файлы бросили на остров — на полку.
    fn dropped(&mut self, files: Vec<String>) {
        // на нижнюю строку «Главной» — ярлыки, в остальных местах — полка
        if self.island.state == State::Expanded && self.island.panel.current == 0 && self.body_xy().1 >= home::LAUNCH_T {
            self.add_shortcuts(files);
            return;
        }
        if self.island.state == State::Expanded && self.island.panel.current == panel::PHONE {
            self.phone_offer(&files);
            return;
        }
        if self.island.state == State::Expanded && self.island.panel.current == panel::CHAT {
            self.island.panel.chat.attach(files);
            self.dirty = true;
            return;
        }
        let one = (files.len() == 1).then(|| shelf::name_of(&files[0]).to_string());
        let n = files.len();
        let added = self.island.panel.shelf.add(files);
        journal::debug("shelf", &format!("брошено файлов: {n}, новых: {added}"));
        self.island.pill.cheer();
        if self.island.state == State::Expanded {
            // подтверждение видно после сворачивания; бросили мимо самой полки — хватает того, что плитка появилась
            if self.island.panel.current == panel::SHELF {
                let title = match added {
                    0 => "Уже на полке".to_string(),
                    1 => "Положено на полку".into(),
                    n => format!("На полке: +{n}"),
                };
                self.status(&title, "", DOWNLOAD, 1400);
            }
        } else {
            let total = self.island.panel.shelf.items.len();
            self.show_status(toast::Status {
                title: format!("На полке: {total}"),
                sub: one.unwrap_or_else(|| format!("Добавлено файлов: {n}")),
                icon: shelf::TRAY,
                accent: theme::hex(0xFFB547, 1.0),
                action: toast::Action::None,
                ms: 2200,
                important: false,
            });
        }
        self.dirty = true;
    }

    fn shelf_act(&mut self, act: shelf::Act) {
        match act {
            shelf::Act::None => {}
            shelf::Act::Removed(title, paths) => self.show_status(toast::Status {
                title: title.into(),
                sub: "Нажми, чтобы вернуть".into(),
                icon: INFO,
                accent: theme::accent(),
                action: toast::Action::Shelf(paths),
                ms: 5000,
                important: true,
            }),
            shelf::Act::Missing => self.show_status(toast::Status {
                title: "Файл не найден".into(),
                sub: "Его переместили или удалили. Убери его с полки".into(),
                icon: INFO,
                accent: theme::status::ERROR,
                action: toast::Action::None,
                ms: 3000,
                important: true,
            }),
            shelf::Act::CopyPath(p) => {
                if clip::copy_text(self.hwnd, &p) {
                    self.status("Путь скопирован", "", textview::COPY, 1200);
                }
            }
        }
        self.dirty = true;
    }

    /// Короткая плашка-подтверждение самого Isle.
    fn status(&mut self, title: &str, sub: &str, icon: &'static str, ms: u64) {
        self.show_status(toast::Status {
            title: title.into(),
            sub: sub.into(),
            icon,
            accent: theme::accent(),
            action: toast::Action::None,
            ms,
            important: true,
        });
    }

    /// При открытой панели важная плашка ждёт в очереди и показывается, когда панель свернётся.
    pub fn show_status(&mut self, s: toast::Status) {
        if self.island.state == State::Expanded && !s.important {
            return;
        }
        // удалили в открытой панели — «Вернуть» нужно здесь и сейчас, а не когда она свернётся
        if self.island.state == State::Expanded && s.action.undoes() {
            self.island.offer_undo(&self.gfx, s);
            self.dirty = true;
            return;
        }
        if self.island.toasts.status(&self.gfx, s) && self.island.state == State::Collapsed {
            self.next_toast();
        }
    }

    fn on_update(&mut self) {
        for n in update::take() {
            let (title, sub, accent, action, ms) = match n {
                update::News::Found(v, size) => (
                    format!("Новая версия Isle {v}"),
                    format!("Нажми — скачаю и установлю · {size}"),
                    theme::status::SUCCESS,
                    toast::Action::Update,
                    12_000,
                ),
                update::News::Failed(e) => (
                    "Не удалось обновить".into(),
                    format!("{e}. Нажми, чтобы повторить"),
                    theme::status::ERROR,
                    toast::Action::Update,
                    10_000,
                ),
                update::News::Load(p, sub) => {
                    if self.island.toasts.load_step(p, sub) {
                        self.begin_anim();
                        self.dirty = true;
                    }
                    continue;
                }
                update::News::Ready => return self.handle(Ev::Quit),
            };
            // скачивание кончилось неудачей: его кольцо уступает место плашке об ошибке
            let failed = self.island.toasts.load_end();
            self.show_status(toast::Status {
                title,
                sub,
                icon: DOWNLOAD,
                accent,
                action,
                ms,
                important: true,
            });
            if failed && self.island.state == State::Toast {
                self.next_toast();
            }
        }
    }

    fn update_install(&mut self) {
        // установщик закрывает Isle — запись экрана оборвалась бы
        if self.rec.is_some() {
            self.status("Сначала останови запись", "Потом поставлю обновление", INFO, 5000);
        } else if update::install() {
            let title = format!("Обновление до {}", update::found_version());
            if self.island.toasts.load_start(&self.gfx, title, DOWNLOAD) && self.island.state == State::Collapsed {
                self.next_toast();
            }
        }
        if self.island.state == State::Toast {
            self.next_toast();
        }
    }

    /// Идущий таймер — на диск: обновление и перезагрузка ПК его не сбросят.
    fn park_timer(&self) {
        if let Some(p) = self.island.panel.notes.timer.park(epoch()) {
            storage::save(TIMER_FILE, &p);
        }
    }

    fn unpark_timer(&mut self) {
        if storage::dir().join(TIMER_FILE).exists() {
            let p: (u64, u64, u64) = storage::load(TIMER_FILE);
            let _ = std::fs::remove_file(storage::dir().join(TIMER_FILE));
            self.island.panel.notes.timer.unpark(p, epoch());
        }
    }

    /// Рядом работает прежняя версия: два острова пишут в одни файлы и могут стереть правки друг друга.
    fn warn_old(&mut self) {
        if migrate::old_running() {
            journal::warn("app", "запущена и прежняя версия");
            self.status("Запущена и старая Isle", "Закрой её через значок у часов", INFO, 12000);
        }
    }

    fn clip_act(&mut self, act: cliptab::Act) {
        match act {
            cliptab::Act::None => {}
            cliptab::Act::Use(i, only) => self.paste_clip(i, only),
            cliptab::Act::Collapse => {
                self.island.collapse();
                self.begin_anim();
            }
        }
    }

    /// Запись истории — в буфер и вставка (Ctrl+V) в окно, где работали до острова, как в C#.
    /// `only` — только скопировать (Shift+клик).
    fn paste_clip(&mut self, i: usize, only: bool) {
        let Some(it) = self.island.panel.clip.history.items.get(i).cloned() else {
            return;
        };
        let ok = match it.kind() {
            clip::Kind::Image => {
                // пиксели читаются в фоне, вставка — когда придут
                self.island.panel.clip.put_image(i, only);
                return;
            }
            clip::Kind::Files => clip::copy_files(self.hwnd, &it.files()),
            _ => clip::copy_text(self.hwnd, it.text()),
        };
        if !ok {
            journal::debug("clipboard", "запись не легла в буфер");
            self.clip_busy();
            return;
        }
        self.after_put(only);
    }

    fn clip_busy(&mut self) {
        self.said(
            "Буфер обмена занят",
            "Другая программа его не отпускает — попробуй ещё раз",
            textview::COPY,
            false,
        );
    }

    /// Запись легла в буфер: свернуться и вставить в прежнее окно (или только скопировать).
    fn after_put(&mut self, only: bool) {
        self.island.collapse();
        self.begin_anim();
        if only {
            self.status("Скопировано", "", textview::COPY, 1200);
            return;
        }
        let target = self.prev_fg;
        if target.is_invalid() {
            return;
        }
        unsafe {
            let _ = SetForegroundWindow(target);
        }
        // нажимаем, только когда окно действительно вышло вперёд, иначе Ctrl+V уйдёт в никуда
        let (target, me) = (target.0 as isize, self.hwnd.0 as isize);
        std::thread::spawn(move || {
            if !clip::paste_into(target) {
                unsafe {
                    let _ = PostMessageW(Some(HWND(me as *mut _)), WM_PASTED, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    /// Поток VPN: новое состояние чипа и плашки «VPN подключён/отключён».
    /// Программа взяла микрофон — показать, кто слушает.
    fn on_mic(&mut self) {
        let (list, fresh) = micwatch::now();
        if list.is_empty() {
            return self.island.toasts.mic_done();
        }
        if !fresh || self.island.panel.dnd || self.island.state == State::Expanded {
            return;
        }
        let off = self.island.panel.home.audio.mic_muted();
        self.wake();
        if !self.island.toasts.mic(&self.gfx, &micwatch::names(&list), off) && self.island.state == State::Collapsed {
            self.next_toast();
        }
        self.dirty = true;
    }

    /// Круглая кнопка на плашке микрофона.
    fn mic_press(&mut self) {
        let audio = &self.island.panel.home.audio;
        let want = !audio.mic_muted();
        audio.set_mic_muted(want);
        let off = audio.mic_muted();
        journal::debug(
            "mic",
            if off {
                "выключен с плашки"
            } else {
                "включён с плашки"
            },
        );
        if self.island.toasts.mic(&self.gfx, &micwatch::names(&micwatch::now().0), off) {
            self.toast_shown();
        }
        self.dirty = true;
    }

    fn on_vpn(&mut self) {
        let Some(v) = &self.vpn else { return };
        let (info, toasts) = v.take();
        let on = info.active;
        if self.island.panel.vpn.set(&self.gfx, info) {
            self.dirty = true;
        }
        for (title, body) in toasts {
            self.vpn_toast(title, body, on);
        }
    }

    fn vpn_toast(&mut self, title: String, body: String, on: bool) {
        if self.island.panel.dnd || self.island.state == State::Expanded {
            journal::debug("vpn", "плашка не показана («Не беспокоить» или открыта панель)");
            return;
        }
        self.wake();
        self.show_status(toast::Status {
            title,
            sub: body,
            icon: vpn::SHIELD,
            accent: if on { theme::status::SUCCESS } else { theme::MUTED },
            action: toast::Action::None,
            ms: 5000,
            important: false,
        });
        self.dirty = true;
    }

    /// Пружина стартует из покоя — отсчёт времени кадра с этого момента, иначе первый шаг будет огромным.
    pub fn wake(&mut self) {
        if !self.island.animating() {
            self.last = Instant::now();
        }
    }

    /// Мышь далеко от чёлки или давно лежит — опрашиваем её реже: процессор спит дольше, а разницы не видно.
    fn pace_hit(&mut self) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        if (p.x, p.y) != self.mouse_was {
            (self.mouse_was, self.mouse_at) = ((p.x, p.y), Instant::now());
        }
        let s = scale(self.dpi);
        let (dx, dy) = ((p.x - self.origin.0) as f64 / s, (p.y - self.origin.1) as f64 / s);
        let calm = self.island.state == State::Collapsed && !self.island.grown && !self.island.drop_hint && !self.modal;
        let ms = if !calm || self.island.hit(dx, dy, 220.0) || (self.island.away() && dy < 220.0) {
            HIT_FAST
        } else if self.mouse_at.elapsed().as_secs() >= 3 {
            HIT_REST
        } else {
            HIT_FAR
        };
        if ms != self.hit_ms {
            self.hit_ms = ms;
            unsafe { SetTimer(Some(self.hwnd), TIMER_HIT, ms, None) };
        }
    }

    /// Мышь: сквозные клики вне острова, «вытягивание» чёлки под курсором, раскрытие толчком в верхний край.
    fn update_hit(&mut self) {
        // курсор над меню — это не «ушёл с острова»
        if self.modal {
            return;
        }
        PANEL_OPEN.set(self.island.state == State::Expanded || self.island.state == State::Toast && self.island.toasts.typing.is_some());
        if let Some(v) = &self.vpn {
            v.watched(self.island.state == State::Expanded);
        }
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.hwnd && fg != self.seen_fg {
            self.seen_fg = fg;
            if worked_in(fg) {
                self.prev_fg = fg;
                shots::front(fg);
            }
        }
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let s = scale(self.dpi);
        let (dx, dy) = ((p.x - self.origin.0) as f64 / s, (p.y - self.origin.1) as f64 / s);
        let over = self.island.hit(dx, dy, 2.0);
        let through = !over;
        if through != self.click_through {
            self.click_through = through;
            unsafe {
                let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
                let t = WS_EX_TRANSPARENT.0 as isize;
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if through { ex | t } else { ex & !t });
            }
        }

        // подсветка элемента панели под курсором
        let hov = if self.island.state == State::Expanded && over {
            self.panel_target()
        } else {
            None
        };
        // курсор над плашкой — не гасим её
        if self.island.state == State::Toast {
            let was = self.island.toasts.animating();
            if let Some((w, h)) = self.island.toasts.hold(&self.gfx, over) {
                self.wake();
                self.island.show_toast(w, h);
            }
            let btn = if over { self.toast_btn() } else { None };
            if btn != self.island.toasts.hover || was != self.island.toasts.animating() {
                self.island.toasts.hover = btn;
                self.dirty = true;
            }
            CURSOR.set(if btn == Some(toast::Btn::Field) { IDC_IBEAM } else { IDC_HAND });
        }
        let (ox, oy) = self.island.panel_origin();
        self.island.panel.cursor = (dx as f32 - ox, dy as f32 - oy);
        if hov != self.island.panel.hover {
            self.island.panel.set_hover(hov);
            CURSOR.set(match hov {
                Some(panel::Target::Text(textview::Hit::Edit)) => IDC_IBEAM,
                Some(panel::Target::Clip(cliptab::Hit::Search)) => IDC_IBEAM,
                Some(panel::Target::Weather(weather_view::Hit::Field)) => IDC_IBEAM,
                Some(panel::Target::Calendar(calendar::Hit::Side(h))) if h.is_text() => IDC_IBEAM,
                Some(panel::Target::Notes(h)) if h.is_text() => IDC_IBEAM,
                Some(panel::Target::Chat(h)) if h.is_text() => IDC_IBEAM,
                Some(panel::Target::Chat(h)) if h.is_blank() => IDC_ARROW,
                Some(_) => IDC_HAND,
                None => IDC_ARROW,
            });
            self.dirty = true;
        }

        // кнопки в чёлке подсвечиваются
        let hov = if self.island.state == State::Collapsed { self.pill_hit() } else { None };
        if self.island.state == State::Collapsed {
            CURSOR.set(if hov.is_some() { IDC_HAND } else { IDC_ARROW });
        }
        if hov != self.island.pill.hover {
            self.island.pill.set_hover(hov);
            self.dirty = true;
        }
        self.dirty |= self.island.pill.tip_tick();

        let now = Instant::now();
        if self.island.state == State::Collapsed {
            if over {
                self.left_at = None;
                if !self.island.grown {
                    self.wake();
                    self.island.set_grown(true);
                }
            } else if self.island.grown {
                // не сжимаемся сразу: курсор на самой границе иначе дёргает остров туда-сюда
                let t0 = *self.left_at.get_or_insert(now);
                if now.duration_since(t0).as_millis() >= 260 && !self.island.hit(dx, dy, 10.0) {
                    self.left_at = None;
                    self.wake();
                    self.island.set_grown(false);
                }
            }
        }

        // панель открыта наведением (окно не в фокусе): курсор ушёл от неё — сворачиваем, как в C#-версии
        if self.island.state == State::Expanded {
            let focused = unsafe { GetForegroundWindow() } == self.hwnd;
            if focused || self.island.panel.pinned || self.island.hit(dx, dy, 14.0) {
                self.away_since = None;
            } else {
                let t0 = *self.away_since.get_or_insert(now);
                if now.duration_since(t0).as_millis() >= 550 {
                    self.away_since = None;
                    self.handle(Ev::Escape);
                }
            }
        } else {
            self.away_since = None;
        }

        // курсор упёрся в верхний край экрана над островом (чуть шире чёлки) и держится 0,2 с — раскрываем
        let (ix, _, iw, _) = self.island.bounds();
        let at_edge = p.y <= self.origin.1 + 1 && p.y >= self.origin.1 && dx >= ix - 12.0 && dx <= ix + iw + 12.0;
        let at_top = self.settings.expand_on_hover && at_edge;
        // поверх полноэкранного окна чёлка сначала выглядывает; уйдёт, когда уйдёт курсор
        let near = p.y <= self.origin.1 + if self.island.peek { (60.0 * s) as i32 } else { 1 };
        let peek = self.island.hidden && near && dx >= ix - 12.0 && dx <= ix + iw + 12.0;
        if peek != self.island.peek {
            self.island.peek = peek;
            self.push_block |= peek;
            self.dirty = true;
        }
        let what = match self.island.state {
            State::Expanded => oled::Now::Open,
            // пропущенное напоминание висит долго — на OLED оно прячется, как сама чёлка
            State::Toast if self.island.toasts.missed() => oled::Now::Pill(over || at_edge),
            State::Toast => oled::Now::Toast,
            State::Collapsed => oled::Now::Pill(over || self.island.drop_hint || at_edge),
        };
        if self.oled.tick(now, what) {
            self.wake();
            self.island.slide(self.oled.hidden);
            // в игре спрятанную чёлку зовут посмотреть нагрузку, а не ради панели
            self.push_block |= at_edge && self.loads.front.front.game.is_some();
            self.dirty = true;
        }
        // тянулись к кнопкам записи — не раскрываем
        let at_top = at_top && !(self.rec.is_some() && self.pill_hit().is_some_and(|h| h != PillHit::Clawd));
        if !at_top {
            self.push_since = None;
            self.push_block = false;
        } else if self.island.state == State::Collapsed && !self.push_block {
            let t0 = *self.push_since.get_or_insert(now);
            if now.duration_since(t0).as_millis() >= 200 {
                self.push_since = None;
                journal::debug("island", "раскрыт: курсор у верхнего края");
                // раскрываем без фокуса: панель, открытая наведением, сама закроется, когда курсор уйдёт
                self.island.expand();
                self.begin_anim();
            }
        }
    }

    fn frame(&mut self) -> Result<()> {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let was = self.island.animating();
        if was {
            self.island.step(dt);
            self.anim_frames += 1;
        }
        // диктуют — Клоди слушает и кивает
        self.island.pill.listening = self.voice.recording();
        let busy = ai::busy();
        if std::mem::replace(&mut self.island.pill.ai_busy, busy) && !busy {
            self.island.pill.cheer();
        }
        let live = now.duration_since(self.pill_last).as_secs_f64();
        // громкость спрашиваем один раз за кадр: вопрос сбрасывает пик
        self.island.pill.voice = self.voice.level();
        if self.island.pill.listening
            && let Ok(mut w) = self.wave.lock()
        {
            w.step(self.island.pill.voice, live as f32);
        }
        self.island.live(live);
        self.pill_last = now;
        self.island.draw(&self.gfx)?;
        self.gfx.present()?;
        if was
            && !self.island.animating()
            && let Some(t0) = self.anim_start.take()
        {
            {
                let secs = t0.elapsed().as_secs_f64();
                if secs > 0.0 {
                    self.last_fps = self.anim_frames as f64 / secs;
                    journal::debug("anim", &format!("{:.0} кадров/с, память {:.0} МБ", self.last_fps, memory_mb()));
                }
            }
        }
        self.update_hit();
        Ok(())
    }
}

/// Окно, в котором человек работал: не панель задач, не рабочий стол и не наши собственные окна.
fn worked_in(h: HWND) -> bool {
    if h.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    let mut buf = [0u16; 64];
    let class = unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
        let n = GetClassNameW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    };
    pid != std::process::id()
        && !matches!(
            class.as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland"
        )
}

/// За компьютером кто-то есть и видит остров: экран не заблокирован, впереди не полноэкранная игра,
/// мышь или клавиатуру трогали за последние две минуты.
fn watched() -> bool {
    use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP, OpenInputDesktop};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    unsafe {
        // на экране блокировки рабочий стол с вводом чужой — открыть его не дадут
        let Ok(d) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) else {
            return false;
        };
        let _ = CloseDesktop(d);
        let mut i = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let now = windows::Win32::System::SystemInformation::GetTickCount();
        let idle = GetLastInputInfo(&mut i).as_bool() && now.wrapping_sub(i.dwTime) > 120_000;
        !idle && SHQueryUserNotificationState().is_ok_and(|s| s != QUNS_RUNNING_D3D_FULL_SCREEN)
    }
}

const TIMER_FILE: &str = "timer.json";

/// Секунды с 1970 года.
fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn run() -> Result<()> {
    unsafe {
        // перетаскивание файлов требует OLE в потоке окна
        let _ = windows::Win32::System::Ole::OleInitialize(None);
        // установщик просит уйти по-хорошему: вернуть баннеры Windows и дописать файлы
        let mine = || FindWindowW(w!("IsleRustIsland"), None).ok();
        if std::env::args().any(|a| a == "--quit") {
            let Some(h) = mine() else {
                banners::restore();
                return Ok(());
            };
            let _ = PostMessageW(Some(h), settings_window::WM_EXIT, WPARAM(0), LPARAM(0));
            for _ in 0..200 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if !migrate::running(w!("Local\\IsleRust.SingleInstance")) {
                    break;
                }
            }
            return Ok(());
        }
        // единственный экземпляр
        let _mutex = CreateMutexW(None, true, w!("Local\\IsleRust.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // уже работает — пусть откроется
            if let Some(h) = mine() {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(h), tray::WM_TRAY, WPARAM(0), LPARAM(WM_LBUTTONUP as isize));
            }
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        journal::start();
        journal::catch_panics();
        migrate::backup(); // до первого чтения и записи
        migrate::tidy();
        let settings = settings::load();
        vpn::set_enabled(settings.vpn_status);
        journal::info("app", &format!("Isle на Rust {} запущен", update::VERSION));

        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleRustIsland");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let dpi0 = {
            let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            dx
        };
        let (x, y, w, h) = placement(None, sized(HWND::default(), dpi0, &settings));
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class,
            w!("Isle"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        // слоистое окно нужно ради сквозных кликов (WS_EX_TRANSPARENT); содержимое рисует композиция
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        let real_dpi = GetDpiForWindow(hwnd).max(96);
        let dpi = sized(hwnd, real_dpi, &settings);
        island::DPI.store(dpi, std::sync::atomic::Ordering::Relaxed);
        let mut gfx = gfx::Gfx::new(hwnd, w as u32, h as u32, dpi as f32)?;
        gfx.white = hdr::sdr_white(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY));
        let mut island = Island::new(&gfx)?;
        island.panel.dnd = settings.do_not_disturb;
        notify::ONLY_IN_ISLAND.store(settings.notifications_only_in_island, std::sync::atomic::Ordering::Relaxed);
        island.pill.apply(&settings);
        island.panel.chat.apply(&settings);
        island.panel.chat.attach_to(hwnd, WM_CHAT);
        island.pill.hz = refresh_rate(hwnd);
        island.panel.notes.h24 = h24(&settings);
        island.panel.home.set_shortcuts(homeacts::shortcuts_of(&settings));
        register_keys(hwnd, &settings);
        tray::add(hwnd, &settings.hotkey);
        shots::start(hwnd, &settings);
        launcher::start(&settings, hwnd);
        let mut app = App {
            hwnd,
            oled: Default::default(),
            settings,
            gfx,
            island,
            dpi,
            real_dpi,
            origin: (x, y),
            click_through: true,
            last: Instant::now(),
            pill_last: Instant::now(),
            dirty: true,
            anim_frames: 0,
            anim_start: None,
            left_at: None,
            push_since: None,
            push_block: false,
            away_since: None,
            last_fps: 0.0,
            media: Some(media::Media::start(hwnd, WM_MEDIA)),
            weather: Some(weather::Weather::start(hwnd, WM_WEATHER)),
            calsync: calsync::Sync::start(hwnd, WM_CALENDAR),
            notify: Some(notify::Notify::start(hwnd, WM_NOTIFY)),
            vpn: Some(vpn::Vpn::start(hwnd, WM_VPN)),
            voice: voice::Voice::new(hwnd, WM_VOICE),
            wave: Default::default(),
            said_before: Vec::new(),
            rec: None,
            rec_frame: None,
            rec_picking: false,
            loads: Default::default(),
            phone_open: false,
            phone_used: Instant::now(),
            power: Default::default(),
            last_tick_draw: Instant::now(),
            slow_at: Instant::now(),
            mouse_was: (0, 0),
            mouse_at: Instant::now(),
            hit_ms: HIT_FAST,
            modal: false,
            agenda: agenda::Agenda::new(),
            weather_told: None,
            toast_press: None,
            ai_timer: None,
            prev_fg: HWND::default(),
            seen_fg: HWND::default(),
            banners: None,
        };
        update::start(hwnd);
        std::thread::spawn(settings_window::tidy_autostart);
        obs::watch(hwnd);
        downloads::start(hwnd);
        keys::apply(&app.settings);
        keys::start(hwnd);
        devbat::apply(&app.settings);
        claude::apply(app.hwnd, ai::flag(&app.settings, "ClaudeCode", false));
        micwatch::apply(app.hwnd, ai::flag(&app.settings, "MicToasts", true));
        notch::apply(app.hwnd, ai::flag(&app.settings, "NotchMode", false), app.dpi);
        steamlive::apply(&app.settings);
        devbat::start(hwnd);
        games::apply(&app.settings.rest);
        games::scan(std::time::Duration::from_secs(6));
        app.phone_boot();
        app.unpark_timer();
        clip::listen(hwnd);
        dragdrop::accept(hwnd);
        app.island.panel.clip.attach(hwnd, WM_CLIPIMG);
        app.look_apply();
        // при запуске переходить не от чего
        app.island.opacity = app.island.opacity_to;
        theme::apply(&ai::text(&app.settings, "AccentHex", "#ECECF1"), theme::sunset());
        app.island.panel.weather.set_cities(weather::cities(&app.settings.rest));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_CLOCK, 1000, None);
        SetTimer(Some(hwnd), TIMER_HIT, HIT_FAST, None); // пока клики идут сквозь окно, мышь над островом видна только опросом

        app.sync_banners();
        welcome::boot();
        if !migrate::greet() {
            app.warn_old();
        }
        let pause = Pause::new()?;
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    banners::restore();
                    journal::info("app", "выход");
                    journal::flush();
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                // клавиши и клики — сразу: в пачке Shift или Ctrl к разбору был бы уже отпущен
                if matches!(msg.message, WM_KEYDOWN | WM_CHAR | WM_LBUTTONDOWN | WM_LBUTTONUP) {
                    app.drain();
                }
            }
            app.drain();
            for f in menu::take_later() {
                app.with_menu(|_| f());
            }
            app.weather_acts();
            app.calendar_acts();
            // панель свернулась — показываем плашки, которые ждали
            if app.island.state == State::Collapsed && app.island.toasts.waiting() > 0 {
                app.next_toast();
            }
            let window = settings_window::step() | welcome::step();
            // чёлке пора показать следующий кадр (Клоди, полоски)?
            match app.next_frame()? {
                Next::Drawn => {}
                Next::Wait(_) if window => {} // движется только другое окно, темп держит его кадр
                // покой: процессор спит до сообщения (клик, таймер) или до следующего кадра чёлки
                Next::Wait(left) => {
                    match left {
                        Some(s) => pause.sleep(s - 0.001),
                        None => _ = MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE),
                    }
                    app.last = Instant::now();
                }
            }
        }
    }
}

/// Что вышло у `next_frame`.
enum Next {
    Drawn,
    Wait(Option<f64>),
}

/// Частота обновления монитора, на котором остров.
fn refresh_rate(h: HWND) -> f64 {
    unsafe {
        let dc = GetDC(Some(h));
        let hz = GetDeviceCaps(Some(dc), VREFRESH);
        ReleaseDC(Some(h), dc);
        // 0 и 1 — «частота по умолчанию»
        if hz > 1 { hz as f64 } else { 60.0 }
    }
}

/// Точное ожидание до кадра: обычные таймеры Windows ходят шагом 15,6 мс, и движение было бы рваным.
struct Pause(HANDLE);

impl Pause {
    fn new() -> Result<Self> {
        unsafe {
            let all = TIMER_ALL_ACCESS.0;
            CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, all)
                .or_else(|_| CreateWaitableTimerExW(None, None, 0, all))
                .map(Self)
        }
    }

    /// Спать `secs` секунд или до сообщения окну.
    fn sleep(&self, secs: f64) {
        let due = -((secs.max(0.0005) * 1e7) as i64);
        unsafe {
            let _ = SetWaitableTimer(self.0, &due, 0, None, None, false);
            MsgWaitForMultipleObjectsEx(Some(&[self.0]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
}

/// Открыть файл, ссылку или программу через оболочку Windows.
/// Все сочетания — заново из настроек.
fn register_keys(hwnd: HWND, s: &settings::Settings) {
    let key = |k: &str, or: &str| s.rest.get(k).and_then(|v| v.as_str()).unwrap_or(or).to_string();
    for (id, name, key) in [
        (hotkeys::HK_TOGGLE, "остров", s.hotkey.clone()),
        (hotkeys::HK_VOICE, "голос в текст", voice_key(s)),
        (hotkeys::HK_COMMAND, "голосовая команда", voicecmd::key(s)),
        (hotkeys::HK_RECORD, "запись экрана", recacts::key(s)),
        (hotkeys::HK_BAR, "командная строка", key("HotkeyCommand", "Ctrl+Alt+K")),
        (hotkeys::HK_CLIPBOARD, "буфер", key("HotkeyClipboard", "Ctrl+Alt+V")),
        (hotkeys::HK_SHOT, "снимок", key("HotkeyScreenshot", "Ctrl+Alt+S")),
    ] {
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(Some(hwnd), id);
        }
        hotkeys::register(hwnd, id, name, &key);
    }
}

fn shell_open(file: &str, args: Option<&str>) {
    let f: Vec<u16> = file.encode_utf16().chain([0]).collect();
    let a: Option<Vec<u16>> = args.map(|a| a.encode_utf16().chain([0]).collect());
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            w!("open"),
            windows::core::PCWSTR(f.as_ptr()),
            a.as_ref().map_or(windows::core::PCWSTR::null(), |a| windows::core::PCWSTR(a.as_ptr())),
            windows::core::PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn main() {
    if let Err(e) = run() {
        journal::error("crash", &format!("остановка: {:#010x}", e.code().0));
        journal::flush();
        // журнала может ещё не быть — техническая причина и в файл рядом с временными файлами
        let _ = std::fs::write(std::env::temp_dir().join("isle-rust-error.txt"), format!("{e}"));
        let text: Vec<u16> = format!("Isle не запустился: {e}\0").encode_utf16().collect();
        unsafe {
            MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), w!("Isle"), MB_ICONERROR);
        }
    }
}
