//! Вкладка «Текст» — как `TextView.xaml` C#-версии: слева поле с текстом и счётчиком, справа инструменты.

use std::cell::RefCell;

use crate::clip;
use crate::edit::Edit;
use crate::gfx::{self, Gfx};
use crate::panel::CONTENT_W;
use crate::texttools as tt;
use crate::theme::{self, Rgba, hex};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::HWND;
use windows::Win32::Globalization::{CompareStringEx, NORM_IGNORECASE};
use windows::Win32::Graphics::Direct2D::ID2D1PathGeometry;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{PCWSTR, Result};

const H: f32 = 400.0;
const RIGHT_W: f32 = 320.0;
const LEFT_W: f32 = CONTENT_W - 12.0 - RIGHT_W;
const RX: f32 = LEFT_W + 12.0;
const EDIT_H: f32 = H - 36.0;
const GHOST: f32 = 28.0;
const TOOLS_T: f32 = 22.0;
const TOOL_W: f32 = RIGHT_W / 2.0;
const TOOL_H: f32 = 40.0;
pub const CARD_HOVER: Rgba = hex(0x1B1B20, 1.0);
const DANGER: Rgba = hex(0xF87171, 1.0);

const PASTE: &str = "M9 3.5h6a1 1 0 0 1 1 1V6H8V4.5a1 1 0 0 1 1-1zM8 5H6.5A1.5 1.5 0 0 0 5 6.5v12A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-12A1.5 1.5 0 0 0 17.5 5H16M9 11h6M9 15h4";
pub const COPY: &str = "M9.5 8.5h9A1.5 1.5 0 0 1 20 10v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 8 19v-9a1.5 1.5 0 0 1 1.5-1.5zM16 8.5v-3A1.5 1.5 0 0 0 14.5 4h-9A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8";
pub const TRASH: &str =
    "M4.5 7h15M9.5 7V5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2M6.5 7l.8 11.6a1.5 1.5 0 0 0 1.5 1.4h6.4a1.5 1.5 0 0 0 1.5-1.4L17.5 7M10 11v5M14 11v5";

const TOOLS: [&str; 18] = [
    "Раскладка",
    "ВЕРХНИЙ",
    "нижний",
    "Каждое Слово",
    "Предложение",
    "Транслит",
    "Убрать переносы",
    "Лишние пробелы",
    "JSON красиво",
    "JSON в строку",
    "→ Base64",
    "Base64 →",
    "→ URL",
    "URL →",
    "Сортировать строки",
    "Без повторов",
    "Задом наперёд",
    "Спросить ИИ",
];
const ASK_AI: u8 = 17;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Edit,
    Tool(u8),
    Paste,
    Copy,
    Clear,
}

pub enum Act {
    None,
    /// текст ушёл в буфер — плашка «Скопировано»
    Copied,
    /// спросить этот текст в чате
    Ask(String),
}

/// Строки по правилам языка Windows, без учёта регистра.
fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b): (Vec<u16>, Vec<u16>) = (a.encode_utf16().collect(), b.encode_utf16().collect());
    let r = unsafe { CompareStringEx(PCWSTR::null(), NORM_IGNORECASE, &a, &b, None, None, None) };
    match r.0 {
        1 => std::cmp::Ordering::Less,
        3 => std::cmp::Ordering::Greater,
        _ => std::cmp::Ordering::Equal,
    }
}

fn run(tool: u8, s: &str) -> std::result::Result<String, ()> {
    Ok(match tool {
        0 => tt::switch_layout(s),
        1 => tt::upper(s),
        2 => tt::lower(s),
        3 => tt::title_case(s),
        4 => tt::sentence_case(s),
        5 => tt::translit(s),
        6 => tt::remove_line_breaks(s),
        7 => tt::collapse_spaces(s),
        8 => tt::json_pretty(s)?,
        9 => tt::json_to_string(s),
        10 => tt::to_base64(s),
        11 => tt::from_base64(s)?,
        12 => tt::url_encode(s),
        13 => tt::url_decode(s),
        14 => tt::sort_lines(s, |a, b| compare(a, b)),
        15 => tt::unique_lines(s),
        16 => tt::reverse(s),
        _ => s.to_string(),
    })
}

pub struct TextView {
    pub edit: Edit,
    error: &'static str,
    stats: RefCell<(u64, String)>,
    icons: [ID2D1PathGeometry; 3],
    f_head: IDWriteTextFormat,
    f_btn: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
}

