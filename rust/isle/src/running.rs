//! Приложения с открытыми окнами — для «Снимки из приложений» у папок буфера.

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, TRUE};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING};

const SKIP: [&str; 8] = [
    "explorer",
    "applicationframehost",
    "textinputhost",
    "systemsettings",
    "shellexperiencehost",
    "searchhost",
    "startmenuexperiencehost",
    "lockapp",
];

/// Запущен ли процесс с одним из этих имён файла.
pub fn process(names: &[&str]) -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        let mut found = false;
        while ok && !found {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..n]);
            found = names.iter().any(|x| exe.eq_ignore_ascii_case(x));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Путь к exe запущенной программы; имена строчными и без «.exe», раньше в списке — важнее.
pub fn path_of(names: &[String]) -> Option<String> {
    let mut best: Option<(usize, u32)> = None;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
            let at = names.iter().position(|x| exe.strip_suffix(".exe") == Some(x));
            if let Some(i) = at.filter(|i| best.is_none_or(|b| *i < b.0)) {
                best = Some((i, e.th32ProcessID));
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    crate::audio::exe_of(best?.1)
}

/// Имя процесса (как его запоминает история) и понятное название.
pub struct Running {
    pub process: String,
    pub title: String,
}

/// Описание из exe («Google Chrome»); нет — None.
pub fn description(exe: &str) -> Option<String> {
    property(exe, "FileDescription")
}

/// Название программы из exe.
pub fn product(exe: &str) -> Option<String> {
    property(exe, "ProductName")
}

/// Окно программы, внутри которой запущен процесс: терминала, редактора. Идём от него вверх по родителям.
pub fn window_above(pid: u32) -> Option<HWND> {
    let mut all: Vec<(u32, u32, String)> = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            all.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let (mut p, mut line) = (pid, Vec::new());
    // дальше Проводника — уже не терминал, а рабочий стол
    while let Some(e) = all.iter().find(|e| e.0 == p && p != 0)
        && !e.2.eq_ignore_ascii_case("explorer.exe")
        && !line.contains(&p)
    {
        line.push(p);
        p = e.1;
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 && GetWindow(h, GW_OWNER).is_err() {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                (*(l.0 as *mut Vec<(u32, HWND)>)).push((pid, h));
            }
        }
        TRUE
    }
    let mut wins: Vec<(u32, HWND)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut wins as *mut Vec<(u32, HWND)> as isize));
    }
    line.iter().find_map(|p| wins.iter().find(|w| w.0 == *p).map(|w| w.1))
}

/// Имя процесса без .exe — работает и там, где путь не отдают (античит, права).
pub fn name_of(pid: u32) -> Option<String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok && e.th32ProcessID != pid {
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        ok.then(|| crate::games::process_name(&String::from_utf16_lossy(&e.szExeFile[..n])))
    }
}

fn property(exe: &str, what: &str) -> Option<String> {
    let path = HSTRING::from(exe);
    unsafe {
        let n = GetFileVersionInfoSizeW(&path, None);
        if n == 0 {
            return None;
        }
        let mut data = vec![0u8; n as usize];
        GetFileVersionInfoW(&path, None, n, data.as_mut_ptr().cast()).ok()?;
        let query = |sub: &str| {
            let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
            VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(sub), &mut p, &mut len)
                .as_bool()
                .then_some((p, len))
                .filter(|(p, l)| !p.is_null() && *l > 0)
        };
        // язык описания у каждой программы свой
        let (lang, len) = query(r"\VarFileInfo\Translation")?;
        if len < 4 {
            return None;
        }
        let l = std::slice::from_raw_parts(lang.cast::<u16>(), 2);
        let (text, len) = query(&format!(r"\StringFileInfo\{:04x}{:04x}\{what}", l[0], l[1]))?;
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text.cast::<u16>(), len as usize));
        let s = s.trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

/// Все приложения с видимыми окнами, по алфавиту.
pub fn list() -> Vec<Running> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 && GetWindow(h, GW_OWNER).is_err() {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let pids = &mut *(l.0 as *mut Vec<u32>);
                if pid != 0 && pid != std::process::id() && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        TRUE
    }
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    let mut out: Vec<Running> = Vec::new();
    for exe in pids.into_iter().filter_map(crate::audio::exe_of) {
        let process = Path::new(&exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if process.is_empty() || SKIP.contains(&process.to_lowercase().as_str()) || out.iter().any(|r| r.process.eq_ignore_ascii_case(&process)) {
            continue;
        }
        let title = description(&exe).unwrap_or_else(|| process.clone());
        out.push(Running { process, title });
    }
    out.sort_by_key(|r| r.title.to_lowercase());
    out
}
