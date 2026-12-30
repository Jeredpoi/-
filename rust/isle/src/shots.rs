//! Снимки экрана, как `Tools.RegionShot` / `Tools.Done` C#-версии: PrintScreen перехватывается (если включено
//! `PrintScreenIsle`), открывается слой выделения (`capture.rs`), итог — в буфер обмена и PNG в «Изображения\Isle».
//! В историю буфера снимок забирает слушатель буфера сам — здесь только запись в буфер.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::capture::Mode;
use crate::media::Cover;
use crate::notify::Note;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_LWIN, VK_RWIN, VK_SNAPSHOT};
use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHCreateMemStream, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// Сообщение главному окну: снимок готов (итог в `take`). Оно же потоку перехвата — нажали PrintScreen.
pub const WM_SHOT: u32 = WM_APP + 0x50;

/// Картинка: строки сверху вниз, 4 байта на пиксель (B, G, R, 255).
pub struct Shot {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

impl Shot {
    /// Кусок картинки (координаты уже внутри неё).
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Shot {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let i = ((row * self.w + x) * 4) as usize;
            out.extend_from_slice(&self.bgra[i..i + (w * 4) as usize]);
        }
        Shot { w, h, bgra: out }
    }
}

/// Итог снимка — для плашки в чёлке.
pub struct Outcome {
    pub w: u32,
    pub h: u32,
    pub copied: bool,
    pub saved: Option<PathBuf>,
    /// сохранять просили, но папка или файл не записались
    pub save_failed: bool,
    pub thumb: Option<Arc<Cover>>,
    /// это прежний снимок, на который добавили пометки
    pub edited: bool,
    /// сама картинка — для «Пометок» с плашки
    pub shot: Arc<Shot>,
}

/// Итог инструмента: снимок или ответ словами (текст распознан, цвет скопирован…).
pub enum Done {
    Shot(Outcome),
    Said(Said),
}

pub struct Said {
    pub title: String,
    pub sub: String,
    pub icon: &'static str,
    pub ok: bool,
    /// цвет пипетки
    pub swatch: Option<(u8, u8, u8)>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static SAVE: AtomicBool = AtomicBool::new(true);
/// каждому приложению — своя папка (`ShotsByApp`)
static BY_APP: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static MAIN: AtomicIsize = AtomicIsize::new(0);
static SHOW: AtomicBool = AtomicBool::new(false);
/// когда сделан последний снимок (мс с запуска Windows)
static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DONE: Mutex<VecDeque<Done>> = Mutex::new(VecDeque::new());

/// Перечитать настройки снимков (PrintScreenIsle по умолчанию выключен, SaveScreenshots — включён).
pub fn apply(s: &crate::settings::Settings) {
    let flag = |k: &str, d: bool| s.rest.get(k).and_then(serde_json::Value::as_bool).unwrap_or(d);
    ENABLED.store(flag("PrintScreenIsle", false), Ordering::Relaxed);
    let thread = KEYS.load(Ordering::Relaxed);
    if thread != 0 {
        let _ = unsafe { PostThreadMessageW(thread, WM_SYNC, WPARAM(0), LPARAM(0)) };
    }
    SHOW.store(flag("ShowInCaptures", false), Ordering::Relaxed);
    settle();
    SAVE.store(flag("SaveScreenshots", true), Ordering::Relaxed);
    BY_APP.store(flag("ShotsByApp", false), Ordering::Relaxed);
}

/// поток перехвата клавиатуры
static KEYS: AtomicU32 = AtomicU32::new(0);
/// когда нажали Win (мс с запуска Windows), 0 — отпущена
static WIN_AT: AtomicU32 = AtomicU32::new(0);
/// Потоку перехвата: настройки сменились.
const WM_SYNC: u32 = WM_APP + 0x51;
/// Потоку перехвата: вперёд вышло другое окно.
const WM_FRONT: u32 = WM_APP + 0x53;
const HK_PRINT: i32 = 1;
/// Как часто сверяться, мс, и на каком по счёту разе ставить перехват заново.
/// В тестах сверка только по просьбе, иначе перехват вернулся бы раньше, чем проверят работу без него.
const CHECK: u32 = if cfg!(test) { 600_000 } else { 2000 };
const RENEW: u32 = 8;
/// Зажатая Win повторяется сама, поэтому нажатие старше этого — залипшее (например, после Win+L).
const WIN_HOLD: u32 = 3000;

/// PrintScreen ловится дважды. Первым — перехват клавиатуры: он забирает клавишу у «Ножниц». Но Windows молча снимает его,
/// если компьютер подвис, и не зовёт, пока впереди окно от администратора. Тогда срабатывает обычное сочетание, а сам
/// перехват время от времени ставится заново. Пока он жив, до сочетания клавиша не доходит — двух снимков не будет.
struct Keys {
    hook: Option<HHOOK>,
    hot: bool,
    /// отдавала ли Windows клавишу «Ножницам», когда сочетание записывали
    snip: bool,
    /// о занятой клавише пишем один раз
    said: bool,
    tick: u32,
    /// окно впереди, о котором уже знаем
    seen: isize,
}

/// Отдаёт ли Windows голый PrintScreen «Ножницам». Тогда до запасного сочетания он не доходит, хотя оно и записано за нами.
/// Настройки нет — значит, отдаёт.
fn snipping_takes_it() -> bool {
    let (mut v, mut n) = (1u32, 4u32);
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Keyboard"),
            w!("PrintScreenKeyForSnippingEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut n),
        )
    };
    v != 0
}

