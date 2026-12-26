//! Раскрытая панель: полоса вкладок с бегущей подсветкой, круглые кнопки справа, место под содержимое вкладки.
//! Раскладка — как в `MainWindow.xaml` C#-версии: поля 16/10/16/16, вкладки высотой 32, иконки 18, подписи 12.

use crate::calendar::{self, Calendar};
use crate::chatview::{self, ChatView};
use crate::cliptab::{self, ClipTab};
use crate::controls::{self, Controls};
use crate::edit::Field;
use crate::gfx::{self, Gfx};
use crate::home::{self, Home};
use crate::motion;
use crate::notesview::{self, NotesView};
use crate::phoneview::{self, PhoneView};
use crate::shelf::{self, Shelf};
use crate::spring::Spring;
use crate::textview::{self, TextView};
use crate::theme;
use crate::tiny::{self, Live};
use crate::ui::{self, Kit};
use crate::weather_view::{self, WeatherView};
use std::time::Instant;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;

pub struct Tab {
    pub id: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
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
pub const GEAR: &str = "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2zM12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6";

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
    Home(home::Hit),
    Weather(weather_view::Hit),
    Calendar(calendar::Hit),
    Clip(cliptab::Hit),
    Shelf(shelf::Hit),
    Phone(phoneview::Hit),
    Text(textview::Hit),
    Chat(chatview::Hit),
    Notes(notesview::Hit),
    Controls(controls::Hit),
    /// чип VPN
    Vpn,
}

/// Индекс вкладки «Погода» в `TABS`.
pub const WEATHER: usize = 8;

/// Все вкладки в порядке из `TabOrder`; новые, которых там ещё нет, встают после своей соседки слева, как в C#.
pub fn tab_order(m: &serde_json::Map<String, serde_json::Value>) -> Vec<usize> {
    let mut v: Vec<usize> = Vec::new();
    let saved = m.get("TabOrder").and_then(|v| v.as_array());
    for id in saved.into_iter().flatten().filter_map(|v| v.as_str()) {
        if let Some(i) = TABS.iter().position(|t| t.id == id)
            && !v.contains(&i)
        {
            v.push(i);
        }
    }
    for i in 0..TABS.len() {
        if !v.contains(&i) {
            let after = (0..i).rev().find_map(|j| v.iter().position(|&k| k == j));
            v.insert(after.map_or(0, |p| p + 1), i);
        }
    }
    v
}

pub fn tab_hidden(m: &serde_json::Map<String, serde_json::Value>, id: &str) -> bool {
    m.get("HiddenTabs")
        .and_then(|v| v.as_array())
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id)))
}

/// Через сколько показать подсказку, мс.
const TIP_MS: u128 = 500;

/// Отступ содержимого вкладки от верха панели (под полосой вкладок).
const BODY_T: f32 = PAD_T + ROW_H + 12.0;

// размеры, DIP
const PAD_L: f32 = 16.0;
const PAD_T: f32 = 10.0;
const ROW_H: f32 = 32.0;
const TAB_PAD: f32 = 9.0;
const TAB_ICON: f32 = 18.0;
const TAB_GAP: f32 = 7.0;
/// смена вкладки целиком, с
const TAB_TIME: f32 = 0.36;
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
    /// видимые вкладки по порядку; «Главная» есть всегда
    order: Vec<usize>,
    ind_x: Spring,
    ind_w: Spring,
    /// насколько выехала подпись вкладки, 0…1
    wide: [f32; TABS.len()],
    /// с какой вкладки ушли и сколько секунд назад
    prev: usize,
    tab_t: f32,
    tab_icons: Vec<ID2D1PathGeometry>,
    chip_icons: Vec<ID2D1PathGeometry>,
    label_w: Vec<f32>,
    label_fmt: IDWriteTextFormat,
    kit: Kit,
    pub home: Home,
    pub weather: WeatherView,
    pub calendar: Calendar,
    pub clip: ClipTab,
    pub shelf: Shelf,
    pub phone: PhoneView,
    pub text: TextView,
    pub chat: ChatView,
    pub notes: NotesView,
    pub controls: Controls,
    /// когда курсор пришёл на `hover` и показана ли уже подсказка
    hover_at: Instant,
    /// значок, который сейчас шевелится: коснулись курсором
    stir: Option<(Target, Instant)>,
    tip_on: bool,
    /// насколько проявились подсказка и карточка VPN
    tip_t: f32,
    vpn_t: f32,
    tip_at: (f32, f32),
    /// где курсор мыши (от угла острова) — у него показываем подсказку
    pub cursor: (f32, f32),
    tip_fmt: IDWriteTextFormat,
    pub vpn: crate::vpn::View,
}

