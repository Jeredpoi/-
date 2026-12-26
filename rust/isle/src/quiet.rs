//! Тихий ответ в чат Claude или ChatGPT: ответить из уведомления эти программы не дают, поэтому Isle
//! открывает их окно невидимым, пишет в тот самый чат, отправляет и возвращает всё как было.
//!
//! Enter нажимается, только если на странице найден текст уведомления и в поле стоит ровно ответ:
//! чужой разговор и недописанный черновик не трогаются — тогда окно просто остаётся открытым.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, DeleteObject, GetWindowRgn, HRGN, NULLREGION, RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RGN_ERROR, RedrawWindow, SetWindowRgn,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

/// Чем кончилось.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sent {
    /// ушло, окно возвращено на место
    Yes,
    /// окно открыто, ответ вставлен или остался в буфере
    Shown,
    /// окно программы не вышло
    No,
    /// неизвестно, дошёл ли: пусть человек посмотрит сам
    Unsure,
}

/// Окна программы, чьё имя файла подходит.
fn windows_of(fits: &dyn Fn(&str) -> bool) -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let all = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
        all.push(h);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut all as isize));
    }
    all.retain(|h| unsafe {
        let mut class = [0u16; 32];
        let n = GetClassNameW(*h, &mut class) as usize;
        // главные окна Electron; у служебных нет заголовка
        String::from_utf16_lossy(&class[..n]).starts_with("Chrome_WidgetWin")
            && GetWindowTextLengthW(*h) > 0
            && GetWindow(*h, GW_OWNER).map_or(true, |o| o.is_invalid())
            && owned(*h, fits)
    });
    all
}

/// Окно принадлежит подходящей программе.
fn owned(h: HWND, fits: &dyn Fn(&str) -> bool) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    crate::audio::exe_of(pid).is_some_and(|e| fits(&e.rsplit('\\').next().unwrap_or_default().to_lowercase()))
}

/// Свёрнутое окно Windows часто оставляет активным, хотя его никто не видит.
fn small(h: HWND) -> bool {
    unsafe { IsIconic(h) }.as_bool()
}

/// Окно, от которого на экране ничего не осталось: его область пустая. Прозрачность не годится —
/// окно Claude «слоистое» само по себе. При любом исходе прежняя область возвращается.
struct Veil {
    h: HWND,
    /// своя область окна, если была
    old: Option<HRGN>,
    shown: bool,
    small: bool,
    /// какое окно было над этим
    above: Option<HWND>,
}

impl Veil {
    fn new(h: HWND) -> Option<Veil> {
        unsafe {
            let old = CreateRectRgn(0, 0, 0, 0);
            let old = if GetWindowRgn(h, old) == RGN_ERROR {
                let _ = DeleteObject(old.into());
                None
            } else {
                Some(old)
            };
            let v = Veil {
                h,
                old,
                shown: IsWindowVisible(h).as_bool(),
                small: small(h),
                above: GetWindow(h, GW_HWNDPREV).ok().filter(|p| !p.is_invalid()),
            };
            v.empty().then_some(v)
        }
    }

    fn empty(&self) -> bool {
        unsafe {
            let none = CreateRectRgn(0, 0, 0, 0);
            // удачно отданной областью владеет Windows
            let ok = SetWindowRgn(self.h, Some(none), true) != 0;
            if !ok {
                let _ = DeleteObject(none.into());
            }
            ok
        }
    }

    /// Программа могла вернуть окну обычный вид, когда разворачивала его, — прячем снова.
    fn hold(&self) {
        if !hidden(self.h) {
            self.empty();
        }
    }