/// Уровень прав программы (обычная — 0x2000, от администратора — 0x3000); None — не сказали.
fn rights(pid: u32) -> Option<u32> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::*;
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut t = HANDLE::default();
        let open = OpenProcessToken(p, TOKEN_QUERY, &mut t).is_ok();
        let _ = CloseHandle(p);
        if !open {
            return None;
        }
        // метка с SID внутри; u64 — ради выравнивания
        let (mut buf, mut n) = ([0u64; 16], 0u32);
        let got = GetTokenInformation(t, TokenIntegrityLevel, Some(buf.as_mut_ptr() as *mut _), size_of_val(&buf) as u32, &mut n);
        let _ = CloseHandle(t);
        got.ok()?;
        let sid = (*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
        let last = *GetSidSubAuthorityCount(sid) as u32;
        Some(*GetSidSubAuthority(sid, last.checked_sub(1)?))
    }
}

/// Права окна выше наших: перехват клавиатуры над ним молчит, а сочетания из одной клавиши Windows не отдаёт.
fn above_us(h: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid != 0 && pid != std::process::id() && rights(pid).is_none_or(|r| Some(r) > rights(std::process::id()))
}

/// Номер буфера, в который Windows сама положила снимок по PrintScreen.
static PRINTED: AtomicU32 = AtomicU32::new(0);

/// В буфере — экран целиком, и положила его сама Windows: над окном администратора нажали PrintScreen.
/// Другого следа нажатие для нас не оставляет. В историю буфера такая картинка не нужна.
pub fn printed() -> bool {
    use windows::Win32::Graphics::Gdi::{BITMAP, GetObjectW, HGDIOBJ};
    use windows::Win32::System::Ole::CF_BITMAP;
    unsafe {
        let seq = GetClipboardSequenceNumber();
        if seq == PRINTED.load(Ordering::Relaxed) {
            return true;
        }
        if !ENABLED.load(Ordering::Relaxed) || !above_us(GetForegroundWindow()) || IsClipboardFormatAvailable(CF_BITMAP.0 as u32).is_err() {
            return false;
        }
        // у снимка от самой Windows хозяина нет, у картинки из программы — есть
        if GetClipboardOwner().is_ok_and(|h| !h.is_invalid()) {
            return false;
        }
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                let size = GetClipboardData(CF_BITMAP.0 as u32).ok().and_then(|h| {
                    let mut b = BITMAP::default();
                    let n = GetObjectW(HGDIOBJ(h.0), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut _));
                    (n != 0).then_some((b.bmWidth, b.bmHeight))
                });
                let _ = CloseClipboard();
                let whole = size == Some((GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)));
                if whole {
                    PRINTED.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
                }
                return whole;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        false
    }
}

/// Буфер сменился: не PrintScreen ли это над окном администратора. Проверка — мимо потока перехвата, ему ждать нельзя.
fn buffer_changed() {
    static LAST_AT: Mutex<Option<Instant>> = Mutex::new(None);
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("isle-printed".into()).spawn(|| {
        // Win+PrintScreen пишет файл сам, без нас
        let win = unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) < 0 || GetAsyncKeyState(VK_RWIN.0 as i32) < 0 };
        if win || !printed() {
            return;
        }
        // об одном снимке Windows сообщает не один раз
        let mut at = LAST_AT.lock().unwrap_or_else(|e| e.into_inner());
        if at.replace(Instant::now()).is_none_or(|t| t.elapsed().as_millis() > 700) {
            pressed("буфер обмена");
        }
    });
}

impl Keys {
    /// В журнал — когда вперёд вышло окно, над которым работает только запасной способ.
    fn look(&mut self) {
        let h = unsafe { GetForegroundWindow() };
        if h.0 as isize != std::mem::replace(&mut self.seen, h.0 as isize) && above_us(h) {
            let to = if self.snip {
                "«Ножницам»"
            } else {
                "в буфер, ловим там"
            };
            crate::journal::debug("capture", &format!("впереди окно от администратора, PrintScreen уходит {to}"));
        }
    }

