//! Значок в трее: видно, что Isle запущен; меню «Открыть остров / Выйти», левый клик — открыть.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;
pub const CMD_OPEN: usize = 1;
pub const CMD_EXIT: usize = 2;
pub const CMD_SETTINGS: usize = 3;

static ICO: &[u8] = include_bytes!("../assets/app.ico");

/// Иконка нужного размера из .ico: ищем ближайшую не меньше `size` (BMP и PNG внутри .ico поддерживает сама Windows).
pub fn icon(size: i32) -> Option<HICON> {
    let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let mut best: Option<(i32, usize, usize)> = None;
    for i in 0..count {
        let e = 6 + i * 16;
        let w = if ICO[e] == 0 { 256 } else { ICO[e] as i32 };
        let len = u32::from_le_bytes(ICO[e + 8..e + 12].try_into().ok()?) as usize;
        let off = u32::from_le_bytes(ICO[e + 12..e + 16].try_into().ok()?) as usize;
        let better = match best {
            None => true,
            Some((bw, _, _)) => (w >= size && (bw < size || w < bw)) || (bw < size && w > bw),
        };
        if better {
            best = Some((w, off, len));
        }
    }
    let (_, off, len) = best?;
    unsafe { CreateIconFromResourceEx(ICO.get(off..off + len)?, true, 0x30000, size, size, LR_DEFAULTCOLOR).ok() }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

pub fn add(hwnd: HWND, hotkey: &str) {
    let mut d = data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    d.hIcon = icon(size).unwrap_or_default();
    let tip = if hotkey.trim().is_empty() {
        "Isle — чёлка работает".to_string()
    } else {
        format!("Isle — чёлка работает. {} — открыть", hotkey.replace("Space", "Пробел"))
    };
    for (i, c) in tip.encode_utf16().take(d.szTip.len() - 1).enumerate() {
        d.szTip[i] = c;
    }
    unsafe {
        if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
            crate::journal::warn("tray", "значок не добавился");
        }
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
    }
}

/// Меню у курсора. Возвращает выбранную команду (или 0).
pub fn menu(hwnd: HWND) -> usize {
    // без этого меню не слышит клавиш
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
    let no = MENU_ITEM_FLAGS(0);
    let items = [
        (CMD_OPEN as u32, "Открыть остров".to_string(), no),
        (CMD_SETTINGS as u32, "Настройки".into(), no),
        (0, String::new(), no),
        (CMD_EXIT as u32, "Выйти из Isle".into(), no),
    ];
    crate::menu::popup(hwnd, &items) as usize
}

#[cfg(test)]
mod tests {
    #[test]
    fn значок_читается() {
        assert!(super::icon(16).is_some());
        assert!(super::icon(32).is_some());
    }
}