    /// Вернуть окно туда, где оно было до ответа.
    fn back(&self) {
        unsafe {
            if !self.shown {
                let _ = ShowWindow(self.h, SW_HIDE);
            } else if self.small {
                let _ = ShowWindow(self.h, SW_SHOWMINNOACTIVE);
            } else {
                let after = self.above.filter(|a| IsWindow(Some(*a)).as_bool()).unwrap_or(HWND_BOTTOM);
                let _ = SetWindowPos(self.h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        // сворачивание ещё рисуется — покажется раньше времени
        std::thread::sleep(Duration::from_millis(250));
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        unsafe {
            SetWindowRgn(self.h, self.old.take(), true);
            let _ = RedrawWindow(Some(self.h), None, None, RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN);
        }
    }
}

/// Область окна пустая — на экране его нет.
fn hidden(h: HWND) -> bool {
    unsafe {
        let r = CreateRectRgn(0, 0, 0, 0);
        let kind = GetWindowRgn(h, r);
        let _ = DeleteObject(r.into());
        kind == NULLREGION
    }
}

fn title(h: HWND) -> String {
    let mut b = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut b) } as usize;
    String::from_utf16_lossy(&b[..n])
}

/// Только буквы и цифры, маленькие: разметка и переносы сравнению не мешают.
fn bare(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// На странице есть текст уведомления: он мог прийти обрезанным или без разметки, поэтому хватает куска.
fn same_chat(page: &str, note: &str) -> bool {
    const PIECE: usize = 24;
    let note: Vec<char> = bare(note).chars().collect();
    if note.len() < 4 {
        return false;
    }
    let mut pieces = note.chunks(PIECE).filter(|c| c.len() == PIECE.min(note.len()));
    pieces.any(|c| page.contains(&c.iter().collect::<String>()))
}

/// Заголовок окна начинается с названия разговора из уведомления: длинное сообщение на страницу попадает не целиком.
fn same_name(window: &str, name: &str) -> bool {
    // длинное название плашка обрезает: тогда хватает начала
    let cut = name.ends_with('…');
    let name = bare(name);
    let common = ["claude", "claudecode", "chatgpt", "newchat", "newsession", "новыйчат", "новаясессия"];
    // заголовок «Название - Claude»: сверяем название целиком, а не начало чужого, подлиннее
    let window = window.rsplit_once(" - ").map_or(window, |w| w.0);
    name.chars().count() >= 6
        && !common.contains(&name.as_str())
        && (bare(window) == name || cut && name.chars().count() >= 30 && bare(window).starts_with(&name))
}

/// Без пробелов и переносов: так сравнивается то, что стоит в поле.
fn tight(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && *c != '\u{feff}' && *c != '\u{200b}').collect()
}

/// Чтение окна через «Специальные возможности» Windows.
struct Eyes {
    ui: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    all: IUIAutomationCondition,
}

impl Eyes {
    fn new() -> windows::core::Result<Eyes> {
        unsafe {
            let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let cache = ui.CreateCacheRequest()?;
            for p in [
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsKeyboardFocusablePropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                cache.AddProperty(p)?;
            }
            let all = ui.CreateTrueCondition()?;
            Ok(Eyes { ui, cache, all })
        }
    }

