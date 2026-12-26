//! Тихий ответ в чат Claude или ChatGPT: ответить из уведомления эти программы не дают, поэтому Isle
//! вписывает ответ в поле нужного чата и нажимает «Отправить» через «Специальные возможности» Windows.
//! Окно на это время прозрачное и не активное: клавиатура остаётся у человека, его нажатия в чат не попадут.
//!
//! Отправляем, только если открыт тот самый разговор (по номеру сессии в адресе, а без номера —
//! по тексту уведомления) и в поле стоит ровно ответ. В чужой разговор ничего не пишем, к черновику
//! ответ дописывается в конец — и то и другое без отправки, окно остаётся открытым.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::*;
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

/// Окно, сделанное полностью прозрачным и развёрнутое поверх остальных: свёрнутую или закрытую другими
/// страницу программа усыпляет. Клики проходят насквозь. Пустая область окна не годится: Claude раз за разом
/// возвращает её на место, и окно мелькает. При любом исходе прежняя прозрачность возвращается.
struct Veil {
    h: HWND,
    /// какой прозрачность была; None — окно её не задавало
    old: Option<(COLORREF, u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS)>,
    shown: bool,
    small: bool,
    /// положение окна: свёрнутое помнит, что было развёрнуто на весь экран
    place: WINDOWPLACEMENT,
    /// какое окно было над этим
    above: Option<HWND>,
}

/// Прозрачность окна, если она ему задана.
fn alpha(h: HWND) -> Option<(COLORREF, u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS)> {
    let (mut key, mut a, mut how) = (COLORREF(0), 255, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
    unsafe { GetLayeredWindowAttributes(h, Some(&mut key), Some(&mut a), Some(&mut how)) }.ok()?;
    Some((key, a, how))
}

/// Включить или выключить свойства окна.
fn style(h: HWND, bits: WINDOW_EX_STYLE, on: bool) {
    let bits = bits.0 as isize;
    unsafe {
        let old = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, if on { old | bits } else { old & !bits });
    }
}

impl Veil {
    fn new(h: HWND) -> Option<Veil> {
        let old = alpha(h);
        if old.is_none() {
            if unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } & WS_EX_LAYERED.0 as isize != 0 {
                return None; // прозрачность рисует сама программа — задать её нельзя
            }
            style(h, WS_EX_LAYERED, true);
        }
        let mut place = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetWindowPlacement(h, &mut place) };
        let v = Veil {
            h,
            place,
            old,
            shown: unsafe { IsWindowVisible(h) }.as_bool(),
            small: small(h),
            above: unsafe { GetWindow(h, GW_HWNDPREV) }.ok().filter(|p| !p.is_invalid()),
        };
        if !v.empty() {
            return None;
        }
        style(h, WS_EX_TRANSPARENT, true);
        unsafe {
            if v.small || !v.shown {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            }
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        Some(v)
    }

    fn empty(&self) -> bool {
        unsafe { SetLayeredWindowAttributes(self.h, COLORREF(0), 0, LWA_ALPHA) }.is_ok()
    }

    /// Программа могла вернуть окну обычный вид, когда разворачивала его, — прячем снова.
    fn hold(&self) {
        if !hidden(self.h) {
            self.empty();
        }
    }

    /// Больше не поверх всех окон.
    fn lower(&self) {
        let _ = unsafe { SetWindowPos(self.h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }

    /// Вернуть окно туда, где оно было до ответа.
    fn back(&self) {
        self.lower();
        unsafe {
            if !self.shown {
                let _ = ShowWindow(self.h, SW_HIDE);
            } else if self.small {
                let mut p = self.place;
                p.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
                let _ = SetWindowPlacement(self.h, &p);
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
        style(self.h, WS_EX_TRANSPARENT, false);
        unsafe {
            // ноль мог остаться от прошлого раза, если Isle закрыли посреди ответа
            let (key, a, how) = self.old.filter(|o| o.1 > 0).unwrap_or((COLORREF(0), 255, LWA_ALPHA));
            let _ = SetLayeredWindowAttributes(self.h, key, a, how);
            if self.old.is_none() {
                style(self.h, WS_EX_LAYERED, false);
            }
            let _ = RedrawWindow(Some(self.h), None, None, RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN);
        }
    }
}

/// Окно полностью прозрачное — на экране его нет.
fn hidden(h: HWND) -> bool {
    alpha(h).is_some_and(|a| a.1 == 0 && a.2.contains(LWA_ALPHA))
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
                UIA_ClassNamePropertyId,
                UIA_IsKeyboardFocusablePropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                cache.AddProperty(p)?;
            }
            let all = ui.CreateTrueCondition()?;
            Ok(Eyes { ui, cache, all })
        }
    }

    /// Кнопка «Отправить» у поля: из похожих по названию — ближайшая.
    fn button(&self, h: HWND, field: &IUIAutomationElement) -> windows::core::Result<Option<IUIAutomationElement>> {
        unsafe {
            let at = field.CurrentBoundingRectangle()?;
            let list = self.ui.ElementFromHandle(h)?.FindAllBuildCache(TreeScope_Descendants, &self.all, &self.cache)?;
            let mut best = None;
            for i in 0..list.Length()? {
                let e = list.GetElement(i)?;
                if e.CachedControlType()? != UIA_ButtonControlTypeId {
                    continue;
                }
                let name = String::from_utf16_lossy(&e.CachedName()?).to_lowercase();
                if name.starts_with("send") || name.starts_with("отправить") {
                    let r = e.CachedBoundingRectangle()?;
                    let far = (r.bottom - at.bottom).abs() + (r.right - at.right).abs();
                    if best.as_ref().is_none_or(|b: &(i32, _)| far < b.0) {
                        best = Some((far, e));
                    }
                }
            }
            Ok(best.map(|b| b.1))
        }
    }

    /// Что в окне сейчас.
    fn look(&self, h: HWND) -> windows::core::Result<Page> {
        unsafe {
            let list = self.ui.ElementFromHandle(h)?.FindAllBuildCache(TreeScope_Descendants, &self.all, &self.cache)?;
            let (mut text, mut id, mut low, mut lowest) = (String::new(), None, i32::MIN, None);
            // поле чата — редактор ProseMirror; у сессий Claude Code оно ещё и названо «Prompt»
            let (mut named, mut chat) = (Vec::new(), Vec::new());
            for i in 0..list.Length()? {
                let e = list.GetElement(i)?;
                let kind = e.CachedControlType()?;
                if kind == UIA_TextControlTypeId {
                    text.push_str(&bare(&String::from_utf16_lossy(&e.CachedName()?)));
                } else if kind == UIA_DocumentControlTypeId {
                    id = id.or_else(|| crate::cloud::any_session(&value(&e)?));
                } else if kind == UIA_EditControlTypeId && e.CachedIsKeyboardFocusable()?.as_bool() {
                    if String::from_utf16_lossy(&e.CachedClassName()?).contains("ProseMirror") {
                        if String::from_utf16_lossy(&e.CachedName()?) == "Prompt" {
                            named.push(e.clone());
                        }
                        chat.push(e.clone());
                    }
                    let bottom = e.CachedBoundingRectangle()?.bottom;
                    if bottom > low {
                        (lowest, low) = (Some(e), bottom);
                    }
                }
            }
            let field = one(named, one(chat, lowest));
            Ok(Page { text, id, field })
        }
    }
}