    fn sync(&mut self) {
        if !ENABLED.load(Ordering::Relaxed) {
            self.unhook();
            if std::mem::take(&mut self.hot) {
                let _ = unsafe { UnregisterHotKey(None, HK_PRINT) };
            }
            self.said = false;
            return;
        }
        // записанное при включённых «Ножницах» молчит и после их выключения — записываем заново
        let snip = snipping_takes_it();
        if snip != self.snip && std::mem::take(&mut self.hot) {
            let _ = unsafe { UnregisterHotKey(None, HK_PRINT) };
        }
        self.snip = snip;
        if !self.hot {
            match unsafe { RegisterHotKey(None, HK_PRINT, MOD_NOREPEAT, VK_SNAPSHOT.0 as u32) } {
                Ok(()) => {
                    self.hot = true;
                    if snip {
                        crate::journal::info(
                            "capture",
                            "PrintScreen отдан «Ножницам» в параметрах Windows: в окнах от администратора откроются они",
                        );
                    }
                }
                Err(e) if !self.said => {
                    self.said = true;
                    #[cfg(test)]
                    tests::REFUSED.lock().unwrap().push_str(&format!("{e:?}"));
                    crate::journal::warn("capture", &format!("запасной PrintScreen занят другой программой ({})", e.code()));
                }
                Err(_) => {}
            }
        }
        if self.hook.is_none() || self.tick >= RENEW {
            self.renew();
        }
    }

    /// Новый перехват ставим до снятия старого: ни одно нажатие не проскочит.
    fn renew(&mut self) {
        self.tick = 0;
        let hmod = unsafe { GetModuleHandleW(None) }.ok().map(|m| HINSTANCE(m.0));
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), hmod, 0) } {
            Ok(h) => {
                if self.hook.is_none() {
                    crate::journal::debug("capture", "перехват клавиатуры поставлен");
                }
                self.unhook();
                self.hook = Some(h);
            }
            Err(e) => crate::journal::warn("capture", &format!("перехват клавиатуры не поставлен ({})", e.code())),
        }
    }

    fn unhook(&mut self) {
        if let Some(h) = self.hook.take()
            && unsafe { UnhookWindowsHookEx(h) }.is_err()
        {
            crate::journal::info("capture", "Windows сняла перехват клавиатуры, ставлю заново");
        }
    }
}

/// Запустить перехват клавиатуры в отдельном потоке со своим циклом сообщений: если главный поток занят
/// (анимации), Windows не ждёт его и нажатия не «залипают».
pub fn start(hwnd: HWND, s: &crate::settings::Settings) {
    MAIN.store(hwnd.0 as isize, Ordering::Relaxed);
    apply(s);
    let _ = std::thread::Builder::new().name("isle-kbhook".into()).spawn(listen);
}

fn listen() {
    unsafe {
        // не успеть с ответом под нагрузкой — значит лишиться перехвата
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let mut msg = MSG::default();
        // у потока появляется очередь: дальше ему можно слать сообщения
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        KEYS.store(GetCurrentThreadId(), Ordering::Relaxed);
        let mut keys = Keys {
            hook: None,
            hot: false,
            snip: false,
            said: false,
            tick: 0,
            seen: 0,
        };
        keys.sync();
        SetTimer(None, 0, CHECK, None);
        use windows::Win32::UI::Accessibility::SetWinEventHook;
        let _ = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(fronted),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        // невидимое окно: ему Windows говорит о новом в буфере
        match CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) {
            Ok(h) => _ = AddClipboardFormatListener(h),
            Err(e) => crate::journal::warn("capture", &format!("за буфером не следим ({})", e.code())),
        }
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_TIMER => {
                    keys.tick += 1;
                    keys.sync();
                    keys.look();
                }
                WM_SYNC => keys.sync(),
                WM_CLIPBOARDUPDATE => buffer_changed(),
                // Удалённый стол, виртуальные машины и часть обычных программ ставят свой перехват, когда выходят вперёд, и
                // забирают клавишу раньше нас. Первым спрашивают последний — встаём за ними: сразу и ещё раз на ближайшем такте.
                WM_FRONT => {
                    keys.tick = RENEW;
                    keys.sync();
                    keys.look();
                    keys.tick = RENEW - 1;
                }
                #[cfg(test)]
                tests::WM_LOSE => keys.unhook(),
                WM_SHOT => pressed("перехват"),
                WM_HOTKEY if ENABLED.load(Ordering::Relaxed) => pressed("запасное сочетание"),
                _ => {}
            }
        }
    }
}

extern "system" fn fronted(_: windows::Win32::UI::Accessibility::HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_FRONT, WPARAM(0), LPARAM(0)) };
}

/// Нажали PrintScreen. Мимо главного потока: он может быть занят, а снимок нужен сейчас.
#[cfg(not(test))]
fn pressed(how: &'static str) {
    let _ = std::thread::Builder::new().name("isle-print".into()).spawn(move || {
        crate::journal::debug("capture", &format!("нажат PrintScreen: {how}"));
        start_tool(Tool::Area(Mode::Region), 0);
    });
}

#[cfg(test)]
fn pressed(how: &'static str) {
    tests::PRESSED.lock().unwrap().push(how);
}

/// Держат ли Win на самом деле: `down` — что говорит Windows, `at` — когда нажали (0 — отпущена).
fn win_held(down: bool, at: u32, now: u32) -> bool {
    down && at != 0 && now.wrapping_sub(at) < WIN_HOLD
}

