//! Вкладка «Буфер»: история копий списком. Клик — вставить в окно, где работали до острова;
//! справа — закрепить и удалить. Закреплённые сверху. Поиск, папки и просмотр картинок пока в C#-версии.

use crate::caldata::{self, Dt};
use crate::clip::{History, Item, Kind};
use crate::gfx::{self, Gfx};
use crate::panel::CONTENT_W;
use crate::spring::Spring;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;
use windows::Win32::Graphics::Direct2D::ID2D1PathGeometry;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;

const LINK: &str = "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1";
const CODE: &str = "M8.5 7.5L4 12l4.5 4.5M15.5 7.5L20 12l-4.5 4.5";
const IMAGE: &str = "M5.5 4.5h13a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1v-13a1 1 0 0 1 1-1zM4.5 16l4.5-4.5 4 4 2.5-2.5 4 4";
const FOLDER: &str = "M3.5 7a1.5 1.5 0 0 1 1.5-1.5h4l2 2h8a1.5 1.5 0 0 1 1.5 1.5v8.5A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5z";
const PIN: &str = "M12 16.5V21M8.5 3.5h7l-1 6 3 3.5h-11l3-3.5z";
const TRASH: &str = "M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12";

const HEAD_H: f32 = 38.0;
const LIST_T: f32 = HEAD_H + 6.0;
const LIST_B: f32 = 400.0;
const ROW_H: f32 = 40.0;
const ROW_GAP: f32 = 4.0;
const BTN: f32 = 28.0;

const ROW_HOVER: Rgba = (0x1B as f32 / 255.0, 0x1B as f32 / 255.0, 0x20 as f32 / 255.0, 1.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Строка: индекс в `History::items`.
    Row(u16),
    Pin(u16),
    Del(u16),
}

pub struct ClipTab {
    pub history: History,
    scroll: Spring,
    icons: [ID2D1PathGeometry; 6],
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    meta: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    empty: IDWriteTextFormat,
}

/// Порядок показа: закреплённые сверху, дальше — как в истории (новые первыми).
fn order(items: &[Item]) -> Vec<usize> {
    let mut v: Vec<usize> = (0..items.len()).filter(|&i| items[i].pinned()).collect();
    v.extend((0..items.len()).filter(|&i| !items[i].pinned()));
    v
}

fn secs(t: Dt) -> i64 {
    t.days() * 86_400 + t.secs_of_day()
}

/// «сейчас», «5 мин», «3 ч», «вчера», «14 дек».
fn ago(t: Option<Dt>) -> String {
    let Some(t) = t else { return String::new() };
    let now = caldata::now();
    let d = secs(now) - secs(t);
    const MONTHS: [&str; 12] = ["янв", "февр", "мар", "апр", "мая", "июн", "июл", "авг", "сент", "окт", "нояб", "дек"];
    match d {
        ..60 => "сейчас".into(),
        60..3600 => format!("{} мин", d / 60),
        _ if now.days() == t.days() => format!("{} ч", d / 3600),
        _ if now.days() - t.days() == 1 => "вчера".into(),
        _ => format!("{} {}", t.day(), MONTHS[t.month() as usize - 1]),
    }
}

/// Одна строка для списка: пробелы и переводы строк схлопнуты, у файлов — имена.
fn preview(it: &Item) -> String {
    match it.kind() {
        Kind::Files => {
            let f = it.files();
            let names: Vec<String> = f
                .iter()
                .map(|p| {
                    std::path::Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.clone())
                })
                .collect();
            names.join(", ")
        }
        _ => it.text().split_whitespace().take(60).collect::<Vec<_>>().join(" "),
    }
}

/// Цвет записи «#rrggbb» / «rgb(…)» для образца.
fn swatch(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.into() };
        let v = u32::from_str_radix(&h, 16).ok()?;
        let c = |sh: u32| (v >> sh & 0xff) as f32 / 255.0;
        return match h.len() {
            6 => Some((c(16), c(8), c(0), 1.0)),
            8 => Some((c(24), c(16), c(8), c(0))),
            _ => None,
        };
    }
    let open = s.find('(')?;
    let n: Vec<f32> = s[open + 1..].trim_end_matches(')').split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (n.len() >= 3).then(|| (n[0] / 255.0, n[1] / 255.0, n[2] / 255.0, n.get(3).copied().unwrap_or(1.0)))
}

