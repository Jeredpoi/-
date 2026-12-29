//! Раскладка и Caps Lock: сменились — короткая плашка. Как `SystemWatchers` C#-версии.
//! Состояние клавиш у фоновой программы устаревает, поэтому отдельный поток спрашивает у окна, которое впереди;
//! отдельный — чтобы зависшая игра не подвесила остров. Сами нажатия нигде не хранятся.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::gfx::Gfx;
use crate::island::State;
use crate::toast::{Action, Status, Toasts};
use crate::{App, ai, theme};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetLocaleInfoEx, LCIDToLocaleName, LOCALE_SISO639LANGNAME, LOCALE_SNATIVELANGUAGENAME};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

/// Главному окну: есть что показать (`take`).
pub const WM_KEYS: u32 = WM_APP + 0x45;

const CAPS: &str = "M12 4.5L19 12h-3.5v4h-7v-4H5zM8.5 19.5h7";
pub const BOLT: &str = "M13 3L5.5 13.5H11L10 21l8-10.5h-5.5z";
const BATTERY: &str = "M4.5 7.5h13A1.5 1.5 0 0 1 19 9v6a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 3 15V9a1.5 1.5 0 0 1 1.5-1.5zM21 10.5v3M6.5 10.5v3";

pub enum News {
    Caps(bool),
    /// язык ввода
    Layout(u16),
    /// громкость 0…1 и «без звука»
    Volume(f32, bool),
}

static NEWS: Mutex<Vec<News>> = Mutex::new(Vec::new());
/// какие плашки нужны
static WANT_CAPS: AtomicBool = AtomicBool::new(true);
static WANT_LAYOUT: AtomicBool = AtomicBool::new(true);
static WANT_VOLUME: AtomicBool = AtomicBool::new(true);
static MAIN: AtomicIsize = AtomicIsize::new(0);

pub fn apply(s: &crate::settings::Settings) {
    WANT_CAPS.store(ai::flag(s, "CapsToasts", true), Relaxed);
    WANT_LAYOUT.store(ai::flag(s, "LayoutToasts", true), Relaxed);
    WANT_VOLUME.store(ai::flag(s, "VolumeToasts", true), Relaxed);
}

fn tell(news: Vec<News>) {
    NEWS.lock().unwrap_or_else(|e| e.into_inner()).extend(news);
    unsafe {
        let _ = PostMessageW(Some(HWND(MAIN.load(Relaxed) as *mut _)), WM_KEYS, WPARAM(0), LPARAM(0));
    }
}

pub fn start(hwnd: HWND) {
    MAIN.store(hwnd.0 as isize, Relaxed);
    let _ = std::thread::Builder::new().name("isle-keys".into()).spawn(move || {
        let mut volume = crate::volume::Watch::new(|v, muted| tell(vec![News::Volume(v, muted)]));
        let mut caps = None;
        let mut lang = (0isize, 0u16);
        let mut combo: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_millis(120));
            volume.tick(WANT_VOLUME.load(Relaxed));
            let (want_caps, want_lang) = (WANT_CAPS.load(Relaxed), WANT_LAYOUT.load(Relaxed));
            if !want_caps {
                caps = None;
            }
            if !want_caps && !want_lang {
                continue;
            }
            if switching() {
                combo = Some(Instant::now());
            }
            let fg = unsafe { GetForegroundWindow() };
            let mut news = Vec::new();
            if want_caps && let Some(on) = caps_of(fg) {
                if caps.is_some_and(|c| c != on) {
                    news.push(News::Caps(on));
                }
                caps = Some(on);
            }
            if want_lang && !shell(fg) {
                let now = (fg.0 as isize, layout_of(fg));
                if now.1 != 0 {
                    // другое окно со своей раскладкой — её никто не переключал; и сама собой она тоже меняется
                    let pressed = combo.is_some_and(|t| t.elapsed().as_secs() < 3);
                    if now.0 == lang.0 && now.1 != lang.1 && lang.1 != 0 && pressed {
                        news.push(News::Layout(now.1));
                    }
                    lang = now;
                }
            }
            if !news.is_empty() {
                tell(news);
            }
        }
    });
}

/// Нажимали ли с прошлого раза то, чем меняют раскладку: Alt+Shift, Ctrl+Shift, Win+Пробел, Caps Lock.
fn switching() -> bool {
    // нижний бит — «нажата после прошлого вопроса»: короткое сочетание между опросами не пропадёт
    let hit = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(k.0 as i32) } != 0;
    let [shift, alt, ctrl, win, space, caps] = [
        hit(VK_SHIFT),
        hit(VK_MENU),
        hit(VK_CONTROL),
        hit(VK_LWIN) | hit(VK_RWIN),
        hit(VK_SPACE),
        hit(VK_CAPITAL),
    ];
    shift && (alt || ctrl) || win && space || caps
}

