//! Горячие клавиши. Строки — в формате C#-версии («Ctrl+Alt+Space», «Escape»): имена клавиш как в WPF `Key`.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub const HK_TOGGLE: i32 = 1;
pub const HK_BAR: i32 = 2;
pub const HK_CLIPBOARD: i32 = 3;
pub const HK_SHOT: i32 = 4;
pub const HK_VOICE: i32 = 5;
pub const HK_COMMAND: i32 = 6;
pub const HK_RECORD: i32 = 8;

/// Разобрать сочетание: (модификаторы, виртуальная клавиша). Без модификатора допускаются только Esc и F1–F24
/// (`allow_single`): буква или пробел мешали бы печатать.
pub fn parse(gesture: &str, allow_single: bool) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    let parts: Vec<&str> = gesture.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() < if allow_single { 1 } else { 2 } {
        return None;
    }
    for p in parts {
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "windows" => mods |= MOD_WIN,
            k => {
                if key.is_some() {
                    return None;
                }
                key = Some(vk(k)?);
            }
        }
    }
    let key = key?;
    let is_f = (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&key);
    if mods.0 == 0 && !(allow_single && (key == VK_ESCAPE.0 as u32 || is_f)) {
        return None;
    }
    Some((mods, key))
}

/// Имя клавиши WPF → код виртуальной клавиши.
fn vk(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphabetic() {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    // цифры в WPF — D0…D9, на цифровом блоке — NumPad0…NumPad9
    if b.len() == 2 && b[0] == b'd' && b[1].is_ascii_digit() {
        return Some(b[1] as u32);
    }
    if let Some(n) = name.strip_prefix("numpad").and_then(|d| d.parse::<u32>().ok())
        && n <= 9
    {
        return Some(VK_NUMPAD0.0 as u32 + n);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|d| d.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(VK_F1.0 as u32 + n - 1);
    }
    let k = match name {
        "space" => VK_SPACE,
        "escape" | "esc" => VK_ESCAPE,
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "back" | "backspace" => VK_BACK,
        "insert" => VK_INSERT,
        "delete" => VK_DELETE,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "prior" => VK_PRIOR,
        "pagedown" | "next" => VK_NEXT,
        "left" => VK_LEFT,
        "up" => VK_UP,
        "right" => VK_RIGHT,
        "down" => VK_DOWN,
        "oemtilde" | "oem3" => VK_OEM_3,
        "oemminus" => VK_OEM_MINUS,
        "oemplus" => VK_OEM_PLUS,
        "oemcomma" => VK_OEM_COMMA,
        "oemperiod" => VK_OEM_PERIOD,
        _ => return None,
    };
    Some(k.0 as u32)
}

/// Сочетания, которые держит другая программа, — настройки помечают их.
static TAKEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn taken(id: i32) -> bool {
    (0..32).contains(&id) && TAKEN.load(std::sync::atomic::Ordering::Relaxed) & (1 << id) != 0
}

fn mark(id: i32, on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    if (0..32).contains(&id) {
        _ = if on {
            TAKEN.fetch_or(1 << id, Relaxed)
        } else {
            TAKEN.fetch_and(!(1 << id), Relaxed)
        };
    }
}

/// Зарегистрировать глобальное сочетание. Занято другой программой — пишем в журнал и живём дальше.
pub fn register(hwnd: HWND, id: i32, name: &str, gesture: &str) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    // настройки применяются при каждой их смене — пишем, только когда у сочетания что-то поменялось
    static SAID: Mutex<Option<HashMap<i32, (String, bool)>>> = Mutex::new(None);
    let news = |ok: bool| {
        let mut s = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let now = (gesture.to_string(), ok);
        s.get_or_insert_default().insert(id, now.clone()) != Some(now)
    };
    mark(id, false);
    let Some((mods, key)) = parse(gesture, false) else {
        if news(false) && !gesture.trim().is_empty() {
            crate::journal::warn("hotkey", &format!("{name}: не разобрать сочетание {gesture}"));
        }
        return;
    };
    match unsafe { RegisterHotKey(Some(hwnd), id, mods | MOD_NOREPEAT, key) } {
        Ok(()) if news(true) => crate::journal::info("hotkey", &format!("{name}: {gesture}")),
        Ok(()) => {}
        Err(e) => {
            mark(id, true);
            if news(false) {
                crate::journal::warn("hotkey", &format!("{name}: {gesture} занято ({})", e.code()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn сочетания() {
        assert_eq!(parse("Ctrl+Alt+Space", false), Some((MOD_CONTROL | MOD_ALT, VK_SPACE.0 as u32)));
        assert_eq!(parse("Ctrl+Alt+K", false), Some((MOD_CONTROL | MOD_ALT, 'K' as u32)));
        assert_eq!(parse("Shift+F5", false), Some((MOD_SHIFT, VK_F5.0 as u32)));
        assert_eq!(parse("Ctrl+D1", false), Some((MOD_CONTROL, '1' as u32)));
    }

    #[test]
    fn одиночные_клавиши() {
        assert_eq!(parse("Escape", true), Some((HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32)));
        assert_eq!(parse("F12", true), Some((HOT_KEY_MODIFIERS(0), VK_F12.0 as u32)));
        assert_eq!(parse("K", true), None); // буква мешала бы печатать
        assert_eq!(parse("Escape", false), None);
        assert_eq!(parse("Ctrl+K+L", false), None);
        assert_eq!(parse("", true), None);
    }
}
