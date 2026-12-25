//! Режим выреза: чёрная полоса вверху экрана высотой с чёлку, как у экранов с вырезом.
//! Место под неё просим у Windows, как панель задач, — развёрнутые окна начинаются ниже.

use std::cell::Cell;

use crate::{journal, pill};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const WM_BAR: u32 = WM_USER + 1;
/// Подвинуться: места на экране стали другими.
const WM_MOVE_BAR: u32 = WM_USER + 2;

thread_local! {
    static BAR: Cell<isize> = const { Cell::new(0) };
    static ISLAND: Cell<isize> = const { Cell::new(0) };
    static HIGH: Cell<i32> = const { Cell::new(0) };
    static MOVING: Cell<bool> = const { Cell::new(false) };
}

fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_BAR,
        uEdge: ABE_TOP,
        ..Default::default()
    }
}

/// Включить, выключить или подогнать под масштаб; звать из главного потока. `dpi` — масштаб чёлки.
pub fn apply(island: HWND, on: bool, dpi: u32) {
    let bar = HWND(BAR.get() as *mut _);
    HIGH.set((pill::H * dpi as f64 / 96.0).ceil() as i32);
    ISLAND.set(island.0 as isize);
    match (on, bar.is_invalid()) {
        (true, true) => match open() {
            Some(h) => {
                BAR.set(h.0 as isize);
                place(h);
                journal::info("notch", "режим выреза включён");
            }
            None => journal::warn("notch", "полоса не создана"),
        },
        (true, false) => place(bar),
        (false, false) => {
            BAR.set(0);
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut data(bar));
                let _ = DestroyWindow(bar);
            }
            journal::info("notch", "режим выреза выключен");
        }
        _ => {}
    }
}

fn open() -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let class = w!("IsleNotch");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc); // второй раз класс уже есть — это не ошибка
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let h = CreateWindowExW(ex, class, w!("Isle — вырез"), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None).ok()?;
        SHAppBarMessage(ABM_NEW, &mut data(h));
        Some(h)
    }
}

/// Полоса во всю ширину экрана острова, под самим островом.
fn place(h: HWND) {
    // Windows на перестановку сама присылает «места сменились»
    if MOVING.replace(true) {
        return;
    }
    unsafe {
        let island = HWND(ISLAND.get() as *mut _);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(MonitorFromWindow(island, MONITOR_DEFAULTTOPRIMARY), &mut mi).as_bool() {
            let mut d = data(h);
            d.rc = mi.rcMonitor;
            d.rc.bottom = d.rc.top + HIGH.get();
            SHAppBarMessage(ABM_QUERYPOS, &mut d);
            d.rc.bottom = d.rc.top + HIGH.get();
            SHAppBarMessage(ABM_SETPOS, &mut d);
            let r = d.rc;
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            // чёлка — поверх полосы
            let _ = SetWindowPos(island, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    MOVING.set(false);
}

extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_BAR if wp.0 as u32 == ABN_FULLSCREENAPP => {
                // игра или видео на весь экран — полоса уходит под них
                let after = if lp.0 != 0 { HWND_BOTTOM } else { HWND_TOPMOST };
                let _ = SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                if lp.0 == 0 {
                    let island = HWND(ISLAND.get() as *mut _);
                    let _ = SetWindowPos(island, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            WM_BAR if wp.0 as u32 == ABN_POSCHANGED => place(h),
            WM_DISPLAYCHANGE => {
                // остров сперва встаёт на своё место на новом экране
                let _ = PostMessageW(Some(h), WM_MOVE_BAR, WPARAM(0), LPARAM(0));
            }
            WM_MOVE_BAR => place(h),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            // Проводник перезапустился и забыл про полосу
            m if m == RegisterWindowMessageW(w!("TaskbarCreated")) => {
                SHAppBarMessage(ABM_NEW, &mut data(h));
                place(h);
            }
            _ => return DefWindowProcW(h, msg, wp, lp),
        }
    }
    LRESULT(0)
}
