//! Цвета и размеры из `Themes/Styles.xaml` C#-версии (sRGB, как в дизайне).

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
pub const TRACK: Rgba = hex(0x2A2A31, 1.0);
/// время у полосы прогресса
pub const TIME: Rgba = hex(0xB4B4BF, 1.0);
pub const FG: Rgba = hex(0xEDEDF2, 1.0);
pub const MUTED: Rgba = hex(0x8A8A96, 1.0);
pub const ACCENT: Rgba = hex(0xECECF1, 1.0);
/// бегущая подсветка выбранной вкладки
pub const TAB_INDICATOR: Rgba = hex(0x24242B, 1.0);
/// наведение на вкладку: #12FFFFFF
pub const TAB_HOVER: Rgba = hex(0xFFFFFF, 0x12 as f32 / 255.0);
pub const CHIP_BG: Rgba = hex(0x1A1A1F, 1.0);
pub const CHIP_HOVER: Rgba = hex(0x24242A, 1.0);
pub const CHIP_FG: Rgba = hex(0xB8B8C2, 1.0);
pub const SEL_BG: Rgba = hex(0x2A2A31, 1.0);
/// обводка острова по бокам и низу
pub const OUTLINE: Rgba = hex(0x23232A, 1.0);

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
    fn hex() {
        assert_eq!(super::hex(0xFF0080, 1.0), (1.0, 0.0, 128.0 / 255.0, 1.0));
    }
}
