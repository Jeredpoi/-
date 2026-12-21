//! Раскрытая панель: полоса вкладок с бегущей подсветкой, круглые кнопки справа, место под содержимое вкладки.
//! Раскладка — как в `MainWindow.xaml` C#-версии: поля 16/10/16/16, вкладки высотой 32, иконки 18, подписи 12.

use crate::gfx::{self, Gfx};
use crate::spring::Spring;
use crate::svgpath;
use crate::theme::{self, Rgba};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;
use windows_numerics::Matrix3x2;

pub struct Tab {
    pub id: &'static str,
    pub title: &'static str,
    icon: &'static str,
}

/// Вкладки в том же порядке и с теми же иконками, что в C#-версии (`Icons` в `Services/Toasts.cs`).
pub const TABS: [Tab; 10] = [
    Tab {
        id: "home",
        title: "Главная",
        icon: "M4 10.5L12 4l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z",
    },
    Tab {
        id: "clipboard",
        title: "Буфер",
        icon: "M9 3.5h6a1 1 0 0 1 1 1V6H8V4.5a1 1 0 0 1 1-1zM8 5H6.5A1.5 1.5 0 0 0 5 6.5v12A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-12A1.5 1.5 0 0 0 17.5 5H16M9 11h6M9 15h4",
    },
    Tab {
        id: "shelf",
        title: "Полка",
        icon: "M4 13.5l2.2-7.2a1.5 1.5 0 0 1 1.4-1.1h8.8a1.5 1.5 0 0 1 1.4 1.1L20 13.5V18a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18zM4 13.5h4.5l1.2 2h4.6l1.2-2H20",
    },
    Tab {
        id: "phone",
        title: "Телефон",
        icon: "M8 3.5h8A1.5 1.5 0 0 1 17.5 5v14a1.5 1.5 0 0 1-1.5 1.5H8A1.5 1.5 0 0 1 6.5 19V5A1.5 1.5 0 0 1 8 3.5zM11 17.5h2",
    },
    Tab {
        id: "text",
        title: "Текст",
        icon: "M5 7.5V5h14v2.5M12 5v14M9.5 19h5",
    },
    Tab {
        id: "chat",
        title: "Чат",
        icon: "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v8.5a1.5 1.5 0 0 1-1.5 1.5h-7l-4.5 3.5V17H5a1.5 1.5 0 0 1-1.5-1.5V7A1.5 1.5 0 0 1 5 5.5zM8.5 11.2h.01M12 11.2h.01M15.5 11.2h.01",
    },
    Tab {
        id: "notes",
        title: "Заметка",
        icon: "M14.5 4.5l5 5L9 20H4v-5zM12.5 6.5l5 5",
    },
    Tab {
        id: "calendar",
        title: "Календарь",
        icon: "M8 2.5v4M16 2.5v4M3.5 9.5h17M5.5 4.5h13a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-12a2 2 0 0 1 2-2z",
    },
    Tab {
        id: "weather",
        title: "Погода",
        icon: "M8 3v1.2M3.2 8h1.2M4.6 4.6l.9.9M11.4 4.6l-.9.9M5.4 10.6a3 3 0 1 1 5.4-2.8M8.5 20h8a3.5 3.5 0 0 0 .4-7a5 5 0 0 0-9.4 1.3A2.9 2.9 0 0 0 8.5 20z",
    },
    Tab {
        id: "controls",
        title: "Управление",
        icon: "M4.5 7h8.5M17 7h2.5M4.5 17h2.5M11 17h8.5M15 4.5v5M9 14.5v5",
    },
];

const MOON: &str = "M19.5 14.5A8 8 0 0 1 9.5 4.5a8 8 0 1 0 10 10z";
const PIN: &str = "M9 4h6l-1 5 3 3v1.5H7V12l3-3zM12 13.5V20";
const GEAR: &str = "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2zM12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6";

/// Круглые кнопки справа.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
    Dnd,
    Pin,
    Settings,
}
const CHIPS: [(Chip, &str); 3] = [(Chip::Dnd, MOON), (Chip::Pin, PIN), (Chip::Settings, GEAR)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Tab(usize),
    Chip(Chip),
}

// размеры, DIP
const PAD_L: f32 = 16.0;
const PAD_T: f32 = 10.0;
const ROW_H: f32 = 32.0;
const TAB_PAD: f32 = 9.0;
const TAB_ICON: f32 = 18.0;
const TAB_GAP: f32 = 7.0;
const TAB_MARGIN: f32 = 2.0;
const CHIP: f32 = 28.0;
const CHIP_ICON: f32 = 13.0;
const CHIP_GAP: f32 = 6.0;
pub const CONTENT_W: f32 = 868.0;

