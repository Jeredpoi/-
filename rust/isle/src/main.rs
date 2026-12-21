//! Isle на Rust — каркас: окно-остров сверху по центру, клик раскрывает панель, Esc или клик мимо — сворачивает.
#![windows_subsystem = "windows"]
// рисование естественно принимает много чисел (координаты, размеры, цвет) — не дробим ради правила
#![allow(clippy::too_many_arguments)]

mod caldata;
mod calendar;
mod clipboard;
mod clipview;
mod gfx;
mod hdr;
mod home;
mod hotkeys;
mod http;
mod island;
mod journal;
mod media;
mod notify;
mod panel;
mod settings;
mod spring;
mod storage;
mod svgpath;
mod theme;
mod toast;
mod tray;
mod ui;
mod weather;
mod weather_view;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;

use island::{FULL_H, FULL_W, Island, State};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, INFINITE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// Что произошло в оконной процедуре. Обрабатывается в главном цикле, а не внутри неё:
/// так нет повторного входа (SetForegroundWindow сам шлёт WM_ACTIVATE).
enum Ev {
    Click,
    Press,
    Mouse,
    CtrlKey(u16),
    Quit,
    Deactivated,
    Escape,
    Dpi(u32),
    Display,
    Tick,
    Hotkey(i32),
    TrayClick,
    TrayMenu,
    Media,
    Clip,
    Weather,
    Key(u16),
    Wheel(i16),
    Notify,
    Middle,
}

/// Медиа-поток сообщает: состояние плеера изменилось.
const WM_MEDIA: u32 = WM_APP + 2;
/// Поток буфера обмена сообщает: история или миниатюры изменились.
const WM_CLIP: u32 = WM_APP + 8;
/// Поток погоды сообщает: прогноз обновился.
const WM_WEATHER: u32 = WM_APP + 7;
/// Поток уведомлений сообщает: пришли новые.
const WM_NOTIFY: u32 = WM_APP + 3;

thread_local! {
    static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
}

fn push(e: Ev) {
    EVENTS.with(|q| q.borrow_mut().push_back(e));
}

