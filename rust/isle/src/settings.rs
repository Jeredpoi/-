//! Настройки — тот же `settings.json`, что у C#-версии (`AppSettings`). Поля переносятся по мере переноса функций;
//! всё, что Rust-версия ещё не знает, хранится как есть (`rest`) и записывается обратно без потерь.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub expand_on_hover: bool,
    pub hotkey: String,
    pub hotkey_collapse: String,
    pub debug_log: bool,
    /// показывать уведомления других приложений в чёлке
    pub notification_toasts: bool,
    /// убирать показанное уведомление из центра уведомлений Windows (без дубля справа снизу)
    pub notifications_only_in_island: bool,
    pub do_not_disturb: bool,
    /// индикатор VPN в раскрытой панели
    pub vpn_status: bool,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            expand_on_hover: true,
            hotkey: "Ctrl+Alt+Space".into(),
            hotkey_collapse: "Escape".into(),
            debug_log: true,
            notification_toasts: true,
            notifications_only_in_island: false,
            do_not_disturb: false,
            vpn_status: true,
            rest: Map::new(),
        }
    }
}

static VERBOSE: AtomicBool = AtomicBool::new(true);

pub fn verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

pub fn load() -> Settings {
    let s: Settings = crate::storage::load("settings.json");
    VERBOSE.store(s.debug_log, Ordering::Relaxed);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn незнакомые_поля_не_теряются() {
        let json = r#"{"ExpandOnHover":false,"Hotkey":"Ctrl+Alt+I","BannersOff":{"App":-1},"ClipboardLimit":50}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(!s.expand_on_hover);
        assert_eq!(s.hotkey, "Ctrl+Alt+I");
        assert_eq!(s.hotkey_collapse, "Escape"); // нет в файле — значение по умолчанию
        let back: Value = serde_json::to_value(&s).unwrap();
        assert_eq!(back["ClipboardLimit"], 50);
        assert_eq!(back["BannersOff"]["App"], -1);
    }
}