impl ClipTab {
    pub fn new(g: &Gfx) -> Result<Self> {
        let geo = |d| ui::geo(g, d);
        Ok(Self {
            history: History::load(),
            scroll: Spring::new(0.0),
            icons: [geo(LINK)?, geo(CODE)?, geo(IMAGE)?, geo(FOLDER)?, geo(PIN)?, geo(TRASH)?],
            title: ui::one_line(g, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            body: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            meta: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            badge: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            empty: ui::one_line(g, 13.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        })
    }

    fn max_scroll(&self) -> f32 {
        let n = self.history.items.len() as f32;
        (n * (ROW_H + ROW_GAP) - ROW_GAP - (LIST_B - LIST_T)).max(0.0)
    }

    /// Вкладку открыли — к началу списка.
    pub fn shown(&mut self) {
        self.scroll = Spring::new(0.0);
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

    pub fn wheel(&mut self, _x: f32, y: f32, delta: i32) -> bool {
        let max = self.max_scroll() as f64;
        if !(LIST_T..LIST_B).contains(&y) || max <= 0.0 {
            return false;
        }
        let to = (self.scroll.target - delta as f64 / 120.0 * 3.0 * (ROW_H + ROW_GAP) as f64).clamp(0.0, max);
        if to == self.scroll.target {
            return false;
        }
        self.scroll.retarget(to, 600.0, 1.0, 1.0);
        true
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !(LIST_T..LIST_B).contains(&y) || !(0.0..CONTENT_W).contains(&x) {
            return None;
        }
        let cy = y - LIST_T + self.scroll.x as f32;
        let k = (cy / (ROW_H + ROW_GAP)) as usize;
        if cy - k as f32 * (ROW_H + ROW_GAP) > ROW_H {
            return None;
        }
        let i = *order(&self.history.items).get(k)? as u16;
        let (pin_x, del_x) = (CONTENT_W - 2.0 * BTN - 10.0, CONTENT_W - BTN - 6.0);
        if (del_x..del_x + BTN).contains(&x) {
            return Some(Hit::Del(i));
        }
        if (pin_x..pin_x + BTN).contains(&x) {
            return Some(Hit::Pin(i));
        }
        Some(Hit::Row(i))
    }

    /// Закрепить/удалить. Строку (вставку) обрабатывает `main.rs` — ему нужно окно и сворачивание острова.
    pub fn press(&mut self, h: Hit) {
        match h {
            Hit::Pin(i) => self.history.toggle_pin(i as usize),
            Hit::Del(i) => {
                self.history.remove(i as usize);
                let max = self.max_scroll() as f64;
                if self.scroll.target > max {
                    self.scroll.retarget(max, 600.0, 1.0, 1.0);
                }
            }
            Hit::Row(_) => {}
        }
    }

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let a = alpha;
        let items = &self.history.items;
        k.text(g, "Буфер обмена", &self.title, gfx::rect(ox, oy, ox + 300.0, oy + HEAD_H), theme::FG, a);
        if !items.is_empty() {
            let n = format!("{} {}", items.len(), plural(items.len()));
            k.text(
                g,
                &n,
                &self.meta,
                gfx::rect(ox + CONTENT_W - 200.0, oy, ox + CONTENT_W - 6.0, oy + HEAD_H),
                theme::MUTED,
                a,
            );
        } else {
            let r = gfx::rect(ox, oy + LIST_T, ox + CONTENT_W, oy + LIST_B);
            k.text(g, "Скопируйте что-нибудь — оно появится здесь", &self.empty, r, theme::MUTED, a);
            return;
        }

        let clip = gfx::rect(ox, oy + LIST_T, ox + CONTENT_W, oy + LIST_B);
        unsafe { g.ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        let top = oy + LIST_T - self.scroll.x as f32;
        for (k_row, &i) in order(items).iter().enumerate() {
            let y = top + k_row as f32 * (ROW_H + ROW_GAP);
            if y + ROW_H < oy + LIST_T || y > oy + LIST_B {
                continue;
            }
            self.row(g, k, &items[i], i as u16, ox, y, hover, a);
        }
        unsafe { g.ctx.PopAxisAlignedClip() };
    }

    #[allow(clippy::too_many_arguments)]
    fn row(&self, g: &Gfx, k: &Kit, it: &Item, i: u16, ox: f32, y: f32, hover: Option<Hit>, a: f32) {
        let over = matches!(hover, Some(Hit::Row(j) | Hit::Pin(j) | Hit::Del(j)) if j == i);
        k.fill_round(g, ox, y, CONTENT_W, ROW_H, 12.0, if over { ROW_HOVER } else { theme::CARD }, a);

        // значок типа
        let (bx, by) = (ox + 8.0, y + 6.0);
        k.fill_round(g, bx, by, 28.0, 28.0, 9.0, theme::PLATE, a);
        let kind = it.kind();
        let icon = match kind {
            Kind::Link => Some(0),
            Kind::Code => Some(1),
            Kind::Image => Some(2),
            Kind::Files => Some(3),
            _ => None,
        };
        match (kind, icon) {
            (_, Some(ic)) => k.icon(g, &self.icons[ic], bx + 6.0, by + 6.0, 16.0, 1.6, theme::CHIP_FG, a),
            (Kind::Color, _) => k.circle(g, bx + 14.0, by + 14.0, 8.0, swatch(it.text()).unwrap_or(theme::MUTED), a),
            _ => {
                let l = match kind {
                    Kind::Email => "@",
                    Kind::Phone => "☏",
                    _ => "T",
                };
                k.text(g, l, &self.badge, gfx::rect(bx, by, bx + 28.0, by + 28.0), theme::CHIP_FG, a);
            }
        }

        // справа: откуда и когда; при наведении — кнопки
        let right = CONTENT_W - 2.0 * BTN - 18.0;
        let src = it.source();
        let meta = if src.is_empty() {
            ago(it.time())
        } else {
            format!("{src} · {}", ago(it.time()))
        };
        k.text(g, &meta, &self.meta, gfx::rect(ox + right - 170.0, y, ox + right, y + ROW_H), theme::MUTED, a);
        let text_r = gfx::rect(ox + 46.0, y, ox + right - 180.0, y + ROW_H);
        k.text(g, &preview(it), &self.body, text_r, theme::FG, a);

        let (pin_x, del_x) = (ox + CONTENT_W - 2.0 * BTN - 10.0, ox + CONTENT_W - BTN - 6.0);
        let by = y + (ROW_H - BTN) / 2.0;
        if over || it.pinned() {
            if hover == Some(Hit::Pin(i)) {
                k.fill_round(g, pin_x, by, BTN, BTN, 9.0, theme::CHIP_HOVER, a);
            }
            let c = if it.pinned() { theme::ACCENT } else { theme::MUTED };
            k.icon(g, &self.icons[4], pin_x + 7.0, by + 7.0, 14.0, 1.6, c, a);
        }
        if over {
            if hover == Some(Hit::Del(i)) {
                k.fill_round(g, del_x, by, BTN, BTN, 9.0, theme::CHIP_HOVER, a);
            }
            k.icon(g, &self.icons[5], del_x + 7.0, by + 7.0, 14.0, 1.6, theme::MUTED, a);
        }
    }
}

fn plural(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (1, r) if r != 11 => "запись",
        (2..=4, r) if !(12..=14).contains(&r) => "записи",
        _ => "записей",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn слова_и_цвета() {
        assert_eq!(plural(1), "запись");
        assert_eq!(plural(3), "записи");
        assert_eq!(plural(11), "записей");
        assert_eq!(plural(22), "записи");
        assert_eq!(swatch("#fff"), Some((1.0, 1.0, 1.0, 1.0)));
        assert!(swatch("rgb(255, 0, 0)").is_some_and(|c| c.0 == 1.0 && c.1 == 0.0));
    }
}
