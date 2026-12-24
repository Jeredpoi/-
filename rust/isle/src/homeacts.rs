//! Что делают кнопки «Главной» за пределами вкладки: меню источников и устройств, ярлыки, инструменты.

use std::path::Path;

use crate::capture::Mode;
use crate::island::State;
use crate::shots::{self, Tool};
use crate::{App, appcatalog, clip, home, journal, launcher, media, panel, theme, toast};
use serde_json::{Map, Value};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED};
use windows::core::{GUID, PCWSTR, PWSTR, w};

const ERASER: &str = "M9 19.5h10.5M5 13.5l8-8a1.5 1.5 0 0 1 2.1 0l3.4 3.4a1.5 1.5 0 0 1 0 2.1L11 19.5H9l-4-4a1.4 1.4 0 0 1 0-2zM9 9.5l5 5";
pub const RECORD: &str = "M4.5 6.5h9A1.5 1.5 0 0 1 15 8v8a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 3 16V8a1.5 1.5 0 0 1 1.5-1.5zM15 10.5l6-3.5v10l-6-3.5";
const SPEAKER: &str = "M4 9.5h3l4.5-4v13L7 14.5H4zM15 9a4 4 0 0 1 0 6M17.8 6.5a7.5 7.5 0 0 1 0 11";
/// Ярлыков в нижней строке — не больше.
const MAX_SHORTCUTS: usize = 16;
/// Сколько ждать сворачивания панели перед снимком, мс.
pub const COLLAPSE_MS: u64 = 420;

const NONE: MENU_ITEM_FLAGS = MENU_ITEM_FLAGS(0);

fn check(on: bool) -> MENU_ITEM_FLAGS {
    if on { MF_CHECKED } else { NONE }
}

/// Ярлыки из settings.json (`Launcher` — как в C#).
pub fn shortcuts_of(s: &crate::settings::Settings) -> Vec<String> {
    s.rest
        .get("Launcher")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn has(list: &[String], p: &str) -> bool {
    list.iter().any(|x| x.to_lowercase() == p.to_lowercase())
}

/// Ярлыки и программы с рабочего стола — своего и общего, по алфавиту, без повторов.
fn desktop() -> Vec<String> {
    let dir = |id: &GUID| unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for d in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].into_iter().filter_map(dir) {
        for f in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = f.path();
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !matches!(ext.as_str(), "lnk" | "url" | "exe" | "appref-ms") {
                continue;
            }
            let name = stem(&p.to_string_lossy());
            if !out.iter().any(|(n, _)| n.to_lowercase() == name.to_lowercase()) {
                out.push((name, p.to_string_lossy().into_owned()));
            }
        }
    }
    out.sort_by_key(|(n, _)| n.to_lowercase());
    out.into_iter().map(|(_, p)| p).collect()
}

/// Имя файла без папки и расширения.
pub fn stem(p: &str) -> String {
    Path::new(p)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string())
}

/// Обычный выбор папки; None — отменили.
fn pick_folder(hwnd: HWND) -> Option<String> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR)
            .ok()?;
        let _ = d.SetTitle(w!("Добавить папку в остров"));
        d.Show(Some(hwnd)).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Выбор нескольких файлов.
pub fn pick_files(hwnd: HWND, filter: &str, title: &str) -> Vec<String> {
    pick(hwnd, filter, title, OPEN_FILENAME_FLAGS(0))
}

fn pick(hwnd: HWND, filter: &str, title: &str, more: OPEN_FILENAME_FLAGS) -> Vec<String> {
    let mut buf = vec![0u16; 32_768];
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_ALLOWMULTISELECT | OFN_EXPLORER | more,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return Vec::new();
    }
    // один файл — полный путь; несколько — папка и имена через ноль
    let parts: Vec<String> = buf.split(|&c| c == 0).take_while(|p| !p.is_empty()).map(String::from_utf16_lossy).collect();
    match parts.as_slice() {
        [dir, names @ ..] if !names.is_empty() => names.iter().map(|n| Path::new(dir).join(n).to_string_lossy().into_owned()).collect(),
        _ => parts,
    }
}

impl App {
    pub fn home_act(&mut self, act: home::Act) {
        use home::Act;
        match act {
            Act::None => {}
            Act::Media(cmd) => self.media_cmd(cmd),
            Act::Paste(i) => self.paste_clip(i, false),
            Act::OpenClipboard => {
                self.wake();
                self.island.panel.select(panel::CLIP);
            }
            Act::Settings => crate::settings_window::open(self.hwnd),
            Act::Sources => self.with_menu(Self::sources_menu),
            Act::Devices => self.with_menu(Self::devices_menu),
            Act::LauncherAdd => match self.with_menu(Self::shortcuts_menu) {
                0 => {}
                n => self.shortcuts_pick(n),
            },
            Act::Launch(p) => {
                self.collapse();
                appcatalog::launch(&p);
            }
            Act::Site(url) => {
                crate::cliptab::shell(url, None);
            }
            Act::Voice => self.voice_toggle(),
            Act::Tool(i) => self.tool(i),
        }
    }

