//! Вкладка «Полка» — как `ShelfView.xaml` и `ShelfService` C#-версии: ссылки на файлы, которые бросили на остров
//! (сами файлы не копируются). Файл — тот же `shelf.json`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::badge::{self, Badges};
use crate::cliptab::{measure, shell};
use crate::edit;
use crate::gfx::{self, Gfx};
use crate::home::cover_bitmap;
use crate::media::Cover;
use crate::menu::popup;
use crate::motion;
use crate::panel::CONTENT_W;
use crate::spring::Spring;
use crate::textview::{CARD_HOVER, flat, ghost};
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use serde_json::{Value, json};
use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY};
use windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS;
use windows::core::{HSTRING, Result};

const FILE: &str = "shelf.json";
const WELL: Rgba = hex(0x0A0A0C, 1.0);
const H: f32 = 400.0;
const PAD: f32 = 13.0; // рамка 1 + поле 12
const TILE_W: f32 = 128.0;
const TILE_H: f32 = 112.0;
const GAP: f32 = 8.0;
const COLS: usize = ((CONTENT_W - 2.0 * PAD) / (TILE_W + GAP)) as usize;
const BTN_H: f32 = 30.0;
/// высота списка плиток
const LIST_H: f32 = H - 2.0 * PAD - BTN_H - 8.0;
const ICON_PX: i32 = 96;

pub const TRAY: &str =
    "M4 13.5l2.2-7.2a1.5 1.5 0 0 1 1.4-1.1h8.8a1.5 1.5 0 0 1 1.4 1.1L20 13.5V18a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18zM4 13.5h4.5l1.2 2h4.6l1.2-2H20";
const CLOSE: &str = "M6.5 6.5l11 11M17.5 6.5l-11 11";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Tile(usize),
    Remove(usize),
    Clear,
}

/// Что сделать снаружи (плашки, буфер).
pub enum Act {
    None,
    /// убрано с полки: заголовок плашки и что вернуть по клику
    Removed(&'static str, Vec<String>),
    Missing,
    CopyPath(String),
}

/// Системный значок: ещё грузится, не нашёлся или готов.
#[derive(Clone)]
enum Pic {
    Wait,
    None,
    /// папка, у которой системный значок не нашёлся
    Folder,
    Ready(Arc<Cover>),
}

type Shared<T> = Arc<Mutex<T>>;

/// Имя списка для плавных мест.
const SHELF: u64 = 1;

pub struct Shelf {
    pub items: Vec<String>,
    icons: Shared<HashMap<String, Pic>>,
    bitmaps: RefCell<HashMap<String, ID2D1Bitmap1>>,
    /// пути, которых больше нет на диске (проверяет фоновый поток); `true` — записать полку без них
    gone: Shared<Vec<(String, bool)>>,
    /// фоновый поток что-то закончил
    news: Shared<bool>,
    scroll: Spring,
    down: Option<(usize, f32, f32)>,
    last_click: Option<(usize, std::time::Instant)>,
    /// над полкой держат файлы
    pub over: bool,
    badges: Badges,
    tray: ID2D1PathGeometry,
    close: ID2D1PathGeometry,
    f_name: IDWriteTextFormat,
    f_ext: IDWriteTextFormat,
    f_title: IDWriteTextFormat,
    f_text: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    f_btn: IDWriteTextFormat,
    f_hint: IDWriteTextFormat,
    clear_w: f32,
    hint_w: f32,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn name_of(path: &str) -> &str {
    path.trim_end_matches('\\').rsplit('\\').next().unwrap_or(path)
}

/// Файла больше нет, хотя место, где он лежал, доступно (отключённый диск или сеть — не «нет»).
fn is_gone(path: &str) -> bool {
    let p = Path::new(path.trim_end_matches('\\'));
    !p.exists() && p.parent().is_some_and(Path::is_dir)
}

/// Папка. Диск не ответил (спит, отключён, нет прав) — судим по имени: без расширения это почти всегда папка.
fn is_folder(path: &str) -> bool {
    match std::fs::metadata(path) {
        Ok(m) => m.is_dir(),
        Err(_) => badge::ext_of(path.trim_end_matches('\\')).is_empty(),
    }
}

/// Добавить пути без повторов (регистр не важен). Сколько добавилось.
fn merge(items: &mut Vec<String>, new: Vec<String>) -> usize {
    let before = items.len();
    for p in new {
        if !items.iter().any(|i| same(i, &p)) {
            items.push(p);
        }
    }
    items.len() - before
}

impl Shelf {
    pub fn new(g: &Gfx) -> Result<Self> {
        let left = DWRITE_TEXT_ALIGNMENT_LEADING;
        let mid = DWRITE_TEXT_ALIGNMENT_CENTER;
        let normal = DWRITE_FONT_WEIGHT_NORMAL;
        let f_btn = ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, mid)?;
        let f_hint = ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, left)?;
        let mut s = Self {
            items: Vec::new(),
            icons: Default::default(),
            bitmaps: Default::default(),
            gone: Default::default(),
            news: Default::default(),
            scroll: Spring::new(0.0),
            down: None,
            last_click: None,
            over: false,
            badges: Badges::new(g)?,
            tray: ui::geo(g, TRAY)?,
            close: ui::geo(g, CLOSE)?,
            f_name: ui::one_line(g, 12.0, normal, mid)?,
            f_ext: ui::one_line(g, 10.0, DWRITE_FONT_WEIGHT_BOLD, mid)?,
            f_title: ui::one_line(g, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, mid)?,
            f_text: ui::one_line(g, 12.0, normal, mid)?,
            f_small: ui::one_line(g, 11.0, normal, left)?,
            clear_w: measure(g, "Очистить полку", &f_btn).ceil() + 24.0,
            hint_w: measure(g, HINT, &f_hint).ceil(),
            f_btn,
            f_hint,
        };
        merge(&mut s.items, crate::texttools::paths_of(&crate::storage::load::<Value>(FILE)));
        s.look_up(s.items.clone());
        // удалённые файлы не показываем, а с отключённого диска — оставляем: диск вернётся; проверка в фоне — сетевой диск может отвечать секунды
        let (all, gone, news) = (s.items.clone(), s.gone.clone(), s.news.clone());
        std::thread::spawn(move || {
            let dead: Vec<_> = all.into_iter().filter(|p| is_gone(p)).map(|p| (p, false)).collect();
            if !dead.is_empty() {
                post(&gone, |g| g.extend(dead));
                post(&news, |n| *n = true);
            }
        });
        Ok(s)
    }

