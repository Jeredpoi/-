//! Командная строка по Alt+Пробел: приложения, файлы и папки со всех дисков (`fileindex`), действия и вкладки острова,
//! калькулятор, поиск в интернете. Своё окно и своя отрисовка, поле ввода — `edit.rs`.
//! Порядок выдачи учитывает частоту и недавность запусков (`LaunchStats` в settings.json, как в C#-версии).
//! Запрос в журнал не пишется.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Instant;

use crate::appcatalog::{self, Entry};
use crate::edit::{Edit, Field};
use crate::fileindex::{self, Hit};
use crate::gfx::{self, Gfx};
use crate::media::Cover;
use crate::ui::{self, Kit};
use crate::{App, home, motion, panel, texttools, theme};
use serde_json::{Value, json};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

/// Своё окно — свой номер горячей клавиши (номера у разных окон не пересекаются).
const HK_LAUNCHER: i32 = 1;
/// Главному окну: выбрали действие острова (`App::on_bar`).
pub const WM_BAR: u32 = WM_APP + 0x46;
/// Фоновый поток: каталог приложений обновился.
const WM_CATALOG: u32 = WM_APP + 20;
/// Готов значок программы или файла.
const WM_ICON: u32 = WM_APP + 21;
/// Нашлись файлы.
const WM_FILES: u32 = WM_APP + 22;
/// Следующий кадр появления.
const WM_FRAME: u32 = WM_APP + 23;
const WM_INPUTLANGCHANGEREQUEST: u32 = 0x0050;
const TIMER_CARET: usize = 1;
const TIMER_FOCUS: usize = 2;

// размеры в DIP; вокруг карточки — место под тень
const M: f32 = 18.0;
const W: f32 = 560.0;
const FIELD_H: f32 = 48.0;
const ROW_H: f32 = 42.0;
/// строка с ответом выше обычной на столько
const ANSWER: f32 = 26.0;
const WM_RATES: u32 = WM_APP + 29;
const FOOT_H: f32 = 31.0;
const LIST_PAD: f32 = 6.0;
const ICON_X: f32 = 14.0;
const CHIP: f32 = 30.0;
const TEXT_X: f32 = ICON_X + CHIP + 10.0;
const RADIUS: f32 = 18.0;
const APPEAR: f32 = 0.13;
/// Первая строка списка от верха окна.
const TOP: f32 = M + FIELD_H + 1.0 + LIST_PAD;

const MAX_ROWS: usize = 7;
const MAX_FILES: usize = 5;

const SEARCH: &str = "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M15.5 15.5L20 20";
const FILE: &str = "M6.5 3.5h7l4 4v12a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1v-15a1 1 0 0 1 1-1zM13.5 3.5v4h4";
const LAYERS: &str = "M12 4l8.5 4.5L12 13 3.5 8.5zM3.5 12.5L12 17l8.5-4.5M3.5 16.5L12 21l8.5-4.5";
const CHECK: &str = "M4.5 12.5l5 5L19.5 7";

/// Что делает строка.
#[derive(Clone, PartialEq, Debug)]
enum Run {
    App(String),
    File(String),
    /// инструмент острова: номер из `App::tool`
    Tool(u8),
    Tab(usize),
    Settings,
    /// выражение и ответ
    Calc(String, String),
    Web(String),
}

/// Как запустить: обычно, от администратора, показать в папке.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Open,
    Admin,
    Reveal,
}

#[derive(Clone, Debug)]
struct Item {
    key: String,
    title: String,
    sub: String,
    icon: &'static str,
    run: Run,
    score: i32,
    /// совпавшие буквы названия (UTF-16)
    hl: Vec<(u32, u32)>,
    /// чем дополнит Tab
    full: Option<String>,
}

impl Item {
    /// Настоящий файл на диске: можно показать в папке.
    fn path(&self) -> Option<&str> {
        match &self.run {
            Run::File(p) => Some(p),
            Run::App(p) if !p.starts_with(appcatalog::APPS_PREFIX) && !p.contains("://") => Some(p),
            _ => None,
        }
    }

    fn admin(&self) -> bool {
        matches!(self.run, Run::App(_)) && self.path().is_some()
    }

    /// Откуда брать картинку.
    fn picture(&self) -> Option<&str> {
        match &self.run {
            Run::App(p) | Run::File(p) => Some(p),
            _ => None,
        }
    }

    fn foot(&self) -> String {
        match self.run {
            Run::Web(_) => return "Enter — искать в интернете  ·  Esc".into(),
            Run::Calc(..) => return "Enter — скопировать  ·  Esc".into(),
            _ => {}
        }
        let mut s = String::from("Enter — открыть");
        for (on, t) in [
            (self.admin(), "Ctrl+Enter — от администратора"),
            (self.path().is_some(), "Shift+Enter — в папке"),
            (self.full.is_some(), "Tab — дополнить"),
        ] {
            if on {
                s = s + "  ·  " + t;
            }
        }
        s + "  ·  Esc"
    }
}

struct Act {
    title: String,
    sub: &'static str,
    keys: String,
    icon: &'static str,
    run: Run,
}

fn acts() -> &'static [Act] {
    static ACTS: OnceLock<Vec<Act>> = OnceLock::new();
    ACTS.get_or_init(|| {
        let tools = [
            ("Снимок области", "Выделить область экрана", "скриншот снимок область screenshot region"),
            ("Снимок всего экрана", "Снимок экрана целиком", "скриншот снимок весь экран full screen"),
            ("Текст с экрана", "Распознать текст в области", "текст экран распознать ocr"),
            ("QR-код", "Считать QR-код с экрана", "qr код куар"),
            ("Пипетка", "Выбрать цвет с экрана", "пипетка цвет color picker"),
            ("Переводчик", "Перевести текст прямо на экране", "переводчик перевод перевести экран translate"),
            ("Запись экрана", "Записать видео области", "запись экрана видео record"),
        ];
        let mut v: Vec<Act> = tools
            .into_iter()
            .enumerate()
            .map(|(i, (title, sub, keys))| Act {
                title: title.into(),
                sub,
                keys: keys.into(),
                icon: home::tool_icon(i),
                run: Run::Tool(i as u8),
            })
            .collect();
        v.extend(panel::TABS.iter().enumerate().skip(1).map(|(i, t)| Act {
            title: format!("Открыть: {}", t.title),
            sub: "Вкладка острова",
            keys: format!("{} вкладка {} open tab", t.title, t.id),
            icon: t.icon,
            run: Run::Tab(i),
        }));
        v.push(Act {
            title: "Настройки".into(),
            sub: "Окно настроек Isle",
            keys: "настройки параметры settings".into(),
            icon: panel::GEAR,
            run: Run::Settings,
        });
        v
    })
}