    /// Раскрыть остров на вкладке, с фокусом: иначе Esc и ввод до неё не дойдут.
    pub fn show_tab(&mut self, i: usize) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd);
        }
        self.wake();
        if self.island.state != State::Expanded {
            self.island.expand();
            self.begin_anim();
        }
        self.island.panel.select(i);
        self.dirty = true;
    }

    pub fn media_cmd(&self, cmd: media::Cmd) {
        if let Some(m) = &self.media {
            m.send(cmd);
        }
    }

    pub fn collapse(&mut self) {
        self.wake();
        self.island.panel.notes.flush();
        self.island.collapse();
        self.begin_anim();
    }

    /// Инструменты сетки — по порядку кнопок.
    pub fn tool(&mut self, i: u8) {
        let shot = |app: &mut App, t| {
            app.collapse();
            shots::start_tool(t, COLLAPSE_MS);
        };
        journal::debug("home", &format!("инструмент {i}"));
        match i {
            0 => shot(self, Tool::Area(Mode::Region)),
            1 => shot(self, Tool::Full),
            2 => shot(self, Tool::Area(Mode::Ocr)),
            3 => shot(self, Tool::Area(Mode::Qr)),
            4 => shot(self, Tool::Area(Mode::Pipette)),
            5 => self.clean_text(),
            6 => self.record(),
            _ => {
                self.collapse();
                launcher::show();
            }
        }
    }

    /// «Чистый текст»: в буфере остаётся только текст, без шрифтов и цветов.
    fn clean_text(&mut self) {
        let text = clip::paste_text(self.hwnd).filter(|t| !t.is_empty());
        let (title, sub, ok) = match text {
            Some(t) if clip::copy_text(self.hwnd, &t) => ("Форматирование убрано", format!("{} симв. — вставляй", t.chars().count()), true),
            Some(_) => ("Буфер обмена занят", "Другая программа его не отпускает — попробуй ещё раз".into(), false),
            None => (
                if unsafe { IsClipboardFormatAvailable(CF_DIB.0 as u32) }.is_ok() {
                    "В буфере картинка"
                } else {
                    "В буфере нет текста"
                },
                "Скопируй текст и нажми снова — шрифты и цвета уберутся".into(),
                false,
            ),
        };
        self.said(title, &sub, ERASER, ok);
    }

    /// Плашка-итог: получилось или нет. Панель сворачивается — плашка видна сразу.
    pub fn said(&mut self, title: &str, sub: &str, icon: &'static str, ok: bool) {
        if self.island.state == State::Expanded && !self.island.panel.pinned {
            self.collapse();
        }
        self.show_status(toast::Status {
            title: title.into(),
            sub: sub.into(),
            icon,
            accent: if ok { theme::status::SUCCESS } else { theme::status::ERROR },
            action: toast::Action::None,
            ms: if ok { 3500 } else { 4000 },
            important: true,
        });
    }

    fn sources_menu(&mut self) {
        let info = self.island.panel.home.info.clone();
        let mut items = vec![
            (1, "Автоматически — что играет".to_string(), check(info.preferred.is_none())),
            (0, String::new(), NONE),
        ];
        if info.list.is_empty() {
            items.push((2, "Музыка нигде не открыта".into(), MF_GRAYED));
        }
        for (i, s) in info.list.iter().enumerate() {
            let mut t = format!("{}{}", if s.playing { "▶ " } else { "" }, s.name);
            if !s.title.is_empty() {
                t += "  ·  ";
                t.extend(s.title.chars().take(50));
            }
            // «&» в меню — подчёркивание следующей буквы
            items.push((10 + i as u32, t.replace('&', "&&"), check(info.preferred.as_deref() == Some(&s.id))));
        }
        let queue = crate::spotify::queue();
        if !queue.is_empty() {
            items.push((0, String::new(), NONE));
            items.push((2, "Дальше в Spotify".into(), MF_GRAYED));
        }
        for (i, t) in queue.iter().enumerate() {
            let name: String = if t.artist.is_empty() {
                t.title.clone()
            } else {
                format!("{}  ·  {}", t.title, t.artist)
            };
            items.push((100 + i as u32, name.chars().take(60).collect::<String>().replace('&', "&&"), NONE));
        }
        let pics = info
            .list
            .iter()
            .enumerate()
            .map(|(i, s)| (10 + i as u32, crate::icons::app(&s.name, &s.id)))
            .collect();
        match crate::menu::popup_pics(self.hwnd, items, pics) {
            1 => self.media_cmd(media::Cmd::Choose(None)),
            n if n >= 100 => self.media_cmd(media::Cmd::Skip(n - 99)),
            n if n >= 10 => {
                if let Some(s) = info.list.get(n as usize - 10) {
                    self.media_cmd(media::Cmd::Choose(Some(s.id.clone())));
                }
            }
            _ => {}
        }
    }

    pub fn devices_menu(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        let (cx, cy, cw, ch) = if self.island.panel.current == crate::panel::CONTROLS {
            crate::controls::OUTPUT_AT
        } else {
            crate::home::OUTPUT_AT
        };
        let ((ox, oy), (bx, by)) = (self.island.panel_origin(), crate::panel::Panel::body(0.0, 0.0));
        let s = crate::island::DPI.load(Relaxed) as f32 / 96.0;
        let px = |v: f32, from: i32| from + (v * s).round() as i32;
        let (l, t) = (ox - bx + cx, oy - by + cy);
        let at = windows::Win32::Foundation::RECT {
            left: px(l, self.origin.0),
            top: px(t, self.origin.1),
            right: px(l + cw, self.origin.0),
            bottom: px(t + ch, self.origin.1),
        };
        let audio = &mut self.island.panel.home.audio;
        let list = audio.devices();
        let mut items: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(i, (id, name))| (10 + i as u32, name.replace('&', "&&"), check(id == audio.device())))
            .collect();
        if items.is_empty() {
            items.push((1, "Устройств вывода нет".into(), MF_GRAYED));
        }
        let n = crate::menu::popup_at(self.hwnd, at, items);
        if let Some((id, _)) = (n as usize).checked_sub(10).and_then(|i| list.get(i))
            && id != audio.device()
            && !audio.set_device(id)
        {
            journal::warn("audio", "устройство вывода не переключилось");
            self.status(
                "Устройство не переключилось",
                "Windows не разрешила — выбери его в настройках звука",
                SPEAKER,
                3500,
            );
        }
    }

    /// «+»: ярлыки с рабочего стола со значками и галочками (можно отметить несколько подряд), выбор файлов и папки.
    /// Возвращает 1 — выбрать файлы, 2 — папку.
    fn shortcuts_menu(&mut self) -> u32 {
        let desk = desktop();
        let rows = |list: &[String]| {
            let mut items = Vec::new();
            if desk.is_empty() {
                items.push((3, "На рабочем столе нет ярлыков".to_string(), MF_GRAYED));
            }
            for (i, p) in desk.iter().enumerate() {
                items.push((10 + i as u32, stem(p).replace('&', "&&"), check(has(list, p))));
            }
            items.push((0, String::new(), NONE));
            items.push((1, "Другой файл или программа…".into(), NONE));
            items.push((2, "Папка…".into(), NONE));
            items
        };
        let pics = desk.iter().enumerate().map(|(i, p)| (10 + i as u32, p.clone())).collect();
        let first = rows(&self.island.panel.home.shortcuts);
        let hwnd = self.hwnd;
        crate::menu::popup_marks(hwnd, first, pics, |id| {
            if let Some(p) = desk.get(id as usize - 10) {
                let mut list = self.island.panel.home.shortcuts.clone();
                if has(&list, p) {
                    list.retain(|x| x.to_lowercase() != p.to_lowercase());
                } else {
                    list.push(p.clone());
                }
                self.save_shortcuts(list);
            }
            rows(&self.island.panel.home.shortcuts)
        })
    }

    fn shortcuts_pick(&mut self, what: u32) {
        let files = self.dialog(move |hwnd| {
            if what == 2 {
                return pick_folder(hwnd).into_iter().collect();
            }
            // ярлык нужен сам, а не файл, на который он указывает
            pick(
                hwnd,
                "Программы и ярлыки\0*.exe;*.lnk;*.url;*.bat;*.cmd\0Все файлы\0*.*\0\0",
                "Добавить ярлык в остров\0",
                OFN_NODEREFERENCELINKS,
            )
        });
        if !files.is_empty() {
            self.add_shortcuts(files);
        }
    }

    pub fn add_shortcuts(&mut self, files: Vec<String>) {
        let mut list = self.island.panel.home.shortcuts.clone();
        for f in files {
            if !has(&list, &f) {
                list.push(f);
            }
        }
        self.save_shortcuts(list);
    }

    pub fn remove_shortcut(&mut self, i: usize) {
        let mut list = self.island.panel.home.shortcuts.clone();
        if i < list.len() {
            list.remove(i);
            self.save_shortcuts(list);
        }
    }

    /// Пишем только своё поле поверх свежего файла: настройки пока общие с C#-версией.
    fn save_shortcuts(&mut self, mut list: Vec<String>) {
        list.truncate(MAX_SHORTCUTS);
        let v = Value::from(list.clone());
        self.settings.rest.insert("Launcher".into(), v.clone());
        let mut map: Map<String, Value> = crate::storage::load("settings.json");
        map.insert("Launcher".into(), v);
        crate::storage::save("settings.json", &map);
        self.island.panel.home.set_shortcuts(list);
        self.dirty = true;
    }
}
