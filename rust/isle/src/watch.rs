//! Что на переднем плане: полноэкранное окно (остров прячется) и игра (в чёлке — нагрузка компьютера).
//! Как `SystemWatchers` и `GameDetector` C#-версии. Внутрь чужих процессов не заглядываем — только путь и класс окна.

use std::collections::HashSet;
use std::time::Instant;

use crate::games::Verdict;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PWSTR, w};

/// Точно не игры, даже если Windows записала их в «игры» или они лежат в папке Steam.
const NOT_GAMES: &str = " chrome msedge firefox opera opera_gx brave vivaldi browser yandex zen arc telegram discord slack \
    whatsapp zoom teams ms-teams spotify vlc mpc-hc64 mpc-hc mpc-be64 potplayermini64 potplayer mpv wmplayer \
    microsoft.media.player video.ui powerpnt winword excel acrobat code devenv rider64 blender photoshop krita aseprite \
    obs64 obs32 steam steamwebhelper epicgameslauncher losslessscaling robloxstudiobeta wallpaper32 wallpaper64 \
    wallpaperengine ui32 soundpad driverbooster fences explorer isle ";

const GAME_FOLDERS: [&str; 12] = [
    r"\steamapps\common\",
    r"\epic games\",
    r"\riot games\",
    r"\rockstar games\",
    r"\gog galaxy\games\",
    r"\gog games\",
    r"\ubisoft game launcher\games\",
    r"\ea games\",
    r"\origin games\",
    r"\xboxgames\",
    r"\battlestate games\",
    r"\roblox\versions\",
];

/// Окна игровых движков: такой класс бывает и у программ, поэтому только на весь экран.
const ENGINES: [&str; 7] = ["unitywndclass", "unrealwindow", "sdl_app", "valve001", "glfw30", "lwjgl", "cryengine"];

/// Растягивают окно на весь экран, но это рабочий стол: обои, виджеты.
const DESKTOP: [&str; 16] = [
    "explorer",
    "fences",
    "desktopfences",
    "stardock",
    "objectdock",
    "start11",
    "rainmeter",
    "wallpaper",
    "lively",
    "deskscapes",
    "nimi places",
    "tidytabs",
    "groupy",
    "displayfusion",
    "translucenttb",
    "roundedtb",
];

#[derive(Clone, Default, PartialEq)]
pub struct Front {
    /// окно занимает весь экран
    pub full: bool,
    /// процесс игры
    pub game: Option<String>,
}

#[derive(Default)]
pub struct Watch {
    pub front: Front,
    /// окно и сколько раз его уже проверили
    seen: (isize, u32),
    at: Option<Instant>,
    /// игры, которые узнала сама Windows (Game Bar)
    known: HashSet<String>,
    known_at: Option<Instant>,
    /// каким был список игр при прошлой проверке
    list: u32,
}

