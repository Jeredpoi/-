//! Цвета и размеры из `Themes/Styles.xaml` C#-версии (sRGB, как в дизайне).

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

/// Цвет (r, g, b, a) в долях 0..1.
pub type Rgba = (f32, f32, f32, f32);

pub const fn hex(rgb: u32, a: f32) -> Rgba {
    (
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
        a,
    )
}

pub const BG: Rgba = hex(0x000000, 1.0);
/// карточки на панели
pub const CARD: Rgba = hex(0x131316, 1.0);
pub const CARD_BORDER: Rgba = hex(0xFFFFFF, 0x12 as f32 / 255.0);
pub const PLATE: Rgba = hex(0x202026, 1.0);
/// дорожка ползунков
pub const TRACK: Rgba = hex(0x2A2A32, 1.0); // на единицу не как SEL_BG: стекло их различает
/// время у полосы прогресса
pub const TIME: Rgba = hex(0xB4B4BF, 1.0);
pub const FG: Rgba = hex(0xEDEDF2, 1.0);
pub const MUTED: Rgba = hex(0x8A8A96, 1.0);
/// бегущая подсветка выбранной вкладки
pub const TAB_INDICATOR: Rgba = hex(0x24242B, 1.0);
/// наведение на вкладку: #12FFFFFF
pub const TAB_HOVER: Rgba = hex(0xFFFFFF, 0x12 as f32 / 255.0);
pub const CARD_HOVER: Rgba = hex(0x1B1B20, 1.0);
pub const CHIP_BG: Rgba = hex(0x1A1A1F, 1.0);
pub const CHIP_HOVER: Rgba = hex(0x24242A, 1.0);
pub const CHIP_FG: Rgba = hex(0xB8B8C2, 1.0);
pub const SEL_BG: Rgba = hex(0x2A2A31, 1.0);
/// обводка острова по бокам и низу
pub const OUTLINE: Rgba = hex(0x23232A, 1.0);

/// Акцент из настроек (`AccentHex`): 0xRRGGBB. У градиента — его более светлый конец.
static ACCENT: AtomicU32 = AtomicU32::new(0xECECF1);

/// Цвет кнопок, ползунков и выбранного.
pub fn accent() -> Rgba {
    hex(ACCENT.load(Ordering::Relaxed), 1.0)
}

/// `#RRGGBB` или градиент `#A>#B`: оба конца (у простого цвета одинаковые). Не разобрали — белый.
pub fn accent_ends(s: &str) -> (u32, u32) {
    let one = |p: &str| {
        let p = p.trim().trim_start_matches('#');
        // старые настройки могли записать цвет с прозрачностью: #FFRRGGBB
        let p = if p.len() == 8 { p.get(2..)? } else { p };
        (p.len() == 6).then(|| u32::from_str_radix(p, 16).ok())?
    };
    let mut it = s.split('>').map(one);
    let a = it.next().flatten().unwrap_or(0xECECF1);
    (a, it.next().flatten().unwrap_or(a))
}

static ENDS: [AtomicU32; 2] = [AtomicU32::new(0xECECF1), AtomicU32::new(0xECECF1)];
/// Тема «Закат»: размытые пальмы и матовое стекло на панели.
static SUNSET: AtomicBool = AtomicBool::new(false);

/// Акцент и концы градиента.
pub type Paint = [u32; 3];

fn paint_of(accent: &str, sunset: bool) -> Paint {
    let light = |c: u32| 299 * (c >> 16 & 0xff) + 587 * (c >> 8 & 0xff) + 114 * (c & 0xff);
    let (a, b) = if sunset { (PINK, 0xFF8A5B) } else { accent_ends(accent) };
    [if !sunset && light(b) > light(a) { b } else { a }, a, b]
}

fn put(p: Paint) {
    ACCENT.store(p[0], Ordering::Relaxed);
    ENDS[0].store(p[1], Ordering::Relaxed);
    ENDS[1].store(p[2], Ordering::Relaxed);
}

/// Применить `AccentHex` и `Theme` сразу.
pub fn apply(accent: &str, sunset: bool) {
    if let Ok(mut f) = FADE.lock() {
        *f = None;
    }
    FADING.store(false, Ordering::Relaxed);
    put(paint_of(accent, sunset));
    SUNSET.store(sunset, Ordering::Relaxed);
}

/// Цвет меняется не сразу: откуда, куда, когда начали.
static FADE: Mutex<Option<(Paint, Paint, Instant)>> = Mutex::new(None);
static FADING: AtomicBool = AtomicBool::new(false);
const FADE_SECS: f32 = 0.32;

/// То же, но цвет плавно перетекает в новый — кадр за кадром через `tick`.
pub fn turn(accent: &str, sunset: bool) {
    SUNSET.store(sunset, Ordering::Relaxed);
    let to = paint_of(accent, sunset);
    let Ok(mut f) = FADE.lock() else { return };
    let now = shade();
    let goal = f.map_or(now, |f| f.1);
    if goal != to {
        *f = Some((now, to, Instant::now()));
        FADING.store(true, Ordering::Relaxed);
    }
}

