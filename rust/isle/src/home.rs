//! Вкладка «Главная» — раскладка один в один с `HomeView.xaml` C#-версии:
//! слева карточка плеера (или «Недавно скопировано»), под ней громкость и устройство,
//! справа сетка инструментов 2×4, внизу ярлыки с отсчётом до Нового года и кнопкой «Голос».
//! Все размеры — DIP от левого верхнего угла содержимого вкладки (868×400).

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::time::Instant;

use crate::audio::{App, Audio};
use crate::aurora::Aurora;
use crate::caldata::{self, Dt};
use crate::clip::{Item, Kind};
use crate::cliptab::ClipTab;
use crate::gfx::{self, Gfx};
use crate::hdr;
use crate::icons::Icons;
use crate::lyrics::{self, Lines, Lyrics, Times};
use crate::media::{Cmd, Cover, Info, Repeat};
use crate::motion;
use crate::spectrum::Heard;
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

// ---------- иконки (`Icons` в Services/Toasts.cs) ----------

const ICONS: [&str; 22] = [
    "M18 6v12l-8.5-6zM6 6v12", // Prev
    "M6 6v12l8.5-6zM18 6v12",  // Next
    "M8 5.5v13l10-6.5z",       // Play
    "M8.5 5.5v13M15.5 5.5v13", // Pause
    "M17 3l3 3-3 3M3 6h3.5c1.3 0 2.5.6 3.2 1.7l4.6 8.6c.7 1.1 1.9 1.7 3.2 1.7H20M17 15l3 3-3 3M3 18h3.5c1 0 1.9-.4 2.6-1M20 6h-3.5c-1 0-1.9.4-2.6 1", // Shuffle
    "M17 2l3 3-3 3M4 11V9a4 4 0 0 1 4-4h12M7 22l-3-3 3-3M20 13v2a4 4 0 0 1-4 4H4", // Repeat
    "M4 10v4M8 7v10M12 4.5v15M16 8v8M20 10.5v3", // Wave
    "M9 6.5h11M9 12h11M9 17.5h11M4.5 6.5h.01M4.5 12h.01M4.5 17.5h.01", // ListBullet
    "M4 9.5h3l4.5-4v13L7 14.5H4zM15 9a4 4 0 0 1 0 6M17.8 6.5a7.5 7.5 0 0 1 0 11", // Volume
    "M4 9.5h3l4.5-4v13L7 14.5H4zM16 10l4 4M20 10l-4 4", // Mute
    "M4.5 7h8.5M17 7h2.5M4.5 17h2.5M11 17h8.5M15 4.5v5M9 14.5v5", // Sliders
    "M12 5v14M5 12h14",        // Plus
    "M12 3.5a3 3 0 0 0-3 3V12a3 3 0 0 0 6 0V6.5a3 3 0 0 0-3-3M18 11.5a6 6 0 0 1-12 0M12 17.5v3", // Mic
    "M12 3v18M4.2 7.5l15.6 9M4.2 16.5l15.6-9M8.5 5l3.5 3 3.5-3M8.5 19l3.5-3 3.5 3M3.5 11l4.5-.5-.5-4.5M20.5 13l-4.5.5.5 4.5M3.5 13l4.5.5-.5 4.5M20.5 11l-4.5-.5.5-4.5", // Snow
    "M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15M9.5 12h5M12 9.5v5", // Crop
    "M4.5 4.5h15A1.5 1.5 0 0 1 21 6v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 15V6a1.5 1.5 0 0 1 1.5-1.5zM9 20h6M12 16.5V20", // Monitor
    "M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16M8.5 9h7M12 9v7", // Scan
    "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h2.5v2.5H14zM17.5 17.5H20V20h-2.5zM7 7h.01M17 7h.01M7 17h.01",                   // Qr
    "M14.5 6.5l3-3a2.1 2.1 0 0 1 3 3l-3 3M12.5 5.5l6 6M14 8.5L5.5 17v1.5H7l8.5-8.5M5.5 18.5L4 20",                              // Pipette
    crate::chatlife::TRANSLATE,
    "M4.5 6.5h9A1.5 1.5 0 0 1 15 8v8a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 3 16V8a1.5 1.5 0 0 1 1.5-1.5zM15 10.5l6-3.5v10l-6-3.5", // Record
    "M4.5 4.5h15A1.5 1.5 0 0 1 21 6v12a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18V6a1.5 1.5 0 0 1 1.5-1.5zM7 9.5l2.5 2.5L7 14.5M12 15h5", // Terminal
];
const I_PREV: usize = 0;
const I_NEXT: usize = 1;
const I_PLAY: usize = 2;
const I_PAUSE: usize = 3;
const I_SHUFFLE: usize = 4;
const I_REPEAT: usize = 5;
const I_WAVE: usize = 6;
const I_LIST: usize = 7;
const I_VOLUME: usize = 8;
const I_MUTE: usize = 9;
const I_SLIDERS: usize = 10;
const I_PLUS: usize = 11;
const I_MIC: usize = 12;
const I_SNOW: usize = 13;
/// Первая иконка инструментов: дальше по порядку сетки.
const I_TOOLS: usize = 14;

/// Инструменты справа — порядок и подписи как в UniformGrid C#-версии.
const TOOLS: [&str; 8] = [
    "Область",
    "Весь экран",
    "Текст с экрана",
    "QR-код",
    "Пипетка",
    "Переводчик",
    "Запись экрана",
    "Команда",
];

// ---------- цвета из Styles.xaml, которых нет в theme ----------

const fn rgb(v: u32, a: f32) -> Rgba {
    (
        ((v >> 16) & 0xff) as f32 / 255.0,
        ((v >> 8) & 0xff) as f32 / 255.0,
        (v & 0xff) as f32 / 255.0,
        a,
    )
}
const CARD_HOVER: Rgba = rgb(0x1B1B20, 1.0);
const HINT: Rgba = rgb(0xA4A4AF, 1.0);
const COMBO_FG: Rgba = rgb(0xECECF1, 1.0);
const SNOW: Rgba = rgb(0x9FD3FF, 1.0);
const BLACK: Rgba = rgb(0x000000, 1.0);
const WHITE: Rgba = rgb(0xFFFFFF, 1.0);

// ---------- раскладка ----------

/// Высота строки текста WPF для Segoe UI: кегль × 1,33.
const LH: f32 = 1.33;
const CARD_W: f32 = 556.0;
/// 400 − ярлыки 56 − громкость 52 − два зазора по 10.
const CARD_H: f32 = 272.0;
/// Рамка 1 + поле карточки 14.
const IN: f32 = 15.0;
const INNER_W: f32 = CARD_W - 2.0 * IN;
const INNER_B: f32 = CARD_H - IN;
const LYR_COL: f32 = 210.0;
// ряды плеера снизу вверх: кнопки 46, время 3 + 13,3, ползунок 8 + 30
const BTN_Y: f32 = INNER_B - 23.0;
const TIME_T: f32 = INNER_B - 46.0 - 10.0 * LH;
const TRACK_Y: f32 = TIME_T - 3.0 - 15.0;
const HEAD_B: f32 = TRACK_Y - 15.0 - 8.0;
// громкость
const VOL_T: f32 = CARD_H + 10.0;
const VOL_H: f32 = 52.0;
const VOL_IN_T: f32 = VOL_T + 9.0;
const VOL_CY: f32 = VOL_IN_T + 17.0;
const MUTE_X: f32 = 13.0;
const SLIDER_L: f32 = MUTE_X + 28.0 + 8.0;
const COMBO_X: f32 = CARD_W - 13.0 - 190.0;
/// Кнопка «Куда выводить звук» от угла вкладки: x, y, ширина, высота.
pub const OUTPUT_AT: (f32, f32, f32, f32) = (COMBO_X, VOL_IN_T, 190.0, 34.0);
const MIXER_X: f32 = COMBO_X - 10.0 - 28.0;
const VOLTXT_X: f32 = MIXER_X - 6.0 - 38.0;
const SLIDER_R: f32 = VOLTXT_X - 8.0;
// инструменты
const TOOLS_X: f32 = CARD_W + 12.0;
const TOOLS_H: f32 = CARD_H + 10.0 + VOL_H;
// ярлыки
pub const LAUNCH_T: f32 = TOOLS_H + 10.0;
const LAUNCH_W: f32 = 868.0;
const LAUNCH_IN_T: f32 = LAUNCH_T + 9.0;
const LAUNCH_R: f32 = LAUNCH_W - 9.0;
// текст песни: колонка от края карточки (поля 14, 10), подпись источника внизу
const LYR_X: f32 = CARD_W - 1.0 - LYR_COL + 1.0 + 14.0;
const LYR_W: f32 = LYR_COL - 1.0 - 28.0;
const LYR_T: f32 = 1.0 + 10.0;
const LYR_VIEW_H: f32 = CARD_H - 2.0 - 20.0 - 4.0 - 9.0 * LH;
const LYR_FONT: f32 = 16.0;
const LYR_ANCHOR: f32 = 0.3;
const LYR_DIM: f32 = 0.9;
const LYR_GAP_ROW: f32 = 30.0;
/// на сколько подрастает буква, которую поют
const GROW: f32 = 0.12;
// «Недавно скопировано»
const RECENT_T: f32 = IN + 28.0 + 8.0;
const RECENT_ROW: f32 = 40.0;
// микшер
const MIX_T: f32 = IN + 36.0;
const MIX_ROW: f32 = 40.0;
const MIX_ROWS: usize = 5;
const MIX_L: f32 = IN + 168.0;
const MIX_R: f32 = IN + INNER_W - 82.0;
/// шаг ярлыков в нижней строке
const SHORT_STEP: f32 = 44.0;
/// Плеер на паузе дольше — вместо него «Недавно скопировано».
const IDLE_SECS: u64 = 180;

/// Кнопки и зоны вкладки.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Shuffle,
    Prev,
    Play,
    Next,
    Repeat,
    /// Полоса прогресса; доля ×1000 — где щёлкнули.
    Progress(u16),
    /// подпись сервиса текстов
    LyricsSite,
    Source,
    /// Строка текста песни.
    Lyric(u16),
    Recent(u8),
    AllHistory,
    MusicSettings,
    Mute,
    /// Ползунок громкости; доля ×1000.
    Volume(u16),
    Mixer,
    Devices,
    Tool(u8),
    LauncherAdd,
    Voice,
    /// ярлык в нижней строке
    Shortcut(u8),
    MixerBack,
    /// ползунок программы в микшере: строка, доля ×1000
    MixVol(u8, u16),
    MixMute(u8),
}