const TIMER_CLOCK: usize = 1;
const TIMER_HIT: usize = 2;

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => push(Ev::Press),
        WM_MOUSEMOVE => push(Ev::Mouse),
        WM_KEYDOWN if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => push(Ev::CtrlKey(wp.0 as u16)),
        WM_HOTKEY => push(Ev::Hotkey(wp.0 as i32)),
        WM_MEDIA => push(Ev::Media),
        WM_CLIP => push(Ev::Clip),
        WM_WEATHER => push(Ev::Weather),
        WM_NOTIFY => push(Ev::Notify),
        WM_MBUTTONUP => push(Ev::Middle),
        tray::WM_TRAY => match (lp.0 & 0xFFFF) as u32 {
            WM_LBUTTONUP => push(Ev::TrayClick),
            WM_RBUTTONUP | WM_CONTEXTMENU => push(Ev::TrayMenu),
            _ => {}
        },
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => push(Ev::Escape),
        WM_KEYDOWN => push(Ev::Key(wp.0 as u16)),
        WM_MOUSEWHEEL => push(Ev::Wheel((wp.0 >> 16) as u16 as i16)),
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => push(Ev::Deactivated),
        WM_TIMER => push(Ev::Tick),
        WM_DPICHANGED => push(Ev::Dpi((wp.0 & 0xFFFF) as u32)),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => push(Ev::Display),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        WM_MOUSEACTIVATE => return LRESULT(MA_ACTIVATE as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

struct App {
    hwnd: HWND,
    settings: settings::Settings,
    gfx: gfx::Gfx,
    island: Island,
    dpi: u32,
    origin: (i32, i32),
    click_through: bool,
    last: Instant,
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
    clipboard: clipboard::Clipboard,
    prev_fg: HWND, // окно, куда вставлять запись буфера
    weather: Option<weather::Weather>,
    notify: Option<notify::Notify>,
    last_tick_draw: Instant,
}

fn scale(dpi: u32) -> f64 {
    dpi as f64 / 96.0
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

fn clock_text() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

impl App {
    fn handle(&mut self, e: Ev) {
        match e {
            Ev::Press => {
                if self.island.state == State::Toast {
                    self.toast_click();
                } else if self.island.state == State::Expanded {
                    let t = self.panel_target();
                    self.press(t);
                } else {
                    self.handle(Ev::Click);
                }
            }
            Ev::Mouse => self.update_hit(),
            Ev::CtrlKey(k) => {
                // Ctrl+1…9 — вкладка по номеру, Ctrl+Tab — следующая (Shift — предыдущая)
                let n = panel::TABS.len();
                let cur = self.island.panel.current;
                let next = match k {
                    k if (b'1' as u16..=b'9' as u16).contains(&k) => Some((k - b'1' as u16) as usize),
                    k if k == VK_TAB.0 => {
                        let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                        Some(if back { (cur + n - 1) % n } else { (cur + 1) % n })
                    }
                    _ => None,
                };
                if let Some(i) = next.filter(|&i| i < n) {
                    self.wake();
                    self.island.panel.select(i);
                    self.dirty = true;
                }
            }
            Ev::Click => {
                if self.island.state == State::Collapsed {
                    unsafe {
                        let _ = SetForegroundWindow(self.hwnd); // чтобы приходили Esc и потеря фокуса
                    }
                }
                self.island.toggle();
                self.begin_anim();
            }
            Ev::Escape | Ev::Deactivated => {
                if self.island.state == State::Expanded {
                    self.island.collapse();
                    self.begin_anim();
                }
            }
            Ev::Hotkey(hotkeys::HK_TOGGLE) => {
                journal::info("island", "горячая клавиша: открыть/свернуть");
                self.handle(Ev::Click);
            }
            Ev::Hotkey(_) => {}
            Ev::TrayClick => {
                if self.island.state == State::Collapsed {
                    self.handle(Ev::Click);
                }
            }
            Ev::TrayMenu => match tray::menu(self.hwnd) {
                tray::CMD_OPEN => self.handle(Ev::TrayClick),
                tray::CMD_EXIT => self.handle(Ev::Quit),
                _ => {}
            },
            Ev::Quit => unsafe {
                tray::remove(self.hwnd);
                let _ = DestroyWindow(self.hwnd);
            },
            Ev::Media => {
                if let Some(m) = &self.media {
                    let info = m.info();
                    self.island.panel.home.set(&self.gfx, info);
                    self.dirty = true;
                }
            }
            Ev::Clip => {
                self.island.panel.clip.refresh(&self.gfx, &self.clipboard);
                self.dirty = true;
            }
            Ev::Weather => {
                if let Some(w) = &self.weather {
                    let snap = w.snap();
                    self.island.panel.weather.set(&self.gfx, snap);
                    self.dirty = true;
                }
            }
            Ev::Key(k) => {
                if self.island.state == State::Expanded && self.island.panel.key(k) {
                    self.dirty = true;
                }
            }
            Ev::Wheel(d) => {
                if self.island.state == State::Expanded {
                    if self.island.panel.current == 1 {
                        // «Буфер» прокручивает свой список
                        if self.island.panel.clip.scroll(d) {
                            self.dirty = true;
                            self.update_hit();
                        }
                    } else {
                        let (dx, dy) = self.cursor_dip();
                        let (ox, oy) = self.island.panel_origin();
                        self.wake();
                        if self.island.panel.wheel(dx as f32 - ox, dy as f32 - oy, d as i32) {
                            self.dirty = true;
                        }
                    }
                }
            }
            Ev::Notify => self.on_notes(),
            Ev::Middle => {
                // средняя кнопка — скрыть плашку, к следующей
                if self.island.state == State::Toast {
                    self.next_toast();
                }
            }
            Ev::Tick => {
                if self.island.state == State::Toast && self.island.toasts.expired() {
                    self.next_toast();
                }
                if self.island.panel.clip.tick(&self.clipboard) {
                    self.dirty = true;
                }
                if self.island.state == State::Expanded && self.island.panel.tick() {
                    self.dirty = true;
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
                let c = clock_text();
                if c != self.island.clock {
                    self.island.clock = c;
                    self.dirty = true;
                }
                self.update_hit();
            }
            Ev::Display => {
                // включили или выключили HDR, сдвинули яркость SDR, переставили мониторы
                self.gfx.white = hdr::sdr_white(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY) });
                journal::debug("display", &format!("белый SDR: {:.2}", self.gfx.white));
                self.island.panel.home.rebuild(&self.gfx);
                self.island.panel.clip.rebuild(&self.gfx, &self.clipboard);
                self.island.toasts.rebuild(&self.gfx);
                self.dirty = true;
            }
            Ev::Dpi(dpi) => {
                self.dpi = dpi;
                let (x, y, w, h) = placement(Some(self.hwnd), dpi);
                self.origin = (x, y);
                unsafe {
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
                }
                if let Err(e) = self.gfx.resize(w as u32, h as u32, dpi as f32) {
                    eprintln!("смена DPI: {e}");
                }
                self.dirty = true;
            }
        }
    }

    /// Пришли уведомления: в очередь плашек (или мимо — «Не беспокоить», открыта панель, показ выключен).
    fn on_notes(&mut self) {
        let Some(n) = &self.notify else { return };
        let notes = n.take();
        let dnd = self.island.panel.dnd;
        let only = self.settings.notifications_only_in_island;
        notify::ONLY_IN_ISLAND.store(only, std::sync::atomic::Ordering::Relaxed);
        for note in notes {
            if !self.settings.notification_toasts || dnd || self.island.state == State::Expanded {
                // не показали — оставляем уведомление Windows, чтобы не потерялось
                journal::debug("notify", "плашка не показана (выключено, «Не беспокоить» или открыта панель)");
                continue;
            }
            let id = note.id;
            self.wake();
            if self.island.toasts.push(&self.gfx, note) && self.island.state != State::Toast {
                self.next_toast();
            }
            if only && let Some(n) = &self.notify {
                n.send(notify::Cmd::Remove(id));
            }
        }
        self.dirty = true;
    }

    /// Следующая плашка из очереди, а если её нет — обратно в чёлку.
    fn next_toast(&mut self) {
        self.wake();
        match self.island.toasts.next(&self.gfx) {
            Some((w, h)) => {
                journal::debug("notify", &format!("плашка, в очереди ещё {}", self.island.toasts.waiting()));
                self.island.show_toast(w, h);
            }
            None => self.island.end_toast(),
        }
        self.begin_anim();
        self.dirty = true;
    }

    /// Клик по плашке: ссылка из текста или само приложение-источник.
    fn toast_click(&mut self) {
        let action = self.island.toasts.cur.as_ref().map(|c| c.action.clone());
        // код подтверждения — сразу в буфер, его ради этого и открывают
        if let Some(code) = self.island.toasts.cur.as_ref().and_then(|c| c.code.clone()) {
            let ok = copy_text(self.hwnd, &code);
            journal::debug(
                "notify",
                if ok {
                    "клик: код скопирован"
                } else {
                    "клик: код не скопировать"
                },
            );
            self.next_toast();
            return;
        }
        match action {
            Some(toast::Action::Url(u)) => {
                journal::debug("notify", "клик: открыта ссылка");
                shell_open(&u, None);
            }
            Some(toast::Action::App(id)) => {
                journal::debug("notify", "клик: открыто приложение");
                // shell:AppsFolder открывает и пакеты, и обычные программы с AUMID из ярлыка «Пуска»
                shell_open("explorer.exe", Some(&format!("shell:AppsFolder\\{id}")));
            }
            _ => {}
        }
        self.next_toast();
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
            Some(Target::Chip(Chip::Dnd)) => self.island.panel.dnd = !self.island.panel.dnd,
            Some(Target::Chip(Chip::Pin)) => self.island.panel.pinned = !self.island.panel.pinned,
            Some(Target::Chip(Chip::Settings)) => journal::debug("panel", "настройки — ещё не перенесены"),
            Some(Target::Calendar(h)) => {
                self.wake();
                if self.island.panel.calendar.press(h) {
                    self.island.collapse();
                    self.begin_anim();
                }
            }
            Some(Target::Home(h)) => {
                use home::Hit;
                use media::Cmd;
                let cmd = match h {
                    Hit::Play => Cmd::Toggle,
                    Hit::Prev => Cmd::Prev,
                    Hit::Next => Cmd::Next,
                    Hit::Shuffle => Cmd::Shuffle,
                    Hit::Repeat => Cmd::Repeat,
                    Hit::Progress(f) => Cmd::Seek(self.island.panel.home.info.dur * f as f64 / 1000.0),
                };
                if let Some(m) = &self.media {
                    m.send(cmd);
                }
            }
            Some(Target::Clip(h)) => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                match self.island.panel.clip.press(&self.gfx, h, shift, &self.clipboard) {
                    clipview::Outcome::Use { id, paste } => {
                        let paste = if paste { self.prev_fg.0 as isize } else { 0 };
                        self.clipboard.send(clipboard::Cmd::Use { id, paste });
                        self.handle(Ev::Escape);
                    }
                    clipview::Outcome::Collapse => self.handle(Ev::Escape),
                    clipview::Outcome::Nothing => {}
                }
            }
            Some(Target::Weather(h)) => {
                use weather_view::Hit;
                match h {
                    Hit::Refresh | Hit::Retry => {
                        if let Some(w) = &self.weather {
                            w.send(weather::Cmd::Refresh);
                        }
                    }
                    Hit::OpenApp => {
                        // подробный прогноз — в системном приложении «Погода», если оно есть
                        let r = unsafe { ShellExecuteW(None, w!("open"), w!("bingweather:"), None, None, SW_SHOWNORMAL) };
                        if r.0 as isize > 32 {
                            self.island.collapse();
                            self.begin_anim();
                        } else {
                            journal::debug("weather", "приложение «Погода» не открылось");
                        }
                    }
                    Hit::PickCity => journal::debug("weather", "выбор города — настройки ещё не перенесены"),
                }
            }
            None => {}
        }
        self.dirty = true;
    }

    /// Пружина стартует из покоя — отсчёт времени кадра с этого момента, иначе первый шаг будет огромным.
    fn wake(&mut self) {
        if !self.island.animating() {
            self.last = Instant::now();
        }
    }

    /// Мышь: сквозные клики вне острова, «вытягивание» чёлки под курсором, раскрытие толчком в верхний край.
    fn update_hit(&mut self) {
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
            self.island.toasts.hold(over);
        }
        if hov != self.island.panel.hover {
            self.island.panel.hover = hov;
            self.dirty = true;
        }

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

        // окно, бывшее активным до острова, — туда «Буфер» вставляет запись
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.hwnd && !fg.is_invalid() {
            self.prev_fg = fg;
        }

        // панель открыта наведением (окно не в фокусе): курсор ушёл от неё — сворачиваем, как в C#-версии
        if self.island.state == State::Expanded {
            let focused = fg == self.hwnd;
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
        let at_top = self.settings.expand_on_hover && p.y <= self.origin.1 + 1 && dx >= ix - 12.0 && dx <= ix + iw + 12.0;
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

fn run() -> Result<()> {
    unsafe {
        // единственный экземпляр
        let _mutex = CreateMutexW(None, true, w!("Local\\IsleRust.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        journal::start();
        let settings = settings::load();
        journal::info("app", concat!("Isle на Rust ", env!("CARGO_PKG_VERSION"), " запущен"));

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
        let (x, y, w, h) = placement(None, dpi0);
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
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut gfx = gfx::Gfx::new(hwnd, w as u32, h as u32, dpi as f32)?;
        gfx.white = hdr::sdr_white(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY));
        let mut island = Island::new(&gfx)?;
        island.panel.dnd = settings.do_not_disturb;
        notify::ONLY_IN_ISLAND.store(settings.notifications_only_in_island, std::sync::atomic::Ordering::Relaxed);
        island.clock = clock_text();
        hotkeys::register(hwnd, hotkeys::HK_TOGGLE, "остров", &settings.hotkey);
        tray::add(hwnd, &settings.hotkey);
        let clipboard = clipboard::Clipboard::start(hwnd, WM_CLIP, clipboard::Opts::from(&settings));
        island.panel.clip.refresh(&gfx, &clipboard);
        let mut app = App {
            hwnd,
            settings,
            gfx,
            island,
            dpi,
            origin: (x, y),
            click_through: true,
            last: Instant::now(),
            dirty: true,
            anim_frames: 0,
            anim_start: None,
            left_at: None,
            push_since: None,
            push_block: false,
            away_since: None,
            last_fps: 0.0,
            media: Some(media::Media::start(hwnd, WM_MEDIA)),
            clipboard,
            prev_fg: HWND::default(),
            weather: Some(weather::Weather::start(hwnd, WM_WEATHER)),
            notify: Some(notify::Notify::start(hwnd, WM_NOTIFY)),
            last_tick_draw: Instant::now(),
        };
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_CLOCK, 1000, None);
        SetTimer(Some(hwnd), TIMER_HIT, 33, None); // пока клики идут сквозь окно, мышь над островом видна только опросом

        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    journal::info("app", "выход");
                    journal::flush();
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while let Some(e) = EVENTS.with(|q| q.borrow_mut().pop_front()) {
                app.handle(e);
            }
            if app.island.animating() || app.dirty {
                app.dirty = false;
                app.frame()?;
            } else {
                // покой: процессор спит до сообщения (клик, таймер)
                MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                app.last = Instant::now();
            }
        }
    }
}

/// Текст в буфер обмена.
fn copy_text(hwnd: HWND, text: &str) -> bool {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let ok = (|| -> Result<()> {
            EmptyClipboard()?;
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(mem);
            // после успеха памятью владеет система
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0)))?;
            Ok(())
        })()
        .is_ok();
        let _ = CloseClipboard();
        ok
    }
}

/// Открыть файл, ссылку или программу через оболочку Windows.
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
        // пока нет журнала — техническая причина в файл рядом с временными файлами
        let _ = std::fs::write(std::env::temp_dir().join("isle-rust-error.txt"), format!("{e}"));
        let text: Vec<u16> = format!("Isle не запустился: {e}\0").encode_utf16().collect();
        unsafe {
            MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), w!("Isle"), MB_ICONERROR);
        }
    }
}
