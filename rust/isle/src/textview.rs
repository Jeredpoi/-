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
const TOOL_H: f32 = 32.0;
const GAP: f32 = 5.0;
pub const CARD_HOVER: Rgba = hex(0x1B1B20, 1.0);
const DANGER: Rgba = hex(0xF87171, 1.0);

const PASTE: &str = "M9 3.5h6a1 1 0 0 1 1 1V6H8V4.5a1 1 0 0 1 1-1zM8 5H6.5A1.5 1.5 0 0 0 5 6.5v12A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-12A1.5 1.5 0 0 0 17.5 5H16M9 11h6M9 15h4";
pub const COPY: &str = "M9.5 8.5h9A1.5 1.5 0 0 1 20 10v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 8 19v-9a1.5 1.5 0 0 1 1.5-1.5zM16 8.5v-3A1.5 1.5 0 0 0 14.5 4h-9A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8";
pub const TRASH: &str =
    "M4.5 7h15M9.5 7V5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2M6.5 7l.8 11.6a1.5 1.5 0 0 0 1.5 1.4h6.4a1.5 1.5 0 0 0 1.5-1.4L17.5 7M10 11v5M14 11v5";

const INTO: &str = "M13 5h5.5a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H13M4 12h10.5M11 8.5l3.5 3.5-3.5 3.5";
const OUT: &str = "M11 5H5.5a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1H11M9.5 12H20M16.5 8.5L20 12l-3.5 3.5";

/// Название и значок; у регистра название само показывает, что получится.
const TOOLS: [(&str, &str); 19] = [
    ("АБВ", ""),
    ("абв", ""),
    ("Абв Где", ""),
    ("Абв где", ""),
    ("Раскладка", crate::controls::KEYBOARD),
    ("Транслит", "M4 8h15M15.5 4.5L19 8l-3.5 3.5M20 16H5M8.5 12.5L5 16l3.5 3.5"),
    ("Убрать переносы", "M4 6h16M4 12h15.5M16.5 9l3 3-3 3M4 18h16"),
    ("Лишние пробелы", "M4 9v5.5h16V9"),
    ("Пустые строки", "M4 5h16M4 19h16M9.5 9.5l5 5M14.5 9.5l-5 5"),
    ("Без повторов", "M9 9h11v11H9zM5.5 15H4V4h11v1.5M12 14.5h5"),
    ("По алфавиту", "M7 4.5v15M3.5 16L7 19.5L10.5 16M13.5 6h4M13.5 12h5.5M13.5 18h7"),
    ("Задом наперёд", "M9 8.5L4.5 13L9 17.5M4.5 13H15a4.5 4.5 0 0 0 4.5-4.5V6"),
    (
        "JSON красиво",
        "M9 4.5c-2.5 0-3 1-3 3v2c0 1.5-.7 2.5-2 2.5c1.3 0 2 1 2 2.5v2c0 2 .5 3 3 3M15 4.5c2.5 0 3 1 3 3v2c0 1.5 .7 2.5 2 2.5c-1.3 0-2 1-2 2.5v2c0 2-.5 3-3 3",
    ),
    ("JSON в строку", "M6 7v4M10 7v4M14 7v4M18 7v4M4.5 17h15"),
    ("В Base64", INTO),
    ("Из Base64", OUT),
    ("В URL", INTO),
    ("Из URL", OUT),
    ("Спросить ИИ", "M12 4l1.8 5.2L19 11l-5.2 1.8L12 18l-1.8-5.2L5 11l5.2-1.8z"),
];
const ASK_AI: u8 = 18;
/// Группы: заголовок, его верх, первый инструмент и сколько в ряду.
const GROUPS: [(&str, f32, usize, usize); 4] = [("РЕГИСТР", 0.0, 0, 4), ("ПРАВКА", 62.0, 4, 2), ("КОД", 235.0, 12, 2), ("", 348.0, 18, 1)];

/// Кнопка инструмента: левый верхний угол и ширина, от угла вкладки.
fn tool_at(i: usize) -> (f32, f32, f32) {
    let &(_, t, first, cols) = GROUPS.iter().rfind(|g| g.2 <= i).unwrap_or(&GROUPS[0]);
    let w = (RIGHT_W + GAP) / cols as f32;
    let n = i - first;
    (RX + (n % cols) as f32 * w, t + 20.0 + (n / cols) as f32 * (TOOL_H + GAP), w - GAP)
}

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
        0 => tt::upper(s),
        1 => tt::lower(s),
        2 => tt::title_case(s),
        3 => tt::sentence_case(s),
        4 => tt::switch_layout(s),
        5 => tt::translit(s),
        6 => tt::remove_line_breaks(s),
        7 => tt::collapse_spaces(s),
        8 => tt::drop_blank(s),
        9 => tt::unique_lines(s),
        10 => tt::sort_lines(s, |a, b| compare(a, b)),
        11 => tt::reverse(s),
        12 => tt::json_pretty(s)?,
        13 => tt::json_to_string(s),
        14 => tt::to_base64(s),
        15 => tt::from_base64(s)?,
        16 => tt::url_encode(s),
        17 => tt::url_decode(s),
        _ => s.to_string(),
    })
}