impl Watch {
    /// Раз в полсекунды. `true` — на переднем плане что-то поменялось.
    pub fn poll(&mut self) -> bool {
        if self.at.is_some_and(|t| t.elapsed().as_millis() < 500) {
            return false;
        }
        self.at = Some(Instant::now());
        let fg = unsafe { GetForegroundWindow() };
        if fg.0 as isize != self.seen.0 {
            self.seen = (fg.0 as isize, 0);
        }
        // список игр поменялся — смотрим заново, не дожидаясь срока
        let list = crate::games::version();
        if std::mem::replace(&mut self.list, list) != list {
            self.seen.1 = 0;
        }
        self.seen.1 += 1;
        // сменилось окно — смотрим сразу и ещё пару секунд (игра не сразу на весь экран), дальше раз в 5 секунд
        if self.seen.1 > 5 && !self.seen.1.is_multiple_of(10) {
            return false;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
        // впереди сам остров — игра никуда не делась
        if fg.is_invalid() || pid == unsafe { GetCurrentProcessId() } {
            return false;
        }
        let path = crate::audio::exe_of(pid).unwrap_or_default().to_lowercase();
        let name = if path.is_empty() {
            crate::running::name_of(pid).unwrap_or_default().to_lowercase()
        } else {
            name_of(&path).to_string()
        };
        let mut cls = [0u16; 128];
        let n = unsafe { GetClassNameW(fg, &mut cls) } as usize;
        let cls = String::from_utf16_lossy(&cls[..n]).to_lowercase();
        let state = unsafe { SHQueryUserNotificationState() }.unwrap_or_default();
        let d3d = state == QUNS_RUNNING_D3D_FULL_SCREEN;
        let full = d3d || state == QUNS_PRESENTATION_MODE || covers(fg, &cls, &name);
        let signs = is_game(&path, &cls, full, full && d3d, self.known_to_windows(&path));
        // сначала слово пользователя, потом найденное в магазинах (кроме браузера в папке игры), потом приметы
        let game = match crate::games::verdict(&path, &name) {
            Verdict::Disabled => false,
            Verdict::Manual => true,
            Verdict::Found if !not_game(&name) => true,
            _ => signs && !(path.is_empty() && not_game(&name)),
        };
        let now = Front {
            full,
            game: game.then_some(name),
        };
        if now == self.front {
            return false;
        }
        crate::journal::info("watch", &format!("полноэкранное: {}, игра: {}", now.full, now.game.is_some()));
        self.front = now;
        true
    }

    fn known_to_windows(&mut self, path: &str) -> bool {
        if !self.known.contains(path) && self.known_at.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            (self.known, self.known_at) = (game_bar(), Some(Instant::now()));
        }
        !path.is_empty() && self.known.contains(path)
    }
}

fn name_of(path: &str) -> &str {
    let n = path.rsplit('\\').next().unwrap_or("");
    n.strip_suffix(".exe").unwrap_or(n)
}

/// Точно не игра — по имени процесса.
pub fn not_game(name: &str) -> bool {
    NOT_GAMES.contains(&format!(" {} ", name.to_lowercase()))
}

/// `path` и `class` — строчными буквами.
fn is_game(path: &str, class: &str, full: bool, exclusive: bool, known: bool) -> bool {
    if not_game(name_of(path)) {
        return false;
    }
    exclusive || known || GAME_FOLDERS.iter().any(|f| path.contains(f)) || full && ENGINES.iter().any(|e| class.starts_with(e))
}

fn covers(fg: HWND, class: &str, name: &str) -> bool {
    if matches!(class, "workerw" | "progman" | "shell_traywnd" | "shell_secondarytraywnd") || DESKTOP.iter().any(|d| name.starts_with(d)) {
        return false;
    }
    unsafe {
        // обычное окно, развёрнутое при скрытой панели задач, — не игра и не видео
        if IsZoomed(fg).as_bool() && GetWindowLongPtrW(fg, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0 {
            return false;
        }
        let mut r = RECT::default();
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(fg, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

fn game_bar() -> HashSet<String> {
    const KEY: &str = r"System\GameConfigStore\Children";
    let mut out = HashSet::new();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(KEY), None, KEY_READ, &mut root).is_err() {
            return out;
        }
        for i in 0.. {
            let mut buf = [0u16; 256];
            let mut n = buf.len() as u32;
            if RegEnumKeyExW(root, i, Some(PWSTR(buf.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            let sub = HSTRING::from_wide(&buf[..n as usize]);
            let mut exe = [0u16; 1024];
            let mut size = size_of_val(&exe) as u32;
            let to = Some(exe.as_mut_ptr().cast());
            if RegGetValueW(root, &sub, w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, to, Some(&mut size)).is_ok() {
                let len = exe.iter().position(|c| *c == 0).unwrap_or(0);
                out.insert(String::from_utf16_lossy(&exe[..len]).to_lowercase());
            }
        }
        let _ = RegCloseKey(root);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn приметы_игр() {
        let steam = r"d:\steamapps\common\game\game.exe";
        assert!(is_game(steam, "", false, false, false));
        assert!(!is_game(r"d:\steamapps\common\wallpaper_engine\wallpaper64.exe", "", true, true, true));
        assert!(is_game(r"c:\x\a.exe", "unitywndclass", true, false, false));
        assert!(!is_game(r"c:\x\a.exe", "unitywndclass", false, false, false));
        assert!(!is_game(r"c:\chrome\chrome.exe", "chrome_widgetwin_1", true, false, false));
    }
}