/// Что сделать снаружи вкладки после щелчка.
pub enum Act {
    None,
    Media(Cmd),
    Paste(usize),
    OpenClipboard,
    Settings,
    /// меню источников музыки
    Sources,
    /// меню устройств вывода
    Devices,
    /// меню «добавить ярлык»
    LauncherAdd,
    Voice,
    Tool(u8),
    /// запустить ярлык
    Launch(String),
    /// страница сервиса текстов
    Site(&'static str),
}

/// Вид плеера (`HomePlayer`).
#[derive(Clone, Copy, PartialEq)]
enum Player {
    /// живой фон
    Glow,
    /// обложка только под плеером
    Mirror,
    /// обложка на всю карточку
    Fill,
    Compact,
}

/// Строка текста в колонке (или проигрыш — без раскладки).
struct LyrItem {
    /// бесконечность — подпись под текстом
    start: f64,
    times: Times,
    /// слова строки: с какой буквы и по какую
    words: Vec<std::ops::Range<usize>>,
    layout: Option<IDWriteTextLayout>,
    /// Высота строки с полями и отступом снизу.
    h: f32,
    op: f32,
    sc: f32,
    /// Текущая высота проигрыша (виден, только пока идёт).
    gh: f32,
}

struct Fmts {
    title: IDWriteTextFormat,
    artist: IDWriteTextFormat,
    source: IDWriteTextFormat,
    time_l: IDWriteTextFormat,
    time_r: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    count: IDWriteTextFormat,
    lyr: IDWriteTextFormat,
    lyr_src: IDWriteTextFormat,
    lyr_head: IDWriteTextFormat,
    lyr_status: IDWriteTextFormat,
    head: IDWriteTextFormat,
    item: IDWriteTextFormat,
    ago: IDWriteTextFormat,
    muted: IDWriteTextFormat,
    semi12: IDWriteTextFormat,
    vol: IDWriteTextFormat,
    body12: IDWriteTextFormat,
    small10: IDWriteTextFormat,
}

pub struct Home {
    pub info: Info,
    pub audio: Audio,
    dwrite: IDWriteFactory,
    icons: Vec<ID2D1PathGeometry>,
    f: Fmts,
    blur: ID2D1Effect,
    edge: ID2D1LinearGradientBrush,
    cover_src: Option<Arc<Cover>>,
    cover: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    /// прежняя обложка и прежние подписи, пока их сменяют новые; доли пути 0…1
    old_cover: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    cover_t: f32,
    old_names: [String; 3],
    names_t: f32,
    aurora: Aurora,
    player: Player,
    lyrics: Lyrics,
    /// У текущей песни есть текст (или он ещё ищется после песни, у которой текст был).
    lyr_shown: bool,
    lyrics_on: bool,
    lyr_lines: Option<Lines>,
    items: Vec<LyrItem>,
    cur: i32,
    y: f32,
    vy: f32,
    snap: bool,
    anim: bool,
    browsing: bool,
    browse_y: f32,
    browse_at: Instant,
    content_h: f32,
    paused_since: Option<Instant>,
    shown_idle: bool,
    audio_at: Option<Instant>,
    ny: Option<(String, String)>,
    voice_w: f32,
    /// микшер громкости программ поверх плеера
    mixer: bool,
    /// что стояло в карточке и насколько она проявилась
    card: u8,
    card_t: f32,
    mix: Vec<App>,
    mix_at: Instant,
    mix_top: usize,
    /// что тянут мышью (ползунок) и куда перемотают, когда отпустят
    drag: Option<Hit>,
    seek_to: Option<f64>,
    /// ярлыки нижней строки
    pub shortcuts: Vec<String>,
    icons_sys: Icons,
}

impl Home {
    pub fn new(g: &Gfx) -> Result<Self> {
        let icons = ICONS.iter().map(|d| ui::geo(g, d)).collect::<Result<Vec<_>>>()?;
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
        let trail = DWRITE_TEXT_ALIGNMENT_TRAILING;
        let (n, sb, b) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_WEIGHT_BOLD);
        let wrap = |size: f32, w: DWRITE_FONT_WEIGHT, a: DWRITE_TEXT_ALIGNMENT, p: DWRITE_PARAGRAPH_ALIGNMENT| -> Result<IDWriteTextFormat> {
            let f = g.text_format(size, w)?;
            unsafe {
                f.SetTextAlignment(a)?;
                f.SetParagraphAlignment(p)?;
            }
            Ok(f)
        };
        let f = Fmts {
            title: ui::one_line(g, 15.0, sb, center)?,
            artist: ui::one_line(g, 12.0, n, center)?,
            source: ui::one_line(g, 9.0, sb, center)?,
            time_l: ui::one_line(g, 10.0, n, lead)?,
            time_r: ui::one_line(g, 10.0, n, trail)?,
            badge: ui::one_line(g, 8.0, b, center)?,
            count: ui::one_line(g, 11.0, b, lead)?,
            lyr: wrap(LYR_FONT, b, lead, DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?,
            lyr_src: ui::one_line(g, 9.0, n, trail)?,
            lyr_head: ui::one_line(g, 14.0, sb, lead)?,
            lyr_status: wrap(13.0, n, lead, DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?,
            head: ui::one_line(g, 10.0, sb, lead)?,
            item: ui::one_line(g, 13.0, n, lead)?,
            ago: ui::one_line(g, 11.0, n, trail)?,
            muted: wrap(12.0, n, lead, DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?,
            semi12: ui::one_line(g, 12.0, sb, lead)?,
            vol: ui::one_line(g, 12.0, n, trail)?,
            body12: ui::one_line(g, 12.0, n, lead)?,
            small10: ui::one_line(g, 10.0, n, lead)?,
        };
        let blur = unsafe { g.ctx.CreateEffect(&CLSID_D2D1GaussianBlur)? };
        unsafe {
            // жёсткий край: размытие не «съедает» картинку к краям прозрачностью
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_BORDER_MODE_HARD.0.to_le_bytes(),
            )?;
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0.to_le_bytes(),
            )?;
        }
        // края колонки текста уходят в прозрачность: 0 → 14 % → 78 % → 100 % высоты окна
        let stop = |p: f32, a: f32| D2D1_GRADIENT_STOP {
            position: p,
            color: D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a },
        };
        let stops = [stop(0.0, 0.0), stop(0.14, 1.0), stop(0.78, 1.0), stop(1.0, 0.0)];
        let edge = unsafe {
            let coll = g.ctx.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            )?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
            g.ctx.CreateLinearGradientBrush(&props, None, &coll)?
        };
        let voice_w = 2.0 + 24.0 + 15.0 + 8.0 + measure(&g.dwrite, "Голос", &f.semi12) + 8.0 + measure(&g.dwrite, "Ctrl+Alt+D", &f.small10);
        Ok(Self {
            info: Info::default(),
            audio: Audio::default(),
            dwrite: g.dwrite.clone(),
            icons,
            f,
            blur,
            edge,
            cover_src: None,
            cover: None,
            old_cover: None,
            cover_t: 1.0,
            old_names: Default::default(),
            names_t: 1.0,
            aurora: Aurora::new(),
            player: Player::Glow,
            lyrics: Lyrics::default(),
            lyr_shown: true,
            lyrics_on: true,
            lyr_lines: None,
            items: Vec::new(),
            cur: -2,
            y: 0.0,
            vy: 0.0,
            snap: true,
            anim: false,
            browsing: false,
            browse_y: 0.0,
            browse_at: Instant::now(),
            content_h: 0.0,
            paused_since: Some(Instant::now()),
            shown_idle: false,
            audio_at: None,
            ny: None,
            voice_w,
            mixer: false,
            card: 1,
            card_t: 1.0,
            mix: Vec::new(),
            mix_at: Instant::now(),
            mix_top: 0,
            drag: None,
            seek_to: None,
            shortcuts: Vec::new(),
            icons_sys: Icons::default(),
        })
    }

    /// Новое состояние плеера. Обложку пересобираем, только если она другая.
    pub fn set(&mut self, g: &Gfx, info: Info) {
        let same = match (&self.cover_src, &info.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        self.cover_src = info.cover.clone();
        if info.has_session && info.playing {
            self.paused_since = None;
        } else if self.paused_since.is_none() {
            self.paused_since = Some(Instant::now());
        }
        let was = std::mem::replace(&mut self.info, info);
        if (&was.title, &was.artist) != (&self.info.title, &self.info.artist) && !was.title.is_empty() {
            self.old_names = [was.title, was.artist, was.source];
            self.names_t = 0.0;
        }
        if !same {
            let old = self.cover.take();
            self.aurora.set_cover(self.cover_src.as_deref());
            self.rebuild(g);
            (self.old_cover, self.cover_t) = (old, 0.0);
        }
        self.shown_idle = self.idle();
        if self.nothing() {
            // колонку очистили: при возвращении трека текст построится заново
            self.set_lines(None);
            self.lyr_shown = false;
        } else {
            self.lyrics.want(&self.info.artist, &self.info.title, self.info.dur);
            // и когда песня та же: после паузы колонка пуста, хотя текст давно найден
            self.apply_lyrics();
        }
    }

    /// Пересобрать обложку под текущую яркость белого (после смены HDR/яркости SDR).
    pub fn rebuild(&mut self, g: &Gfx) {
        (self.cover, self.old_cover, self.cover_t) = (None, None, 1.0);
        self.aurora.rebuild();
        self.icons_sys.rebuild();
        let Some(c) = self.cover_src.clone() else { return };
        match cover_bitmap(g, &c) {
            Ok(b) => {
                unsafe { self.blur.SetInput(0, &b, true) };
                let brush = unsafe {
                    let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    };
                    g.ctx.CreateBitmapBrush(&b, Some(&props), None)
                };
                if let Ok(br) = brush {
                    self.cover = Some((b, br));
                }
            }
            Err(e) => crate::journal::debug("media", &format!("обложка не легла в кадр: {e}")),
        }
    }

    /// Текст песни в карточке плеера (`LyricsEnabled` и `LyricsOnHome`).
    pub fn set_lyrics_on(&mut self, on: bool) {
        self.lyrics_on = on;
    }

    pub fn set_player(&mut self, mode: &str) {
        self.player = match mode {
            "mirror" => Player::Mirror,
            "fill" => Player::Fill,
            "compact" => Player::Compact,
            _ => Player::Glow,
        };
    }

    /// Нужны ли кадры подряд: течёт фон или закрашивается строка песни.
    pub fn alive(&self) -> bool {
        let glow = self.player == Player::Glow;
        !self.mixer && !self.nothing() && (self.info.playing && (glow || self.lyr_col() && self.cur >= 0) || glow && self.aurora.fading())
    }

    pub fn live(&mut self, dt: f64, h: &Heard) {
        if self.player == Player::Glow && self.alive() {
            self.aurora.step(dt, h);
        }
    }

    #[cfg(test)]
    pub fn pretend(&mut self, lines: Lines, credit: lyrics::Credit) {
        self.lyrics.pretend(lines, credit);
        self.apply_lyrics();
    }

    /// Ярлыки из настроек или после правки.
    pub fn set_shortcuts(&mut self, list: Vec<String>) {
        self.icons_sys.want(list.iter().cloned());
        self.shortcuts = list;
    }

    /// Esc и «‹» — из микшера обратно к плееру.
    pub fn close_mixer(&mut self) -> bool {
        self.mix.clear();
        std::mem::take(&mut self.mixer)
    }

    fn load_mix(&mut self) {
        self.mix_at = Instant::now();
        self.mix = self.audio.apps();
        self.icons_sys.want(self.mix.iter().filter(|a| !a.exe.is_empty()).map(|a| a.exe.clone()));
        self.mix_top = self.mix_top.min(self.mix.len().saturating_sub(MIX_ROWS));
    }

    /// Программы понарошку — для снимка: громкость и звук до ползунка.
    #[cfg(test)]
    pub fn fake_mix(&mut self) {
        self.mix = [("Spotify", 0.6, 0.45), ("Discord", 1.0, 0.0), ("Firefox", 0.25, 0.2)]
            .map(|(n, v, p)| crate::audio::App::fake(n, v, p))
            .into();
    }

    /// Мышь тянет ползунок. `true` — перерисовать.
    pub fn drag(&mut self, x: f32) -> bool {
        match self.drag {
            Some(Hit::Volume(_)) => self.audio.set_level(((x - SLIDER_L) / (SLIDER_R - SLIDER_L)).clamp(0.0, 1.0)),
            Some(Hit::MixVol(i, _)) => {
                if let Some(a) = self.mix.get_mut(i as usize) {
                    a.set_volume((x - MIX_L) / (MIX_R - MIX_L));
                }
            }
            Some(Hit::Progress(_)) => self.seek_to = Some(self.info.dur * ((x - IN) / self.col_w()).clamp(0.0, 1.0) as f64),
            _ => return false,
        }
        true
    }

    /// Ползунок отпустили: перемотка — один раз, туда, где отпустили.
    pub fn up(&mut self) -> Option<Cmd> {
        self.drag = None;
        let to = self.seek_to.take()?;
        // пока плеер отвечает, показываем уже новое место
        self.info.pos = to;
        self.info.stamp = Some(Instant::now());
        Some(Cmd::Seek(to))
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn pos(&self) -> f64 {
        self.seek_to.unwrap_or_else(|| self.info.live_pos())
    }

    /// Правый край места под ярлыки: дальше отсчёт до Нового года и «Голос».
    fn shortcuts_r(&self) -> f32 {
        let vl = LAUNCH_R - self.voice_w;
        match &self.ny {
            Some((main, clk)) => {
                let c = if clk.is_empty() {
                    0.0
                } else {
                    8.0 + measure(&self.dwrite, clk, &self.f.body12)
                };
                vl - 20.0 - (24.0 + 15.0 + 8.0 + measure(&self.dwrite, main, &self.f.semi12) + c)
            }
            None => vl - 10.0,
        }
    }

    /// Нужна ли перерисовка раз в долю секунды: пока играет, бежит полоса и время.
    pub fn ticking(&self) -> bool {
        self.info.has_session && self.info.playing
    }

    fn idle(&self) -> bool {
        self.paused_since.is_some_and(|t| t.elapsed().as_secs() >= IDLE_SECS)
    }

    /// Ничего не играет (или пауза затянулась) — вместо плеера «Недавно скопировано».
    fn nothing(&self) -> bool {
        !self.info.has_session || self.info.title.is_empty() || self.shown_idle
    }

    fn lyr_col(&self) -> bool {
        self.lyrics_on && self.lyr_shown
    }

    /// Ширина колонки плеера: без текста песни — вся карточка.
    fn col_w(&self) -> f32 {
        if self.lyr_col() { INNER_W - LYR_COL } else { INNER_W }
    }

    /// Такт панели (пока «Главная» на экране). `true` — надо перерисовать.
    pub fn tick(&mut self) -> bool {
        let mut dirty = self.icons_sys.news();
        if self.mixer {
            // список — раз в секунду, живой уровень — чаще; пока тянут ползунок, список не трогаем
            if self.drag.is_none() && self.mix_at.elapsed().as_millis() >= 1000 {
                self.load_mix();
            }
            for a in &mut self.mix {
                let was = a.peak;
                a.measure();
                // вниз — плавно, вверх — сразу
                a.peak = a.peak.max(was * 0.8);
                dirty |= (a.peak - was).abs() > 0.004;
            }
        }
        if self.lyrics.poll() {
            self.apply_lyrics();
            dirty = true;
        }
        let idle = self.idle();
        if idle != self.shown_idle {
            self.shown_idle = idle;
            if self.nothing() {
                self.set_lines(None);
                self.lyr_shown = false;
            }
            dirty = true;
        }
        if !self.items.is_empty() && !self.nothing() {
            let c = self.item_at(self.info.sung_pos());
            if c != self.cur {
                self.cur = c;
                self.anim = true;
                dirty = true;
            }
            if self.browsing && self.browse_at.elapsed().as_secs_f32() >= 3.0 {
                self.browsing = false;
                self.anim = true;
            }
        }
        if self.audio_at.is_none_or(|t| t.elapsed().as_millis() >= 250) {
            self.audio_at = Some(Instant::now());
            dirty |= self.audio.refresh();
        }
        let ny = new_year(caldata::now());
        if ny != self.ny {
            self.ny = ny;
            dirty = true;
        }
        dirty
    }

    /// Строки текущей песни — для чёлки: сеть спрашивает только «Главная».
    pub fn song(&mut self) -> Option<Lines> {
        if self.lyrics.poll() {
            self.apply_lyrics();
        }
        self.lyrics.lines.clone()
    }

    /// Текст из состояния поиска — в колонку.
    fn apply_lyrics(&mut self) {
        if self.lyrics.loading {
            self.set_lines(None);
            return;
        }
        let lines = self.lyrics.lines.clone();
        let has = lines.as_ref().is_some_and(|l| !l.is_empty());
        self.lyr_shown = has;
        self.set_lines(lines);
    }

    fn set_lines(&mut self, lines: Option<Lines>) {
        let same = match (&self.lyr_lines, &lines) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.lyr_lines = lines;
        self.items.clear();
        self.cur = -2;
        self.y = 0.0;
        self.vy = 0.0;
        self.browsing = false;
        self.snap = true;
        self.anim = true;
        let Some(lines) = self.lyr_lines.clone() else { return };
        let gap = |start: f64| LyrItem {
            start,
            times: Vec::new(),
            words: Vec::new(),
            layout: None,
            h: 0.0,
            op: 0.0,
            sc: 1.0,
            gh: 0.0,
        };
        // длинное вступление — сверху точки, как у Spotify перед первой строкой
        if lines.first().is_some_and(|l| l.at >= 3.0) {
            self.items.push(gap(0.0));
        }
        // текст: ширина колонки − поля строки 6+6 − запас справа 4
        let pace = lyrics::pace(&lines);
        let tw = LYR_W - 16.0;
        for (n, l) in lines.iter().enumerate() {
            if l.text.trim().is_empty() {
                self.items.push(gap(l.at));
                continue;
            }
            let wide: Vec<u16> = l.text.encode_utf16().collect();
            let layout = unsafe { self.dwrite.CreateTextLayout(&wide, &self.f.lyr, tw, 10_000.0).ok() };
            let th = layout
                .as_ref()
                .and_then(|lay| {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    unsafe { lay.GetMetrics(&mut m).ok().map(|_| m.height) }
                })
                .unwrap_or(LYR_FONT * LH);
            self.items.push(LyrItem {
                start: l.at,
                words: lyrics::spans(&wide),
                times: l.times(lines.get(n + 1).map(|x| x.at), pace),
                layout,
                h: th + 3.0 + 4.0 + 5.0,
                op: 0.3,
                sc: LYR_DIM,
                gh: 0.0,
            });
        }
        self.sign(tw);
        // текущая строка — сразу, чтобы первый кадр поставил список на место без «въезда»
        self.cur = self.item_at(self.info.sung_pos());
    }

    /// Подпись под текстом: авторы песни и чья разметка (условие сервисов).
    fn sign(&mut self, tw: f32) {
        let Some(c) = self.lyrics.credit.clone() else { return };
        let mut v = Vec::new();
        for (what, who) in [("Авторы", &c.writers), ("Загрузил", &c.uploader), ("Разметка", &c.maker)] {
            if !who.is_empty() {
                v.push(format!("{what}: {who}"));
            }
        }
        v.push(format!("Текст: {}", c.from));
        let wide: Vec<u16> = v.join("\n").encode_utf16().collect();
        let all = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: wide.len() as u32,
        };
        let made = unsafe {
            self.dwrite.CreateTextLayout(&wide, &self.f.lyr, tw, 10_000.0).and_then(|l| {
                l.SetFontSize(11.0, all)?;
                l.SetFontWeight(DWRITE_FONT_WEIGHT_NORMAL, all)?;
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                Ok((l, m.height))
            })
        };
        if let Ok((l, h)) = made {
            self.items.push(LyrItem {
                start: f64::INFINITY,
                times: Vec::new(),
                words: Vec::new(),
                layout: Some(l),
                h: h + 12.0,
                op: 0.3,
                sc: LYR_DIM,
                gh: 0.0,
            });
        }
    }

    /// Какая строка поётся: последняя начавшаяся (−1 — ещё ни одна).
    fn item_at(&self, pos: f64) -> i32 {
        self.items.iter().rposition(|it| it.start <= pos).map_or(-1, |i| i as i32)
    }

    fn item_h(it: &LyrItem) -> f32 {
        if it.layout.is_some() { it.h } else { it.gh }
    }

    /// Целевые прозрачность и масштаб строки.
    fn target(&self, i: usize) -> (f32, f32) {
        let d = if self.cur < 0 { i as i32 + 1 } else { (i as i32 - self.cur).abs() };
        let mut op: f32 = match d {
            0 => 1.0,
            1 => 0.5,
            2 => 0.38,
            _ => 0.3,
        };
        // пока листают — дальние строки читаемее
        if self.browsing && d != 0 {
            op = op.max(if d == 1 { 0.62 } else { 0.52 });
        }
        (op, if d == 0 { 1.0 } else { LYR_DIM })
    }

    fn scroll_target(&self) -> f32 {
        if self.browsing {
            return self.clamp_scroll(self.browse_y);
        }
        let cur_top: f32 = self.items.iter().take(self.cur.max(0) as usize).map(Self::item_h).sum();
        LYR_VIEW_H * LYR_ANCHOR - if self.cur >= 0 { cur_top } else { 0.0 }
    }

    /// Пределы сдвига: сверху первая строка не ниже места текущей, снизу конец списка — до 70 % окна.
    fn clamp_scroll(&self, y: f32) -> f32 {
        let max = LYR_VIEW_H * LYR_ANCHOR;
        let min = max.min(LYR_VIEW_H * 0.7 - self.content_h);
        y.clamp(min, max)
    }

    pub fn animating(&self) -> bool {
        self.anim || self.names_t < 1.0 || self.cover_t < 1.0 || self.card_t < 1.0 || self.card != self.card_now()
    }

    /// Что в левой карточке: плеер, недавнее, микшер.
    fn card_now(&self) -> u8 {
        if self.mixer { 2 } else { self.nothing() as u8 }
    }

    /// Шаг анимации текста: прозрачность, масштаб, проигрыши, прокрутка пружиной.
    pub fn step(&mut self, dt: f64) {
        self.card_t = (self.card_t + dt as f32 / 0.24).min(1.0);
        self.names_t = (self.names_t + dt as f32 / 0.34).min(1.0);
        self.cover_t = (self.cover_t + dt as f32 / 0.42).min(1.0);
        if self.cover_t >= 1.0 {
            self.old_cover = None;
        }
        let now = self.card_now();
        if std::mem::replace(&mut self.card, now) != now {
            self.card_t = 0.0;
        }
        if !self.anim {
            return;
        }
        let dt = (dt as f32).clamp(0.0, 0.1);
        let snap = self.snap;
        // «x += (цель − x)·k», одинаково на любой частоте; 0,27 за 1/30 с ≈ 250 мс на смену
        let k = if snap { 1.0 } else { 1.0 - (1.0f32 - 0.27).powf(dt * 30.0) };
        let kf = if snap { 1.0 } else { 1.0 - (1.0f32 - 0.3).powf(dt * 30.0) };
        let mut moving = false;
        for i in 0..self.items.len() {
            let (op_t, sc_t) = self.target(i);
            let cur = i as i32 == self.cur;
            let it = &mut self.items[i];
            if it.layout.is_none() {
                let ht = if cur { LYR_GAP_ROW } else { 0.0 };
                it.gh += (ht - it.gh) * kf;
                if (it.gh - ht).abs() < 0.3 {
                    it.gh = ht;
                } else {
                    moving = true;
                }
                continue;
            }
            it.op += (op_t - it.op) * k;
            it.sc += (sc_t - it.sc) * k;
            if (it.op - op_t).abs() < 0.003 {
                it.op = op_t;
            } else {
                moving = true;
            }
            if (it.sc - sc_t).abs() < 0.0005 {
                it.sc = sc_t;
            } else {
                moving = true;
            }
        }
        self.content_h = self.items.iter().map(Self::item_h).sum();
        let target = self.scroll_target();
        if snap {
            self.y = target;
            self.vy = 0.0;
        } else {
            // пружина с критическим затуханием мелкими шагами: без рывка в начале и перелёта в конце
            let w = if self.browsing { 9.0 } else { 7.5 };
            let mut rest = dt;
            while rest > 0.0 {
                let h = rest.min(1.0 / 120.0);
                self.vy += (w * w * (target - self.y) - 2.0 * w * self.vy) * h;
                self.y += self.vy * h;
                rest -= h;
            }
            if (self.y - target).abs() < 0.15 && self.vy.abs() < 2.0 {
                self.y = target;
                self.vy = 0.0;
            } else {
                moving = true;
            }
        }
        self.snap = false;
        self.anim = moving;
    }

    /// Колесо над текстом песни — листать; через 3 с тишины список вернётся к текущей строке.
    pub fn wheel(&mut self, x: f32, y: f32, delta: i32) -> bool {
        // колесо над громкостью — на 2 %
        if (0.0..CARD_W).contains(&x) && (VOL_T..VOL_T + VOL_H).contains(&y) {
            self.audio.set_level(self.audio.level + delta as f32 / 120.0 * 0.02);
            return true;
        }
        if self.mixer {
            let max = self.mix.len().saturating_sub(MIX_ROWS);
            self.mix_top = (self.mix_top as i32 - delta.signum()).clamp(0, max as i32) as usize;
            return true;
        }
        if self.nothing() || !self.lyr_col() || self.items.is_empty() {
            return false;
        }
        if !(LYR_X..LYR_X + LYR_W).contains(&x) || !(LYR_T..LYR_T + LYR_VIEW_H).contains(&y) {
            return false;
        }
        if !self.browsing {
            self.browsing = true;
            self.browse_y = self.y;
        }
        self.browse_at = Instant::now();
        self.browse_y = self.clamp_scroll(self.browse_y + delta as f32 / 120.0 * 56.0);
        self.anim = true;
        true
    }

    // ---------- щелчки ----------

    pub fn hit(&self, x: f32, y: f32, recent: usize) -> Option<Hit> {
        let inr = |l: f32, t: f32, w: f32, h: f32| x >= l && x < l + w && y >= t && y < t + h;
        for i in 0..8 {
            let (l, t, w, h) = tool_rect(i);
            if inr(l, t, w, h) {
                return Some(Hit::Tool(i as u8));
            }
        }
        if inr(MUTE_X, VOL_IN_T, 28.0, 34.0) {
            return Some(Hit::Mute);
        }
        if inr(SLIDER_L - 4.0, VOL_CY - 15.0, SLIDER_R - SLIDER_L + 8.0, 30.0) {
            let f = ((x - SLIDER_L) / (SLIDER_R - SLIDER_L)).clamp(0.0, 1.0);
            return Some(Hit::Volume((f * 1000.0) as u16));
        }
        if inr(MIXER_X, VOL_IN_T, 28.0, 34.0) {
            return Some(Hit::Mixer);
        }
        if inr(COMBO_X, VOL_IN_T, 190.0, 34.0) {
            return Some(Hit::Devices);
        }
        if inr(9.0, LAUNCH_IN_T, 38.0, 38.0) {
            return Some(Hit::LauncherAdd);
        }
        let vw = self.voice_w();
        if inr(LAUNCH_R - vw, LAUNCH_IN_T, vw, 38.0) {
            return Some(Hit::Voice);
        }
        if inr(57.0, LAUNCH_IN_T, self.shortcuts_r() - 57.0, 38.0) {
            let i = ((x - 57.0) / SHORT_STEP) as usize;
            // ярлык, который не влез целиком, не рисуется — и не нажимается
            let whole = 57.0 + i as f32 * SHORT_STEP + 38.0 <= self.shortcuts_r();
            return (whole && i < self.shortcuts.len() && (x - 57.0) % SHORT_STEP < 38.0).then_some(Hit::Shortcut(i as u8));
        }
        if !(0.0..CARD_W).contains(&x) || !(0.0..CARD_H).contains(&y) {
            return None;
        }
        if self.mixer {
            if inr(IN, IN, 28.0, 28.0) {
                return Some(Hit::MixerBack);
            }
            for (n, i) in (self.mix_top..self.mix.len()).take(MIX_ROWS).enumerate() {
                let t = MIX_T + n as f32 * MIX_ROW;
                if inr(MIX_L - 6.0, t, MIX_R - MIX_L + 12.0, 38.0) {
                    let f = ((x - MIX_L) / (MIX_R - MIX_L)).clamp(0.0, 1.0);
                    return Some(Hit::MixVol(i as u8, (f * 1000.0) as u16));
                }
                if inr(IN + INNER_W - 30.0, t + 4.0, 30.0, 30.0) {
                    return Some(Hit::MixMute(i as u8));
                }
            }
            return None;
        }
        if self.nothing() {
            if inr(IN + INNER_W - 28.0, IN, 28.0, 28.0) {
                return Some(Hit::AllHistory);
            }
            if recent == 0 {
                let (l, t, w, h) = self.settings_btn();
                if inr(l, t, w, h) {
                    return Some(Hit::MusicSettings);
                }
            }
            for i in 0..recent.min(4) {
                if inr(IN, RECENT_T + i as f32 * RECENT_ROW, INNER_W, RECENT_ROW) {
                    return Some(Hit::Recent(i as u8));
                }
            }
            return None;
        }
        let cw = self.col_w();
        let cx = IN + cw / 2.0;
        let (sl, st, sw, sh) = self.source_rect();
        if inr(sl, st, sw, sh) {
            return Some(Hit::Source);
        }
        if inr(IN, TRACK_Y - 15.0, cw, 30.0) && self.info.dur > 0.0 {
            let f = ((x - IN) / cw).clamp(0.0, 1.0);
            return Some(Hit::Progress((f * 1000.0) as u16));
        }
        if (BTN_Y - 20.0..BTN_Y + 20.0).contains(&y) {
            for h in [Hit::Shuffle, Hit::Prev, Hit::Play, Hit::Next, Hit::Repeat] {
                let (dx, r) = button(h);
                if (x - cx - dx).abs() < r {
                    return Some(h);
                }
            }
        }
        if self.lyr_col() && self.lyrics.credit.is_some() && inr(LYR_X, INNER_B - 14.0, LYR_W, 20.0) {
            return Some(Hit::LyricsSite);
        }
        if self.lyr_col() && inr(LYR_X, LYR_T, LYR_W, LYR_VIEW_H) {
            let mut top = LYR_T + self.y;
            for (i, it) in self.items.iter().enumerate() {
                let h = Self::item_h(it);
                if it.layout.is_some() && y >= top && y < top + h - 5.0 && x < LYR_X + LYR_W - 4.0 {
                    return Some(Hit::Lyric(i as u16));
                }
                top += h;
            }
        }
        None
    }

    /// Сайт сервиса, чей текст показан.
    fn lyrics_site(&self) -> &'static str {
        self.lyrics.credit.as_ref().map_or(crate::lastwave::SITE, |c| c.site)
    }

    /// Подсказка у курсора.
    pub fn tip(&self, h: Hit) -> String {
        match h {
            Hit::LyricsSite => format!("Открыть {}", self.lyrics_site().trim_start_matches("https://")),
            Hit::Source => "Откуда играет музыка".into(),
            Hit::Mixer => "Громкость программ".into(),
            Hit::Devices => "Куда выводить звук".into(),
            Hit::Mute => if self.audio.muted {
                "Включить звук"
            } else {
                "Выключить звук"
            }
            .into(),
            Hit::LauncherAdd => "Добавить ярлык программы, папки или файла".into(),
            Hit::MixerBack => "Назад к плееру (Esc)".into(),
            Hit::Shuffle => "Перемешивание".into(),
            Hit::Repeat => "Повтор".into(),
            Hit::AllHistory => "Вся история буфера".into(),
            Hit::Shortcut(i) => self
                .shortcuts
                .get(i as usize)
                .map(|p| format!("{} · правый клик — убрать", crate::homeacts::stem(p)))
                .unwrap_or_default(),
            Hit::MixMute(i) => match self.mix.get(i as usize) {
                Some(a) if a.muted => "Включить звук".into(),
                _ => "Выключить звук".into(),
            },
            _ => String::new(),
        }
    }

    /// Щелчок по вкладке: своё делаем сами, остальное — наружу.
    pub fn press(&mut self, h: Hit) -> Act {
        match h {
            Hit::Play => Act::Media(Cmd::Toggle),
            Hit::Prev => Act::Media(Cmd::Prev),
            Hit::Next => Act::Media(Cmd::Next),
            Hit::Shuffle => Act::Media(Cmd::Shuffle),
            Hit::Repeat => Act::Media(Cmd::Repeat),
            Hit::Progress(f) => {
                self.drag = Some(h);
                self.seek_to = Some(self.info.dur * f as f64 / 1000.0);
                Act::None
            }
            Hit::LyricsSite => Act::Site(self.lyrics_site()),
            Hit::Lyric(i) => {
                // перемотка на начало строки; список снова следит за песней
                let at = self.items.get(i as usize).map_or(0.0f64, |it| it.start);
                if at.is_infinite() {
                    return Act::Site(self.lyrics_site());
                }
                self.browsing = false;
                self.anim = true;
                Act::Media(Cmd::Seek(at.max(0.0)))
            }
            Hit::Recent(i) => Act::Paste(i as usize),
            Hit::AllHistory => Act::OpenClipboard,
            Hit::MusicSettings => Act::Settings,
            Hit::Mute => {
                self.audio.toggle_mute();
                Act::None
            }
            Hit::Volume(f) => {
                self.audio.set_level(f as f32 / 1000.0);
                self.drag = Some(h);
                Act::None
            }
            Hit::Source => Act::Sources,
            Hit::Mixer => {
                if !self.close_mixer() {
                    self.mixer = true;
                    self.mix_top = 0;
                    self.load_mix();
                }
                Act::None
            }
            Hit::MixerBack => {
                self.close_mixer();
                Act::None
            }
            Hit::MixVol(i, f) => {
                if let Some(a) = self.mix.get_mut(i as usize) {
                    a.set_volume(f as f32 / 1000.0);
                    self.drag = Some(h);
                }
                Act::None
            }
            Hit::MixMute(i) => {
                if let Some(a) = self.mix.get_mut(i as usize) {
                    a.toggle_mute();
                }
                Act::None
            }
            Hit::Devices => Act::Devices,
            Hit::LauncherAdd => Act::LauncherAdd,
            Hit::Voice => Act::Voice,
            Hit::Tool(i) => Act::Tool(i),
            Hit::Shortcut(i) => self.shortcuts.get(i as usize).map_or(Act::None, |p| Act::Launch(p.clone())),
        }
    }

    // ---------- рисование ----------

    pub fn draw(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32, clip: &ClipTab) {
        // карточка плеера
        let card = D2D1_ROUNDED_RECT {
            rect: gfx::rect(ox, oy, ox + CARD_W, oy + CARD_H),
            radiusX: 16.0,
            radiusY: 16.0,
        };
        unsafe { g.ctx.FillRoundedRectangle(&card, k.color(g, theme::CARD, alpha)) };
        // карточка сменилась (плеер, недавнее, микшер) — новая въезжает и проявляется
        let p = motion::out(self.card_t);
        let dx = 14.0 * (1.0 - p);
        if self.mixer {
            k.stroke_round(g, ox, oy, CARD_W, CARD_H, 16.0, theme::CARD_BORDER, alpha);
            self.draw_mixer(g, k, ox + dx, oy, hover, alpha * p);
        } else if self.nothing() {
            k.stroke_round(g, ox, oy, CARD_W, CARD_H, 16.0, theme::CARD_BORDER, alpha);
            self.draw_recent(g, k, ox + dx, oy, hover, alpha * p, clip);
        } else {
            if !crate::island::skip(128)
                && let Err(e) = self.backdrop(g, k, ox, oy, alpha)
            {
                crate::journal::debug("media", &format!("фон плеера: {e}"));
            }
            k.stroke_round(g, ox, oy, CARD_W, CARD_H, 16.0, theme::CARD_BORDER, alpha);
            // под плеером размытая обложка, а не чёрное: полупрозрачные подписи и кнопки считаются под неё
            if self.player == Player::Glow || self.player != Player::Compact && self.info.cover.is_some() {
                g.ground.set(0.35);
            }
            if !crate::island::skip(64) {
                self.draw_player(g, k, ox, oy, hover, alpha);
            }
            if self.lyr_col() && !crate::island::skip(32) {
                self.draw_lyrics(g, k, ox, oy, hover, alpha);
            }
            g.ground.set(gfx::DARK);
        }
        self.draw_volume(g, k, ox, oy, hover, alpha);
        self.draw_tools(g, k, ox, oy, hover, alpha);
        self.draw_launcher(g, k, ox, oy, hover, alpha);
    }

    fn icon(&self, g: &Gfx, k: &Kit, i: usize, x: f32, y: f32, size: f32, width: f32, c: Rgba, alpha: f32) {
        k.icon(g, &self.icons[i], x, y, size, width, c, alpha);
    }

    /// Кнопка источника: «стекляшка» со списком и числом сессий, в правом верхнем углу колонки плеера.
    fn source_rect(&self) -> (f32, f32, f32, f32) {
        let tw = measure(&self.dwrite, &self.sources_text(), &self.f.count);
        let w = 2.0 + 14.0 + 12.0 + 5.0 + tw;
        let h = 2.0 + 6.0 + 11.0 * LH;
        (IN + self.col_w() - 2.0 - w, IN - 4.0, w, h)
    }

    fn sources_text(&self) -> String {
        self.info.sources.max(1).to_string()
    }

    fn draw_player(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let i = &self.info;
        let cw = self.col_w();
        let cx = ox + IN + cw / 2.0;

        // источник
        let (sl, st, sw, sh) = self.source_rect();
        let sa = alpha * if hover == Some(Hit::Source) { 0.88 } else { 1.0 };
        k.fill_round(g, ox + sl, oy + st, sw, sh, 10.0, rgb(0xFFFFFF, 0x26 as f32 / 255.0), sa);
        k.stroke_round(g, ox + sl, oy + st, sw, sh, 10.0, rgb(0xFFFFFF, 0x33 as f32 / 255.0), sa);
        self.icon(g, k, I_LIST, ox + sl + 8.0, oy + st + (sh - 12.0) / 2.0, 12.0, 1.75, theme::FG, sa);
        let tr = gfx::rect(ox + sl + 25.0, oy + st + 1.0, ox + sl + sw, oy + st + sh - 1.0);
        k.text(g, &self.sources_text(), &self.f.count, tr, theme::FG, sa);

        // обложка и подписи: столбик по центру верхнего ряда; не влез — низ обрезается по ряду, а верх обложки и тень целы
        let head_h: f32 = 84.0 + 10.0 + 15.0 * LH + 2.0 + 12.0 * LH + 3.0 + 9.0 * LH;
        let top = oy + IN + (HEAD_B - IN - head_h) / 2.0;
        unsafe {
            g.ctx
                .PushAxisAlignedClip(&gfx::rect(ox + IN, oy + 1.0, ox + IN + cw, oy + HEAD_B), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
        };
        let small = self.player == Player::Compact;
        let side = if small { 72.0 } else { 84.0 };
        let (cl, ct) = if small {
            (ox + IN, oy + IN + (HEAD_B - IN - side) / 2.0)
        } else {
            (cx - 42.0, top)
        };
        // тень: размытие 24, сдвиг 6 вниз, 50 %
        for s in 1..=8 {
            let e = s as f32 * 1.5;
            k.fill_round(g, cl - e, ct + 6.0 - e, side + 2.0 * e, side + 2.0 * e, 14.0 + e, BLACK, alpha * 0.05);
        }
        let rr = D2D1_ROUNDED_RECT {
            rect: gfx::rect(cl, ct, cl + side, ct + side),
            radiusX: 14.0,
            radiusY: 14.0,
        };
        unsafe { g.ctx.FillRoundedRectangle(&rr, k.color(g, theme::PLATE, alpha)) };
        // новая обложка проявляется поверх прежней, чуть подрастая
        let p = motion::out(self.cover_t);
        let mid = (cl + side / 2.0, ct + side / 2.0);
        let picture = |c: &Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>, alpha: f32| match c {
            Some((b, br)) => unsafe {
                // как UniformToFill: короткая сторона во всю обложку, лишнее обрезается по центру
                let sz = b.GetSize();
                let s = side / sz.width.min(sz.height);
                let m = Matrix3x2 {
                    m11: s,
                    m12: 0.0,
                    m21: 0.0,
                    m22: s,
                    m31: cl + (side - sz.width * s) / 2.0,
                    m32: ct + (side - sz.height * s) / 2.0,
                };
                br.SetTransform(&m);
                br.SetOpacity(alpha);
                g.ctx.FillRoundedRectangle(&rr, br);
            },
            None => self.icon(g, k, I_WAVE, mid.0 - 13.0, mid.1 - 13.0, 26.0, 1.75, theme::MUTED, alpha),
        };
        if p < 1.0 {
            // под непрозрачной новой прежняя не гаснет, иначе на середине просвечивала бы плашка
            let fade = if self.cover.is_some() && self.old_cover.is_some() { 1.0 } else { 1.0 - p };
            picture(&self.old_cover, alpha * fade);
        }
        motion::placed(g, 0.9 + 0.1 * p, 0.0, mid, (0.0, 0.0), || picture(&self.cover, alpha * p));
        // компактный — подписи справа от обложки, остальные — под ней
        let (l, r, y, fonts) = if small {
            let l = cl + side + 14.0;
            (l, ox + IN + cw, ct + 9.0, (&self.f.lyr_head, &self.f.body12, &self.f.head))
        } else {
            let tw = cw.min(330.0) / 2.0;
            (cx - tw, cx + tw, ct + side + 10.0, (&self.f.title, &self.f.artist, &self.f.source))
        };
        let names = |[title, artist, source]: [&str; 3], dx: f32, alpha: f32| {
            let (l, r, mut y) = (l + dx, r + dx, y);
            k.text(g, title, fonts.0, gfx::rect(l, y, r, y + 15.0 * LH), theme::FG, alpha);
            y += 15.0 * LH + 2.0;
            k.text(g, artist, fonts.1, gfx::rect(l, y, r, y + 12.0 * LH), rgb(0xFFFFFF, 0.78), alpha);
            y += 12.0 * LH + 3.0;
            let r = gfx::rect(l, y, r, y + 9.0 * LH);
            k.text(g, &source.to_uppercase(), fonts.2, r, rgb(0xFFFFFF, 0.6), alpha);
        };
        // прежние подписи уходят влево, новые приходят справа
        let gone = motion::span(self.names_t, 0.0, 0.45);
        if gone < 1.0 {
            names(self.old_names.each_ref().map(String::as_str), -14.0 * gone, alpha * (1.0 - gone));
        }
        let come = motion::out(motion::span(self.names_t, 0.3, 0.7));
        names([&i.title, &i.artist, &i.source], 14.0 * (1.0 - come), alpha * come);
        unsafe { g.ctx.PopAxisAlignedClip() };

        // прогресс: тонкая полоска 4, без ручки
        let pos = self.pos();
        let frac = if i.dur > 0.0 { (pos / i.dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let (l, r, ty) = (ox + IN, ox + IN + cw, oy + TRACK_Y);
        k.fill_round(g, l, ty - 2.0, r - l, 4.0, 2.0, theme::TRACK, alpha);
        if frac > 0.0 {
            k.fill_round(g, l, ty - 2.0, (r - l) * frac, 4.0, 2.0, theme::accent(), alpha);
        }
        let t = gfx::rect(l, oy + TIME_T, r, oy + TIME_T + 10.0 * LH);
        k.text(g, &clock(pos), &self.f.time_l, t, rgb(0xFFFFFF, 0.75), alpha);
        k.text(g, &clock(i.dur), &self.f.time_r, t, rgb(0xFFFFFF, 0.75), alpha);

        // кнопки
        let by = oy + BTN_Y;
        for h in [Hit::Shuffle, Hit::Prev, Hit::Next, Hit::Repeat] {
            let bx = cx + button(h).0;
            if hover == Some(h) {
                k.fill_round(g, bx - 20.0, by - 20.0, 40.0, 40.0, 12.0, CARD_HOVER, alpha);
            }
            match h {
                Hit::Prev | Hit::Next => {
                    let ic = if h == Hit::Prev { I_PREV } else { I_NEXT };
                    self.icon(g, k, ic, bx - 8.5, by - 8.5, 17.0, 1.75, theme::FG, alpha);
                }
                _ => {
                    // включено — подложка, яркая иконка и точка снизу; выключено — приглушено; не умеет — еле видно
                    let (on, supported) = match h {
                        Hit::Shuffle => (i.shuffle == Some(true), i.shuffle.is_some()),
                        _ => (matches!(i.repeat, Some(Repeat::All | Repeat::One)), i.repeat.is_some()),
                    };
                    let lit = k.flow.ease(("mode", h == Hit::Shuffle), on as u8 as f32);
                    if lit > 0.0 {
                        k.fill_round(g, bx - 15.0, by - 15.0, 30.0, 30.0, 10.0, theme::accent(), alpha * 0.14 * lit);
                        k.circle(g, bx, by + 12.0, 2.0 * lit, theme::accent(), alpha * lit);
                    }
                    let (fg, a) = if on {
                        (theme::accent(), 1.0)
                    } else if supported {
                        (theme::FG, 0.5)
                    } else {
                        (theme::FG, 0.25)
                    };
                    let ic = if h == Hit::Shuffle { I_SHUFFLE } else { I_REPEAT };
                    self.icon(g, k, ic, bx - 8.0, by - 8.0, 16.0, 2.0, fg, alpha * a);
                    if h == Hit::Repeat && i.repeat == Some(Repeat::One) {
                        // «1» в кружке — повтор одного трека
                        k.circle(g, bx + 8.5, by - 8.5, 5.5, theme::accent(), alpha);
                        let r = gfx::rect(bx + 3.0, by - 15.0, bx + 14.0, by - 3.0);
                        k.text(g, "1", &self.f.badge, r, BLACK, alpha);
                    }
                }
            }
        }
        // «играть / пауза» — светлый круг 42; при наведении всё содержимое 88 %
        let pa = alpha * if hover == Some(Hit::Play) { 0.88 } else { 1.0 };
        k.circle(g, cx, by, 21.0, theme::FG, pa);
        // значки перетекают один в другой
        let p = k.flow.ease("play", i.playing as u8 as f32);
        for (ic, p) in [(I_PAUSE, p), (I_PLAY, 1.0 - p)] {
            if p > 0.01 {
                motion::placed(g, 0.6 + 0.4 * p, 0.0, (cx, by), (0.0, 0.0), || {
                    self.icon(g, k, ic, cx - 8.0, by - 8.0, 16.0, 2.4, BLACK, pa * p);
                });
            }
        }
    }

    /// Фон карточки по виду плеера: живой или обложка, сильно размытая, и лёгкая тень сверху.
    fn backdrop(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, alpha: f32) -> Result<()> {
        if self.player == Player::Glow {
            return self.glow(g, ox, oy, alpha);
        }
        let Some((b, _)) = self.cover.as_ref().filter(|_| self.player != Player::Compact) else {
            return Ok(());
        };
        // «Зеркало» — только под плеером, текст песни остаётся на ровном фоне
        let cover_w = if self.player == Player::Mirror && self.lyr_col() {
            LYR_X - 15.0
        } else {
            CARD_W
        };
        // обрезка по скруглению карточки внутри рамки (отступ 2, радиус 15)
        let clip = D2D1_ROUNDED_RECT {
            rect: gfx::rect(ox + 2.0, oy + 2.0, ox + cover_w - 2.0, oy + CARD_H - 2.0),
            radiusX: 15.0,
            radiusY: 15.0,
        };
        let (gl, gt, gw, gh) = (ox + 1.0, oy + 1.0, cover_w - 2.0, CARD_H - 2.0);
        unsafe {
            let sz = b.GetSize();
            let s0 = (gw / sz.width).max(gh / sz.height);
            self.blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &(14.0 / s0).to_le_bytes(),
            )?;
            let mask = g.factory.CreateRoundedRectangleGeometry(&clip)?;
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: gfx::rect(-1e6, -1e6, 1e6, 1e6),
                geometricMask: ManuallyDrop::new(Some(mask.cast()?)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: alpha * motion::out(self.cover_t),
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            g.ctx.PushLayer(&params, None);
            let mut old = Matrix3x2::default();
            g.ctx.GetTransform(&mut old);
            // настоящие границы результата размытия — по ним и растягиваем на всё поле
            let img = self.blur.GetOutput()?;
            g.ctx.SetTransform(&Matrix3x2::identity());
            let bb = g.ctx.GetImageLocalBounds(&img)?;
            let (bw, bh) = ((bb.right - bb.left).max(1.0), (bb.bottom - bb.top).max(1.0));
            let s = (gw / bw).max(gh / bh);
            let m = Matrix3x2 {
                m11: s,
                m12: 0.0,
                m21: 0.0,
                m22: s,
                m31: gl + (gw - bw * s) / 2.0 - bb.left * s,
                m32: gt + (gh - bh * s) / 2.0 - bb.top * s,
            };
            g.ctx.SetTransform(&(m * old));
            g.ctx
                .DrawImage(&img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            g.ctx.SetTransform(&old);
            // затемнение: на светлой обложке подписи должны читаться (в C# было #30)
            let shade = gfx::rect(gl, gt, gl + gw, gt + gh);
            g.ctx
                .FillRectangle(&shade, k.color(g, rgb(0x000000, if self.player == Player::Fill { 0.35 } else { 0.5 }), 1.0));
            g.ctx.PopLayer();
            drop(ManuallyDrop::into_inner(params.geometricMask));
        }
        Ok(())
    }

    /// Живой фон: маленький кадр, плавно растянутый на карточку сразу затемнённый под белый текст.
    fn glow(&self, g: &Gfx, ox: f32, oy: f32, alpha: f32) -> Result<()> {
        let b = self.aurora.bitmap(g, 0.72)?;
        let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_CUBIC,
        };
        let card = D2D1_ROUNDED_RECT {
            rect: gfx::rect(ox + 1.0, oy + 1.0, ox + CARD_W - 1.0, oy + CARD_H - 1.0),
            radiusX: 15.0,
            radiusY: 15.0,
        };
        unsafe {
            let br = g.ctx.CreateBitmapBrush(&b, Some(&props), None)?;
            let sz = b.GetSize();
            br.SetTransform(&Matrix3x2 {
                m11: CARD_W / sz.width,
                m12: 0.0,
                m21: 0.0,
                m22: CARD_H / sz.height,
                m31: ox,
                m32: oy,
            });
            br.SetOpacity(alpha);
            g.ctx.FillRoundedRectangle(&card, &br);
        }
        Ok(())
    }

    /// Поющаяся строка: спетое — белое, дальше — приглушённое, граница мягко едет по буквам.
    unsafe fn karaoke(&self, g: &Gfx, k: &Kit, it: &LyrItem, lay: &IDWriteTextLayout, (x, y): (f32, f32), alpha: f32) -> Result<()> {
        let plain = |a: f32| unsafe {
            g.ctx
                .DrawTextLayout(gfx::pt(x, y), lay, k.color(g, theme::FG, a), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT)
        };
        let pos = self.info.sung_pos();
        let n = lyrics::sung(&it.times, pos);
        // слова на голосе рисуются отдельно, по букве: из самой строки их на этот кадр прячем
        let size = |i: usize| it.times.get(i).map_or(0.0, |t| lyrics::swell(*t, pos));
        let live: Vec<_> = it.words.iter().filter(|w| (*w).clone().any(|i| size(i) > 0.02)).cloned().collect();
        let hide = |on: bool| -> Result<()> {
            let (Some(a), Some(b)) = (live.first(), live.last()) else { return Ok(()) };
            let r = DWRITE_TEXT_RANGE {
                startPosition: a.start as u32,
                length: (b.end - a.start) as u32,
            };
            unsafe {
                if on {
                    let none = g.ctx.CreateSolidColorBrush(&g.srgb(0.0, 0.0, 0.0, 0.0), None)?;
                    lay.SetDrawingEffect(&none, r)
                } else {
                    lay.SetDrawingEffect(None, r)
                }
            }
        };
        let done = it.times.is_empty() || n >= it.times.len() as f32 - 0.01;
        hide(true)?;
        let drawn = if done {
            plain(it.op);
            Ok(None)
        } else {
            self.sweep(g, k, it, lay, (x, y), n)
        };
        hide(false)?;
        let front = drawn?;
        // пока панель проявляется, ореола не видно — не рисуем: каждый кадр на счету
        let glow = motion::span(alpha, 0.75, 0.25);
        for (i, shift) in live.iter().flat_map(|w| {
            // подросшие буквы раздвигают слово от середины, чтобы не налезать друг на друга
            let wide = |i: usize| lyrics::cell(lay, i).map_or(0.0, |c| c.2) * GROW * size(i);
            let mut left = -w.clone().map(wide).sum::<f32>() / 2.0;
            w.clone().map(move |i| {
                let own = wide(i);
                left += own;
                (i, left - own / 2.0)
            })
        }) {
            let s = size(i);
            let Some((cx, top, w, h)) = lyrics::cell(lay, i).filter(|c| c.2 > 0.1) else {
                continue;
            };
            // растёт от низа строки и чуть приподнимается
            let sc = 1.0 + GROW * s;
            let (px, py) = (x + cx + w / 2.0, y + top + h * 0.8);
            let m = Matrix3x2 {
                m11: sc,
                m12: 0.0,
                m21: 0.0,
                m22: sc,
                m31: px - px * sc + shift,
                m32: py - py * sc - 0.8 * s,
            };
            unsafe {
                let mut old = Matrix3x2::default();
                g.ctx.GetTransform(&mut old);
                g.ctx.SetTransform(&(m * old));
                let r = gfx::rect(x + cx, y + top - 2.0, x + cx + w, y + top + h + 2.0);
                // ореол идёт за буквой: догорает вместе с ней
                let halo = it.op * 0.17 * glow * s;
                if halo > 0.02 && (i as f32) < n {
                    let wide = gfx::rect(r.left - 1.2, r.top, r.right + 1.2, r.bottom);
                    g.ctx.PushAxisAlignedClip(&wide, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    for (dx, dy) in [(-1.1, 0.0), (1.1, 0.0), (0.0, -1.1), (0.0, 1.1)] {
                        let (at, c) = (gfx::pt(x + dx, y + dy), k.color(g, theme::FG, halo));
                        g.ctx.DrawTextLayout(at, lay, c, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                    }
                    g.ctx.PopAxisAlignedClip();
                }
                g.ctx.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                match &front {
                    _ if done || (i as f32) < n - 3.0 => plain(it.op),
                    Some(b) if (i as f32) < n + 3.0 => {
                        plain(it.op.min(0.45));
                        // граница спетого — только на своей строчке; выше всё спето, ниже ещё нет
                        match lyrics::edge(lay, n) {
                            Some(e) if (e.1 - top).abs() < 1.0 => g.ctx.DrawTextLayout(gfx::pt(x, y), lay, b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT),
                            Some(e) if e.1 > top => plain(it.op),
                            _ => {}
                        }
                    }
                    _ => plain(it.op.min(0.45)),
                }
                g.ctx.PopAxisAlignedClip();
                g.ctx.SetTransform(&old);
            }
        }
        Ok(())
    }

    /// Строка с границей спетого на букве `n`. Возвращает кисть границы — ею же красятся подросшие буквы.
    fn sweep(&self, g: &Gfx, k: &Kit, it: &LyrItem, lay: &IDWriteTextLayout, (x, y): (f32, f32), n: f32) -> Result<Option<ID2D1LinearGradientBrush>> {
        let plain = |a: f32| unsafe {
            g.ctx
                .DrawTextLayout(gfx::pt(x, y), lay, k.color(g, theme::FG, a), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT)
        };
        plain(it.op.min(0.45));
        let Some((ex, top, h)) = lyrics::edge(lay, n).filter(|_| n > 0.0) else {
            return Ok(None);
        };
        let clip = |t: f32, b: f32| gfx::rect(x - 4.0, t, x + LYR_W, b);
        unsafe {
            if top > 0.5 {
                g.ctx.PushAxisAlignedClip(&clip(y - 4.0, y + top), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                plain(it.op);
                g.ctx.PopAxisAlignedClip();
            }
            let stops = [(0.0, theme::FG, it.op), (0.5, theme::FG, it.op * 0.62), (1.0, theme::FG, 0.0)];
            let b = crate::weather_view::linear(g, &stops, (x + ex - 9.0, 0.0), (x + ex + 13.0, 0.0))?;
            g.ctx.PushAxisAlignedClip(&clip(y + top, y + top + h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            g.ctx.DrawTextLayout(gfx::pt(x, y), lay, &b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            g.ctx.PopAxisAlignedClip();
            Ok(Some(b))
        }
    }

    fn draw_lyrics(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        // граница слева от колонки
        let bx = ox + LYR_X - 15.0;
        unsafe {
            g.ctx
                .FillRectangle(&gfx::rect(bx, oy + 1.0, bx + 1.0, oy + CARD_H - 1.0), k.color(g, theme::CARD_BORDER, alpha))
        };
        let (vx, vt) = (ox + LYR_X, oy + LYR_T);
        if self.lyrics.loading && self.items.is_empty() {
            let r = gfx::rect(vx, vt, vx + LYR_W, vt + LYR_VIEW_H);
            k.text(g, "Ищу текст песни…", &self.f.lyr_status, r, rgb(0xFFFFFF, 0.6), alpha);
            return;
        }
        if self.items.is_empty() {
            return;
        }
        let src = match &self.lyrics.credit {
            Some(c) if !c.by.is_empty() => format!("{} · {}", c.from, c.by),
            Some(c) => c.from.into(),
            None => String::new(),
        };
        let src_t = oy + CARD_H - 1.0 - 10.0 - 9.0 * LH;
        k.text(
            g,
            &src,
            &self.f.lyr_src,
            gfx::rect(vx, src_t, vx + LYR_W, src_t + 9.0 * LH),
            theme::MUTED,
            alpha * if hover == Some(Hit::LyricsSite) { 1.0 } else { 0.7 },
        );
        unsafe {
            self.edge.SetStartPoint(Vector2 { x: 0.0, y: vt });
            self.edge.SetEndPoint(Vector2 { x: 0.0, y: vt + LYR_VIEW_H });
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: gfx::rect(vx, vt, vx + LYR_W, vt + LYR_VIEW_H),
                geometricMask: ManuallyDrop::new(None),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: alpha,
                opacityBrush: ManuallyDrop::new(self.edge.cast().ok()),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            g.ctx.PushLayer(&params, None);
            let mut old = Matrix3x2::default();
            g.ctx.GetTransform(&mut old);
            let mut top = vt + self.y;
            for (i, it) in self.items.iter().enumerate() {
                let h = Self::item_h(it);
                if top + h < vt - 40.0 || top > vt + LYR_VIEW_H + 40.0 {
                    top += h;
                    continue;
                }
                match &it.layout {
                    None if h > 0.5 => {
                        // проигрыш: три точки загораются по очереди, а перед словами вспыхивают и гаснут
                        let pos = self.info.sung_pos();
                        let next = self.items.get(i + 1).map_or(self.info.dur, |n| n.start);
                        // последняя дозагорается чуть раньше слов
                        let p = ((pos - it.start) / (next - it.start - 0.45).max(0.5)).clamp(0.0, 1.0) as f32;
                        let bye = motion::span((pos - next) as f32, -0.45, 0.45);
                        let a = (h / LYR_GAP_ROW).clamp(0.0, 1.0) * (1.0 - bye * bye);
                        let breath = 1.0 + 0.07 * (pos * 2.6).sin() as f32 + 0.35 * (bye * std::f32::consts::PI).sin();
                        for (d, on) in lyrics::dots(p).into_iter().enumerate() {
                            let on = motion::out(on);
                            let (r, dx) = ((3.0 + 1.2 * on) * breath, (d as f32 - 1.0) * 14.0 * breath);
                            let c = (vx + 25.0 + dx, top + h / 2.0);
                            k.circle(g, c.0, c.1, r + 3.0, theme::FG, a * 0.12 * on);
                            k.circle(g, c.0, c.1, r, theme::FG, a * (0.3 + 0.7 * on));
                        }
                    }
                    None => {}
                    Some(lay) => {
                        let hov = hover == Some(Hit::Lyric(i as u16));
                        let ph = h - 5.0;
                        // масштаб от левого края по середине строки
                        let (px, py) = (vx, top + ph / 2.0);
                        let m = Matrix3x2 {
                            m11: it.sc,
                            m12: 0.0,
                            m21: 0.0,
                            m22: it.sc,
                            m31: px - px * it.sc,
                            m32: py - py * it.sc,
                        };
                        g.ctx.SetTransform(&(m * old));
                        if hov {
                            k.fill_round(g, vx, top, LYR_W - 4.0, ph, 10.0, rgb(0xFFFFFF, 0x22 as f32 / 255.0), 1.0);
                        }
                        let mut op = it.op;
                        if hov && i as i32 != self.cur {
                            op = (op + 0.22).min(1.0);
                        }
                        // у только что допетой строки последние буквы ещё опадают
                        let fresh = i as i32 + 1 == self.cur && it.times.last().is_some_and(|t| (0.0..lyrics::FADE).contains(&(self.info.sung_pos() - t.1)));
                        if i as i32 == self.cur || fresh {
                            let _ = self.karaoke(g, k, it, lay, (vx + 6.0, top + 3.0), alpha);
                        } else {
                            g.ctx.DrawTextLayout(
                                gfx::pt(vx + 6.0, top + 3.0),
                                lay,
                                k.color(g, theme::FG, op),
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                        g.ctx.SetTransform(&old);
                    }
                }
                top += h;
            }
            g.ctx.PopLayer();
            drop(ManuallyDrop::into_inner(params.opacityBrush));
        }
    }

    /// «Недавно скопировано» — пока ничего не играет.
    #[allow(clippy::too_many_arguments)]
    fn draw_recent(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32, clip: &ClipTab) {
        let hist = &clip.history;
        let (l, t) = (ox + IN, oy + IN);
        let r = l + INNER_W;
        k.text(
            g,
            "НЕДАВНО СКОПИРОВАНО",
            &self.f.head,
            gfx::rect(l + 2.0, t, r - 28.0, t + 28.0),
            theme::MUTED,
            alpha,
        );
        if hover == Some(Hit::AllHistory) {
            k.fill_round(g, r - 28.0, t, 28.0, 28.0, 12.0, CARD_HOVER, alpha);
        }
        self.icon(g, k, I_NEXT, r - 19.5, t + 8.5, 11.0, 1.75, theme::MUTED, alpha);
        let items: Vec<&Item> = hist.items.iter().take(4).collect();
        if items.is_empty() {
            let et = t + 28.0 + 8.0 + 20.0;
            let msg = "Включи музыку или скопируй что-нибудь — появится здесь";
            k.text(g, msg, &self.f.muted, gfx::rect(l + 2.0, et, r, et + 40.0), theme::MUTED, alpha);
            let (bl, bt, bw, bh) = self.settings_btn();
            if hover == Some(Hit::MusicSettings) {
                k.fill_round(g, ox + bl, oy + bt, bw, bh, 12.0, CARD_HOVER, alpha);
            }
            let tr = gfx::rect(ox + bl + 10.0, oy + bt, ox + bl + bw, oy + bt + bh);
            k.text(g, "Настроить музыку", &self.f.semi12, tr, theme::accent(), alpha);
            return;
        }
        let recent = motion::key("recent");
        for (i, it) in items.iter().enumerate() {
            let (_, y, seen) = k.flow.at(recent, it.key(), (0.0, i as f32 * RECENT_ROW), 2.5 * RECENT_ROW);
            let (rt, alpha) = (oy + RECENT_T + y, alpha * seen);
            if hover == Some(Hit::Recent(i as u8)) {
                k.fill_round(g, l, rt, INNER_W, RECENT_ROW, 10.0, CARD_HOVER, alpha);
            }
            if !clip.thumb(g, it, gfx::rect(l + 8.0, rt + 6.0, l + 36.0, rt + 34.0), 8.0, alpha) {
                clip.glyph(g, k, it, l + 8.0, rt + 6.0, alpha);
            }
            let ago = ago(it.time());
            let aw = measure(&self.dwrite, &ago, &self.f.ago);
            let row = gfx::rect(l + 8.0, rt + 6.0, r - 8.0, rt + 34.0);
            k.text(g, &ago, &self.f.ago, row, theme::MUTED, alpha);
            let pr = gfx::rect(l + 8.0 + 40.0 + 10.0, rt + 6.0, r - 8.0 - aw - 10.0, rt + 34.0);
            k.text(g, &preview(it), &self.f.item, pr, theme::FG, alpha);
        }
    }

    /// Кнопка «Настроить музыку» в пустом состоянии: (x, y, ш, в) от начала вкладки.
    fn settings_btn(&self) -> (f32, f32, f32, f32) {
        let w = 20.0 + measure(&self.dwrite, "Настроить музыку", &self.f.semi12);
        (IN, IN + 28.0 + 8.0 + 20.0 + 12.0 * LH + 8.0, w, 28.0)
    }

    fn draw_mixer(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let (l, t) = (ox + IN, oy + IN);
        if hover == Some(Hit::MixerBack) {
            k.fill_round(g, l, t, 28.0, 28.0, 10.0, CARD_HOVER, alpha);
        }
        let br = k.color(g, theme::FG, alpha);
        unsafe {
            g.ctx.DrawLine(gfx::pt(l + 16.0, t + 8.5), gfx::pt(l + 10.5, t + 14.0), br, 2.0, None);
            g.ctx.DrawLine(gfx::pt(l + 10.5, t + 14.0), gfx::pt(l + 16.0, t + 19.5), br, 2.0, None);
        }
        let r = gfx::rect(l + 34.0, t, l + 300.0, t + 28.0);
        k.text(g, "Громкость программ", &self.f.lyr_head, r, theme::FG, alpha);
        if self.mix.is_empty() {
            let r = gfx::rect(l + 4.0, t + 48.0, l + INNER_W, t + 70.0);
            k.text(g, "Сейчас ни одна программа не выводит звук", &self.f.body12, r, theme::MUTED, alpha);
        }
        for (n, i) in (self.mix_top..self.mix.len()).take(MIX_ROWS).enumerate() {
            let a = &self.mix[i];
            let y = oy + MIX_T + n as f32 * MIX_ROW;
            let dim = alpha
                * if a.muted {
                    0.5
                } else if a.active {
                    1.0
                } else {
                    0.7
                };
            if a.exe.is_empty() || !self.icons_sys.draw(g, &a.exe, l, y + 8.0, 22.0, dim) {
                self.icon(g, k, I_VOLUME, l + 3.0, y + 11.0, 16.0, 1.75, theme::MUTED, dim);
            }
            k.text(g, &a.name, &self.f.item, gfx::rect(l + 34.0, y, l + 160.0, y + 38.0), theme::FG, dim);
            let (sl, sr, cy) = (ox + MIX_L, ox + MIX_R, y + 19.0);
            k.fill_round(g, sl, cy - 2.0, sr - sl, 4.0, 2.0, theme::TRACK, dim);
            let vx = sl + (sr - sl) * a.volume;
            if a.volume > 0.0 {
                k.fill_round(g, sl, cy - 2.0, vx - sl, 4.0, 2.0, theme::accent(), dim * 0.45);
            }
            // живой звук программы бежит внутри её же ползунка и дальше ручки не уходит
            let live = (sr - sl) * a.peak.min(a.volume);
            if live > 1.0 {
                k.fill_round(g, sl, cy - 2.0, live, 4.0, 2.0, theme::accent(), dim);
            }
            if matches!(hover, Some(Hit::MixVol(h, _)) if h as usize == i) || matches!(self.drag, Some(Hit::MixVol(h, _)) if h as usize == i) {
                k.circle(g, vx, cy, 6.0, theme::FG, dim);
            }
            let txt = format!("{}\u{a0}%", (a.volume * 100.0).round() as i32);
            k.text(g, &txt, &self.f.vol, gfx::rect(sr + 4.0, y, sr + 44.0, y + 38.0), theme::MUTED, dim);
            let ml = ox + IN + INNER_W - 30.0;
            if hover == Some(Hit::MixMute(i as u8)) {
                k.fill_round(g, ml, y + 4.0, 30.0, 30.0, 10.0, CARD_HOVER, alpha);
            }
            let ic = if a.muted || a.volume < 0.005 { I_MUTE } else { I_VOLUME };
            self.icon(g, k, ic, ml + 7.5, y + 11.5, 15.0, 1.75, theme::FG, dim);
        }
    }

    fn draw_volume(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let t = oy + VOL_T;
        k.fill_round(g, ox, t, CARD_W, VOL_H, 16.0, theme::CARD, alpha);
        k.stroke_round(g, ox, t, CARD_W, VOL_H, 16.0, theme::CARD_BORDER, alpha);
        let (it, cy) = (oy + VOL_IN_T, oy + VOL_CY);
        let a = &self.audio;
        if hover == Some(Hit::Mute) {
            k.fill_round(g, ox + MUTE_X, it, 28.0, 34.0, 12.0, CARD_HOVER, alpha);
        }
        // как на «Управлении»: на нуле — перечёркнутый
        let ic = if a.muted || a.level < 0.005 { I_MUTE } else { I_VOLUME };
        self.icon(g, k, ic, ox + MUTE_X + 6.0, cy - 8.0, 16.0, 1.75, theme::FG, alpha);
        let (sl, sr) = (ox + SLIDER_L, ox + SLIDER_R);
        k.fill_round(g, sl, cy - 2.0, sr - sl, 4.0, 2.0, theme::TRACK, alpha);
        if a.level > 0.0 {
            k.fill_round(g, sl, cy - 2.0, (sr - sl) * a.level, 4.0, 2.0, theme::accent(), alpha);
        }
        if matches!(hover, Some(Hit::Volume(_))) || matches!(self.drag, Some(Hit::Volume(_))) {
            k.circle(g, sl + (sr - sl) * a.level, cy, 6.5, theme::FG, alpha);
        }
        let txt = format!("{}\u{a0}%", (a.level * 100.0).round() as i32);
        k.text(
            g,
            &txt,
            &self.f.vol,
            gfx::rect(ox + VOLTXT_X, it, ox + VOLTXT_X + 38.0, it + 34.0),
            theme::MUTED,
            alpha,
        );
        if hover == Some(Hit::Mixer) {
            k.fill_round(g, ox + MIXER_X, it, 28.0, 34.0, 12.0, CARD_HOVER, alpha);
        }
        self.icon(g, k, I_SLIDERS, ox + MIXER_X + 6.0, cy - 8.0, 16.0, 1.75, theme::FG, alpha);
        // выпадающий список устройств
        let bg = if hover == Some(Hit::Devices) { theme::CHIP_HOVER } else { theme::CHIP_BG };
        k.fill_round(g, ox + COMBO_X, it, 190.0, 34.0, 10.0, bg, alpha);
        k.stroke_round(g, ox + COMBO_X, it, 190.0, 34.0, 10.0, theme::CARD_BORDER, alpha);
        if a.name.is_empty() {
            let r = gfx::rect(ox + COMBO_X + 20.0, it, ox + COMBO_X + 170.0, it + 34.0);
            k.text(g, "Устройство вывода", &self.f.body12, r, HINT, alpha);
        } else {
            let r = gfx::rect(ox + COMBO_X + 12.0, it, ox + COMBO_X + 190.0 - 28.0, it + 34.0);
            k.text(g, &a.name, &self.f.body12, r, COMBO_FG, alpha);
        }
        // галочка «M0 0L4 4L8 0», справа с отступом 10
        let (vx, vy) = (ox + COMBO_X + 190.0 - 10.0 - 8.0, cy - 2.0);
        let br = k.color(g, theme::MUTED, alpha);
        unsafe {
            g.ctx.DrawLine(gfx::pt(vx, vy), gfx::pt(vx + 4.0, vy + 4.0), br, 1.5, None);
            g.ctx.DrawLine(gfx::pt(vx + 4.0, vy + 4.0), gfx::pt(vx + 8.0, vy), br, 1.5, None);
        }
    }

    fn draw_tools(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        for (i, name) in TOOLS.iter().enumerate() {
            let (l, t, w, h) = tool_rect(i);
            let (l, t) = (ox + l, oy + t);
            let bg = if hover == Some(Hit::Tool(i as u8)) { CARD_HOVER } else { theme::CARD };
            k.fill_round(g, l, t, w, h, 12.0, bg, alpha);
            k.stroke_round(g, l, t, w, h, 12.0, theme::CARD_BORDER, alpha);
            let (cl, ct) = (l + 11.0, t + (h - 28.0) / 2.0);
            k.fill_round(g, cl, ct, 28.0, 28.0, 9.0, theme::PLATE, alpha);
            self.icon(g, k, I_TOOLS + i, cl + 6.5, ct + 6.5, 15.0, 2.0, WHITE, alpha);
            let r = gfx::rect(cl + 38.0, t, l + w - 11.0, t + h);
            k.text(g, name, &self.f.semi12, r, theme::FG, alpha);
        }
    }

    /// Ширина кнопки «Голос»: поля 12, иконка 15, «Голос», «Ctrl+Alt+D».
    fn voice_w(&self) -> f32 {
        self.voice_w
    }

    fn draw_launcher(&self, g: &Gfx, k: &Kit, ox: f32, oy: f32, hover: Option<Hit>, alpha: f32) {
        let t = oy + LAUNCH_T;
        k.fill_round(g, ox, t, LAUNCH_W, 56.0, 16.0, theme::CARD, alpha);
        k.stroke_round(g, ox, t, LAUNCH_W, 56.0, 16.0, theme::CARD_BORDER, alpha);
        let (it, cy) = (oy + LAUNCH_IN_T, oy + LAUNCH_IN_T + 19.0);
        // «+» слева
        let bg = if hover == Some(Hit::LauncherAdd) { CARD_HOVER } else { theme::CARD };
        k.fill_round(g, ox + 9.0, it, 38.0, 38.0, 12.0, bg, alpha);
        k.stroke_round(g, ox + 9.0, it, 38.0, 38.0, 12.0, theme::CARD_BORDER, alpha);
        self.icon(g, k, I_PLUS, ox + 9.0 + 12.0, cy - 7.0, 14.0, 1.75, theme::MUTED, alpha);
        // «Голос» справа
        let vw = self.voice_w();
        let vl = ox + LAUNCH_R - vw;
        let bg = if hover == Some(Hit::Voice) { CARD_HOVER } else { theme::CARD };
        k.fill_round(g, vl, it, vw, 38.0, 12.0, bg, alpha);
        k.stroke_round(g, vl, it, vw, 38.0, 12.0, theme::CARD_BORDER, alpha);
        let mut x = vl + 13.0;
        self.icon(g, k, I_MIC, x, cy - 7.5, 15.0, 1.75, theme::FG, alpha);
        x += 15.0 + 8.0;
        let w1 = measure(&self.dwrite, "Голос", &self.f.semi12);
        k.text(g, "Голос", &self.f.semi12, gfx::rect(x, it, x + w1 + 1.0, it + 38.0), theme::FG, alpha);
        x += w1 + 8.0;
        k.text(g, "Ctrl+Alt+D", &self.f.small10, gfx::rect(x, it, vl + vw, it + 38.0), theme::MUTED, alpha);
        // отсчёт до Нового года (с 1 декабря)
        let mut fill_r = vl - 10.0;
        if let Some((main, clk)) = &self.ny {
            let mw = measure(&self.dwrite, main, &self.f.semi12);
            let cw = if clk.is_empty() {
                0.0
            } else {
                8.0 + measure(&self.dwrite, clk, &self.f.body12)
            };
            let pw = 24.0 + 15.0 + 8.0 + mw + cw;
            let pl = vl - 10.0 - pw;
            k.fill_round(g, pl, it, pw, 38.0, 10.0, theme::PLATE, alpha);
            let mut x = pl + 12.0;
            self.icon(g, k, I_SNOW, x, cy - 7.5, 15.0, 1.75, SNOW, alpha);
            x += 15.0 + 8.0;
            k.text(g, main, &self.f.semi12, gfx::rect(x, it, x + mw + 1.0, it + 38.0), theme::FG, alpha);
            if !clk.is_empty() {
                x += mw + 8.0;
                k.text(g, clk, &self.f.body12, gfx::rect(x, it, pl + pw, it + 38.0), theme::MUTED, alpha);
            }
            fill_r = pl - 10.0;
        }
        let short = motion::key("shortcuts");
        for (i, p) in self.shortcuts.iter().enumerate() {
            let (x, _, seen) = k.flow.at(short, motion::key(p), (i as f32 * SHORT_STEP, 0.0), 2.5 * SHORT_STEP);
            let (l, alpha) = (ox + 57.0 + x, alpha * seen);
            if l + 38.0 > fill_r {
                break;
            }
            if hover == Some(Hit::Shortcut(i as u8)) {
                k.fill_round(g, l, it, 38.0, 38.0, 12.0, CARD_HOVER, alpha);
            }
            if !self.icons_sys.draw(g, p, l + 6.0, it + 6.0, 26.0, alpha) {
                // значка нет — первая буква: пустые плитки не отличить друг от друга
                k.fill_round(g, l + 6.0, it + 6.0, 26.0, 26.0, 8.0, theme::PLATE, alpha);
                let first: String = crate::homeacts::stem(p).chars().next().into_iter().flat_map(char::to_uppercase).collect();
                let w = measure(&self.dwrite, &first, &self.f.semi12);
                let x = l + 19.0 - w / 2.0;
                k.text(g, &first, &self.f.semi12, gfx::rect(x, it, x + w + 1.0, it + 38.0), theme::FG, alpha);
            }
        }
        if !self.shortcuts.is_empty() {
            return;
        }
        let hint = "Нажми + или перетащи сюда ярлыки программ, папки и файлы · правый клик по значку — убрать";
        let r = gfx::rect(ox + 9.0 + 38.0 + 10.0, it, fill_r, it + 38.0);
        k.text(g, hint, &self.f.body12, r, theme::MUTED, alpha);
    }
}

/// (сдвиг центра от оси колонки, полуширина) кнопок ряда управления:
/// по центру «назад 40 · 10 · пауза 46 · 10 · вперёд 40», по бокам на 4 дальше — перемешать и повтор.
fn button(h: Hit) -> (f32, f32) {
    match h {
        Hit::Shuffle => (-97.0, 20.0),
        Hit::Prev => (-53.0, 20.0),
        Hit::Play => (0.0, 23.0),
        Hit::Next => (53.0, 20.0),
        Hit::Repeat => (97.0, 20.0),
        _ => (0.0, 0.0),
    }
}

/// Кнопка инструмента i в сетке 2×4 (ячейка 150 × 83,5, зазоры по 4 внутрь).
fn tool_rect(i: usize) -> (f32, f32, f32, f32) {
    let (col, row) = ((i % 2) as f32, (i / 2) as f32);
    let (cw, ch) = (300.0 / 2.0, TOOLS_H / 4.0);
    let ml = if col == 1.0 { 4.0 } else { 0.0 };
    let mr = if col == 0.0 { 4.0 } else { 0.0 };
    let mt = if row == 0.0 { 0.0 } else { 4.0 };
    let mb = if row == 3.0 { 0.0 } else { 4.0 };
    (TOOLS_X + col * cw + ml, row * ch + mt, cw - ml - mr, ch - mt - mb)
}

/// Ширина строки в формате (без переносов).
fn measure(dw: &IDWriteFactory, s: &str, f: &IDWriteTextFormat) -> f32 {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let Ok(lay) = dw.CreateTextLayout(&wide, f, 10_000.0, 100.0) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        if lay.GetMetrics(&mut m).is_err() {
            return 0.0;
        }
        m.widthIncludingTrailingWhitespace.ceil()
    }
}

/// Отсчёт до Нового года: (крупно, часы:минуты:секунды); None — не декабрь и не 1 января.
fn new_year(now: Dt) -> Option<(String, String)> {
    let (y, m, d) = now.ymd_parts();
    if m == 1 && d == 1 {
        return Some(("С Новым годом!".into(), String::new()));
    }
    if m != 12 {
        return None;
    }
    let left = Dt::ymd(y + 1, 1, 1).0 - now.0;
    if left <= 0 {
        return Some(("С Новым годом!".into(), String::new()));
    }
    let clock = format!("{:02}:{:02}:{:02}", left / 3600 % 24, left / 60 % 60, left % 60);
    let days = left / 86_400;
    Some(if days == 0 {
        ("Сегодня!".into(), clock)
    } else {
        (format!("{days} {}", days_word(days)), clock)
    })
}

/// 1 день, 2 дня, 5 дней, 11 дней, 21 день.
fn days_word(n: i64) -> &'static str {
    let (m100, m10) = (n % 100, n % 10);
    if (11..=14).contains(&m100) {
        "дней"
    } else if m10 == 1 {
        "день"
    } else if (2..=4).contains(&m10) {
        "дня"
    } else {
        "дней"
    }
}

/// «сейчас», «5 мин», «3 ч», «вчера», «14 дек».
fn ago(t: Option<Dt>) -> String {
    let Some(t) = t else { return String::new() };
    let now = caldata::now();
    let d = now.0 - t.0;
    const MONTHS: [&str; 12] = ["янв", "февр", "мар", "апр", "мая", "июн", "июл", "авг", "сент", "окт", "нояб", "дек"];
    match d {
        ..60 => "сейчас".into(),
        60..3600 => format!("{} мин", d / 60),
        _ if now.days() == t.days() => format!("{} ч", d / 3600),
        _ if now.days() - t.days() == 1 => "вчера".into(),
        _ => format!("{} {}", t.day(), MONTHS[t.month() as usize - 1]),
    }
}

/// Одна строка для списка: пробелы схлопнуты, у файлов — имена.
fn preview(it: &Item) -> String {
    match it.kind() {
        Kind::Files => it
            .files()
            .iter()
            .map(|p| {
                std::path::Path::new(p)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.clone())
            })
            .collect::<Vec<_>>()
            .join(", "),
        _ => it.text().split_whitespace().take(60).collect::<Vec<_>>().join(" "),
    }
}

/// 3:07, 1:02:33.
fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// f32 → половинная точность (для неотрицательных конечных чисел, как здесь).
pub fn half(v: f32) -> u16 {
    let b = v.to_bits();
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let mant = b & 0x7f_ffff;
    if v <= 0.0 || exp < -10 {
        0
    } else if exp <= 0 {
        ((mant | 0x80_0000) >> (14 - exp)) as u16
    } else if exp >= 31 {
        0x7c00
    } else {
        let h = ((exp as u32) << 10) | (mant >> 13);
        (h + ((mant >> 12) & 1)) as u16
    }
}

/// Обложка в кадр: sRGB → линейный свет × уровень белого SDR, половинная точность (как весь кадр в HDR).
/// Значок инструмента сетки — по порядку кнопок.
pub fn tool_icon(i: usize) -> &'static str {
    ICONS[I_TOOLS + i]
}

pub fn cover_bitmap(g: &Gfx, c: &Cover) -> Result<ID2D1Bitmap1> {
    let lut: Vec<u16> = (0..256).map(|v| half(hdr::linear(v as f32 / 255.0) * g.white)).collect();
    let mut px = Vec::with_capacity((c.w * c.h * 4) as usize);
    for p in c.bgra.as_chunks::<4>().0 {
        let a = p[3];
        let ch = |v: u8| {
            if a == 255 {
                lut[v as usize]
            } else if a == 0 {
                0
            } else {
                // умноженная альфа: линеаризуем сам цвет, потом умножаем обратно
                let af = a as f32 / 255.0;
                half(hdr::linear((v as f32 / 255.0 / af).min(1.0)) * g.white * af)
            }
        };
        px.extend_from_slice(&[ch(p[2]), ch(p[1]), ch(p[0]), half(a as f32 / 255.0)]);
    }
    float_bitmap(g, c.w, c.h, &px)
}

/// Картинка для чёрного фона острова: полупрозрачное свечение на нём такое же, как при обычном смешивании в sRGB.
/// `cover_bitmap` честно смешивает в линейном свете, и слабый ореол выходит втрое ярче задуманного.
pub fn glow_bitmap(g: &Gfx, c: &Cover) -> Result<ID2D1Bitmap1> {
    let lut: Vec<u16> = (0..256).map(|v| half(hdr::linear(v as f32 / 255.0) * g.white)).collect();
    let one = |p: &[u8; 4]| [lut[p[2] as usize], lut[p[1] as usize], lut[p[0] as usize], half(p[3] as f32 / 255.0)];
    let px: Vec<u16> = c.bgra.as_chunks::<4>().0.iter().flat_map(one).collect();
    float_bitmap(g, c.w, c.h, &px)
}

/// Картинка из линейных чисел половинной точности, RGBA с умноженной альфой.
fn float_bitmap(g: &Gfx, w: u32, h: u32, px: &[u16]) -> Result<ID2D1Bitmap1> {
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    unsafe { g.ctx.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 8, &props) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn половинная_точность() {
        assert_eq!(half(1.0), 0x3c00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(2.0), 0x4000);
        assert_eq!(half(0.0), 0);
        assert_eq!(half(65504.0), 0x7bff);
    }

    #[test]
    fn время() {
        assert_eq!(clock(187.4), "3:07");
        assert_eq!(clock(3753.0), "1:02:33");
        assert_eq!(clock(-1.0), "0:00");
    }

    #[test]
    fn новый_год() {
        assert_eq!(new_year(Dt::new(2026, 11, 30, 12, 0, 0)), None);
        assert_eq!(new_year(Dt::new(2026, 12, 21, 10, 0, 0)), Some(("10 дней".into(), "14:00:00".into())));
        assert_eq!(new_year(Dt::new(2026, 12, 31, 23, 59, 30)), Some(("Сегодня!".into(), "00:00:30".into())));
        assert_eq!(new_year(Dt::new(2027, 1, 1, 0, 0, 5)), Some(("С Новым годом!".into(), String::new())));
        assert_eq!(days_word(1), "день");
        assert_eq!(days_word(3), "дня");
        assert_eq!(days_word(11), "дней");
        assert_eq!(days_word(21), "день");
    }

    #[test]
    fn раскладка_как_в_xaml() {
        // карточка плеера + громкость + ярлыки с зазорами — ровно высота содержимого
        assert_eq!(CARD_H + 10.0 + VOL_H + 10.0 + 56.0, 400.0);
        // инструменты: две колонки, последняя кнопка упирается в правый край
        let (l, _, w, h) = tool_rect(7);
        assert_eq!(l + w, 868.0);
        assert_eq!(tool_rect(7).1 + h, TOOLS_H);
        // ползунок громкости между кнопкой звука и подписью
        const { assert!(SLIDER_L < SLIDER_R) };
    }
}