fn caps_of(fg: HWND) -> Option<bool> {
    unsafe {
        let (to, me) = (GetWindowThreadProcessId(fg, None), GetCurrentThreadId());
        if to == 0 || !AttachThreadInput(me, to, true).as_bool() {
            return None; // окно запущено от администратора
        }
        let on = GetKeyState(VK_CAPITAL.0 as i32) & 1 != 0;
        let _ = AttachThreadInput(me, to, false);
        Some(on)
    }
}

/// Раскладка поля, где стоит курсор ввода.
fn layout_of(fg: HWND) -> u16 {
    unsafe {
        let t = GetWindowThreadProcessId(fg, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let focus = GetGUIThreadInfo(t, &mut gui).is_ok() && !gui.hwndFocus.is_invalid();
        let t = if focus { GetWindowThreadProcessId(gui.hwndFocus, None) } else { t };
        GetKeyboardLayout(t).0 as usize as u16
    }
}

/// Рабочий стол, панель задач, консоль и сам остров называют раскладку по умолчанию, а не ту, что включена.
fn shell(fg: HWND) -> bool {
    const CLASSES: [&str; 7] = [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "Windows.UI.Core.CoreWindow",
        "ConsoleWindowClass",
    ];
    unsafe {
        let mut b = [0u16; 64];
        let n = GetClassNameW(fg, &mut b) as usize;
        let mut pid = 0;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        n == 0 || pid == GetCurrentProcessId() || CLASSES.contains(&String::from_utf16_lossy(&b[..n]).as_str())
    }
}

/// «Русский», «RU».
fn language(id: u16) -> (String, String) {
    unsafe {
        let mut b = [0u16; 85];
        let n = LCIDToLocaleName(id as u32, Some(&mut b), 0).max(1) as usize;
        let name = HSTRING::from_wide(&b[..n - 1]);
        let get = |what| {
            let mut b = [0u16; 128];
            let n = GetLocaleInfoEx(&name, what, Some(&mut b)).max(1) as usize;
            String::from_utf16_lossy(&b[..n - 1])
        };
        let full = get(LOCALE_SNATIVELANGUAGENAME);
        let mut c = full.chars();
        let full = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
        (full, get(LOCALE_SISO639LANGNAME).to_uppercase())
    }
}

/// Что было с батареей.
#[derive(Default)]
pub struct Power {
    charging: Option<bool>,
    warned: bool,
}

impl App {
    pub fn on_keys(&mut self) {
        let news = std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()));
        // важно только последнее состояние
        if let Some(n) = news.into_iter().last() {
            let s = match n {
                News::Caps(on) => brief(if on { "Caps Lock включён" } else { "Caps Lock выключен" }, "", CAPS, on, 1400),
                News::Layout(id) => {
                    let (name, code) = language(id);
                    brief(&name, &code, crate::controls::KEYBOARD, true, 1200)
                }
                News::Volume(v, muted) => {
                    self.island.pill.volume(if muted { 0.0 } else { v });
                    return self.show_brief(|t, g| t.volume(g, v, muted));
                }
            };
            self.show_brief(|t, g| t.brief(g, s));
        }
    }

    /// Мгновенная плашка: не ждёт в очереди, а текущая вернётся после неё.
    fn show_brief(&mut self, push: impl FnOnce(&mut Toasts, &Gfx) -> bool) {
        if self.island.state == State::Expanded || self.island.toasts.ringing() {
            return;
        }
        if push(&mut self.island.toasts, &self.gfx) {
            if let Some((w, h)) = self.island.toasts.cur.as_ref().map(|c| (c.w, c.h)) {
                self.island.show_toast(w, h);
            }
            self.begin_anim();
            self.dirty = true;
        } else {
            self.next_toast();
        }
    }

    /// Зарядку включили, выключили или она кончается.
    pub fn power_tick(&mut self) {
        let Some((v, on)) = self.island.pill.power() else { return };
        let was = self.power.charging.replace(on);
        if on || v > 20 {
            self.power.warned = false;
        }
        if !ai::flag(&self.settings, "BatteryToasts", true) {
            return;
        }
        let pct = format!("{v}\u{a0}%");
        if was.is_some_and(|w| w != on) {
            let (title, icon) = if on { ("Зарядка", BOLT) } else { ("От батареи", BATTERY) };
            self.show_status(brief(title, &pct, icon, on, 2500));
        }
        if !on && v <= 15 && !self.power.warned {
            self.power.warned = true;
            let mut s = brief("Низкий заряд", &format!("{pct} · подключи зарядку"), BATTERY, false, 4000);
            (s.accent, s.important) = (theme::status::ERROR, true);
            self.show_status(s);
        }
    }
}

fn brief(title: &str, sub: &str, icon: &'static str, on: bool, ms: u64) -> Status {
    Status {
        title: title.into(),
        sub: sub.into(),
        icon,
        accent: if on { theme::status::SUCCESS } else { theme::MUTED },
        action: Action::None,
        ms,
        important: false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn язык_ввода() {
        assert_eq!(super::language(0x0419), ("Русский".into(), "RU".into()));
        assert_eq!(super::language(0x0409).1, "EN");
    }
}
