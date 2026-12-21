//! «Не беспокоить»: чип-луна в шапке панели. Пока режим включён, уведомления других приложений
//! в чёлке не показываются (остаются в центре уведомлений Windows, ничего не теряется).
//! Состояние живёт в `settings.json` (поле `DoNotDisturb`, как у C#-версии) и переживает перезапуск.

use serde_json::{Map, Value};

use crate::settings::Settings;

const FILE: &str = "settings.json";
const KEY: &str = "DoNotDisturb";

/// Переключить режим по клику на чип: меняет флаг и сразу сохраняет.
pub fn toggle(on: &mut bool, settings: &mut Settings) {
    set(!*on, on, settings);
}

/// Включить/выключить режим и записать в настройки.
pub fn set(value: bool, on: &mut bool, settings: &mut Settings) {
    *on = value;
    settings.do_not_disturb = value;
    save(value);
    crate::journal::debug("dnd", if value { "включено" } else { "выключено" });
}

/// Пишем только своё поле поверх свежего файла: настройки пока общие с C#-версией,
/// и целиком перезаписывать их снимком с момента запуска нельзя — потеряем чужие правки.
fn save(value: bool) {
    let mut map: Map<String, Value> = crate::storage::load(FILE);
    map.insert(KEY.into(), Value::Bool(value));
    crate::storage::save(FILE, &map);
}