/// Индекс вкладки «Календарь» в `TABS`.
pub const CALENDAR: usize = 7;
/// Индекс вкладки «Буфер» в `TABS`.
pub const CLIP: usize = 1;
pub const SHELF: usize = 2;
pub const PHONE: usize = 3;
pub const TEXT: usize = 4;
pub const CHAT: usize = 5;
pub const NOTES: usize = 6;
pub const CONTROLS: usize = 9;

impl Panel {
    pub fn new(g: &Gfx) -> Result<Self> {
        let label_fmt = g.text_format(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        unsafe {
            label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            // пока вкладка раздвигается, подпись обрезается краем, а не ломается на две строки
            label_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        let geo = |d: &str| ui::geo(g, d);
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
        let kit = Kit::new(g)?;
        kit.cooling();
        let home = Home::new(g)?;
        let weather = WeatherView::new(g)?;
        let calendar = Calendar::new(g)?;
        let clip = ClipTab::new(g)?;
        let mut p = Self {
            current: 0,
            hover: None,
            dnd: false,
            pinned: false,
            order: (0..TABS.len()).collect(),
            ind_x: Spring::new(0.0),
            ind_w: Spring::new(0.0),
            wide: std::array::from_fn(|i| (i == 0) as u8 as f32),
            prev: 0,
            tab_t: TAB_TIME,
            tab_icons,
            chip_icons,
            label_w,
            label_fmt,
            kit,
            home,
            weather,
            calendar,
            clip,
            shelf: Shelf::new(g)?,
            phone: PhoneView::new(g)?,
            text: TextView::new(g)?,
            chat: ChatView::new(g)?,
            notes: NotesView::new(g)?,
            controls: Controls::new(g)?,
            hover_at: Instant::now(),
            stir: None,
            tip_on: false,
            tip_t: 0.0,
            vpn_t: 0.0,
            tip_at: (0.0, 0.0),
            cursor: (0.0, 0.0),
            tip_fmt: ui::one_line(g, 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            vpn: crate::vpn::View::new(g)?,
        };
        let (x, w) = p.tab_rect(0);
        p.ind_x = Spring::new(x as f64);
        p.ind_w = Spring::new(w as f64);
        Ok(p)
    }

    /// Ширина вкладки: только иконка, у выбранной — ещё подпись.
    /// Подпись выезжает плавно, поэтому соседние вкладки раздвигаются, а не прыгают.
    fn tab_w(&self, i: usize) -> f32 {
        TAB_PAD * 2.0 + TAB_ICON + (TAB_GAP + self.label_w[i]) * self.wide[i]
    }

    /// Место выбранной вкладки, когда всё доедет.
    fn tab_final(&self) -> (f32, f32) {
        let base = TAB_PAD * 2.0 + TAB_ICON;
        (
            self.place_of(self.current) as f32 * (base + TAB_MARGIN),
            base + TAB_GAP + self.label_w[self.current],
        )
    }

    /// (x, ширина) вкладки относительно левого края содержимого.
    fn tab_rect(&self, i: usize) -> (f32, f32) {
        let x: f32 = self.strip().take_while(|&k| k != i).map(|k| self.tab_w(k) + TAB_MARGIN).sum();
        (x, self.tab_w(i))
    }

    fn chip_x(&self, k: usize) -> f32 {
        // справа налево: настройки у самого края
        CONTENT_W - (CHIPS.len() - k) as f32 * CHIP - (CHIPS.len() - 1 - k) as f32 * CHIP_GAP
    }

    /// Левый верхний угол чипа VPN (слева от круглых кнопок) относительно левого края содержимого.
    fn vpn_xy(&self) -> (f32, f32) {
        (self.chip_x(0) - CHIP_GAP - self.vpn.width(), (ROW_H - crate::vpn::H) / 2.0)
    }

    /// Карточка VPN поверх содержимого вкладки, пока курсор на чипе.
    pub fn draw_vpn_card(&self, g: &Gfx, ox: f32, oy: f32, alpha: f32) {
        let p = motion::out(self.vpn_t);
        if self.vpn_t > 0.0 && alpha > 0.01 {
            let (vx, vy) = self.vpn_xy();
            let (right, top) = (ox + PAD_L + vx + self.vpn.width(), oy + PAD_T + vy + crate::vpn::H);
            // карточка вырастает из чипа
            motion::placed(g, 0.9 + 0.1 * p, 0.0, (right - 20.0, top), (0.0, -6.0 * (1.0 - p)), || {
                self.vpn.draw_card(g, right, top, ox + PAD_L, alpha * p)
            });
        }
    }

    /// Вкладки полосы слева направо: видимые по порядку и открытая, даже если она скрыта.
    fn strip(&self) -> impl Iterator<Item = usize> + '_ {
        let extra = (!self.order.contains(&self.current)).then_some(self.current);
        self.order.iter().copied().chain(extra)
    }

    fn place_of(&self, i: usize) -> usize {
        self.strip().position(|k| k == i).unwrap_or(self.order.len())
    }

    /// Порядок и скрытые вкладки из настроек.
    pub fn set_tabs(&mut self, s: &crate::settings::Settings) {
        let order = tab_order(&s.rest);
        let order: Vec<usize> = order.into_iter().filter(|&i| i == 0 || !tab_hidden(&s.rest, TABS[i].id)).collect();
        if order == self.order {
            return;
        }
        self.order = order;
        if !self.order.contains(&self.current) {
            self.select(0);
        }
        let (x, w) = self.tab_final();
        self.ind_x = Spring::new(x as f64);
        self.ind_w = Spring::new(w as f64);
        self.wide = std::array::from_fn(|i| (i == self.current) as u8 as f32);
    }

    /// Вкладка по номеру в полосе (Ctrl+1…9).
    pub fn nth(&self, n: usize) -> Option<usize> {
        self.order.get(n).copied()
    }

    /// Соседняя вкладка полосы (Ctrl+Tab).
    pub fn beside(&self, back: bool) -> usize {
        let n = self.order.len();
        let p = self.place_of(self.current).min(n - 1);
        self.order[if back { (p + n - 1) % n } else { (p + 1) % n }]
    }

    pub fn select(&mut self, i: usize) {
        if i >= TABS.len() || i == self.current {
            return;
        }
        self.prev = self.current;
        self.tab_t = 0.0;
        self.current = i;
        self.text.edit.focus(false);
        if i == CHAT {
            self.chat.shown();
        } else {
            self.chat.edit.focus(false);
        }
        self.notes.focus(None);
        self.notes.flush();
        if i == NOTES {
            self.notes.shown();
        }
        self.weather.escape();
        if i == WEATHER {
            self.weather.shown();
        }
        if i == CALENDAR {
            self.calendar.shown();
        }
        if i == CLIP {
            self.clip.shown();
        }
        if i == CONTROLS {
            self.controls.shown();
        }
        let (x, w) = self.tab_final();
        self.ind_x.retarget(x as f64, 300.0, 1.0, 3.0);
        self.ind_w.retarget(w as f64, 300.0, 1.0, 3.0);
    }

    /// Остров раскрыли: открытая вкладка перечитывает своё.
    pub fn opened(&mut self) {
        self.kit.flow.forget();
        self.clip.opened();
        if self.current == CHAT {
            self.chat.shown();
        }
        if self.current == CONTROLS {
            self.controls.shown();
        }
        if self.current == WEATHER {
            self.weather.shown();
        }
    }

    pub fn animating(&self) -> bool {
        !(self.ind_x.settled() && self.ind_w.settled())
            || self.tab_t < TAB_TIME
            || self.wide.iter().enumerate().any(|(i, w)| *w != (i == self.current) as u8 as f32)
            || self.vpn_t != (self.hover == Some(Target::Vpn)) as u8 as f32
            || self.tip_t != self.tip_on as u8 as f32
            || self.hover_at.elapsed().as_millis() < ui::HOVER_MS
            || self.kit.tapping()
            || self.kit.flow.moving()
            || self.stir.is_some_and(|(_, at)| at.elapsed().as_secs_f32() < tiny::TIME + 0.05)
            || self.current == NOTES && self.notes.animating()
            || self.calendar.animating()
            || self.clip.animating()
            || self.shelf.animating()
            || (self.current == PHONE && self.phone.animating())
            || (self.current == 0 && self.home.animating())
            || (self.current == CHAT && self.chat.animating())
            || (self.current == CONTROLS && self.controls.animating())
    }

    pub fn step(&mut self, dt: f64) {
        self.kit.flow.step(dt as f32);
        self.ind_x.step(dt);
        self.ind_w.step(dt);
        self.tab_t = (self.tab_t + dt as f32).min(TAB_TIME);
        for (i, w) in self.wide.iter_mut().enumerate() {
            motion::toward(w, (i == self.current) as u8 as f32, 13.0, dt as f32);
        }
        let vpn = self.hover == Some(Target::Vpn);
        let step = |t: f32, on: bool, up: f32, down: f32| (t + dt as f32 * if on { 1.0 / up } else { -1.0 / down }).clamp(0.0, 1.0);
        self.vpn_t = step(self.vpn_t, vpn, 0.2, 0.12);
        self.tip_t = step(self.tip_t, self.tip_on, 0.13, 0.01);
        self.calendar.step(dt);
        self.clip.step(dt);
        self.shelf.step(dt);
        self.phone.step(dt);
        self.home.step(dt);
        self.controls.step(dt);
        self.chat.step(dt);
        if self.ind_x.settled() && self.ind_w.settled() {
            self.ind_x.snap();
            self.ind_w.snap();
        }
    }

    /// Колёсико над содержимым вкладки. (px, py) — как в `hit`. `true` — надо перерисовать.
    pub fn wheel(&mut self, px: f32, py: f32, delta: i32) -> bool {
        match self.current {
            WEATHER => self.weather.wheel(py - BODY_T, delta),
            CALENDAR => self.calendar.wheel(px - PAD_L, py - BODY_T, delta),
            CLIP => self.clip.wheel(px - PAD_L, py - BODY_T, delta),
            SHELF => self.shelf.wheel(delta),
            PHONE => self.phone.wheel(px - PAD_L, py - BODY_T, delta),
            CHAT => self.chat.wheel(px - PAD_L, py - BODY_T, delta),
            TEXT => self.text.wheel(px - PAD_L, py - BODY_T, delta),
            NOTES => self.notes.wheel(px - PAD_L, py - BODY_T, delta),
            CONTROLS => self.controls.wheel(px - PAD_L, py - BODY_T, delta, &mut self.home.audio),
            0 => self.home.wheel(px - PAD_L, py - BODY_T, delta),
            _ => false,
        }
    }

    /// Точка острова → точка содержимого вкладки.
    pub fn body(px: f32, py: f32) -> (f32, f32) {
        (px - PAD_L, py - BODY_T)
    }

    /// Набранный символ — полю ввода, если курсор в нём.
    pub fn type_char(&mut self, c: char) -> bool {
        match self.current {
            CHAT => self.chat.char(c),
            WEATHER => self.weather.char(c),
            CALENDAR => self.calendar.char(c),
            TEXT => self.text.edit.char(c),
            NOTES => self.notes.char(c),
            CONTROLS => self.controls.char(c),
            _ => false,
        }
    }

    /// Клавиша — полю ввода, если курсор в нём. `true` — обработана.
    pub fn type_key(&mut self, vk: u16, ctrl: bool, shift: bool, hwnd: HWND) -> bool {
        match self.current {
            CHAT => self.chat.key(vk, ctrl, shift, hwnd),
            WEATHER => self.weather.type_key(vk, ctrl, shift, hwnd),
            CALENDAR => self.calendar.type_key(vk, ctrl, shift, hwnd),
            TEXT => self.text.edit.key(vk, ctrl, shift, hwnd),
            NOTES => self.notes.key(vk, ctrl, shift, hwnd),
            CONTROLS => self.controls.type_key(vk, ctrl, shift, hwnd),
            CLIP => self.clip.type_key(vk, ctrl, shift, hwnd),
            _ => false,
        }
    }

    /// Мышь тянет выделение в поле ввода. `true` — надо перерисовать.
    pub fn select_drag(&mut self, x: f32, y: f32) -> bool {
        match self.current {
            CHAT => self.chat.drag(x, y),
            TEXT => self.text.edit.drag(x, y),
            WEATHER => self.weather.drag(x, y),
            CALENDAR => self.calendar.drag(x, y),
            NOTES => self.notes.drag(x, y),
            CONTROLS => self.controls.drag(x, y, &mut self.home.audio),
            _ => false,
        }
    }

    /// Кнопку мыши отпустили. `true` — надо перерисовать.
    pub fn mouse_up(&mut self) -> bool {
        self.shelf.up();
        self.text.edit.up();
        self.weather.edit.up();
        self.calendar.up();
        self.chat.up();
        self.controls.up();
        self.notes.up()
    }

    /// По элементу под курсором щёлкнули.
    pub fn tapped(&self) {
        if self.hover.is_some() {
            self.kit.tap();
        }
    }

    /// Курсор мыши перешёл на другой элемент (или ушёл).
    pub fn set_hover(&mut self, t: Option<Target>) {
        self.hover = t;
        self.hover_at = Instant::now();
        self.tip_on = false;
        if let Some(t @ (Target::Tab(_) | Target::Chip(_))) = t {
            self.stir = Some((t, self.hover_at));
        }
    }

    /// Текст подсказки для элемента под курсором.
    fn tip(&self) -> Option<String> {
        let s = match self.hover? {
            Target::Chip(Chip::Dnd) => "Не беспокоить: уведомления приложений не показываются".into(),
            Target::Chip(Chip::Pin) => "Закрепить: остров не сворачивается".into(),
            Target::Chip(Chip::Settings) if crate::update::found() => "Настройки · вышло обновление".into(),
            Target::Chip(Chip::Settings) => "Настройки".into(),
            // у открытой вкладки название и так видно
            Target::Tab(i) if i != self.current => TABS[i].title.into(),
            Target::Clip(h) => self.clip.tip(h).into(),
            Target::Home(h) => self.home.tip(h),
            Target::Weather(h) => self.weather.tip(h),
            Target::Calendar(h) => self.calendar.tip(h),
            Target::Shelf(h) => self.shelf.tip(h),
            Target::Phone(h) => self.phone.tip(h),
            Target::Text(h) => TextView::tip(h).into(),
            Target::Chat(h) => self.chat.tip(h),
            Target::Notes(h) => self.notes.tip(h),
            Target::Controls(h) => self.controls.tip(h),
            _ => return None,
        };
        (!s.is_empty()).then_some(s)
    }

    /// Сколько секунд значок под курсором уже шевелится; не он — стоит.
    fn stirred(&self, t: Target) -> f32 {
        self.stir.filter(|s| s.0 == t).map_or(tiny::TIME, |s| s.1.elapsed().as_secs_f32())
    }

    /// Подсказка у курсора — как `ToolTip` в `Styles.xaml`, но внутри панели.
    pub fn draw_tip(&self, g: &Gfx, ox: f32, oy: f32, alpha: f32) {
        if !self.tip_on {
            return;
        }
        let Some(s) = self.tip() else { return };
        let w = (cliptab::measure(g, &s, &self.tip_fmt).ceil() + 22.0).min(CONTENT_W);
        let (cx, cy) = self.tip_at;
        let x = (cx - w / 2.0).min(CONTENT_W + 2.0 * PAD_L - w - 6.0).max(6.0);
        // под курсором, а у нижнего края панели — целиком под кнопками, на краю острова: соседние кнопки не закрывает
        let y = if cy + 50.0 > BODY_T + 400.0 {
            (cy + 24.0).max(BODY_T + 404.0)
        } else {
            cy + 24.0
        };
        let p = motion::out(self.tip_t);
        let (oy, alpha) = (oy + 5.0 * (1.0 - p), alpha * p);
        self.kit.fill_round(g, ox + x, oy + y, w, 30.0, 10.0, theme::CHIP_BG, alpha);
        self.kit.stroke_round(g, ox + x, oy + y, w, 30.0, 10.0, theme::CARD_BORDER, alpha);
        let r = gfx::rect(ox + x + 11.0, oy + y, ox + x + w - 9.0, oy + y + 30.0);
        self.kit.text(g, &s, &self.tip_fmt, r, theme::FG, alpha);
    }

    /// Ширина чёлки, в которую подсказка влезает целиком.
    pub fn drop_hint_w(&self) -> f64 {
        self.shelf.hint_w() as f64
    }

    pub fn draw_drop_hint(&self, g: &Gfx, x: f32, y: f32, w: f32, h: f32) {
        self.shelf.draw_hint(g, &self.kit, x, y, w, h);
    }

    /// Клавиша без Ctrl. `true` — вкладка её обработала.
    pub fn key(&mut self, vk: u16) -> bool {
        match self.current {
            CALENDAR => self.calendar.key(vk),
            WEATHER => self.weather.key(vk),
            CONTROLS => self.controls.key(vk, &mut self.home.audio),
            _ => false,
        }
    }

    /// Таймер, пока панель раскрыта. `true` — надо перерисовать.
    pub fn tick(&mut self) -> bool {
        if !self.tip_on && self.hover_at.elapsed().as_millis() >= TIP_MS && self.tip().is_some() {
            self.tip_on = true;
            self.tip_at = self.cursor;
            return true;
        }
        match self.current {
            CHAT => self.chat.tick(),
            PHONE => self.phone.tick(),
            TEXT => self.text.edit.tick(),
            CLIP => self.clip.blink(),
            WEATHER => self.weather.edit.tick(),
            0 => self.home.tick(),
            CALENDAR => self.calendar.tick(),
            CONTROLS => self.controls.tick(&mut self.home.audio),
            _ => false,
        }
    }

    /// Что под курсором. (px, py) — DIP относительно левого верхнего угла острова.
    pub fn hit(&self, px: f32, py: f32) -> Option<Target> {
        let (x, y) = (px - PAD_L, py - PAD_T);
        if y >= ROW_H {
            return match self.current {
                0 => self.home.hit(px - PAD_L, py - BODY_T, self.clip.history.items.len()).map(Target::Home),
                WEATHER => self.weather.hit(px - PAD_L, py - BODY_T).map(Target::Weather),
                CALENDAR => self.calendar.hit(px - PAD_L, py - BODY_T).map(Target::Calendar),
                CLIP => self.clip.hit(px - PAD_L, py - BODY_T).map(Target::Clip),
                SHELF => self.shelf.hit(px - PAD_L, py - BODY_T).map(Target::Shelf),
                PHONE => self.phone.hit(px - PAD_L, py - BODY_T).map(Target::Phone),
                CHAT => self.chat.hit(px - PAD_L, py - BODY_T).map(Target::Chat),
                TEXT => self.text.hit(px - PAD_L, py - BODY_T).map(Target::Text),
                NOTES => self.notes.hit(px - PAD_L, py - BODY_T).map(Target::Notes),
                CONTROLS => self.controls.hit(px - PAD_L, py - BODY_T).map(Target::Controls),
                _ => None,
            };
        }
        if y < 0.0 {
            return None;
        }
        for i in self.strip() {
            let (tx, tw) = self.tab_rect(i);
            if x >= tx && x < tx + tw {
                return Some(Target::Tab(i));
            }
        }
        if self.vpn.info.active {
            let (vx, vy) = self.vpn_xy();
            if x >= vx && x < vx + self.vpn.width() && y >= vy && y < vy + crate::vpn::H {
                return Some(Target::Vpn);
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

    /// Нарисовать панель. (ox, oy) — левый верхний угол острова, `alpha` — проявление при раскрытии.
    pub fn draw(&self, g: &Gfx, ox: f32, oy: f32, alpha: f32) {
        if alpha <= 0.01 {
            return;
        }
        self.kit.flow.frame();
        let (x0, y0) = (ox + PAD_L, oy + PAD_T);
        // бегущая подсветка выбранной вкладки
        self.kit
            .fill_round(g, x0 + self.ind_x.x as f32, y0, self.ind_w.x as f32, ROW_H, 16.0, theme::TAB_INDICATOR, alpha);
        for i in self.strip() {
            let t = &TABS[i];
            let (tx, tw) = self.tab_rect(i);
            let sel = i == self.current;
            let hov = self.hover == Some(Target::Tab(i));
            let hot = self.kit.glow([x0 + tx, y0, TAB_ICON, ROW_H], hov && !sel);
            if hot > 0.0 {
                self.kit.fill_round(g, x0 + tx, y0, tw, ROW_H, 16.0, theme::TAB_HOVER, alpha * hot);
            }
            let fg = theme::mix(theme::MUTED, theme::FG, self.wide[i].max(hot));
            let ix = x0 + tx + TAB_PAD;
            let live = match i {
                0 | CALENDAR | CHAT => Live::Hop,
                SHELF => Live::Drop,
                PHONE => Live::Buzz,
                _ => Live::Rock,
            };
            let (iy, t0) = (y0 + (ROW_H - TAB_ICON) / 2.0, self.stirred(Target::Tab(i)));
            tiny::icon(&self.kit, g, &self.tab_icons[i], live, t0, ix, iy, TAB_ICON, 1.75, fg, alpha);
            if self.wide[i] > 0.02 {
                let lx = ix + TAB_ICON + TAB_GAP;
                let r = gfx::rect(lx, y0, lx + (self.label_w[i] + 4.0) * self.wide[i], y0 + ROW_H);
                unsafe { g.ctx.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                self.kit.text(g, t.title, &self.label_fmt, r, fg, alpha * motion::both(self.wide[i]));
                unsafe { g.ctx.PopAxisAlignedClip() };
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
            self.kit.fill_round(g, cx, cy, CHIP, CHIP, 13.0, bg, alpha);
            let fg = if on { theme::accent() } else { theme::CHIP_FG };
            let o = (CHIP - CHIP_ICON) / 2.0;
            let live = if *chip == Chip::Settings { Live::Spin } else { Live::Rock };
            let t0 = self.stirred(Target::Chip(*chip));
            tiny::icon(&self.kit, g, &self.chip_icons[k], live, t0, cx + o, cy + o, CHIP_ICON, 1.75, fg, alpha);
            // вышло обновление — точка на шестерёнке
            if *chip == Chip::Settings && crate::update::found() {
                self.kit.circle(g, cx + CHIP - 7.0, cy + 7.0, 5.5, theme::hex(0x000000, 1.0), alpha);
                self.kit.circle(g, cx + CHIP - 7.0, cy + 7.0, 3.5, theme::status::SUCCESS, alpha);
            }
        }
        let (vx, vy) = self.vpn_xy();
        self.vpn.draw_chip(g, x0 + vx, y0 + vy, self.hover == Some(Target::Vpn), alpha);
        let top = oy + BODY_T;
        // прежняя вкладка гаснет и чуть отъезжает, новая въезжает следом с той стороны, куда перешли
        let dir = if self.place_of(self.current) >= self.place_of(self.prev) { 1.0 } else { -1.0 };
        let gone = motion::out(motion::span(self.tab_t, 0.0, 0.11));
        if self.tab_t < TAB_TIME && gone < 1.0 {
            motion::placed(g, 1.0, 0.0, (0.0, 0.0), (-10.0 * dir * gone, 0.0), || {
                self.body_of(self.prev, g, (x0, top), alpha * (1.0 - gone))
            });
        }
        let p = motion::out(motion::span(self.tab_t, 0.06, TAB_TIME - 0.06));
        motion::placed(g, 1.0, 0.0, (0.0, 0.0), (26.0 * dir * (1.0 - p), 0.0), || {
            self.body_of(self.current, g, (x0, top), alpha * p)
        });
    }

    /// Содержимое вкладки `tab`.
    fn body_of(&self, tab: usize, g: &Gfx, (x0, top): (f32, f32), alpha: f32) {
        if alpha <= 0.01 {
            return;
        }
        let hov = match self.hover {
            Some(Target::Home(h)) => Some(h),
            _ => None,
        };
        if tab == 0 {
            self.home.draw(g, &self.kit, x0, top, hov, alpha, &self.clip);
            return;
        }
        if tab == CLIP {
            let hov = match self.hover {
                Some(Target::Clip(h)) => Some(h),
                _ => None,
            };
            self.clip.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == WEATHER {
            let hov = match self.hover {
                Some(Target::Weather(h)) => Some(h),
                _ => None,
            };
            self.weather.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == CALENDAR {
            let hov = match self.hover {
                Some(Target::Calendar(h)) => Some(h),
                _ => None,
            };
            self.calendar.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == SHELF {
            let hov = match self.hover {
                Some(Target::Shelf(h)) => Some(h),
                _ => None,
            };
            self.shelf.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == TEXT {
            let hov = match self.hover {
                Some(Target::Text(h)) => Some(h),
                _ => None,
            };
            self.text.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == CHAT {
            let hov = match self.hover {
                Some(Target::Chat(h)) => Some(h),
                _ => None,
            };
            self.chat.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == NOTES {
            let hov = match self.hover {
                Some(Target::Notes(h)) => Some(h),
                _ => None,
            };
            self.notes.draw(g, &self.kit, x0, top, hov, alpha);
            return;
        }
        if tab == CONTROLS {
            let hov = match self.hover {
                Some(Target::Controls(h)) => Some(h),
                _ => None,
            };
            self.controls.draw(g, &self.kit, x0, top, hov, alpha, &self.home.audio);
            return;
        }
        if tab == PHONE {
            let hov = match self.hover {
                Some(Target::Phone(h)) => Some(h),
                _ => None,
            };
            self.phone.draw(g, &self.kit, x0, top, hov, alpha);
        }
    }
}