    /// Текст окна (буквы и цифры подряд) и поле ввода — самое нижнее из полей.
    fn look(&self, h: HWND) -> windows::core::Result<(String, Option<IUIAutomationElement>)> {
        unsafe {
            let list = self.ui.ElementFromHandle(h)?.FindAllBuildCache(TreeScope_Descendants, &self.all, &self.cache)?;
            let (mut text, mut field, mut low) = (String::new(), None, i32::MIN);
            for i in 0..list.Length()? {
                let e = list.GetElement(i)?;
                let kind = e.CachedControlType()?;
                if kind == UIA_TextControlTypeId {
                    text.push_str(&bare(&String::from_utf16_lossy(&e.CachedName()?)));
                } else if kind == UIA_EditControlTypeId && e.CachedIsKeyboardFocusable()?.as_bool() {
                    let bottom = e.CachedBoundingRectangle()?.bottom;
                    if bottom > low {
                        (field, low) = (Some(e), bottom);
                    }
                }
            }
            Ok((text, field))
        }
    }
}

fn value(e: &IUIAutomationElement) -> Option<String> {
    let v: IUIAutomationValuePattern = unsafe { e.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()?;
    Some(tight(&String::from_utf16_lossy(&unsafe { v.CurrentValue() }.ok()?)))
}

/// Повторять, пока не выйдет или не кончится время.
fn until<T>(ms: u64, step: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if let Some(t) = f() {
            return Some(t);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(step));
    }
}

/// Уведомление: название разговора и текст.
pub struct Note {
    pub name: String,
    pub text: String,
}

/// Отправить `text` (он уже в буфере обмена) в чат, куда ведёт уведомление `note`.
/// `press` открывает чат, `back` — окно, где человек работал.
pub fn send(fits: &dyn Fn(&str) -> bool, press: impl FnOnce(), note: &Note, text: &str, back: HWND) -> Sent {
    let front = || unsafe { GetForegroundWindow() };
    // чат и так перед глазами — прятать нечего
    let open = owned(front(), fits) && !small(front());
    let veils: Vec<Veil> = if open {
        Vec::new()
    } else {
        windows_of(fits).into_iter().filter_map(Veil::new).collect()
    };
    let count = veils.len();
    press();
    let hold = || veils.iter().for_each(Veil::hold);
    let out = |h: &HWND| owned(*h, fits) && !small(*h);
    let Some(h) = until(5000, 15, || {
        hold();
        Some(front()).filter(out)
    }) else {
        crate::journal::debug("quiet", &format!("окно не вышло вперёд (спрятано {count})"));
        return Sent::No;
    };
    let why = match write(h, note, text, &hold) {
        Ok(()) => {
            unsafe {
                if !open && IsWindow(Some(back)).as_bool() && !small(back) {
                    let _ = SetForegroundWindow(back);
                }
            }
            veils.iter().for_each(Veil::back);
            crate::journal::info("quiet", &format!("ответ отправлен, спрятано окон {count}"));
            return Sent::Yes;
        }
        Err(e) => e,
    };
    crate::journal::info("quiet", &format!("сам не отправил: {why}; окно открыто"));
    Sent::Shown
}

/// Написать и отправить; ошибка — на чём остановились.
fn write(h: HWND, note: &Note, text: &str, hold: &dyn Fn()) -> Result<(), &'static str> {
    let front = || unsafe { GetForegroundWindow() } == h;
    let paste = |e: &'static str| {
        // как раньше: вставить, а отправит человек
        crate::clip::paste_into(h.0 as isize);
        Err(e)
    };
    let Ok(eyes) = Eyes::new() else {
        return paste("нет доступа к окну");
    };
    // программа ещё переключает разговоры: верим странице, только если текст виден дважды подряд
    for _ in 0..25 {
        hold();
        std::thread::sleep(Duration::from_millis(20));
    }
    let (mut seen, mut tries, mut size) = (0, 0, 0);
    let (mut by_text, mut by_name, mut has) = (false, false, false);
    let began = Instant::now();
    let field = until(8000, 250, || {
        hold();
        tries += 1;
        let (page, field) = eyes.look(h).ok()?;
        (by_text, by_name) = (same_chat(&page, &note.text), same_name(&title(h), &note.name));
        (size, has) = (page.chars().count(), field.is_some());
        seen = if by_text || by_name { seen + 1 } else { 0 };
        field.filter(|_| seen >= 2)
    });
    crate::journal::info(
        "quiet",
        &format!(
            "чат: проходов {tries}, {} мс, букв {size}, по тексту {by_text}, по названию {by_name}, поле {has}",
            began.elapsed().as_millis()
        ),
    );
    let Some(field) = field else {
        return paste("нужный чат не найден");
    };
    let want = tight(text);
    unsafe {
        let _ = field.SetFocus();
    }
    if !front() || until(1000, 40, || unsafe { field.CurrentHasKeyboardFocus() }.ok().filter(|b| b.as_bool())).is_none() {
        return paste("поле ввода не взялось");
    }
    if !crate::clip::paste_into(h.0 as isize) {
        return Err("окно ушло назад");
    }
    if until(1500, 60, || value(&field).filter(|v| *v == want)).is_none() {
        let v = value(&field);
        let (n, inside) = v.map_or((0, false), |v| (v.chars().count(), v.contains(&want)));
        crate::journal::info("quiet", &format!("поле: букв {n}, в ответе {}, ответ внутри {inside}", want.chars().count()));
        return Err("в поле не только ответ");
    }
    if !front() {
        return Err("окно ушло назад");
    }
    crate::clip::press_key(VK_RETURN);
    match until(2000, 60, || Some(value(&field).unwrap_or_default()).filter(|v| *v != want)) {
        Some(_) => Ok(()),
        None => Err("Enter не отправил"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::COLORREF;

    #[test]
    fn тот_ли_чат() {
        let page = bare("Готово, проверки зелёные. Выпускаю PR #276 для всех? Ответить");
        assert!(same_chat(&page, "Выпускаю **PR #276** для всех?"));
        assert!(same_chat(
            &page,
            "Готово, проверки зелёные.\nВыпускаю PR #276 для всех? И ещё что-то обрезанное…"
        ));
        assert!(!same_chat(&page, "Удалить старые снимки из папки?"));
        assert!(!same_chat(&page, "ок"), "слишком коротко, чтобы узнать чат");
        assert!(same_name("Правки острова - Claude", "Правки острова"));
        assert!(!same_name("Правки острова и снега - Claude", "Правки острова"), "похожее название — другой чат");
        assert!(!same_name("New chat - Claude", "New chat"), "таких разговоров много");
        assert_eq!(tight(" да,\r\n конечно\u{200b}"), "да,конечно");
    }

    /// Живое окно Edge вместо чата: ответ должен уйти, а окно — остаться невидимым и вернуться.
    #[test]
    #[ignore = "нужен рабочий стол и Edge — CI запускает отдельным шагом"]
    fn quiet_ответ_уходит_в_окно() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let dir = std::env::temp_dir().join(format!("isle-quiet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("chat.html");
        std::fs::write(
            &page,
            r#"<!doctype html><meta charset=utf-8><title>wait</title><p>Проверки зелёные. Выпускаю <b>новую версию</b> для всех?</p>
            <div id=t contenteditable role=textbox aria-multiline=true style="position:fixed;bottom:20px;width:300px;height:40px;border:1px solid"></div>
            <script>t.onkeydown=e=>{if(e.key=='Enter'){e.preventDefault();document.title='got '+t.innerText.trim();t.innerText=''}}</script>"#,
        )
        .unwrap();
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        let mut run = std::process::Command::new(edge)
            .arg(format!("--app=file:///{}", page.display().to_string().replace('\\', "/")))
            .arg(format!("--user-data-dir={}", dir.join("p").display()))
            .args(["--no-first-run", "--no-default-browser-check"])
            .spawn()
            .unwrap();
        let fits = |e: &str| e == "msedge.exe";
        let h = until(20_000, 200, || windows_of(&fits).into_iter().find(|h| title(*h).contains("wait"))).expect("окно Edge");
        std::thread::sleep(Duration::from_secs(2));
        unsafe {
            // как у Claude: окно «слоистое», а свёрнутым остаётся активным
            SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | WS_EX_LAYERED.0 as isize);
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
            let _ = SetForegroundWindow(h);
            let _ = ShowWindow(h, SW_MINIMIZE);
        }
        std::thread::sleep(Duration::from_secs(1));
        assert!(crate::clip::copy_text(HWND::default(), "да, давай"));
        let press = || unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        };
        let back = unsafe { GetForegroundWindow() };
        let note = |text: &str| Note {
            name: "Другое название".into(),
            text: text.into(),
        };
        // всё это время следим, не показалось ли окно
        let (at, stop) = (h.0 as isize, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let end = stop.clone();
        let watch = std::thread::spawn(move || {
            let (h, mut seen, mut all) = (HWND(at as *mut _), 0, 0);
            while !end.load(std::sync::atomic::Ordering::Relaxed) {
                all += 1;
                if !small(h) && !hidden(h) && !small(h) {
                    seen += 1;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            (seen, all)
        });
        let sent = send(&fits, press, &note("Выпускаю новую версию для всех?"), "да, давай", back);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let (seen, all) = watch.join().unwrap();
        println!("окно видно {seen} раз из {all}");
        let bare_region = || unsafe {
            let r = CreateRectRgn(0, 0, 0, 0);
            let kind = GetWindowRgn(h, r);
            let _ = DeleteObject(r.into());
            kind == RGN_ERROR
        };
        let (got, whole, folded) = (title(h), bare_region(), small(h));
        // чужой разговор: текст вставлен, но не отправлен
        let other = send(&fits, press, &note("Удалить все снимки из папки?"), "нет", back);
        let after = title(h);
        let _ = run.kill();
        let _ = run.wait();
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, Default::default(), Default::default());
        }
        assert_eq!(sent, Sent::Yes);
        assert!(got.contains("got да, давай"), "заголовок: {got}");
        assert!(whole, "окно осталось с пустой областью");
        assert_eq!(seen, 0, "окно мелькнуло");
        assert!(folded, "свёрнутое окно должно свернуться обратно");
        assert_eq!(other, Sent::Shown);
        assert!(after.contains("got да, давай"), "в чужой чат ушло: {after}");
    }
}