    fn save(&self) {
        crate::storage::save(FILE, &json!({ "Paths": self.items }));
    }

    pub fn add(&mut self, paths: Vec<String>) -> usize {
        let n = merge(&mut self.items, paths.clone());
        self.look_up(paths);
        self.save();
        n
    }

    fn remove(&mut self, path: &str) {
        self.items.retain(|p| !same(p, path));
        self.save();
        self.clamp();
    }

    /// Узнать в фоне, что это (папка или файл), и достать системный значок, если нужен он.
    fn look_up(&mut self, paths: Vec<String>) {
        let todo: Vec<String> = {
            let Ok(mut m) = self.icons.lock() else { return };
            paths.into_iter().filter(|p| m.insert(p.clone(), Pic::Wait).is_none()).collect()
        };
        if todo.is_empty() {
            return;
        }
        let (icons, news) = (self.icons.clone(), self.news.clone());
        std::thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            for p in todo {
                // хвостовая косая черта мешает Windows найти значок (кроме корня диска)
                let clean = if p.len() > 3 { p.trim_end_matches('\\') } else { &p };
                let dir = is_folder(&p);
                let icon = || {
                    // значок папки Windows иногда отдаёт не с первого раза
                    let again = || {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        shell_icon(clean).ok()
                    };
                    shell_icon(clean).ok().or_else(|| dir.then(again).flatten())
                };
                let pic = if badge::prefers(&p) && !dir {
                    Pic::None
                } else {
                    match icon() {
                        Some(c) => Pic::Ready(Arc::new(c)),
                        None if dir => Pic::Folder,
                        None => Pic::None,
                    }
                };
                if dir {
                    let how = if matches!(pic, Pic::Folder) { "свой" } else { "системный" };
                    crate::journal::debug("shelf", &format!("значок папки: {how}"));
                }
                post(&icons, |m| {
                    m.insert(p, pic);
                });
                post(&news, |n| *n = true);
            }
            if com {
                CoUninitialize();
            }
        });
    }

    /// Фоновые потоки что-то принесли? `true` — перерисовать.
    pub fn tick(&mut self) -> bool {
        let fresh = self.news.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or(false);
        if !fresh {
            return false;
        }
        let gone = self.gone.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
        self.items.retain(|p| !gone.iter().any(|x| same(&x.0, p)));
        if gone.iter().any(|x| x.1) {
            self.save();
        }
        self.clamp();
        true
    }

    /// Сменилась яркость белого — значки пересобрать.
    pub fn rebuild(&mut self) {
        self.bitmaps.borrow_mut().clear();
    }

    pub fn animating(&self) -> bool {
        !self.scroll.settled()
    }

    pub fn step(&mut self, dt: f64) {
        self.scroll.step(dt);
        if self.scroll.settled() {
            self.scroll.snap();
        }
    }

    fn max_scroll(&self) -> f32 {
        let rows = self.items.len().div_ceil(COLS) as f32;
        (rows * (TILE_H + GAP) - LIST_H).max(0.0)
    }

    fn clamp(&mut self) {
        let max = self.max_scroll() as f64;
        if self.scroll.target > max {
            self.scroll = Spring::new(max);
        }
    }

    pub fn wheel(&mut self, delta: i32) -> bool {
        let to = (self.scroll.target - delta as f64).clamp(0.0, self.max_scroll() as f64);
        if to == self.scroll.target {
            return false;
        }
        self.scroll.retarget(to, 600.0, 1.0, 1.0);
        true
    }

    fn tile_xy(&self, i: usize) -> (f32, f32) {
        let (c, r) = ((i % COLS) as f32, (i / COLS) as f32);
        (PAD + c * (TILE_W + GAP), PAD + r * (TILE_H + GAP) - self.scroll.x as f32)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.items.is_empty() {
            return None;
        }
        if (H - PAD - BTN_H..H - PAD).contains(&y) && (CONTENT_W - PAD - self.clear_w..CONTENT_W - PAD).contains(&x) {
            return Some(Hit::Clear);
        }
        if !(PAD..PAD + LIST_H).contains(&y) {
            return None;
        }
        (0..self.items.len()).find_map(|i| {
            let (tx, ty) = self.tile_xy(i);
            if !(tx..tx + TILE_W).contains(&x) || !(ty..ty + TILE_H).contains(&y) {
                return None;
            }
            let cross = x >= tx + TILE_W - 31.0 && y < ty + 31.0;
            Some(if cross { Hit::Remove(i) } else { Hit::Tile(i) })
        })
    }

    pub fn tip(&self, h: Hit) -> String {
        if let Hit::Remove(_) = h {
            "Убрать с полки".into()
        } else {
            String::new()
        }
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32) -> Act {
        self.down = None;
        match h {
            Hit::Tile(i) => {
                let double = self.last_click.take().is_some_and(|(j, t)| {
                    i == j && t.elapsed().as_millis() < unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u128
                });
                if double {
                    return self.open(i);
                }
                self.last_click = Some((i, std::time::Instant::now()));
                self.down = Some((i, x, y));
                Act::None
            }
            Hit::Remove(i) => self.take(vec![i], "Убрано с полки"),
            Hit::Clear => self.take((0..self.items.len()).collect(), "Полка очищена"),
        }
    }

    pub fn up(&mut self) {
        self.down = None;
    }

    /// Мышь с нажатой кнопкой отъехала от места нажатия — пора тащить этот файл.
    pub fn drag(&mut self, x: f32, y: f32) -> Option<String> {
        let (i, dx, dy) = self.down?;
        if (x - dx).abs() < 6.0 && (y - dy).abs() < 6.0 {
            return None;
        }
        self.down = None;
        self.last_click = None;
        self.items.get(i).cloned()
    }

    /// Файл утащили. Проводник на том же диске не копирует, а перемещает, и уже после броска — тогда плитку убираем.
    pub fn dragged(&self, path: String) {
        let (gone, news) = (self.gone.clone(), self.news.clone());
        std::thread::spawn(move || {
            for ms in [700, 3000] {
                std::thread::sleep(Duration::from_millis(ms));
                if is_gone(&path) {
                    post(&gone, |g| g.push((path, true)));
                    post(&news, |n| *n = true);
                    return;
                }
            }
        });
    }

    fn take(&mut self, idx: Vec<usize>, title: &'static str) -> Act {
        let paths: Vec<String> = idx.iter().filter_map(|&i| self.items.get(i).cloned()).collect();
        for p in &paths {
            self.remove(p);
        }
        if paths.is_empty() { Act::None } else { Act::Removed(title, paths) }
    }

    fn open(&self, i: usize) -> Act {
        let Some(p) = self.items.get(i) else { return Act::None };
        if !Path::new(p).exists() {
            return Act::Missing;
        }
        shell(p, None);
        Act::None
    }

    pub fn right(&mut self, h: Hit, hwnd: HWND) -> Act {
        let (Hit::Tile(i) | Hit::Remove(i)) = h else { return Act::None };
        let Some(p) = self.items.get(i).cloned() else { return Act::None };
        let no = MENU_ITEM_FLAGS(0);
        let menu = [
            (1, "Открыть".to_string(), no),
            (2, "Показать в папке".into(), no),
            (3, "Скопировать путь".into(), no),
            (0, String::new(), no),
            (4, "Убрать с полки".into(), no),
        ];
        match popup(hwnd, &menu) {
            1 => self.open(i),
            2 if !Path::new(&p).exists() => Act::Missing,
            2 => {
                shell("explorer.exe", Some(&format!("/select,\"{p}\"")));
                Act::None
            }
            3 => Act::CopyPath(p),
            4 => self.take(vec![i], "Убрано с полки"),
            _ => Act::None,
        }
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        k.fill_round(g, ox, oy, CONTENT_W, H, 16.0, WELL, a);
        let border = if self.over { theme::accent() } else { theme::CARD_BORDER };
        k.stroke_round(g, ox, oy, CONTENT_W, H, 16.0, border, a);
        if self.items.is_empty() {
            let t = oy + (H - 69.0) / 2.0;
            k.icon(g, &self.tray, ox + (CONTENT_W - 22.0) / 2.0, t, 22.0, 1.75, theme::MUTED, a);
            let line = |y: f32, h: f32| gfx::rect(ox + PAD, y, ox + CONTENT_W - PAD, y + h);
            k.text(g, "Полка пуста", &self.f_title, line(t + 30.0, 19.0), theme::FG, a);
            k.text(
                g,
                "Перетащи файлы на остров — они полежат здесь, пока не вытащишь их в нужное окно",
                &self.f_text,
                line(t + 53.0, 16.0),
                theme::MUTED,
                a,
            );
            return;
        }
        unsafe {
            g.ctx.PushAxisAlignedClip(
                &gfx::rect(ox + PAD, oy + PAD, ox + CONTENT_W - PAD, oy + PAD + LIST_H),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }
        for (i, p) in self.items.iter().enumerate() {
            let (tx, ty) = self.tile_xy(i);
            let sy = self.scroll.x as f32;
            let (tx, ty, seen) = k.flow.at(SHELF, motion::key(p), (tx, ty + sy), TILE_H + GAP + 20.0);
            let ty = ty - sy;
            if ty + TILE_H > PAD && ty < PAD + LIST_H {
                let mid = (ox + tx + TILE_W / 2.0, oy + ty + TILE_H / 2.0);
                motion::placed(g, 0.9 + 0.1 * seen, 0.0, mid, (0.0, 0.0), || {
                    self.tile(g, k, i, p, ox + tx, oy + ty, hover, a * seen);
                });
            }
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
        let max = self.max_scroll();
        if max > 0.0 {
            edit::bar(g, k, ox + CONTENT_W - PAD - 6.0, oy + PAD, LIST_H, self.scroll.x as f32, max, a);
        }
        let by = oy + H - PAD - BTN_H;
        let bx = ox + CONTENT_W - PAD - self.clear_w;
        k.text(
            g,
            "Тяни файл из полки в любое окно · двойной клик — открыть · файлы не копируются, хранится только ссылка",
            &self.f_small,
            gfx::rect(ox + PAD + 2.0, by, bx - 8.0, by + BTN_H),
            theme::MUTED,
            a,
        );
        flat(g, k, "Очистить полку", &self.f_btn, bx, by, self.clear_w, BTN_H, hover == Some(Hit::Clear), a);
    }

    fn tile(&self, g: &Gfx, k: &Kit, i: usize, p: &str, x: f32, y: f32, hover: Option<Hit>, a: f32) {
        let on = matches!(hover, Some(Hit::Tile(j) | Hit::Remove(j)) if j == i);
        k.fill_round(g, x, y, TILE_W, TILE_H, 14.0, if on { CARD_HOVER } else { theme::CARD }, a);
        k.stroke_round(g, x, y, TILE_W, TILE_H, 14.0, theme::CARD_BORDER, a);
        let top = y + (TILE_H - 68.0) / 2.0;
        let (ix, iy) = (x + (TILE_W - 36.0) / 2.0, top + 4.0);
        let pic = self.icons.lock().ok().and_then(|m| m.get(p).cloned()).unwrap_or(Pic::None);
        match pic {
            Pic::Wait => {}
            Pic::Ready(c) => {
                let mut bm = self.bitmaps.borrow_mut();
                if !bm.contains_key(p)
                    && let Ok(b) = cover_bitmap(g, &c)
                {
                    bm.insert(p.into(), b);
                }
                if let Some(b) = bm.get(p) {
                    let r = gfx::rect(ix, iy, ix + 36.0, iy + 36.0);
                    unsafe {
                        g.ctx.DrawBitmap(b, Some(&r), a, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                    }
                }
            }
            Pic::Folder => self.badges.folder(g, k, ix, iy, 36.0, a),
            Pic::None if badge::prefers(p) => self.badges.draw(g, k, p, ix, iy, 36.0, a),
            Pic::None => {
                // системного значка нет — плитка с расширением
                let bx = x + (TILE_W - 44.0) / 2.0;
                k.fill_round(g, bx, top, 44.0, 44.0, 10.0, theme::PLATE, a);
                let ext = badge::ext_of(p).to_uppercase();
                let ext = if ext.is_empty() { "ФАЙЛ" } else { &ext };
                k.text(g, ext, &self.f_ext, gfx::rect(bx + 2.0, top, bx + 42.0, top + 44.0), theme::accent(), a);
            }
        }
        k.text(
            g,
            name_of(p),
            &self.f_name,
            gfx::rect(x + 11.0, top + 52.0, x + TILE_W - 11.0, top + 68.0),
            theme::FG,
            a,
        );
        if on {
            ghost(g, k, &self.close, x + TILE_W - 31.0, y + 3.0, 12.0, hover == Some(Hit::Remove(i)), a);
        }
    }

    pub fn hint_w(&self) -> f32 {
        self.hint_w + 28.0 + 40.0
    }

    /// Подсказка поверх чёлки, пока над ней держат файлы.
    pub fn draw_hint(&self, g: &Gfx, k: &Kit, x: f32, y: f32, w: f32, h: f32) {
        let l = x + (w - self.hint_w - 28.0) / 2.0;
        k.icon(g, &self.tray, l, y + (h - 18.0) / 2.0, 18.0, 1.75, theme::accent(), 1.0);
        k.text(
            g,
            HINT,
            &self.f_hint,
            gfx::rect(l + 28.0, y, l + 28.0 + self.hint_w + 2.0, y + h),
            theme::FG,
            1.0,
        );
    }
}

const HINT: &str = "Отпусти — положу на полку";

fn post<T>(m: &Mutex<T>, f: impl FnOnce(&mut T)) {
    if let Ok(mut v) = m.lock() {
        f(&mut v);
    }
}

/// Системный значок файла или папки, пиксели BGRA с умноженной альфой.
pub fn shell_icon(path: &str) -> Result<Cover> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let bmp = f.GetImage(SIZE { cx: ICON_PX, cy: ICON_PX }, SIIGBF_ICONONLY)?;
        let mut info = BITMAP::default();
        GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some((&raw mut info).cast()));
        let (w, h) = (info.bmWidth.max(1), info.bmHeight.abs().max(1));
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // сверху вниз
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let n = GetDIBits(dc, bmp, 0, h as u32, Some(bgra.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if n == 0 {
            return Err(windows::core::Error::from_thread());
        }
        // старые значки без прозрачности приходят с нулевой альфой — считаем их непрозрачными
        if bgra.iter().skip(3).step_by(4).all(|&a| a == 0) {
            bgra.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        Ok(Cover {
            w: w as u32,
            h: h as u32,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn без_повторов() {
        let mut v = vec![r"C:\А.txt".to_string()];
        assert_eq!(merge(&mut v, vec![r"c:\а.TXT".into(), r"C:\б".into(), r"C:\Б".into()]), 1);
        assert_eq!(v.len(), 2);
        assert_eq!(name_of(r"C:\Папка\"), "Папка");
        assert_eq!(name_of(r"C:\Папка\ф.txt"), "ф.txt");
    }

    #[test]
    fn пропал_или_недоступен() {
        let dir = std::env::temp_dir();
        assert!(is_gone(dir.join("isle-нет-такого-файла").to_str().unwrap()));
        assert!(!is_gone(dir.to_str().unwrap()));
        assert!(!is_gone(r"Q:\нет\такого\диска"));
        assert!(is_folder(dir.to_str().unwrap()) && is_folder(r"Q:\Fraps\") && !is_folder(r"Q:\нет.txt"));
    }
}