/// Единственное из полей; ни одного — `other`. Несколько (разделённое окно) — которое из них наше, не угадываем.
fn one<T>(mut v: Vec<T>, other: Option<T>) -> Option<T> {
    match v.len() {
        0 => other,
        1 => v.pop(),
        _ => None,
    }
}

/// Окно программы: текст (буквы и цифры подряд), номер открытой сессии из адреса, поле ввода.
struct Page {
    text: String,
    id: Option<String>,
    field: Option<IUIAutomationElement>,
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

/// Подождать, не давая окну показаться: программа может вернуть ему обычный вид.
fn nap(ms: u64, hold: &dyn Fn()) {
    let _ = until(ms, 5, || {
        hold();
        None::<()>
    });
}

/// Уведомление: название разговора и текст.
pub struct Note {
    pub name: String,
    pub text: String,
    /// номер сессии Claude, если известен
    pub id: Option<String>,
}

const DRAFT: &str = "в поле черновик, ответ дописан в конец";

/// Отправить `text` (он уже в буфере обмена) в чат, куда ведёт уведомление `note`.
/// `press` открывает чат, `back` — окно, где человек работает.
pub fn send(fits: &dyn Fn(&str) -> bool, press: impl FnOnce(), note: &Note, text: &str, back: HWND) -> Sent {
    let front = || unsafe { GetForegroundWindow() };
    // программа и так перед глазами — прятать нечего
    let open = owned(front(), fits) && !small(front());
    let veils: Vec<Veil> = if open {
        Vec::new()
    } else {
        windows_of(fits).into_iter().filter_map(Veil::new).collect()
    };
    let count = veils.len();
    // свёрнутая программа бывает активной сама — тогда клавиатуру отдаём рабочему столу
    let home = Some(back)
        .filter(|b| unsafe { IsWindow(Some(*b)) }.as_bool() && !small(*b) && !owned(*b, fits))
        .unwrap_or_else(|| unsafe { GetShellWindow() });
    let hold = || {
        veils.iter().for_each(Veil::hold);
        // программа, открывая чат, выходит вперёд — сразу возвращаем человека туда, где он был
        if count > 0 && owned(front(), fits) {
            let _ = unsafe { SetForegroundWindow(home) };
        }
    };
    let mut press = Some(press);
    let mut h = if open { Some(front()) } else { veils.first().map(|v| v.h) };
    if h.is_none() {
        // программа закрыта: запустится сама, прятать её поздно
        press.take().into_iter().for_each(|p| p());
        h = until(8000, 50, || windows_of(fits).into_iter().find(|h| !small(*h)));
    }
    let Some(h) = h else {
        crate::journal::info("quiet", "окна программы нет");
        return Sent::No;
    };
    let why = match write(h, note, text, &hold, press) {
        Ok(()) => {
            veils.iter().for_each(Veil::back);
            crate::journal::info("quiet", &format!("ответ отправлен, спрятано окон {count}"));
            return Sent::Yes;
        }
        Err(e) => e,
    };
    veils.iter().for_each(Veil::lower);
    drop(veils);
    let _ = unsafe { SetForegroundWindow(h) };
    if why == DRAFT {
        append(h);
    }
    crate::journal::info("quiet", &format!("сам не отправил: {why}; окно открыто"));
    Sent::Shown
}

/// Дописать ответ из буфера в конец черновика; окно уже на виду.
fn append(h: HWND) {
    let field = Eyes::new().and_then(|e| e.look(h)).ok().and_then(|p| p.field);
    let Some(f) = field else { return };
    let _ = unsafe { f.SetFocus() };
    if until(1000, 40, || unsafe { f.CurrentHasKeyboardFocus() }.ok().filter(|b| b.as_bool())).is_some() && unsafe { GetForegroundWindow() } == h {
        crate::clip::press_end();
        crate::clip::paste_into(h.0 as isize);
    }
}

/// Написать и отправить; ошибка — на чём остановились. `press` нужен, только если открыт другой разговор.
fn write(h: HWND, note: &Note, text: &str, hold: &dyn Fn(), mut press: Option<impl FnOnce()>) -> Result<(), &'static str> {
    let Ok(eyes) = Eyes::new() else {
        return Err("нет доступа к окну");
    };
    let (mut seen, mut tries, mut size) = (0, 0, 0);
    let (mut by_id, mut by_text, mut by_name, mut has) = (false, false, false, false);
    let began = Instant::now();
    // программа ещё переключает разговоры: верим странице, только если видим его дважды подряд
    let field = until(8000, 0, || {
        nap(250, hold);
        tries += 1;
        let Page { text: page, id, field } = eyes.look(h).ok()?;
        (by_text, by_name) = (same_chat(&page, &note.text), same_name(&title(h), &note.name));
        by_id = note.id.is_some() && id == note.id;
        (size, has) = (page.chars().count(), field.is_some());
        // номер известен — верим только ему: похожие тексты бывают в разных сессиях
        let ours = if note.id.is_some() { by_id } else { by_text || by_name };
        seen = if ours { seen + 1 } else { 0 };
        // окно только что проснулось: первому взгляду не верим
        if !ours
            && tries >= 2
            && let Some(p) = press.take()
        {
            p();
        }
        field.filter(|_| seen >= 2)
    });
    crate::journal::info(
        "quiet",
        &format!(
            "чат: проходов {tries}, {} мс, букв {size}, по номеру {by_id}, по тексту {by_text}, по названию {by_name}, поле {has}",
            began.elapsed().as_millis()
        ),
    );
    let Some(field) = field else {
        return Err("нужный чат не найден");
    };
    // пустым считаем только то, что прочиталось пустым
    if value(&field).is_none_or(|v| !v.is_empty()) {
        return Err(DRAFT);
    }
    let want = tight(text);
    let put = unsafe { field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }.and_then(|v| unsafe { v.SetValue(&text.into()) });
    if put.is_err() {
        return Err("поле не приняло ответ");
    }
    let stands = || value(&field).filter(|v| *v == want);
    // кнопка появляется, когда в поле есть текст
    let button = until(2000, 0, || {
        nap(100, hold);
        stands()?;
        eyes.button(h, &field)
            .ok()
            .flatten()
            .filter(|b| unsafe { b.CurrentIsEnabled() }.is_ok_and(|e| e.as_bool()))
    });
    let Some(button) = button else {
        return Err("нет кнопки «Отправить» или в поле не только ответ");
    };
    let click = unsafe { button.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) };
    if stands().is_none() || click.and_then(|c| unsafe { c.Invoke() }).is_err() {
        return Err("кнопка «Отправить» не нажалась");
    }
    let gone = until(3000, 0, || {
        nap(60, hold);
        Some(value(&field).unwrap_or_default()).filter(|v| *v != want)
    });
    gone.map(|_| ()).ok_or("ответ остался в поле")
}

#[cfg(test)]
mod tests {
    use super::*;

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
            <button id=s aria-label=Send style="position:fixed;bottom:20px;left:340px">→</button>
            <script>s.onclick=e=>{document.title='got '+t.innerText.trim();t.innerText=''}</script>"#,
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
            id: None,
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
        let (got, whole, folded) = (title(h), alpha(h).is_some_and(|a| a.1 == 255), small(h));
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
        assert!(whole, "окно осталось прозрачным");
        assert_eq!(seen, 0, "окно мелькнуло");
        assert!(folded, "свёрнутое окно должно свернуться обратно");
        assert_eq!(other, Sent::Shown);
        assert!(after.contains("got да, давай"), "в чужой чат ушло: {after}");
    }
}