extern "system" fn kb_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 && ENABLED.load(Ordering::Relaxed) {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let m = wp.0 as u32;
            let press = m == WM_KEYDOWN || m == WM_SYSKEYDOWN;
            if k.vkCode == VK_LWIN.0 as u32 || k.vkCode == VK_RWIN.0 as u32 {
                WIN_AT.store(if press { k.time.max(1) } else { 0 }, Ordering::Relaxed);
            } else if k.vkCode == VK_SNAPSHOT.0 as u32 {
                let alt = k.flags.0 & LLKHF_ALTDOWN.0 != 0;
                let down = GetAsyncKeyState(VK_LWIN.0 as i32) < 0 || GetAsyncKeyState(VK_RWIN.0 as i32) < 0;
                // Alt+PrintScreen и Win+PrintScreen работают как в Windows
                if !alt && !win_held(down, WIN_AT.load(Ordering::Relaxed), k.time) {
                    if press {
                        let _ = PostThreadMessageW(GetCurrentThreadId(), WM_SHOT, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(1); // Windows клавишу уже не увидит — «Ножницы» не откроются
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// Что сделать со снятым.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Area(Mode),
    /// весь экран, все мониторы
    Full,
}

/// Слой открыт; снимается сам, когда слой убран (или поток кончился раньше).
struct Busy;

impl Busy {
    fn take() -> Option<Self> {
        if BUSY.swap(true, Ordering::AcqRel) {
            crate::journal::debug("capture", "слой выделения уже открыт");
            return None;
        }
        Some(Self)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

/// Последнее окно, где человек работал: оттуда и снимок, даже если сейчас впереди сам остров.
static FRONT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// Приложение, которое сняли, и когда снимок лёг в буфер.
static TAKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);

pub fn front(h: HWND) {
    FRONT.store(h.0 as isize, Ordering::Relaxed);
}

/// Чей снимок сейчас попал в буфер от Isle: по нему выбирается папка буфера. Расходуется один раз.
pub fn taken_in() -> String {
    let t = TAKEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    t.filter(|t| t.1.elapsed().as_secs() < 30).map(|t| t.0).unwrap_or_default()
}

/// Имя программы, годное для папки: без знаков, которых Windows в именах не терпит.
fn folder_name(app: &str) -> String {
    let s: String = app.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).collect();
    s.trim_matches([' ', '.']).to_string()
}

/// Инструмент со снимком экрана: слой выделения в своём потоке, итог — плашкой. Слой уже открыт — второй не открываем.
/// `delay` — мс до снимка: панель успевает свернуться и не попадает в кадр.
pub fn start_tool(tool: Tool, delay: u64) {
    let Some(busy) = Busy::take() else { return };
    let app = crate::clip::app_of(HWND(FRONT.load(Ordering::Relaxed) as *mut _)).unwrap_or_default();
    let _ = std::thread::Builder::new().name("isle-capture".into()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(delay));
        let main = HWND(MAIN.load(Ordering::Relaxed) as *mut _);
        // остров в снимок не попадает, если это не разрешено настройкой: Windows сама вырезает окно из кадра
        let hide = !SHOW.load(Ordering::Relaxed);
        if hide {
            exclude(main, true);
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (full, area) = match tool {
            Tool::Area(m) => (None, crate::capture::run(m).map(|p| (m, p))),
            Tool::Full => (crate::capture::screen(), None),
        };
        if let Some(a) = crate::capture::video() {
            crate::recorder::push(main, crate::recorder::News::Want(a));
        }
        if let Some(shot) = full {
            push(Done::Shot(store(&Arc::new(shot), None, &app)));
        }
        if let Some((mode, p)) = area {
            if mode == Mode::Region {
                // в буфер — сразу, не дожидаясь полёта: быстрая вставка не должна взять прошлую картинку
                let (p, shot) = (&p, &p.shot);
                // снимают обычно то окно, что под выделением, даже если работали в другом
                let app = if p.app.is_empty() { &app } else { &p.app };
                let out = std::thread::scope(|s| {
                    let work = s.spawn(|| {
                        unsafe {
                            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                        }
                        store(shot, None, app)
                    });
                    // слой убран — можно снимать дальше, полёта не ждём
                    crate::flight::fly(main, shot, p.at, move || {
                        p.close();
                        drop(busy);
                    });
                    work.join()
                });
                match out {
                    Ok(o) => push(Done::Shot(o)),
                    Err(_) => crate::journal::error("capture", "снимок не сохранён: сбой при записи"),
                }
            } else if mode == Mode::Translate {
                p.close();
                // перевод висит, сколько захочется, — новые снимки ему не мешают
                drop(busy);
                if let Some(s) = crate::translate::run(p.shot.clone(), p.at) {
                    say(s);
                }
            } else {
                p.close();
                // текст ещё читается, а снимать уже можно
                drop(busy);
                say(match mode {
                    Mode::Ocr => crate::screentools::ocr(main, &p.shot),
                    Mode::Qr => crate::screentools::qr(main, &p.shot),
                    _ => crate::screentools::color(main, &p.shot),
                });
            }
        }
    });
}

/// Пометки на готовом снимке: слой с картинкой, итог — в буфер и поверх того же файла (если он был).
pub fn edit(shot: Arc<Shot>, path: Option<PathBuf>) {
    let Some(busy) = Busy::take() else { return };
    let _ = std::thread::Builder::new().name("isle-capture".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Some(p) = crate::capture::edit(shot) {
            p.close();
            push(Done::Shot(store(&p.shot, Some(path), "")));
        }
        drop(busy);
    });
}

/// Пока Isle пишет экран, остров спрятан от видео и снимков.
pub fn hold(on: bool) {
    HOLD.store(on, Ordering::Relaxed);
    settle();
}

/// Остров спрятан от снимков и записи любой программы, пока это не разрешено настройкой.
fn settle() {
    let main = MAIN.load(Ordering::Relaxed);
    if main != 0 {
        exclude(HWND(main as *mut _), !SHOW.load(Ordering::Relaxed) || HOLD.load(Ordering::Relaxed));
    }
}

static HOLD: AtomicBool = AtomicBool::new(false);

/// Убрать остров из снимков экрана (и вернуть). Уже как надо — ничего не делаем.
fn exclude(hwnd: HWND, on: bool) {
    let want = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    unsafe {
        let mut now = 0;
        if GetWindowDisplayAffinity(hwnd, &mut now).is_ok() && now == want.0 {
            return;
        }
        match SetWindowDisplayAffinity(hwnd, want) {
            Ok(()) if on => {
                // пока Windows не перерисует экран без окна, снимок застал бы его чёрным прямоугольником
                let _ = DwmFlush();
                let _ = DwmFlush();
            }
            Ok(()) => {}
            Err(e) => crate::journal::warn("capture", &format!("остров не спрятать от снимков ({})", e.code())),
        }
    }
}

/// Меню Isle видно на снимках тогда же, когда и сам остров.
pub fn hide_like_island(hwnd: HWND) {
    if !SHOW.load(Ordering::Relaxed) {
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
    }
}

/// Плашку инструмента — главному потоку.
fn say(s: Said) {
    push(Done::Said(s));
}

fn push(d: Done) {
    if matches!(d, Done::Shot(_)) {
        LAST.store(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }, Ordering::Relaxed);
    }
    if let Ok(mut q) = DONE.lock() {
        q.push_back(d);
    }
    unsafe {
        let main = HWND(MAIN.load(Ordering::Relaxed) as *mut _);
        let _ = PostMessageW(Some(main), WM_SHOT, WPARAM(1), LPARAM(0));
    }
}

/// Итоги, накопившиеся с прошлого раза.
pub fn take() -> Vec<Done> {
    DONE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
}

/// Плашка для чёлки по итогу.
/// Снимок сделан только что — «Ножницы» пришлют о нём и своё уведомление.
pub fn just_taken() -> bool {
    let at = LAST.load(Ordering::Relaxed);
    at != 0 && unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } < at + 15_000
}