impl TextView {
    pub fn new(g: &Gfx) -> Result<Self> {
        let left = DWRITE_TEXT_ALIGNMENT_LEADING;
        Ok(Self {
            edit: Edit::new(
                g,
                true,
                13.0,
                LEFT_W,
                EDIT_H,
                (10.0, 8.0),
                "Вставь или напиши текст, затем нажми инструмент справа",
            )?,
            error: "",
            stats: RefCell::new((u64::MAX, String::new())),
            icons: [ui::geo(g, PASTE)?, ui::geo(g, COPY)?, ui::geo(g, TRASH)?],
            f_head: ui::one_line(g, 10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, left)?,
            f_btn: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            f_small: ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, left)?,
        })
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(0.0..H).contains(&y) {
            return None;
        }
        if (0.0..LEFT_W).contains(&x) {
            if y < EDIT_H {
                return Some(Hit::Edit);
            }
            let i = ((LEFT_W - x) / GHOST) as usize;
            return if y >= EDIT_H + 8.0 {
                [Hit::Clear, Hit::Copy, Hit::Paste].get(i).copied()
            } else {
                None
            };
        }
        let (tx, ty) = (x - RX, y - TOOLS_T);
        if tx < 0.0 || ty < 0.0 || tx % TOOL_W >= TOOL_W - 6.0 || ty % TOOL_H >= TOOL_H - 6.0 {
            return None;
        }
        let i = (ty / TOOL_H) as usize * 2 + (tx / TOOL_W) as usize;
        (i < TOOLS.len()).then_some(Hit::Tool(i as u8))
    }

    pub fn tip(h: Hit) -> &'static str {
        match h {
            Hit::Paste => "Вставить из буфера",
            Hit::Copy => "Скопировать результат",
            Hit::Clear => "Очистить",
            _ => "",
        }
    }

    pub fn press(&mut self, h: Hit, x: f32, y: f32, shift: bool, hwnd: HWND) -> Act {
        match h {
            Hit::Edit => self.edit.down(x, y, shift),
            Hit::Paste => {
                if let Some(t) = clip::paste_text(hwnd) {
                    self.edit.set_text(&t);
                }
            }
            Hit::Copy => {
                if !self.edit.buf.is_empty() && clip::copy_text(hwnd, &self.edit.text()) {
                    return Act::Copied;
                }
            }
            Hit::Clear => self.edit.set_text(""),
            Hit::Tool(i) => {
                self.error = "";
                let (a, b) = self.edit.buf.sel();
                let part = a != b;
                let src = if part { self.edit.buf.selected() } else { self.edit.text() };
                if src.is_empty() {
                    self.error = "Сначала вставь или напиши текст слева";
                    return Act::None;
                }
                if i == ASK_AI {
                    return if src.trim().is_empty() { Act::None } else { Act::Ask(src) };
                }
                match run(i, &src) {
                    Ok(r) if r == src => {}
                    Ok(r) if part => self.edit.insert(&r, true),
                    Ok(r) => self.edit.set_text(&r),
                    Err(()) => self.error = "Не получилось: что-то пошло не так",
                }
            }
        }
        Act::None
    }

    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        self.hit(x, y) == Some(Hit::Edit) && self.edit.wheel(delta)
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, a: f32) {
        self.edit.draw(g, k, ox, oy, a);
        let rev = self.edit.buf.rev;
        let mut st = self.stats.borrow_mut();
        if st.0 != rev {
            *st = (rev, tt::stats(&self.edit.text()));
        }
        let by = oy + EDIT_H + 8.0;
        let icons = ox + LEFT_W - 3.0 * GHOST;
        k.text(g, &st.1, &self.f_small, gfx::rect(ox + 2.0, by, icons - 8.0, by + GHOST), theme::MUTED, a);
        for (i, h) in [Hit::Paste, Hit::Copy, Hit::Clear].into_iter().enumerate() {
            ghost(g, k, &self.icons[i], icons + i as f32 * GHOST, by, 14.0, hover == Some(h), a);
        }

        let rx = ox + RX;
        k.text(
            g,
            "ИНСТРУМЕНТЫ",
            &self.f_head,
            gfx::rect(rx + 2.0, oy, rx + RIGHT_W, oy + 14.0),
            theme::MUTED,
            a,
        );
        for (i, t) in TOOLS.iter().enumerate() {
            let (x, y) = (rx + (i % 2) as f32 * TOOL_W, oy + TOOLS_T + (i / 2) as f32 * TOOL_H);
            flat(g, k, t, &self.f_btn, x, y, TOOL_W - 6.0, TOOL_H - 6.0, hover == Some(Hit::Tool(i as u8)), a);
        }
        if !self.error.is_empty() {
            k.text(
                g,
                self.error,
                &self.f_small,
                gfx::rect(rx + 2.0, oy + H - 17.0, rx + RIGHT_W, oy + H),
                DANGER,
                a,
            );
        }
    }
}

/// Кнопка `Flat` из `Styles.xaml`: карточка со скруглением 12.
pub fn flat(g: &Gfx, k: &Kit, text: &str, f: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, hover: bool, a: f32) {
    k.fill_round(g, x, y, w, h, 12.0, if hover { CARD_HOVER } else { theme::CARD }, a);
    k.stroke_round(g, x, y, w, h, 12.0, theme::CARD_BORDER, a);
    k.text(g, text, f, gfx::rect(x + 6.0, y, x + w - 6.0, y + h), theme::FG, a);
}

/// Кнопка `Ghost`: только значок, подложка — при наведении.
pub fn ghost(g: &Gfx, k: &Kit, icon: &ID2D1PathGeometry, x: f32, y: f32, size: f32, hover: bool, a: f32) {
    if hover {
        k.fill_round(g, x, y, GHOST, GHOST, 12.0, CARD_HOVER, a);
    }
    let o = (GHOST - size) / 2.0;
    k.icon(g, icon, x + o, y + o, size, 1.75, theme::FG, a);
}