/// Цвет на экране сейчас. Окно помнит, каким рисовало в последний раз, и рисует снова, если он другой:
/// переход мог закончить не оно.
pub fn shade() -> Paint {
    [&ACCENT, &ENDS[0], &ENDS[1]].map(|c| c.load(Ordering::Relaxed))
}

/// Цвет ещё перетекает.
pub fn fading() -> bool {
    FADING.load(Ordering::Relaxed)
}

/// Цвет на сейчас. Зовут и остров, и окно настроек — считается от часов, поэтому лишний вызов ничего не ускоряет.
pub fn tick() {
    if !fading() {
        return;
    }
    let Ok(mut f) = FADE.lock() else { return };
    let Some((from, to, at)) = *f else { return };
    let t = at.elapsed().as_secs_f32() / FADE_SECS;
    if t >= 1.0 {
        put(to);
        *f = None;
        FADING.store(false, Ordering::Relaxed);
    } else {
        let p = crate::motion::both(t);
        put(std::array::from_fn(|i| between(from[i], to[i], p)));
    }
}

/// Цвет на доле пути `p`.
fn between(a: u32, b: u32, p: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, s| {
        let (x, y) = ((a >> s & 0xff) as f32, (b >> s & 0xff) as f32);
        out | ((x + (y - x) * p).round() as u32) << s
    })
}

/// Между двумя цветами.
pub fn mix(a: Rgba, b: Rgba, p: f32) -> Rgba {
    // концы — ровно эти цвета: по ним узнают акцент и плашки
    if p <= 0.0 {
        return a;
    }
    if p >= 1.0 {
        return b;
    }
    let m = |x: f32, y: f32| x + (y - x) * p;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2), m(a.3, b.3))
}

pub fn sunset() -> bool {
    SUNSET.load(Ordering::Relaxed)
}

/// Концы градиента; цвет один — `None`.
pub fn gradient() -> Option<(u32, u32)> {
    let e = (ENDS[0].load(Ordering::Relaxed), ENDS[1].load(Ordering::Relaxed));
    (e.0 != e.1).then_some(e)
}

const PINK: u32 = 0xF2679F;

thread_local! {
    static GLASS: Cell<bool> = const { Cell::new(false) };
}

/// Нарисовать `draw` на стекле: в «Закате» серые плашки становятся полупрозрачными.
pub fn on_glass(draw: impl FnOnce()) {
    GLASS.set(sunset());
    draw();
    GLASS.set(false);
}

/// Цвет с поправкой на стекло.
pub fn glass(c: Rgba) -> Rgba {
    if !GLASS.get() {
        return c;
    }
    let white = |a: f32| hex(0xFFFFFF, a);
    match c {
        CARD => white(0.075),
        CARD_BORDER => white(0.11),
        CHIP_BG => white(0.13),
        CHIP_HOVER => white(0.21),
        PLATE => white(0.12),
        TRACK => white(0.28),
        SEL_BG => hex(PINK, 0.24),
        TAB_INDICATOR => hex(PINK, 0.55),
        MUTED => hex(0xCFC7DA, 1.0),
        CARD_HOVER => white(0.15),
        c if c == hex(0x0B0B0D, 1.0) || c == hex(0x0A0A0C, 1.0) => white(0.05),
        c => c,
    }
}

/// Цвета свечения всплывашки статуса: получилось, внимание, ошибка (`Look::glow`).
#[allow(dead_code)] // подключатся вместе со всплывашками статуса
pub mod status {
    use super::{Rgba, hex};
    pub const SUCCESS: Rgba = hex(0x4ADE80, 1.0);
    pub const WARNING: Rgba = hex(0xFBBF24, 1.0);
    pub const ERROR: Rgba = hex(0xF87171, 1.0);
}

#[cfg(test)]
mod tests {
    #[test]
    fn акцент_из_настроек() {
        use super::accent_ends;
        assert_eq!(accent_ends("#F5B544"), (0xF5B544, 0xF5B544));
        assert_eq!(accent_ends("#22D3EE>#A855F7"), (0x22D3EE, 0xA855F7));
        assert_eq!(accent_ends("#FF2DD4BF"), (0x2DD4BF, 0x2DD4BF));
        assert_eq!(accent_ends("ерунда"), (0xECECF1, 0xECECF1));
    }

    #[test]
    fn цвет_на_полпути() {
        assert_eq!(super::between(0x000000, 0xFF8040, 0.0), 0);
        assert_eq!(super::between(0x000000, 0xFF8040, 1.0), 0xFF8040);
        assert_eq!(super::between(0x102030, 0x304050, 0.5), 0x203040);
    }

    #[test]
    fn hex() {
        assert_eq!(super::hex(0xFF0080, 1.0), (1.0, 0.0, 128.0 / 255.0, 1.0));
    }
}