pub fn note(o: &Outcome) -> Note {
    let title = if o.copied && o.edited {
        "Снимок с пометками скопирован"
    } else if o.copied {
        "Снимок скопирован"
    } else {
        "Буфер обмена занят"
    };
    let body = match (o.copied, o.saved.is_some(), o.save_failed) {
        (true, true, _) if o.edited => "Сохранён поверх прежнего".to_string(),
        (true, true, _) => "Сохранён в Изображения\\Isle".to_string(),
        (true, false, true) => "В буфере обмена · в файл сохранить не вышло".to_string(),
        (true, false, false) => "В буфере обмена".to_string(),
        (false, true, _) => "Снимок в Изображения\\Isle".to_string(),
        (false, false, _) => "Снимок не сохранён".to_string(),
    };
    Note {
        id: 0,
        app: "Снимок".into(),
        app_id: String::new(),
        title: title.into(),
        body: format!("{}×{} · {body}", o.w, o.h),
        updated: false,
        logo: o.thumb.clone(),
        launch: Default::default(),
        acts: Default::default(),
    }
}

/// Записать поверх: через соседний файл, чтобы сбой не оставил от снимка половину.
fn replace(path: PathBuf, png: &[u8]) -> std::io::Result<PathBuf> {
    let tmp = path.with_extension("png.tmp");
    let res = std::fs::write(&tmp, png).and_then(|_| std::fs::rename(&tmp, &path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map(|_| path)
}

/// Как `Tools.Done`: буфер обмена (DIB + PNG), файл в «Изображения\Isle»; вернёт итог для плашки.
/// `over` — снимок с пометками: пишется поверх своего файла, а не было файла — только в буфер.
fn store(shot: &Arc<Shot>, over: Option<Option<PathBuf>>, app: &str) -> Outcome {
    let edited = over.is_some();
    let save = over.as_ref().map_or(SAVE.load(Ordering::Relaxed), Option::is_some);
    let t = Instant::now();
    let png = match encode_png(shot) {
        Ok(p) => Some(p),
        Err(e) => {
            crate::journal::error("capture", &format!("PNG не собран ({})", e.code()));
            None
        }
    };
    let main = HWND(MAIN.load(Ordering::Relaxed) as *mut _);
    if !app.is_empty() {
        *TAKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((app.to_string(), Instant::now()));
    }
    let copied = copy_image(main, shot, png.as_deref());
    let copy_ms = t.elapsed().as_millis();
    let (mut saved, mut save_failed) = (None, false);
    if save && let Some(png) = &png {
        let res = match over.flatten() {
            Some(p) => replace(p, png),
            None => new_shot_path(app).and_then(|p| std::fs::write(&p, png).map(|_| p)),
        };
        match res {
            Ok(p) => saved = Some(p),
            Err(e) => {
                save_failed = true;
                crate::journal::error("capture", &format!("PNG не сохранился: {:?}", e.kind()));
            }
        }
    } else if save {
        save_failed = true;
    }
    crate::journal::info(
        "capture",
        &format!(
            "снимок {}×{}: буфер {} за {copy_ms} мс, файл {}",
            shot.w,
            shot.h,
            if copied { "да" } else { "нет" },
            if saved.is_some() { "да" } else { "нет" }
        ),
    );
    Outcome {
        w: shot.w,
        h: shot.h,
        copied,
        saved,
        save_failed,
        thumb: Some(Arc::new(thumb(shot, 96))),
        edited,
        shot: shot.clone(),
    }
}

/// Уменьшенная копия (сторона не больше `max`) — значок плашки.
fn thumb(s: &Shot, max: u32) -> Cover {
    let k = (s.w.max(s.h) as f32 / max as f32).max(1.0);
    let (w, h) = (((s.w as f32 / k) as u32).max(1), ((s.h as f32 / k) as u32).max(1));
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let sy = ((y as f32 + 0.5) * k) as u32;
        for x in 0..w {
            let sx = ((x as f32 + 0.5) * k) as u32;
            let i = ((sy.min(s.h - 1) * s.w + sx.min(s.w - 1)) * 4) as usize;
            bgra.extend_from_slice(&s.bgra[i..i + 4]);
        }
    }
    Cover { w, h, bgra }
}

/// «Изображения\Isle\Снимок ГГГГ-ММ-ДД ЧЧ.ММ.СС.png»; имя занято — «(2)», «(3)»…
fn new_shot_path(app: &str) -> std::io::Result<PathBuf> {
    let mut dir = pictures_dir().join("Isle");
    let own = folder_name(app);
    if BY_APP.load(Ordering::Relaxed) && !own.is_empty() {
        dir.push(own);
    }
    std::fs::create_dir_all(&dir)?;
    let d = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let stamp = format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", d.wYear, d.wMonth, d.wDay, d.wHour, d.wMinute, d.wSecond);
    let mut path = dir.join(format!("Снимок {stamp}.png"));
    let mut i = 2;
    while path.exists() {
        path = dir.join(format!("Снимок {stamp} ({i}).png"));
        i += 1;
    }
    Ok(path)
}

fn pictures_dir() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Pictures")
}