/// Найденное для запроса: (запрос, файлы).
type Found = (String, Vec<Hit>);
static FOUND: Mutex<Option<Found>> = Mutex::new(None);
/// Готовые значки: None — не достался, рисуем векторный.
static ICONS: Mutex<Vec<(String, Option<Arc<Cover>>)>> = Mutex::new(Vec::new());
/// Действия для главного окна.
static JOBS: Mutex<Vec<Run>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Res {
    gfx: Gfx,
    kit: Kit,
    edit: Edit,
    title: IDWriteTextFormat,
    answer: IDWriteTextFormat,
    small: IDWriteTextFormat,
    glyphs: RefCell<HashMap<&'static str, ID2D1PathGeometry>>,
    pics: HashMap<String, Option<ID2D1Bitmap1>>,
}

struct Launcher {
    hwnd: HWND,
    main: HWND,
    res: Option<Res>,
    visible: bool,
    /// запрос, для которого собран список
    q: String,
    items: Vec<Item>,
    sel: usize,
    /// строку выбрали стрелками или мышью: подоспеют файлы — выбор останется на ней
    touched: bool,
    /// высота за одно открытие только растёт: при вводе и стирании окно не прыгает
    peak: usize,
    files: Option<Found>,
    asked: String,
    retried: bool,
    /// когда открыли: карточка проявляется и опускается
    since: Instant,
    framing: Cell<bool>,
    /// где был курсор: строки, выехавшие под неподвижную мышь, она не выбирает
    mouse: POINT,
    dpi: u32,
    stats: HashMap<String, (i32, i64)>,
    icons: Option<mpsc::Sender<String>>,
    /// Alt+Пробел сейчас наш
    alt_space: bool,
}

thread_local! {
    static STATE: RefCell<Option<Launcher>> = const { RefCell::new(None) };
}

/// Создать скрытое окно и зарегистрировать Alt+Пробел (если не выключено настройкой `CommandBarHotkey`).
pub fn start(settings: &crate::settings::Settings, main: HWND) {
    let hwnd = match unsafe { create() } {
        Ok(h) => h,
        Err(e) => {
            crate::journal::error("launcher", &format!("окно: {}", e.code()));
            return;
        }
    };
    let mut l = Launcher::new(hwnd, main, parse_stats(settings.rest.get("LaunchStats")));
    l.icons = icon_thread(hwnd);
    STATE.with(|s| *s.borrow_mut() = Some(l));
    apply(settings);
    // каталог и индекс собираем заранее, чтобы первое открытие было мгновенным
    appcatalog::ensure(hwnd, WM_CATALOG);
    fileindex::start();
}

/// Alt+Пробел по настройке `CommandBarHotkey`.
pub fn apply(settings: &crate::settings::Settings) {
    let on = settings.rest.get("CommandBarHotkey").and_then(Value::as_bool).unwrap_or(true);
    with(|l| {
        if l.alt_space == on {
            return;
        }
        l.alt_space = on;
        if on {
            crate::hotkeys::register(l.hwnd, HK_LAUNCHER, "запускалка", "Alt+Space");
        } else {
            crate::journal::info("launcher", "Alt+Пробел выключен в настройках");
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(Some(l.hwnd), HK_LAUNCHER);
            }
        }
    });
}

/// Значки достаёт отдельный поток: первое извлечение бывает долгим и не должно тормозить ввод.
fn icon_thread(hwnd: HWND) -> Option<mpsc::Sender<String>> {
    let (tx, rx) = mpsc::channel::<String>();
    let hwnd = hwnd.0 as isize;
    let run = move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        while let Ok(path) = rx.recv() {
            let pic = crate::shelf::shell_icon(&path).ok().map(Arc::new);
            lock(&ICONS).push((path, pic));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_ICON, WPARAM(0), LPARAM(0));
            }
        }
    };
    std::thread::Builder::new().name("isle-icons".into()).spawn(run).ok().map(|_| tx)
}

fn parse_stats(v: Option<&Value>) -> HashMap<String, (i32, i64)> {
    let mut m = HashMap::new();
    if let Some(Value::Object(o)) = v {
        for (k, s) in o {
            let n = s.get("N").and_then(Value::as_i64).unwrap_or(0) as i32;
            let last = s.get("Last").and_then(Value::as_i64).unwrap_or(0);
            m.insert(k.clone(), (n, last));
        }
    }
    m
}

unsafe fn create() -> Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IsleRustLauncher");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Isle — запуск"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
}

/// Сочетание «Командная строка» (`HotkeyCommand`): открыть или закрыть.
pub fn toggle() {
    with(|l| l.toggle());
}

/// Открыть запускалку кнопкой «Команда». Состояние создаётся при старте, даже если Alt+Пробел выключен.
pub fn show() {
    with(|l| {
        if !l.visible {
            l.open()
        }
    });
}

/// Сделать что-то с состоянием; при повторном входе (SetForegroundWindow, меню шлют сообщения сами) — пропуск.
fn with<R>(f: impl FnOnce(&mut Launcher) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let done = match msg {
        WM_HOTKEY if wp.0 as i32 == HK_LAUNCHER => with(|l| l.toggle()).is_some(),
        WM_CATALOG => with(|l| l.refresh()).is_some(),
        WM_ICON => with(|l| l.render()).is_some(),
        WM_FILES => with(|l| l.on_files()).is_some(),
        WM_RATES => with(|l| l.refresh()).is_some(),
        WM_FRAME => with(|l| {
            l.framing.set(false);
            l.render();
        })
        .is_some(),
        WM_CHAR => with(|l| l.on_char(wp.0 as u32)).is_some(),
        WM_KEYDOWN => with(|l| l.on_key(wp.0 as u16)).unwrap_or(false),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => with(|l| l.on_mouse(msg, lp)).is_some(),
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => with(|l| l.hide()).is_some(),
        // Alt+F4 только прячет окно
        WM_CLOSE => with(|l| l.hide()).is_some(),
        WM_TIMER => with(|l| l.on_timer(wp.0)).is_some(),
        WM_DPICHANGED => with(|l| {
            if l.visible {
                l.place();
                l.render();
            }
        })
        .is_some(),
        _ => false,
    };
    if done { LRESULT(0) } else { unsafe { DefWindowProcW(hwnd, msg, wp, lp) } }
}

impl Launcher {
    fn new(hwnd: HWND, main: HWND, stats: HashMap<String, (i32, i64)>) -> Self {
        Self {
            hwnd,
            main,
            res: None,
            visible: false,
            q: String::new(),
            items: Vec::new(),
            sel: 0,
            touched: false,
            peak: 0,
            files: None,
            asked: String::new(),
            retried: false,
            since: Instant::now(),
            framing: Cell::new(false),
            mouse: POINT::default(),
            dpi: 96,
            stats,
            icons: None,
            alt_space: false,
        }
    }