pub struct Panel {
    pub current: usize,
    pub hover: Option<Target>,
    pub dnd: bool,
    pub pinned: bool,
    ind_x: Spring,
    ind_w: Spring,
    tab_icons: Vec<ID2D1PathGeometry>,
    chip_icons: Vec<ID2D1PathGeometry>,
    label_w: Vec<f32>,
    label_fmt: IDWriteTextFormat,
    body_fmt: IDWriteTextFormat,
    stroke: ID2D1StrokeStyle1,
    brush: ID2D1SolidColorBrush,
}

impl Panel {
    pub fn new(g: &Gfx) -> Result<Self> {
        let label_fmt = g.text_format(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let body_fmt = g.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            body_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            body_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let geo = |d: &str| svgpath::geometry(&g.factory, &svgpath::parse(d), 1.0, 0.0, 0.0, false);
        let tab_icons = TABS.iter().map(|t| geo(t.icon)).collect::<Result<Vec<_>>>()?;
        let chip_icons = CHIPS.iter().map(|c| geo(c.1)).collect::<Result<Vec<_>>>()?;
        let mut label_w = Vec::new();
        for t in &TABS {
            let wide: Vec<u16> = t.title.encode_utf16().collect();
            let layout = unsafe { g.dwrite.CreateTextLayout(&wide, &label_fmt, 1000.0, 100.0)? };
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut m)? };
            label_w.push(m.widthIncludingTrailingWhitespace.ceil());
        }
        let props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            ..Default::default()
        };
        let stroke = unsafe { g.factory.CreateStrokeStyle(&props, None)? };
        let brush = unsafe { g.ctx.CreateSolidColorBrush(&g.srgb(1.0, 1.0, 1.0, 1.0), None)? };
        let mut p = Self {
            current: 0,
            hover: None,
            dnd: false,
            pinned: false,
            ind_x: Spring::new(0.0),
            ind_w: Spring::new(0.0),
            tab_icons,
            chip_icons,
            label_w,
            label_fmt,
            body_fmt,
            stroke,
            brush,
        };
        let (x, w) = p.tab_rect(0);
        p.ind_x = Spring::new(x as f64);
        p.ind_w = Spring::new(w as f64);
        Ok(p)
    }

    /// Ширина вкладки: только иконка, у выбранной — ещё подпись.
    fn tab_w(&self, i: usize) -> f32 {
        let base = TAB_PAD * 2.0 + TAB_ICON;
        if i == self.current { base + TAB_GAP + self.label_w[i] } else { base }
    }

    /// (x, ширина) вкладки относительно левого края содержимого.
    fn tab_rect(&self, i: usize) -> (f32, f32) {
        let x: f32 = (0..i).map(|k| self.tab_w(k) + TAB_MARGIN).sum();
        (x, self.tab_w(i))
    }

    fn chip_x(&self, k: usize) -> f32 {
        // справа налево: настройки у самого края
        CONTENT_W - (CHIPS.len() - k) as f32 * CHIP - (CHIPS.len() - 1 - k) as f32 * CHIP_GAP
    }

    pub fn select(&mut self, i: usize) {
        if i >= TABS.len() || i == self.current {
            return;
        }
        self.current = i;
        let (x, w) = self.tab_rect(i);
        self.ind_x.retarget(x as f64, 700.0, 0.9, 3.0);
        self.ind_w.retarget(w as f64, 700.0, 0.9, 3.0);
    }

    pub fn animating(&self) -> bool {
        !(self.ind_x.settled() && self.ind_w.settled())
    }

    pub fn step(&mut self, dt: f64) {
        self.ind_x.step(dt);
        self.ind_w.step(dt);
        if !self.animating() {
            self.ind_x.snap();
            self.ind_w.snap();
        }
    }

    /// Что под курсором. (px, py) — DIP относительно левого верхнего угла острова.
    pub fn hit(&self, px: f32, py: f32) -> Option<Target> {
        let (x, y) = (px - PAD_L, py - PAD_T);
        if !(0.0..ROW_H).contains(&y) {
            return None;
        }
        for i in 0..TABS.len() {
            let (tx, tw) = self.tab_rect(i);
            if x >= tx && x < tx + tw {
                return Some(Target::Tab(i));
            }
        }
        for (k, c) in CHIPS.iter().enumerate() {
            let cx = self.chip_x(k);
            let cy = (ROW_H - CHIP) / 2.0;
            if x >= cx && x < cx + CHIP && y >= cy && y < cy + CHIP {
                return Some(Target::Chip(c.0));
            }
        }
        None
    }

    fn fill_round(&self, g: &Gfx, l: f32, t: f32, w: f32, h: f32, r: f32, c: Rgba, alpha: f32) {
        unsafe {
            self.brush.SetColor(&g.srgb(c.0, c.1, c.2, c.3 * alpha));
            let rr = D2D1_ROUNDED_RECT {
                rect: gfx::rect(l, t, l + w, t + h),
                radiusX: r,
                radiusY: r,
            };
            g.ctx.FillRoundedRectangle(&rr, &self.brush);
        }
    }

    fn icon(&self, g: &Gfx, geo: &ID2D1PathGeometry, x: f32, y: f32, size: f32, c: Rgba, alpha: f32) {
        let s = size / 24.0;
        unsafe {
            g.ctx.SetTransform(&Matrix3x2 {
                m11: s,
                m12: 0.0,
                m21: 0.0,
                m22: s,
                m31: x,
                m32: y,
            });
            self.brush.SetColor(&g.srgb(c.0, c.1, c.2, c.3 * alpha));
            g.ctx.DrawGeometry(geo, &self.brush, 1.75, &self.stroke);
            g.ctx.SetTransform(&Matrix3x2::identity());
        }
    }

    fn text(&self, g: &Gfx, s: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F, c: Rgba, alpha: f32) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&g.srgb(c.0, c.1, c.2, c.3 * alpha));
            g.ctx
                .DrawText(&wide, fmt, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Нарисовать панель. (ox, oy) — левый верхний угол острова, `alpha` — проявление при раскрытии.
    pub fn draw(&self, g: &Gfx, ox: f32, oy: f32, h: f32, alpha: f32) {
        if alpha <= 0.01 {
            return;
        }
        let (x0, y0) = (ox + PAD_L, oy + PAD_T);
        // бегущая подсветка выбранной вкладки
        self.fill_round(g, x0 + self.ind_x.x as f32, y0, self.ind_w.x as f32, ROW_H, 16.0, theme::TAB_INDICATOR, alpha);
        for (i, t) in TABS.iter().enumerate() {
            let (tx, tw) = self.tab_rect(i);
            let sel = i == self.current;
            let hov = self.hover == Some(Target::Tab(i));
            if hov && !sel {
                self.fill_round(g, x0 + tx, y0, tw, ROW_H, 16.0, theme::TAB_HOVER, alpha);
            }
            let fg = if sel || hov { theme::FG } else { theme::MUTED };
            let ix = x0 + tx + TAB_PAD;
            self.icon(g, &self.tab_icons[i], ix, y0 + (ROW_H - TAB_ICON) / 2.0, TAB_ICON, fg, alpha);
            if sel {
                let lx = ix + TAB_ICON + TAB_GAP;
                self.text(
                    g,
                    t.title,
                    &self.label_fmt,
                    gfx::rect(lx, y0, lx + self.label_w[i] + 4.0, y0 + ROW_H),
                    fg,
                    alpha,
                );
            }
        }
        for (k, (chip, _)) in CHIPS.iter().enumerate() {
            let cx = x0 + self.chip_x(k);
            let cy = y0 + (ROW_H - CHIP) / 2.0;
            let on = match chip {
                Chip::Dnd => self.dnd,
                Chip::Pin => self.pinned,
                Chip::Settings => false,
            };
            let bg = if on {
                theme::SEL_BG
            } else if self.hover == Some(Target::Chip(*chip)) {
                theme::CHIP_HOVER
            } else {
                theme::CHIP_BG
            };
            self.fill_round(g, cx, cy, CHIP, CHIP, 13.0, bg, alpha);
            let fg = if on { theme::ACCENT } else { theme::CHIP_FG };
            let o = (CHIP - CHIP_ICON) / 2.0;
            self.icon(g, &self.chip_icons[k], cx + o, cy + o, CHIP_ICON, fg, alpha);
        }
        // содержимое вкладки — пока заглушка: вкладки переносятся по одной
        let top = y0 + ROW_H + 12.0;
        let msg = format!("«{}» переносится на Rust", TABS[self.current].title);
        self.text(g, &msg, &self.body_fmt, gfx::rect(x0, top, x0 + CONTENT_W, oy + h - 16.0), theme::MUTED, alpha);
    }
}