/// PNG через WIC (без альфы — снимок непрозрачный).
pub fn encode_png(s: &Shot) -> Result<Vec<u8>> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bmp = wic.CreateBitmapFromMemory(s.w, s.h, &GUID_WICPixelFormat32bppBGR, s.w * 4, &s.bgra)?;
        let stream = SHCreateMemStream(None).ok_or_else(|| windows::core::Error::from(E_OUTOFMEMORY))?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut props = None;
        enc.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        frame.Initialize(props.as_ref())?;
        frame.SetSize(s.w, s.h)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WriteSource(&bmp, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()?;
        let mut st = STATSTG::default();
        stream.Stat(&mut st, STATFLAG_NONAME)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut out = vec![0u8; st.cbSize as usize];
        let mut read = 0u32;
        stream.Read(out.as_mut_ptr() as *mut _, out.len() as u32, Some(&mut read)).ok()?;
        out.truncate(read as usize);
        Ok(out)
    }
}

/// CF_DIB (32 бита, снизу вверх) и «PNG» одним открытием буфера; буфер занят — несколько попыток.
fn copy_image(owner: HWND, s: &Shot, png: Option<&[u8]>) -> bool {
    let mut dib = Vec::with_capacity(size_of::<BITMAPINFOHEADER>() + s.bgra.len());
    let hdr = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: s.w as i32,
        biHeight: s.h as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: s.w * s.h * 4,
        ..Default::default()
    };
    // SAFETY: заголовок — простая структура без указателей
    dib.extend_from_slice(unsafe { std::slice::from_raw_parts(&hdr as *const _ as *const u8, size_of::<BITMAPINFOHEADER>()) });
    for row in (0..s.h).rev() {
        let i = (row * s.w * 4) as usize;
        dib.extend_from_slice(&s.bgra[i..i + (s.w * 4) as usize]);
    }
    for attempt in 0..10 {
        unsafe {
            if OpenClipboard(Some(owner)).is_ok() {
                let _ = EmptyClipboard();
                let ok = global_of(&dib).and_then(|m| SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(m.0)))).is_ok();
                if let Some(png) = png {
                    let f = RegisterClipboardFormatW(w!("PNG"));
                    if f != 0 {
                        let _ = global_of(png).and_then(|m| SetClipboardData(f, Some(HANDLE(m.0))));
                    }
                }
                let _ = CloseClipboard();
                return ok;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(30 + attempt * 20));
    }
    crate::journal::warn("capture", "буфер обмена занят другой программой — картинку положить не удалось");
    false
}