    fn toggle(&mut self) {
        if self.visible { self.hide() } else { self.open() }
    }

    fn open(&mut self) {
        unsafe {
            // раскладка окна, из которого вызвали: в поле печатается на том же языке
            let fg = GetForegroundWindow();
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(fg, Some(&mut pid));
            let hkl = (!fg.is_invalid() && pid != GetCurrentProcessId()).then(|| GetKeyboardLayout(tid));

            if let Some(r) = &mut self.res {
                r.edit.wipe();
            }
            (self.sel, self.peak, self.touched, self.retried) = (0, 0, false, false);
            (self.files, self.asked) = (None, String::new());
            let _ = GetCursorPos(&mut self.mouse);
            appcatalog::ensure(self.hwnd, WM_CATALOG);
            self.rebuild(String::new(), false);
            self.visible = true;
            self.since = Instant::now();
            self.place();
            if let Some(r) = &mut self.res {
                r.edit.focus(true);
            }
            self.render();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            self.force_foreground();
            let _ = SetFocus(Some(self.hwnd));
            if let Some(hkl) = hkl {
                let _ = PostMessageW(Some(self.hwnd), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl.0 as isize));
            }
            SetTimer(Some(self.hwnd), TIMER_CARET, 100, None);
            // Windows иногда не отдаёт фокус с первого раза — одна повторная попытка
            SetTimer(Some(self.hwnd), TIMER_FOCUS, 120, None);
        }
        crate::journal::debug("launcher", "открыта");
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        fileindex::cancel();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Вывести окно на передний план. После горячей клавиши Windows обычно разрешает; если нет —
    /// на миг привязываем ввод к потоку активного окна.
    fn force_foreground(&self) {
        unsafe {
            if SetForegroundWindow(self.hwnd).as_bool() {
                return;
            }
            let fg = GetForegroundWindow();
            let other = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let attached = other != 0 && other != me && AttachThreadInput(me, other, true).as_bool();
            let _ = BringWindowToTop(self.hwnd);
            let _ = SetForegroundWindow(self.hwnd);
            if attached {
                let _ = AttachThreadInput(me, other, false);
            }
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_CARET if self.res.as_ref().is_some_and(|r| r.edit.tick()) => self.render(),
            TIMER_FOCUS => unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FOCUS);
                if self.visible && !self.retried && GetForegroundWindow() != self.hwnd {
                    self.retried = true;
                    self.force_foreground();
                    let _ = SetFocus(Some(self.hwnd));
                }
            },
            _ => {}
        }
    }

    // ---------- выдача ----------

    /// Подоспели программы или файлы: запрос тот же.
    fn refresh(&mut self) {
        if self.visible {
            self.rebuild(self.q.clone(), true);
            self.place();
            self.render();
        }
    }

    fn on_files(&mut self) {
        let found = lock(&FOUND).take();
        if let Some(f) = found
            && f.0 == self.asked
        {
            self.files = Some(f);
            self.refresh();
        }
    }

    fn ask_files(&mut self, q: &str) {
        if self.asked == q {
            return;
        }
        self.asked = q.to_string();
        if q.chars().count() < 2 {
            fileindex::cancel();
            self.files = None;
            return;
        }
        let (q, hwnd) = (q.to_string(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let other = appcatalog::other_layout(&q);
            if let Some(hits) = fileindex::search(&q, other.as_deref(), MAX_FILES) {
                *lock(&FOUND) = Some((q, hits));
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_FILES, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    /// Пересобрать выдачу. `keep` — запрос тот же, выбранная человеком строка остаётся выбранной.
    fn rebuild(&mut self, q: String, keep: bool) {
        let chosen = self.items.get(self.sel).filter(|_| keep && self.touched).map(|i| i.key.clone());
        self.ask_files(&q);
        let hwnd = self.hwnd.0 as isize;
        crate::convert::prepare(&q, move || unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_RATES, WPARAM(0), LPARAM(0));
        });
        let ql = appcatalog::norm(&q);
        let other = appcatalog::other_layout(&q);
        // пока ищутся новые файлы, показываем прежние, если подходят: список не схлопывается на каждой букве
        let files: Vec<Hit> = match &self.files {
            Some((fq, v)) => {
                let fits = |f: &&Hit| {
                    let n = appcatalog::norm(&f.name);
                    *fq == q || n.contains(&ql) || other.as_ref().is_some_and(|o| n.contains(o))
                };
                v.iter().filter(fits).cloned().collect()
            }
            None => Vec::new(),
        };
        let apps = appcatalog::apps().unwrap_or_default();
        self.items = compose(&q, &ql, other.as_deref(), &apps, &self.stats, &files, chosen.as_deref());
        self.q = q;
        self.sel = match chosen.and_then(|c| self.items.iter().position(|i| i.key == c)) {
            Some(i) => i,
            None if keep => self.sel.min(self.items.len().saturating_sub(1)),
            None => 0,
        };
        self.peak = self.peak.max(self.items.len());
        self.ask_icons();
    }

    fn ask_icons(&mut self) {
        let (Some(r), Some(tx)) = (&mut self.res, &self.icons) else { return };
        if r.pics.len() > 300 {
            r.pics.clear();
        }
        for p in self.items.iter().filter_map(Item::picture) {
            if !r.pics.contains_key(p) {
                r.pics.insert(p.to_string(), None);
                let _ = tx.send(p.to_string());
            }
        }
    }

    // ---------- ввод ----------

    fn edited(&mut self) {
        let Some(r) = &self.res else { return };
        let q = r.edit.text().trim().to_string();
        // добавили пробел — искать заново нечего
        if q != self.q {
            self.touched = false;
            self.rebuild(q, false);
            self.place();
        }
        self.render();
    }

    fn on_char(&mut self, c: u32) {
        if let (Some(c), Some(r)) = (char::from_u32(c), &mut self.res)
            && !c.is_control()
        {
            r.edit.char(c);
            self.edited();
        }
    }

    /// true — клавиша обработана.
    fn on_key(&mut self, vk: u16) -> bool {
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
        let n = self.items.len();
        let Some(r) = &mut self.res else { return false };
        let ends = ctrl || r.edit.text().is_empty();
        let to = match VIRTUAL_KEY(vk) {
            VK_ESCAPE => {
                // первый Esc чистит поле, второй закрывает
                if r.edit.text().is_empty() {
                    self.hide();
                } else {
                    r.edit.set_text("");
                    self.edited();
                }
                return true;
            }
            VK_TAB => {
                if let Some(full) = self.items.get(self.sel).and_then(|i| i.full.clone()) {
                    r.edit.set_text(&full);
                    r.edit.key(VK_END.0, false, false, self.hwnd);
                    self.edited();
                }
                return true;
            }
            VK_RETURN => {
                let i = self.sel;
                match self.items.get(i) {
                    // Ctrl+Shift+Enter — сразу в интернет, даже если выше есть программа с таким именем
                    Some(_) if ctrl && shift && !self.q.is_empty() => self.run(n - 1, How::Open),
                    Some(it) if ctrl && it.admin() => self.run(i, How::Admin),
                    Some(it) if shift && it.path().is_some() => self.run(i, How::Reveal),
                    Some(_) => self.run(i, How::Open),
                    None => {}
                }
                return true;
            }
            VK_DOWN if n > 0 => (self.sel + 1) % n,
            VK_UP if n > 0 => (self.sel + n - 1) % n,
            VK_NEXT if n > 0 => (self.sel + 4).min(n - 1),
            VK_PRIOR if n > 0 => self.sel.saturating_sub(4),
            VK_HOME if n > 0 && ends => 0,
            VK_END if n > 0 && ends => n - 1,
            _ => {
                let took = r.edit.key(vk, ctrl, shift, self.hwnd);
                if took {
                    self.edited();
                }
                return took;
            }
        };
        (self.sel, self.touched) = (to, true);
        self.render();
        true
    }

    fn on_mouse(&mut self, msg: u32, lp: LPARAM) {
        let k = self.dpi as f32 / 96.0;
        let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32 / k, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / k);
        let Some(r) = &mut self.res else { return };
        let (ex, ey) = (x - M - TEXT_X, y - M);
        let field = (M..M + FIELD_H).contains(&y);
        if msg == WM_LBUTTONUP && r.edit.dragging() {
            r.edit.up();
            unsafe {
                let _ = ReleaseCapture();
            }
            return;
        }
        match msg {
            WM_LBUTTONDOWN if field => {
                r.edit.down(ex, ey, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                unsafe { SetCapture(self.hwnd) };
                return self.render();
            }
            WM_RBUTTONUP if field => {
                crate::menu::later(|| {
                    with(|l| {
                        if let Some(r) = &mut l.res {
                            r.edit.menu(l.hwnd);
                            l.edited();
                        }
                    });
                });
                return;
            }
            WM_MOUSEMOVE if r.edit.dragging() => {
                if r.edit.drag(ex, ey) {
                    self.render();
                }
                return;
            }
            WM_MOUSEMOVE => {
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                }
                if (p.x, p.y) == (self.mouse.x, self.mouse.y) {
                    return;
                }
                self.mouse = p;
            }
            _ => {}
        }
        // первая строка с ответом выше остальных
        let more = answer_h(&self.items);
        let y = if y < TOP + ROW_H + more { y.min(TOP + ROW_H - 0.1) } else { y - more };
        let i = ((y - TOP) / ROW_H).floor();
        if !(M..M + W).contains(&x) || i < 0.0 || i as usize >= self.items.len() {
            return;
        }
        let i = i as usize;
        match msg {
            WM_LBUTTONUP => return self.run(i, How::Open),
            WM_MOUSEMOVE if self.sel == i => return,
            _ => {}
        }
        (self.sel, self.touched) = (i, true);
        self.render();
        if msg == WM_RBUTTONUP {
            let key = self.items[i].key.clone();
            crate::menu::later(move || {
                with(|l| l.item_menu(i, &key));
            });
        }
    }

    /// Меню строки. Пока оно открыто, список мог смениться — тогда ничего не делаем.
    fn item_menu(&mut self, i: usize, key: &str) {
        if let Some(it) = self.items.get(i).filter(|it| it.key == key) {
            let mut menu = vec![(1, "Открыть".to_string(), MENU_ITEM_FLAGS(0))];
            if it.admin() {
                menu.push((2, "Запустить от администратора".into(), MENU_ITEM_FLAGS(0)));
            }
            if it.path().is_some() {
                menu.push((3, "Показать в папке".into(), MENU_ITEM_FLAGS(0)));
            }
            match crate::menu::popup(self.hwnd, &menu) {
                1 => self.run(i, How::Open),
                2 => self.run(i, How::Admin),
                3 => self.run(i, How::Reveal),
                _ => {}
            }
        }
    }

    /// Выполнить выбранное и запомнить запуск программы или действия.
    fn run(&mut self, i: usize, how: How) {
        let Some(it) = self.items.get(i).cloned() else { return };
        self.hide();
        if it.key.starts_with("app:") || it.key.starts_with("act:") {
            let st = self.stats.entry(it.key.clone()).or_insert((0, 0));
            *st = (st.0 + 1, appcatalog::now_ticks());
            save_stat(&it.key, *st);
        }
        crate::journal::debug("launcher", if it.key.starts_with("act:") { "действие" } else { "запуск" });
        match (it.path(), how) {
            (Some(p), How::Reveal) => return crate::shell_open("explorer.exe", Some(&format!("/select,\"{p}\""))),
            (Some(p), How::Admin) => return run_admin(p),
            _ => {}
        }
        match it.run {
            Run::App(p) => appcatalog::launch(&p),
            Run::File(p) => crate::shell_open(&p, None),
            Run::Web(q) => crate::shell_open(&format!("https://www.google.com/search?q={}", texttools::url_encode(&q)), None),
            job => {
                lock(&JOBS).push(job);
                unsafe {
                    let _ = PostMessageW(Some(self.main), WM_BAR, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    // ---------- окно ----------

    /// Высота окна в DIP.
    fn height(&self) -> f32 {
        let list = if self.peak == 0 {
            0.0
        } else {
            1.0 + LIST_PAD + ROW_H * self.peak as f32 + answer_h(&self.items) + FOOT_H
        };
        FIELD_H + list + M * 2.0
    }

    /// По центру рабочей области монитора с курсором, под чёлкой; размер — под строки.
    fn place(&mut self) {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // пока открыта — остаётся на своём мониторе
            let mon = if IsWindowVisible(self.hwnd).as_bool() {
                MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY)
            };
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.dpi = dx.max(96);
            let k = self.dpi as f32 / 96.0;
            let (pw, ph) = (((W + M * 2.0) * k).round() as i32, (self.height() * k).round() as i32);
            let wa = mi.rcWork;
            let x = wa.left + (wa.right - wa.left - pw) / 2;
            let y = wa.top + (40.0 * k).round() as i32;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, pw, ph, SWP_NOACTIVATE);
            match &mut self.res {
                Some(r) => {
                    if (r.gfx.width, r.gfx.height) != (pw as u32, ph as u32)
                        && let Err(e) = r.gfx.resize(pw as u32, ph as u32, self.dpi as f32)
                    {
                        crate::journal::warn("launcher", &format!("размер: {}", e.code()));
                    }
                }
                None => match Res::new(self.hwnd, pw as u32, ph as u32, self.dpi as f32, mon) {
                    Ok(r) => {
                        self.res = Some(r);
                        self.ask_icons();
                    }
                    Err(e) => crate::journal::error("launcher", &format!("графика: {}", e.code())),
                },
            }
        }
    }

    fn render(&mut self) {
        if !self.visible {
            return;
        }
        let t = (self.since.elapsed().as_secs_f32() / APPEAR).min(1.0);
        let Some(r) = &mut self.res else { return };
        r.take_icons();
        if let Err(e) = self.draw(motion::out(t)).and_then(|_| self.res.as_ref().map_or(Ok(()), |r| r.gfx.present())) {
            crate::journal::warn("launcher", &format!("кадр: {}", e.code()));
        }
        // проявляется — просим следующий кадр; частоту держит вывод на экран
        if t < 1.0 && !self.framing.replace(true) {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// `a` — насколько карточка проявилась.
    fn draw(&self, a: f32) -> Result<()> {
        let Some(r) = &self.res else { return Ok(()) };
        let (g, k) = (&r.gfx, &r.kit);
        let h = self.height() - M * 2.0;
        let (x, y) = (M, M - 8.0 * (1.0 - a));
        unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
            // мягкая тень: слои, каждый чуть шире
            for i in 1..=14 {
                let d = i as f32;
                k.fill_round(g, x - d, y - d + 4.0, W + d * 2.0, h + d * 2.0 - 1.0, RADIUS + d, theme::BG, 0.045 * a);
            }
            k.fill_round(g, x, y, W, h, RADIUS, theme::CARD, a);
            k.stroke_round(g, x + 0.5, y + 0.5, W - 1.0, h - 1.0, RADIUS, theme::CARD_BORDER, a);
        }
        r.glyph(SEARCH, x + ICON_X + 6.0, y + 15.0, 18.0, theme::MUTED, a);
        r.edit.draw_bare(g, k, x + TEXT_X, y, a);
        if !self.items.is_empty() {
            k.fill_round(g, x, y + FIELD_H, W, 1.0, 0.0, theme::CARD_BORDER, a);
            let top = y + TOP - M;
            for (i, it) in self.items.iter().enumerate() {
                if matches!(it.run, Run::Calc(..)) {
                    r.answer(it, x, top, i == self.sel, a);
                    continue;
                }
                r.row(it, x, top + answer_h(&self.items) + i as f32 * ROW_H, i == self.sel, a)?;
            }
            if let Some(it) = self.items.get(self.sel) {
                let fy = y + h - FOOT_H;
                k.text(
                    g,
                    &it.foot(),
                    &r.small,
                    gfx::rect(x + 16.0, fy, x + W - 16.0, fy + FOOT_H - 3.0),
                    theme::MUTED,
                    a,
                );
            }
        }
        unsafe { g.ctx.EndDraw(None, None) }
    }
}

impl Res {
    fn new(hwnd: HWND, w: u32, h: u32, dpi: f32, mon: HMONITOR) -> Result<Self> {
        let mut gfx = Gfx::new(hwnd, w, h, dpi)?;
        gfx.white = crate::hdr::sdr_white(mon);
        let kit = Kit::new(&gfx)?;
        let hint = "Найти программу, файл или действие…";
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        Ok(Self {
            edit: Edit::new(&gfx, false, 16.0, W - TEXT_X - 16.0, FIELD_H, (0.0, 13.0), hint)?,
            title: ui::one_line(&gfx, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            answer: ui::one_line(&gfx, 25.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
            small: ui::one_line(&gfx, 11.0, DWRITE_FONT_WEIGHT_NORMAL, lead)?,
            glyphs: RefCell::default(),
            pics: HashMap::new(),
            gfx,
            kit,
        })
    }

    fn take_icons(&mut self) {
        for (path, pic) in lock(&ICONS).drain(..) {
            let b = pic.and_then(|c| home::cover_bitmap(&self.gfx, &c).ok());
            self.pics.insert(path, b);
        }
    }

    fn glyph(&self, d: &'static str, x: f32, y: f32, size: f32, c: theme::Rgba, a: f32) {
        let mut m = self.glyphs.borrow_mut();
        if !m.contains_key(d)
            && let Ok(i) = ui::geo(&self.gfx, d)
        {
            m.insert(d, i);
        }
        if let Some(i) = m.get(d) {
            self.kit.icon(&self.gfx, i, x, y, size, 2.0, c, a);
        }
    }

    /// Ответ на пример или перевод единиц: крупно.
    fn answer(&self, it: &Item, x: f32, y: f32, sel: bool, a: f32) {
        let (g, k, h) = (&self.gfx, &self.kit, ROW_H + ANSWER);
        if sel {
            k.fill_round(g, x + LIST_PAD, y, W - LIST_PAD * 2.0, h, 12.0, theme::SEL_BG, a);
        }
        let (cx, cy) = (x + ICON_X, y + (h - CHIP) / 2.0);
        k.fill_round(g, cx, cy, CHIP, CHIP, 9.0, theme::accent(), a);
        self.glyph(it.icon, cx + 7.5, cy + 7.5, 15.0, theme::BG, a);
        let (l, r) = (x + TEXT_X, x + W - 16.0);
        k.text(g, &it.sub, &self.small, gfx::rect(l, y + 9.0, r, y + 25.0), theme::MUTED, a);
        k.text(g, &it.title, &self.answer, gfx::rect(l, y + 24.0, r, y + 60.0), theme::FG, a);
    }

    fn row(&self, it: &Item, x: f32, y: f32, sel: bool, a: f32) -> Result<()> {
        let (g, k) = (&self.gfx, &self.kit);
        if sel {
            k.fill_round(g, x + LIST_PAD, y, W - LIST_PAD * 2.0, ROW_H, 10.0, theme::SEL_BG, a);
        }
        let (cx, cy) = (x + ICON_X, y + (ROW_H - CHIP) / 2.0);
        k.fill_round(g, cx, cy, CHIP, CHIP, 9.0, theme::PLATE, a);
        match it.picture().and_then(|p| self.pics.get(p)) {
            Some(Some(b)) => unsafe {
                let r = gfx::rect(cx + 5.0, cy + 5.0, cx + CHIP - 5.0, cy + CHIP - 5.0);
                let how = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
                g.ctx.DrawBitmap(b, Some(&r), a, how, None, None);
            },
            _ => self.glyph(it.icon, cx + 7.5, cy + 7.5, 15.0, theme::FG, a),
        }
        let (l, right) = (x + TEXT_X, x + W - 16.0);
        unsafe {
            let text: Vec<u16> = it.title.encode_utf16().collect();
            let t = g.dwrite.CreateTextLayout(&text, &self.title, right - l, 19.0)?;
            for &(from, length) in &it.hl {
                t.SetFontWeight(DWRITE_FONT_WEIGHT_BLACK, DWRITE_TEXT_RANGE { startPosition: from, length })?;
            }
            // совпавшие буквы яркие, остальное чуть приглушено
            let rest = if it.hl.is_empty() { theme::FG } else { theme::CHIP_FG };
            let hot = g.ctx.CreateSolidColorBrush(&g.srgb(1.0, 1.0, 1.0, a), None)?;
            for &(from, length) in &it.hl {
                t.SetDrawingEffect(&hot, DWRITE_TEXT_RANGE { startPosition: from, length })?;
            }
            g.ctx.DrawTextLayout(
                gfx::pt(l, y + 4.5),
                &t,
                k.color(g, rest, a),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        k.text(g, &it.sub, &self.small, gfx::rect(l, y + 22.0, right, y + 38.0), theme::MUTED, a);
        Ok(())
    }
}

/// Запуск от имени администратора. Отказ в окне Windows — не ошибка.
fn run_admin(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("runas"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

impl App {
    /// Действие острова, выбранное в командной строке.
    pub fn on_bar(&mut self) {
        for job in std::mem::take(&mut *lock(&JOBS)) {
            match job {
                Run::Tool(i) => self.tool(i),
                Run::Tab(i) => self.show_tab(i),
                Run::Settings => crate::settings_window::open(self.hwnd),
                Run::Calc(expr, r) => {
                    let ok = crate::clip::copy_text(self.hwnd, &r);
                    let sub = if ok {
                        "Результат скопирован"
                    } else {
                        "Буфер обмена занят"
                    };
                    self.said(&format!("{expr} = {r}"), sub, CHECK, ok);
                }
                _ => {}
            }
        }
    }
}

// ---------- что показать ----------

/// Прибавка высоты, когда первой стоит строка с ответом.
fn answer_h(items: &[Item]) -> f32 {
    if items.first().is_some_and(|i| matches!(i.run, Run::Calc(..))) {
        ANSWER
    } else {
        0.0
    }
}

const SWAP: &str = "M4 8h15M15.5 4.5L19 8l-3.5 3.5M20 16H5M8.5 12.5L5 16l3.5 3.5";

fn compose(q: &str, ql: &str, other: Option<&str>, apps: &[Entry], stats: &HashMap<String, (i32, i64)>, files: &[Hit], chosen: Option<&str>) -> Vec<Item> {
    let any = !ql.is_empty();
    let now = appcatalog::now_ticks();
    // последняя строка — «Искать в интернете»; с файлами строк чуть больше
    let room = MAX_ROWS - usize::from(any) + if files.is_empty() { 0 } else { 2 };
    let stat = |key: &str| stats.get(key).copied();
    let act = |a: &Act, score| Item {
        key: format!("act:{}", a.title),
        title: a.title.clone(),
        sub: a.sub.into(),
        icon: a.icon,
        run: a.run.clone(),
        score,
        hl: ranges(&a.title, ql, other),
        full: None,
    };
    let app = |e: &Entry, score| Item {
        key: format!("app:{}", e.path),
        title: e.name.clone(),
        sub: "Приложение".into(),
        icon: LAYERS,
        run: Run::App(e.path.clone()),
        score,
        hl: ranges(&e.name, ql, other),
        full: Some(e.name.clone()),
    };
    let mut out = Vec::new();
    if any && let Some(r) = calc(q) {
        out.push(Item {
            key: "calc".into(),
            title: format!("= {r}"),
            sub: q.into(),
            icon: CHECK,
            run: Run::Calc(q.to_string(), r),
            score: 0,
            hl: Vec::new(),
            full: None,
        });
    }
    if any
        && out.is_empty()
        && let Some(r) = crate::convert::answer(q)
    {
        out.push(Item {
            key: "calc".into(),
            title: r.to,
            sub: if r.money {
                format!("{} · курс exchangerate-api.com", r.from)
            } else {
                r.from
            },
            icon: SWAP,
            run: Run::Calc(q.to_string(), r.copy),
            score: 0,
            hl: Vec::new(),
            full: None,
        });
    }
    let mut found: Vec<Item> = Vec::new();
    if any {
        let more = |key: &str| stat(key).map_or(0, |(n, last)| appcatalog::boost(n, last, now));
        for a in acts() {
            let name = appcatalog::score(&[appcatalog::norm(&a.title)], ql, other);
            let s = name.max(appcatalog::score(&[appcatalog::norm(&a.keys)], ql, other) / 2);
            if s > 0 {
                found.push(act(a, s + more(&format!("act:{}", a.title))));
            }
        }
        for e in apps {
            let s = appcatalog::score(&e.names, ql, other);
            if s > 0 {
                // при равной оценке приложение выше действия
                found.push(app(e, s + 1 + more(&format!("app:{}", e.path))));
            }
        }
        found.sort_by_key(|i| (std::cmp::Reverse(i.score), i.title.chars().count()));
    } else {
        // пустой ввод: недавние и частые программы и действия, затем остальные действия
        let rank = |key: &str| stat(key).map(|(n, last)| appcatalog::frecency(n, last, now));
        found.extend(apps.iter().filter_map(|e| rank(&format!("app:{}", e.path)).map(|r| app(e, r))));
        found.extend(acts().iter().map(|a| act(a, rank(&format!("act:{}", a.title)).unwrap_or(0))));
        found.sort_by_key(|i| std::cmp::Reverse(i.score));
    }
    // программы и действия — сверху, но место под файлы оставляем
    let top = room.saturating_sub(files.len().min(MAX_FILES)).max(3).saturating_sub(out.len());
    let mine = chosen.and_then(|c| found.iter().skip(top).find(|i| i.key == c).cloned());
    found.truncate(top);
    if let (Some(m), Some(last)) = (mine, found.last_mut()) {
        *last = m; // файлы заняли место — выбранная строка не должна пропасть из-под рук
    }
    out.append(&mut found);
    for f in files {
        if out.len() >= room {
            break;
        }
        // ярлык уже показан как программа
        if out.iter().any(|i| i.path().is_some_and(|p| p.eq_ignore_ascii_case(&f.path))) {
            continue;
        }
        let place = f.path.rfind('\\').map_or("", |i| &f.path[..i]);
        // одинаковые имена различаем по папке: «dev — Documents»
        let twin = files.iter().filter(|x| x.name.to_lowercase() == f.name.to_lowercase()).count() > 1;
        let title = if twin {
            format!("{} — {}", f.name, place.rsplit('\\').next().unwrap_or(place))
        } else {
            f.name.clone()
        };
        out.push(Item {
            key: format!("file:{}", f.path),
            sub: format!("{}{place}", if f.dir { "Папка · " } else { "" }),
            icon: if f.dir { crate::pill::FOLDER } else { FILE },
            run: Run::File(f.path.clone()),
            score: 0,
            hl: ranges(&title, ql, other),
            full: Some(f.name.clone()),
            title,
        });
    }
    if any {
        // «ghbdtn» ищем в интернете уже как «привет»
        let fixed = appcatalog::slipped(q);
        let q = fixed.as_deref().unwrap_or(q);
        let short: String = q.chars().take(40).collect();
        let dots = if short.len() < q.len() { "…" } else { "" };
        let sub = if out.is_empty() {
            "Ничего не найдено · Enter — искать в интернете"
        } else {
            "Откроется в браузере · Ctrl+Shift+Enter — сразу"
        };
        out.push(Item {
            key: "web".into(),
            title: format!("Искать в интернете: {short}{dots}"),
            sub: sub.into(),
            icon: SEARCH,
            run: Run::Web(q.to_string()),
            score: 0,
            hl: Vec::new(),
            full: None,
        });
    }
    out
}

/// Какие буквы названия совпали: (начало, длина) в UTF-16.
fn ranges(title: &str, q: &str, other: Option<&str>) -> Vec<(u32, u32)> {
    let hay: Vec<char> = appcatalog::norm(title).chars().collect();
    let src: Vec<char> = title.chars().collect();
    if hay.len() != src.len() || q.is_empty() {
        return Vec::new();
    }
    let chars = |s: &str| s.chars().collect::<Vec<_>>();
    // позиции букв → UTF-16
    let at = |i: usize| src[..i].iter().map(|c| c.len_utf16() as u32).sum::<u32>();
    let span = |i: usize, n: usize| (at(i), at(i + n) - at(i));
    for c in [Some(q), other].into_iter().flatten().map(chars) {
        if let Some(i) = hay.windows(c.len().max(1)).position(|w| w == c) {
            return vec![span(i, c.len())];
        }
    }
    let starts: Vec<usize> = (0..hay.len())
        .filter(|&i| hay[i].is_alphanumeric() && (i == 0 || !hay[i - 1].is_alphanumeric()))
        .collect();
    let parts: Vec<Vec<char>> = q.split(' ').filter(|p| !p.is_empty()).map(chars).collect();
    if parts.len() > 1 {
        let found = parts
            .iter()
            .map(|p| starts.iter().find(|&&i| hay[i..].starts_with(p)).map(|&i| span(i, p.len())));
        let mut v: Vec<_> = found.collect::<Option<_>>().unwrap_or_default();
        v.sort_unstable();
        return v;
    }
    let q = chars(q);
    if starts.len() > 1 && q.len() <= starts.len() && q.iter().zip(&starts).all(|(c, &i)| hay[i] == *c) {
        return starts[..q.len()].iter().map(|&i| span(i, 1)).collect();
    }
    Vec::new()
}

/// «2+2*3», «15%*2000», «(1,5+2)^2» — ответ или None, если это не пример.
fn calc(expr: &str) -> Option<String> {
    let s: String = expr
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            '−' => '-',
            ',' => '.',
            c => c,
        })
        .collect();
    if !(3..=120).contains(&s.len()) || !s.contains(|c: char| c.is_ascii_digit()) || !s.contains(|c| "+-*/^%".contains(c)) {
        return None;
    }
    let mut p = Calc {
        s: s.as_bytes(),
        i: 0,
        depth: 0,
    };
    let v = p.sum()?;
    if p.i != s.len() || !v.is_finite() {
        return None;
    }
    let r = format!("{v:.10}");
    let r = r.trim_end_matches('0').trim_end_matches('.');
    Some(if r == "-0" { "0".into() } else { r.replace('.', ",") })
}

struct Calc<'a> {
    s: &'a [u8],
    i: usize,
    depth: u32,
}

impl Calc<'_> {
    fn eat(&mut self, any: &[u8]) -> Option<u8> {
        let c = *self.s.get(self.i).filter(|c| any.contains(c))?;
        self.i += 1;
        Some(c)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut v = self.product()?;
        while let Some(o) = self.eat(b"+-") {
            let r = self.product()?;
            v = if o == b'+' { v + r } else { v - r };
        }
        Some(v)
    }

    fn product(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(o) = self.eat(b"*/") {
            let r = self.power()?;
            v = if o == b'*' {
                v * r
            } else if r == 0.0 {
                return None;
            } else {
                v / r
            };
        }
        Some(v)
    }

    /// Каждый заход вглубь (скобка, степень, минус) проходит здесь — тут и предел.
    fn power(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 40 {
            return None;
        }
        let v = if let Some(o) = self.eat(b"+-") {
            // «-2^2» — это −4: сперва степень
            let v = self.power()?;
            if o == b'-' { -v } else { v }
        } else {
            let mut v = self.atom()?;
            while self.eat(b"%").is_some() {
                v /= 100.0;
            }
            if self.eat(b"^").is_some() { v.powf(self.power()?) } else { v }
        };
        self.depth -= 1;
        Some(v)
    }

    fn atom(&mut self) -> Option<f64> {
        if self.eat(b"(").is_some() {
            let v = self.sum()?;
            return self.eat(b")").map(|_| v);
        }
        let from = self.i;
        while self.eat(b"0123456789.").is_some() {}
        std::str::from_utf8(&self.s[from..self.i]).ok()?.parse().ok()
    }
}

/// Записать счётчик запуска в settings.json (поле `LaunchStats`, формат C#-версии), остальное — как было.
fn save_stat(key: &str, (n, last): (i32, i64)) {
    let mut s = crate::settings::load();
    let stats = s.rest.entry("LaunchStats").or_insert_with(|| json!({}));
    if !stats.is_object() {
        *stats = json!({});
    }
    if let Some(o) = stats.as_object_mut() {
        o.insert(key.to_string(), json!({ "N": n, "Last": last }));
    }
    crate::storage::save("settings.json", &s);
}

/// Снимок для проверки глазами.
#[cfg(test)]
pub fn shoot(dir: &std::path::Path) -> Result<()> {
    let ex = WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = unsafe { CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 0, 0, 100, 100, None, None, None, None)? };
    let mut l = Launcher::new(hwnd, hwnd, HashMap::new());
    let app = |name: &str, path: &str| Entry {
        name: name.into(),
        path: path.into(),
        names: vec![appcatalog::norm(name)],
    };
    let win = std::env::var("SystemRoot").unwrap_or_default();
    let apps = [app("Блокнот", &format!(r"{win}\System32\notepad.exe")), app("Записки", r"C:\нет.exe")];
    let hit = |name: &str, path: &str, dir| Hit::sample(name, path, dir);
    let files = [
        hit("Запись", r"C:\Users\user\Videos\Запись", true),
        hit("Запись звонка.mp3", r"D:\Музыка\Запись звонка.mp3", false),
    ];
    crate::convert::sample();
    for (name, q) in [
        ("bar-empty", ""),
        ("bar-find", "зап"),
        ("bar-calc", "15%*2000"),
        ("bar-units", "5 км в милях"),
        ("bar-money", "100$ в рублях"),
        ("bar-none", "ъъъ"),
    ] {
        let files = if q == "зап" { &files[..] } else { &[] };
        l.items = compose(q, q, None, &apps, &HashMap::new(), files, None);
        l.peak = l.items.len();
        let (w, h) = ((W + M * 2.0) * 1.25, l.height() * 1.25);
        l.res = None; // одно окно — одна картинка
        let mut r = Res::new(hwnd, w as u32, h as u32, 120.0, HMONITOR::default());
        if r.is_err() {
            // окно уже занято прошлой — берём новое
            let hwnd = unsafe { CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 0, 0, 100, 100, None, None, None, None)? };
            r = Res::new(hwnd, w as u32, h as u32, 120.0, HMONITOR::default());
        }
        let mut r = r?;
        r.edit.set_text(q);
        r.edit.focus(true);
        for p in l.items.iter().filter_map(Item::picture) {
            let b = crate::shelf::shell_icon(p).ok().and_then(|c| home::cover_bitmap(&r.gfx, &c).ok());
            r.pics.insert(p.to_string(), b);
        }
        l.res = Some(r);
        if let Some(r) = &l.res {
            crate::snap::picture(&r.gfx, dir, name, |_| l.draw(1.0))?;
        }
    }
    Ok(())
}

/// Для видео: строка открывается, в ней печатают. `shot` получает поверхность и рисование кадра.
#[cfg(test)]
pub fn promo(dpi: f32, mut shot: impl FnMut(&Gfx, &dyn Fn() -> Result<()>) -> Result<()>) -> Result<()> {
    let ex = WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = unsafe { CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 0, 0, 100, 100, None, None, None, None)? };
    let mut l = Launcher::new(hwnd, hwnd, HashMap::new());
    let win = std::env::var("SystemRoot").unwrap_or_default();
    let app = |name: &str, exe: &str| Entry {
        name: name.into(),
        path: format!(r"{win}\{exe}"),
        names: vec![appcatalog::norm(name)],
    };
    let apps = [app("Блокнот", r"System32\notepad.exe"), app("Проводник", "explorer.exe")];
    let files = [
        Hit::sample("Блог о путешествиях.docx", r"D:\Документы\Блог о путешествиях.docx", false),
        Hit::sample("Блюда на праздник", r"D:\Рецепты\Блюда на праздник", true),
    ];
    let s = dpi / 96.0;
    let mut r = Res::new(hwnd, ((W + M * 2.0) * s) as u32, (430.0 * s) as u32, dpi, HMONITOR::default())?;
    r.edit.focus(true);
    for p in apps.iter().map(|a| &a.path) {
        let b = crate::shelf::shell_icon(p).ok().and_then(|c| home::cover_bitmap(&r.gfx, &c).ok());
        r.pics.insert(p.clone(), b);
    }
    l.res = Some(r);
    let mut n = 0;
    let mut play = |l: &mut Launcher, q: &str, frames: usize| -> Result<()> {
        let files = if q.starts_with("бл") { &files[..] } else { &[] };
        l.items = compose(q, q, None, &apps, &HashMap::new(), files, None);
        l.peak = l.items.len();
        if let Some(r) = &mut l.res {
            r.edit.set_text("");
            r.edit.insert(q, false); // курсор — в конце
        }
        for _ in 0..frames {
            n += 1;
            let a = (n as f32 / 12.0).min(1.0);
            if let Some(r) = &l.res {
                shot(&r.gfx, &|| l.draw(1.0 - (1.0 - a).powi(3)))?;
            }
        }
        Ok(())
    };
    play(&mut l, "", 32)?;
    for q in ["б", "бл"] {
        play(&mut l, q, 9)?;
    }
    play(&mut l, "бло", 80)?;
    play(&mut l, "", 12)?;
    for q in ["1", "15", "15%", "15%*", "15%*2", "15%*20", "15%*200"] {
        play(&mut l, q, 6)?;
    }
    play(&mut l, "15%*2000", 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn калькулятор() {
        for (e, r) in [
            ("2+2*3", "8"),
            ("0,1 + 0,2", "0,3"),
            ("15%*2000", "300"),
            ("(1+2)^2", "9"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("10÷4", "2,5"),
        ] {
            assert_eq!(calc(e).as_deref(), Some(r), "{e}");
        }
        for e in ["1/0", "2+", "c++", "2024", "a-1", "1.2.3+1"] {
            assert_eq!(calc(e), None, "{e}");
        }
        assert_eq!(calc(&"(".repeat(100)), None);
        assert_eq!(calc(&format!("{}1", "-".repeat(100))), None);
    }

    #[test]
    fn подсветка_совпадений() {
        assert_eq!(ranges("Блокнот", "лок", None), [(1, 3)]);
        assert_eq!(ranges("Visual Studio Code", "vsc", None), [(0, 1), (7, 1), (14, 1)]);
        assert_eq!(ranges("Visual Studio Code", "code studio", None), [(7, 6), (14, 4)]);
        assert_eq!(ranges("Калькулятор", "rfkm", Some("каль")), [(0, 4)]);
        assert!(ranges("Блокнот", "xyz", None).is_empty() && ranges("Блокнот", "", None).is_empty());
    }

    #[test]
    fn выдача() {
        let files: Vec<Hit> = (0..5).map(|i| Hit::sample("dev", &format!(r"C:\{i}\dev"), true)).collect();
        let v = compose("dev", "dev", None, &[], &HashMap::new(), &files, None);
        assert_eq!(v.len(), 6);
        assert_eq!((v[0].title.as_str(), v[0].sub.as_str()), ("dev — 0", r"Папка · C:\0"));
        assert!(matches!(&v[5].run, Run::Web(q) if q == "dev"));
        // без запроса — действия острова, без интернета
        let v = compose("", "", None, &[], &HashMap::new(), &[], None);
        assert!(v.len() == MAX_ROWS && v.iter().all(|i| i.key.starts_with("act:")));
        // выбранная строка остаётся, даже если файлы заняли место
        let all = compose("открыть", "открыть", None, &[], &HashMap::new(), &[], None);
        let key = all[4].key.clone();
        let v = compose("открыть", "открыть", None, &[], &HashMap::new(), &files, Some(&key));
        assert!(v.iter().any(|i| i.key == key));
    }
}