pub struct TextView {
    pub edit: Edit,
    error: &'static str,
    stats: RefCell<(u64, String)>,
    icons: [ID2D1PathGeometry; 3],
    tools: Vec<ID2D1PathGeometry>,
    f_head: IDWriteTextFormat,
    f_btn: IDWriteTextFormat,
    f_tool: IDWriteTextFormat,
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
            tools: TOOLS
                .iter()
                .map(|t| ui::geo(g, if t.1.is_empty() { "M0 0" } else { t.1 }))
                .collect::<Result<_>>()?,
            f_tool: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, left)?,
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
        let on = |&i: &usize| {
            let (l, t, w) = tool_at(i);
            (l..l + w).contains(&x) && (t..t + TOOL_H).contains(&y)
        };
        (0..TOOLS.len()).find(on).map(|i| Hit::Tool(i as u8))
    }

    pub fn tip(h: Hit) -> &'static str {
        match h {
            Hit::Paste => "Вставить из буфера",
            Hit::Copy => "Скопировать результат",
            Hit::Clear => "Очистить",
            Hit::Tool(0) => "ВСЕ БУКВЫ БОЛЬШИЕ",
            Hit::Tool(1) => "все буквы маленькие",
            Hit::Tool(2) => "Каждое Слово С Большой",
            Hit::Tool(3) => "Как в предложении",
            Hit::Tool(4) => "Исправить «ghbdtn» на «привет» и наоборот",
            Hit::Tool(8) => "Убрать пустые строки",
            Hit::Tool(9) => "Убрать повторяющиеся строки",
            Hit::Tool(10) => "Строки по алфавиту",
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
                    Err(()) => {
                        self.error = if i == 12 {
                            "Это не похоже на JSON"
                        } else {
                            "Это не похоже на Base64"
                        }
                    }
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
        let (said, c) = if self.error.is_empty() {
            (st.1.as_str(), theme::MUTED)
        } else {
            (self.error, DANGER)
        };
        k.text(g, said, &self.f_small, gfx::rect(ox + 2.0, by, icons - 8.0, by + GHOST), c, a);
        for (i, h) in [Hit::Paste, Hit::Copy, Hit::Clear].into_iter().enumerate() {
            ghost(g, k, &self.icons[i], icons + i as f32 * GHOST, by, 14.0, hover == Some(h), a);
        }

        for (head, t, ..) in GROUPS {
            let r = gfx::rect(ox + RX + 2.0, oy + t, ox + CONTENT_W, oy + t + 14.0);
            k.text(g, head, &self.f_head, r, theme::MUTED, a);
        }
        for (i, (name, icon)) in TOOLS.iter().enumerate() {
            let (l, t, w) = tool_at(i);
            let (x, y) = (ox + l, oy + t);
            let on = hover == Some(Hit::Tool(i as u8));
            if icon.is_empty() {
                flat(g, k, name, &self.f_btn, x, y, w, TOOL_H, on, a);
                continue;
            }
            flat(g, k, "", &self.f_btn, x, y, w, TOOL_H, on, a);
            let c = if on || i == ASK_AI as usize { theme::accent() } else { theme::MUTED };
            k.icon(g, &self.tools[i], x + 11.0, y + 8.5, 15.0, 1.75, c, a);
            k.text(g, name, &self.f_tool, gfx::rect(x + 34.0, y, x + w - 4.0, y + TOOL_H), theme::FG, a);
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
    let p = k.glow([x, y, GHOST, GHOST + 1.0], hover);
    if p > 0.0 {
        k.fill_round(g, x, y, GHOST, GHOST, 12.0, CARD_HOVER, a * p);
    }
    let o = (GHOST - size) / 2.0;
    k.icon(g, icon, x + o, y + o, size, 1.75, theme::FG, a);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn инструменты_влезают() {
        for i in 0..TOOLS.len() {
            let (l, t, w) = tool_at(i);
            assert!(l >= RX && l + w <= CONTENT_W + 0.1 && t + TOOL_H <= H, "{i}");
            // не налезают друг на друга и на заголовки
            for j in 0..i {
                let (l2, t2, w2) = tool_at(j);
                assert!(l + w <= l2 || l2 + w2 <= l || t >= t2 + TOOL_H, "{i} {j}");
            }
            for (head, y, first, _) in GROUPS {
                assert!(head.is_empty() || i >= first || t + TOOL_H <= y, "{i} {head}");
            }
        }
    }
}