fn global_of(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(mem);
        Ok(mem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Потоку перехвата: сделать вид, что Windows его сняла.
    pub const WM_LOSE: u32 = WM_APP + 0x52;
    pub static REFUSED: Mutex<String> = Mutex::new(String::new());
    pub static PRESSED: Mutex<Vec<&str>> = Mutex::new(Vec::new());

    #[test]
    fn залипшая_win_не_мешает_снимку() {
        assert!(win_held(true, 1000, 1200));
        assert!(!win_held(true, 0, 1200), "Win отпустили");
        assert!(!win_held(true, 1000, 60_000), "залипла после Win+L");
        assert!(!win_held(false, 1000, 1200));
        assert!(win_held(true, u32::MAX - 100, 50), "счётчик Windows пошёл по кругу");
    }

    /// Настройка Windows «PrintScreen открывает "Ножницы"».
    fn snipping(on: bool) {
        let v = if on { "1" } else { "0" };
        let key = r"HKCU\Control Panel\Keyboard";
        let args = ["add", key, "/v", "PrintScreenKeyForSnippingEnabled", "/t", "REG_DWORD", "/d", v, "/f"];
        assert!(std::process::Command::new("reg").args(args).status().unwrap().success());
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 500, None) };
    }

    /// Настоящее нажатие через Windows: с перехватом, без него и снова с ним.
    #[test]
    fn принтскрин_не_теряется() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let key = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_SNAPSHOT,
                    wScan: 0x37,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    ..Default::default()
                },
            },
        };
        let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
        let press = || {
            PRESSED.lock().unwrap().clear();
            // как живой палец: нажал, подержал, отпустил
            for up in [false, true] {
                unsafe { SendInput(&[key(up)], size_of::<INPUT>() as i32) };
                wait(60);
            }
            wait(400);
            PRESSED.lock().unwrap().clone()
        };
        let tell = |m| {
            unsafe { PostThreadMessageW(KEYS.load(Ordering::Relaxed), m, WPARAM(0), LPARAM(0)) }.unwrap();
            wait(100);
        };
        ENABLED.store(true, Ordering::Relaxed);
        std::thread::spawn(listen);
        wait(500);
        assert_eq!(press(), ["перехват"]);
        // программа вышла вперёд и забирает клавишу себе: встаём перед ней
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            extern "system" fn greedy(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
                let print = code >= 0 && unsafe { (*(lp.0 as *const KBDLLHOOKSTRUCT)).vkCode } == VK_SNAPSHOT.0 as u32;
                if print { LRESULT(1) } else { unsafe { CallNextHookEx(None, code, wp, lp) } }
            }
            let hmod = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(greedy), hmod, 0).unwrap();
            tx.send(GetCurrentThreadId()).unwrap();
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {}
            let _ = UnhookWindowsHookEx(h);
        });
        let greedy = rx.recv().unwrap();
        assert!(press().is_empty(), "чужой перехват ничего не забрал — проверять нечего");
        tell(WM_FRONT);
        assert_eq!(press(), ["перехват"], "клавишу забрала программа впереди");
        unsafe { PostThreadMessageW(greedy, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        // настройку Windows трогаем только на сборочной машине
        if std::env::var_os("CI").is_some() {
            snipping(false);
            wait(1500);
            tell(WM_SYNC);
            tell(WM_LOSE);
            assert_eq!(press(), ["запасное сочетание"], "перехвата нет, а нажатие пропало: {}", REFUSED.lock().unwrap());
            assert!(!snipping_takes_it());
            // а теперь как у людей: Isle без прав, впереди — окно с правами администратора
            tell(WM_LOSE);
            ENABLED.store(false, Ordering::Relaxed);
            tell(WM_SYNC);
            let said = over_admin(&|| {
                for up in [false, true] {
                    unsafe { SendInput(&[key(up)], size_of::<INPUT>() as i32) };
                    wait(60);
                }
            });
            ENABLED.store(true, Ordering::Relaxed);
            println!("{said}");
            assert!(said.contains("прав меньше: true"), "{said}");
            assert!(said.contains("нажатия: [\"буфер обмена\"]"), "{said}");
            assert!(said.contains("слой сверху: true"), "{said}");
        }
        tell(WM_SYNC);
        assert_eq!(press(), ["перехват"], "перехват не вернулся");
        ENABLED.store(false, Ordering::Relaxed);
        tell(WM_SYNC);
        assert!(press().is_empty(), "выключено, а клавишу всё равно забрали");
        // только теперь: раньше последнее нажатие открыло бы настоящие «Ножницы», и они висели бы на экране
        if std::env::var_os("CI").is_some() {
            snipping(true);
            assert!(snipping_takes_it());
        }
    }

    const REPORT: &str = "ISLE_TEST_REPORT";

    /// Запускает `без_прав` обычным пользователем, ставит вперёд своё окно и жмёт клавишу. Возвращает, что тот увидел.
    fn over_admin(press: &dyn Fn()) -> String {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::*;
        use windows::Win32::System::Threading::*;
        let pump = |ms: u64| unsafe {
            let (t, mut m) = (Instant::now(), MSG::default());
            while t.elapsed().as_millis() < ms as u128 {
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let file = std::env::temp_dir().join(format!("isle-print-{}.txt", std::process::id()));
        std::fs::write(&file, "").unwrap();
        unsafe {
            std::env::set_var(REPORT, &file);
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let win = CreateWindowExW(WS_EX_TOPMOST, w!("STATIC"), w!("admin"), style, 0, 0, 700, 500, None, None, None, None).unwrap();
            crate::capture::force_foreground(win);
            pump(300);
            // копия своего же пропуска, но со средним уровнем — как у программы, запущенной двойным щелчком
            let (mut own, mut low) = (HANDLE::default(), HANDLE::default());
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own).unwrap();
            DuplicateTokenEx(own, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut low).unwrap();
            let mut sid = [0u8; 68];
            let mut n = sid.len() as u32;
            let psid = PSID(sid.as_mut_ptr() as *mut _);
            CreateWellKnownSid(WinMediumLabelSid, None, Some(psid), &mut n).unwrap();
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES { Sid: psid, Attributes: 0x20 },
            };
            let size = size_of::<TOKEN_MANDATORY_LABEL>() as u32 + n;
            SetTokenInformation(low, TokenIntegrityLevel, &label as *const _ as *const _, size).unwrap();
            let exe = std::env::current_exe().unwrap();
            let line = format!("\"{}\" --exact shots::tests::без_прав --ignored", exe.display());
            let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
            let si = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                ..Default::default()
            };
            let mut pi = PROCESS_INFORMATION::default();
            let text = Some(windows::core::PWSTR(line.as_mut_ptr()));
            CreateProcessAsUserW(Some(low), None, text, None, None, false, CREATE_NO_WINDOW, None, None, &si, &mut pi).unwrap();
            let read = || std::fs::read_to_string(&file).unwrap_or_default();
            let t = Instant::now();
            while !read().contains("готов") && t.elapsed().as_secs() < 20 {
                pump(50);
            }
            crate::capture::force_foreground(win);
            pump(300);
            let front = GetForegroundWindow() == win;
            press();
            while !read().contains("конец") && t.elapsed().as_secs() < 40 {
                pump(50);
            }
            let _ = TerminateProcess(pi.hProcess, 0);
            for h in [pi.hProcess, pi.hThread, own, low] {
                let _ = CloseHandle(h);
            }
            let _ = DestroyWindow(win);
            let out = format!("окно администратора впереди: {front}; {}", read());
            let _ = std::fs::remove_file(&file);
            out
        }
    }

    /// Вторая половина `принтскрин_не_теряется`: сам по себе ничего не проверяет, его запускает `over_admin`.
    #[test]
    #[ignore]
    fn без_прав() {
        let Some(file) = std::env::var_os(REPORT) else { return };
        let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
        ENABLED.store(true, Ordering::Relaxed);
        std::thread::spawn(listen);
        wait(700);
        let less = above_us(unsafe { GetForegroundWindow() });
        std::fs::write(&file, "готов").unwrap();
        let t = Instant::now();
        while PRESSED.lock().unwrap().is_empty() && t.elapsed().as_secs() < 8 {
            wait(20);
        }
        wait(200);
        let pressed = PRESSED.lock().unwrap().clone();
        std::thread::spawn(|| drop(crate::capture::run(Mode::Region)));
        wait(2500);
        let (top, keys) = unsafe {
            let layer = FindWindowW(w!("IsleCaptureOverlay"), None).unwrap_or_default();
            let at = WindowFromPoint(windows::Win32::Foundation::POINT { x: 200, y: 200 });
            (!layer.is_invalid() && at == layer, !layer.is_invalid() && GetForegroundWindow() == layer)
        };
        let refused = REFUSED.lock().unwrap().clone();
        let owner = unsafe { GetClipboardOwner() }.map(|h| h.0 as usize).unwrap_or(0);
        let text = format!(
            "прав меньше: {less}; нажатия: {pressed:?}; слой сверху: {top}, клавиатура у него: {keys}; отказ: {refused}; хозяин буфера: {owner}; конец"
        );
        std::fs::write(&file, text).unwrap();
    }

    fn shot(w: u32, h: u32) -> Shot {
        let mut bgra = Vec::new();
        for y in 0..h {
            for x in 0..w {
                bgra.extend_from_slice(&[x as u8, y as u8, 0, 255]);
            }
        }
        Shot { w, h, bgra }
    }

    #[test]
    fn вырезка() {
        let c = shot(10, 8).crop(3, 2, 4, 5);
        assert_eq!((c.w, c.h, c.bgra.len()), (4, 5, 80));
        assert_eq!(&c.bgra[0..2], &[3, 2]);
        assert_eq!(&c.bgra[76..78], &[6, 6]);
    }

    #[test]
    fn миниатюра() {
        let t = thumb(&shot(400, 200), 96);
        assert_eq!((t.w, t.h), (96, 48));
        let t = thumb(&shot(20, 10), 96);
        assert_eq!((t.w, t.h), (20, 10));
    }

    #[test]
    fn png_собирается() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let png = encode_png(&shot(16, 9)).unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }
}
