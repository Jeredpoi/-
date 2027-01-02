//! Содержание окна настроек: разделы, строки и что каждая меняет в `settings.json`.
//! Тут только то, что Rust-версия действительно умеет: переключателей «на будущее» нет.

use crate::aisettings::{Pick, Press};
use crate::{hotkeys, panel};

const SLIDERS: &str = "M4.5 7h8.5M17 7h2.5M4.5 17h2.5M11 17h8.5M15 4.5v5M9 14.5v5";
const CONTRAST: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 3.5v17M13.4 4v16M14.8 4.5v15M16.2 5v14M17.6 6.2v11.6M19 8v8";
const WAVE: &str = "M4 10v4M8 7v10M12 4.5v15M16 8v8M20 10.5v3";
const BELL: &str = "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4";
const CLIPBOARD: &str = "M9 3.5h6a1 1 0 0 1 1 1V6H8V4.5a1 1 0 0 1 1-1zM8 5H6.5A1.5 1.5 0 0 0 5 6.5v12A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-12A1.5 1.5 0 0 0 17.5 5H16M9 11h6M9 15h4";
const RECORD: &str = "M4.5 6.5h9A1.5 1.5 0 0 1 15 8v8a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 3 16V8a1.5 1.5 0 0 1 1.5-1.5zM15 10.5l6-3.5v10l-6-3.5";
const CHAT: &str = "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v8.5a1.5 1.5 0 0 1-1.5 1.5h-7l-4.5 3.5V17H5a1.5 1.5 0 0 1-1.5-1.5V7A1.5 1.5 0 0 1 5 5.5zM8.5 11.2h.01M12 11.2h.01M15.5 11.2h.01";
const MIC: &str = "M12 3.5a3 3 0 0 0-3 3V12a3 3 0 0 0 6 0V6.5a3 3 0 0 0-3-3M18 11.5a6 6 0 0 1-12 0M12 17.5v3";
const KEYBOARD: &str =
    "M4.5 6h15A1.5 1.5 0 0 1 21 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 16.5v-9A1.5 1.5 0 0 1 4.5 6zM7 10h.01M10 10h.01M13 10h.01M16 10h.01M8 14.5h8";
const INFO: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 11v5M12 8h.01";
const SEARCH: &str = "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M15.5 15.5L20 20";
const POWER: &str = "M12 3.5V11M7 6.2a7.5 7.5 0 1 0 10 0";
const MONITOR: &str = "M4.5 4.5h15A1.5 1.5 0 0 1 21 6v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 15V6a1.5 1.5 0 0 1 1.5-1.5zM9 20h6M12 16.5V20";
const GAMEPAD: &str = "M7.5 8h9a4.5 4.5 0 0 1 4.4 5.5l-.8 3.6a2 2 0 0 1-3.5.8L15 16H9l-1.6 1.9a2 2 0 0 1-3.5-.8l-.8-3.6A4.5 4.5 0 0 1 7.5 8zM8 11v3M6.5 12.5h3M15.5 12h.01M17.5 13.5h.01";
const SCAN: &str =
    "M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16M8.5 9h7M12 9v7";
const MAP_PIN: &str = "M12 21s6.5-5.8 6.5-11a6.5 6.5 0 0 0-13 0c0 5.2 6.5 11 6.5 11zM12 7.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5";
const CAPS: &str = "M12 4.5L19 12h-3.5v4h-7v-4H5zM8.5 19.5h7";
const BATTERY: &str = "M4.5 7.5h13A1.5 1.5 0 0 1 19 9v6a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 3 15V9a1.5 1.5 0 0 1 1.5-1.5zM21 10.5v3M6.5 10.5v3";
const SHIELD: &str = "M12 3.5L19 6v5.5c0 4.4-3 7.6-7 9c-4-1.4-7-4.6-7-9V6zM9 12l2 2 4-4";
const DOWN: &str = "M12 4v10.5M7.5 10.5L12 15l4.5-4.5M5 19.5h14";
const MOON: &str = "M19.5 14.5A8 8 0 0 1 9.5 4.5a8 8 0 1 0 10 10z";
const IMAGE: &str =
    "M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5zM3.5 16l5-5 4 4 2.5-2.5 5.5 5.5M15.5 8.5h.01";
const FOLDER: &str = "M3.5 7A1.5 1.5 0 0 1 5 5.5h4l2 2h8A1.5 1.5 0 0 1 20.5 9v9a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18z";
const HEADPHONES: &str = "M4 15.5V13a8 8 0 0 1 16 0v2.5M4 15.5A1.5 1.5 0 0 1 5.5 14H7a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5.5A1.5 1.5 0 0 1 4 18.5v-3zM20 15.5A1.5 1.5 0 0 0 18.5 14H17a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h1.5a1.5 1.5 0 0 0 1.5-1.5v-3z";
const TEXT: &str = "M5 7.5V5h14v2.5M12 5v14M9.5 19h5";
const BOLT: &str = "M13 3L5.5 13.5H11L10 21l8-10.5h-5.5z";
const LOCK: &str =
    "M6.5 10.5h11A1.5 1.5 0 0 1 19 12v6.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 5 18.5V12a1.5 1.5 0 0 1 1.5-1.5zM8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2";
const LAYERS: &str = "M12 4l8.5 4.5L12 13 3.5 8.5zM3.5 12.5L12 17l8.5-4.5M3.5 16.5L12 21l8.5-4.5";
const FACE: &str = "M12 3a9 9 0 1 0 0.01 0 M8.5 14.5c1.8 2 5.2 2 7 0 M9 9.5v1 M15 9.5v1";
const NOTCH: &str = "M3 6h4c0 2.2 1.8 4 4 4h2c2.2 0 4-1.8 4-4h4 M3 6v12h18V6";
const CURSOR: &str = "M6 4l12 7.5-5.2 1.3L10 18z";
const EYE: &str = "M2.5 12s3.5-6.5 9.5-6.5 9.5 6.5 9.5 6.5-3.5 6.5-9.5 6.5S2.5 12 2.5 12zM12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6";
const RESIZE: &str = "M4.5 9V4.5H9M19.5 15v4.5H15M4.5 4.5l6 6M19.5 19.5l-6-6";
const DROP: &str = "M12 3.5C12 3.5 6 9.8 6 14.2a6 6 0 0 0 12 0C18 9.8 12 3.5 12 3.5z";
const DISC: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5";
const GAUGE: &str = "M4.6 17a8.5 8.5 0 1 1 14.8 0M12 14l4-4.5";
const SHIRT: &str = "M8.5 4L4 7l2 4 2-1v10h8V10l2 1 2-4-4.5-3a3.5 3.5 0 0 1-7 0z";
const SNOW: &str = "M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9M9.5 4.5L12 7l2.5-2.5M9.5 19.5L12 17l2.5 2.5";
const BULB: &str = "M9.5 3.5h5v4h-5zM9.5 7.5C7 10 6.5 12.5 6.5 14.5a5.5 6 0 0 0 11 0C17.5 12.5 17 10 14.5 7.5";
const CLOCK: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M12 7.5V12l3 2";
const KEY: &str = "M8 10.5a4 4 0 1 0 0 8a4 4 0 1 0 0-8M11 11.5L19.5 4M16 7l2.5 2.5";
const CUBE: &str = "M12 3.5l7.5 4.2v8.6L12 20.5l-7.5-4.2V7.7zM4.5 7.7L12 12l7.5-4.3M12 12v8.5";
const GLOBE: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M3.5 12h17M12 3.5C7 8.5 7 15.5 12 20.5C17 15.5 17 8.5 12 3.5";
const CHECK: &str = "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17M8.5 12.2l2.5 2.5 4.5-5";
const PLUG: &str = "M9 3.5V8M15 3.5V8M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0zM12 17v3.5";
const SOUND: &str = "M4.5 9.5v5H8l4.5 4v-13L8 9.5zM16 9a4.5 4.5 0 0 1 0 6";
const LINES: &str = "M5 7h14M5 12h14M5 17h8";
const SPARK: &str = "M12 4l1.8 5.2L19 11l-5.2 1.8L12 18l-1.8-5.2L5 11l5.2-1.8z";
const PROMPT: &str = "M5 7l5 5-5 5M12.5 17H19";
pub const FIND: &str = SEARCH;
pub const EXIT: &str = POWER;

/// «Isle 0.4»
static NAME: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("Isle {}", crate::update::version()));

/// Список изменений; он же — текст выпуска на GitHub.
const NOTES: &str = include_str!("../../../docs/releases/0.4.md");

/// Сколько сейчас строк, файлов и проверок: считает `build.rs`.
mod code {
    include!(concat!(env!("OUT_DIR"), "/stats.rs"));
}

/// Переезд в цифрах: (было, стало, подпись). «Было» 0 — считаем с нуля.
pub const STATS: [(u32, u32, &str); 6] = [
    (0, 55_335, "строк было на C#"),
    (0, code::LINES, "строк на Rust"),
    (0, code::FILES, "файлов кода с нуля"),
    (0, code::TESTS, "проверок в каждой сборке"),
    (230, 5, "МБ на диске"),
    (236, 94, "МБ памяти"),
];

/// Числа сборки меняются сами — первое слово подписи подстраивается: «324 проверки», «325 проверок».
pub fn counted(n: u32, what: &str) -> String {
    let (word, rest) = what.split_once(' ').unwrap_or((what, ""));
    let word = match word {
        "строк" => crate::texttools::plural(n as usize, "строка", "строки", "строк"),
        "файлов" => crate::texttools::plural(n as usize, "файл", "файла", "файлов"),
        "проверок" => crate::texttools::plural(n as usize, "проверка", "проверки", "проверок"),
        w => w,
    };
    format!("{word} {rest}")
}

/// Граница сезона `SnowFrom` или `SnowTo` как «15.12».
pub fn snow_date(m: &serde_json::Map<String, serde_json::Value>, key: &str) -> String {
    let num = |part: &str, def| m.get(&format!("{key}{part}")).and_then(|v| v.as_i64()).unwrap_or(def);
    format!("{:02}.{:02}", num("Day", 15), num("Month", if key == "SnowFrom" { 12 } else { 1 }))
}

/// «15.12», «5/1», «5 1» → день и месяц.
pub fn day_month(text: &str) -> Option<(u32, u32)> {
    let mut it = text.split(['.', '/', '-', ' ', ',']).filter(|s| !s.is_empty()).map(str::parse::<u32>);
    let (d, m) = (it.next()?.ok()?, it.next()?.ok()?);
    let days = match m {
        2 => 29,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    ((1..=12).contains(&m) && (1..=days).contains(&d)).then_some((d, m))
}

/// Акценты: цвет или градиент, как у C#-версии.
pub const ACCENTS: [(&str, &str); 13] = [
    ("#ECECF1", "Белый"),
    ("#F5B544", "Янтарный"),
    ("#D97757", "Терракотовый"),
    ("#FB7185", "Розовый"),
    ("#2DD4BF", "Бирюзовый"),
    ("#6EA8FE", "Голубой"),
    ("#A78BFA", "Фиолетовый"),
    ("#22D3EE>#A855F7", "Аврора"),
    ("#FB923C>#F43F5E", "Персик"),
    ("#38BDF8>#34D399", "Лагуна"),
    ("#F472B6>#818CF8", "Неон"),
    ("#FBBF24>#F97316", "Огонь"),
    ("#A3E635>#2DD4BF", "Мята"),
];

/// Заголовки списка изменений — подписи карточек, пункты — строки.
fn notes() -> Vec<Row> {
    let line = |l: &'static str| {
        if let Some(t) = l.strip_prefix("### ") {
            return Some(group(t));
        }
        l.strip_prefix("- ").map(|t| row(Kind::Line(t), "", "", ""))
    };
    NOTES.lines().filter_map(|l| line(l.trim())).collect()
}

pub enum Kind {
    /// переезд в цифрах
    Stats,
    /// пункт списка изменений: текст в несколько строк
    Line(&'static str),
    /// подпись над следующей карточкой
    Group,
    /// логическое поле и его значение по умолчанию
    Flag(&'static str, bool),
    /// выбор из нескольких кнопок: поле, по умолчанию, варианты; `num` — в файле число
    Seg {
        key: &'static str,
        def: &'static str,
        opts: &'static [(&'static str, &'static str)],
        num: bool,
    },
    /// ползунок в процентах; в файле — доля единицы
    Slide(&'static str, i32, i32),
    /// вкладка острова на этом месте по порядку
    Tab(usize),
    /// сочетание клавиш: поле, номер у Windows, по умолчанию
    Hotkey(&'static str, i32, &'static str),
    Pick(Pick),
    Press(Press),
    /// поле ввода: ключ настройки и подсказка; `…Protected` хранится зашифрованным и обратно не показывается
    Text(&'static str, &'static str),
    /// наряд Клоди
    Outfits,
    /// как выглядит свёрнутая чёлка и полоса вкладок
    Preview,
    /// живой Клоди в выбранном наряде
    Buddy,
    Autostart,
    /// цвет акцента
    Accent,
    /// игра из списка на этом месте
    Game(usize),
    Note,
}

pub struct Row {
    pub kind: Kind,
    pub icon: &'static str,
    pub title: &'static str,
    pub hint: &'static str,
    /// поле, без которого строка неактивна
    pub dep: Option<&'static str>,
}

impl Row {
    fn under(mut self, key: &'static str) -> Self {
        self.dep = Some(key);
        self
    }
}

pub struct Section {
    pub title: &'static str,
    pub desc: &'static str,
    pub icon: &'static str,
    pub rows: Vec<Row>,
}

fn row(kind: Kind, icon: &'static str, title: &'static str, hint: &'static str) -> Row {
    Row {
        kind,
        icon,
        title,
        hint,
        dep: None,
    }
}

fn group(title: &'static str) -> Row {
    row(Kind::Group, "", title, "")
}

fn flag(icon: &'static str, key: &'static str, def: bool, title: &'static str, hint: &'static str) -> Row {
    row(Kind::Flag(key, def), icon, title, hint)
}

fn text(icon: &'static str, key: &'static str, title: &'static str, hint: &'static str, place: &'static str) -> Row {
    row(Kind::Text(key, place), icon, title, hint)
}

fn press(p: Press) -> Row {
    let icon = match p {
        Press::NotifyAccess => LOCK,
        Press::Releases => GLOBE,
        Press::Update => DOWN,
        Press::Welcome => FACE,
        Press::DataDir | Press::GameFile => FOLDER,
        Press::GameRunning => MONITOR,
        Press::GameScan => FIND,
        Press::Steam => GAUGE,
        Press::SpotifyUri => GLOBE,
        Press::Spotify => WAVE,
        _ => CHECK,
    };
    row(Kind::Press(p), icon, "", "")
}

fn pick(p: Pick) -> Row {
    let icon = match p {
        Pick::Lang => GLOBE,
        _ => SPARK,
    };
    row(Kind::Pick(p), icon, "", "")
}

fn hotkey(icon: &'static str, key: &'static str, id: i32, def: &'static str, title: &'static str, hint: &'static str) -> Row {
    row(Kind::Hotkey(key, id, def), icon, title, hint)
}

fn seg(
    icon: &'static str,
    key: &'static str,
    def: &'static str,
    opts: &'static [(&'static str, &'static str)],
    title: &'static str,
    hint: &'static str,
) -> Row {
    row(Kind::Seg { key, def, opts, num: false }, icon, title, hint)
}

fn voice_key() -> Row {
    hotkey(MIC, "HotkeyVoice", hotkeys::HK_VOICE, "Ctrl+Alt+D", "Диктовка", "Скажи — и текст в буфере")
}

fn record_key() -> Row {
    hotkey(
        RECORD,
        "HotkeyRecord",
        hotkeys::HK_RECORD,
        "Ctrl+Alt+R",
        "Запись экрана",
        "Начать, потом — пауза и стоп",
    )
}

fn shot_key() -> Row {
    hotkey(SCAN, "HotkeyScreenshot", hotkeys::HK_SHOT, "Ctrl+Alt+S", "Снимок экрана", "Выделить область")
}

/// Раздел «Игры»: его строки зависят от того, что нашлось.
pub const GAMES: usize = 1;

pub fn games(n: usize) -> Vec<Row> {
    let mut v = vec![
        group("ИГРОВОЙ РЕЖИМ"),
        flag(GAMEPAD, "LoadInGames", true, "Нагрузка в играх", "Процессор, видеокарта, память и сеть в чёлке"),
        press(Press::GameRunning),
        press(Press::GameFile),
        press(Press::GameScan),
        group("ЗАГРУЗКИ STEAM"),
        flag(GAUGE, "SteamExactSpeed", true, "Точная скорость", "Скорость и остаток — как в самом Steam"),
        press(Press::Steam).under("SteamExactSpeed"),
        group("ИГРЫ НА ЭТОМ ПК"),
    ];
    v.extend((0..n).map(|i| row(Kind::Game(i), GAMEPAD, "", "").under("LoadInGames")));
    if n == 0 {
        v.push(row(Kind::Note, GAMEPAD, "Игры не найдены", "Добавь свою кнопками выше"));
    }
    v
}

pub fn sections() -> Vec<Section> {
    let section = |title, desc, icon, rows| Section { title, desc, icon, rows };
    let mut tabs = vec![group("ВКЛАДКИ")];
    tabs.extend((0..panel::TABS.len()).map(|i| row(Kind::Tab(i), "", "", "")));
    tabs.extend([
        group("СВЁРНУТАЯ ЧЁЛКА"),
        flag(CLOCK, "ShowClock", true, "Часы", "Когда больше ничего не происходит"),
        flag(GAUGE, "ClockSeconds", false, "Секунды", "21:05:33 вместо 21:05").under("ShowClock"),
        flag(LINES, "Use24h", true, "24-часовой формат", "21:05 вместо 9:05 PM"),
    ]);
    let mut news = vec![
        group("ВЕРСИЯ"),
        row(Kind::Note, INFO, NAME.as_str(), "Написан на Rust"),
        press(Press::Update),
        flag(BOLT, "AutoUpdateCheck", true, "Сообщать о новых версиях", "Проверка раз в полчаса"),
        press(Press::Releases),
        group("ISLE 0.4 — ПЕРЕЕЗД НА RUST"),
        row(Kind::Stats, "", "", ""),
    ];
    news.extend(notes());
    vec![
        section(
            "Общее",
            "Запуск и поведение острова",
            SLIDERS,
            vec![
                group("ПОКАЗ ОСТРОВА"),
                flag(CURSOR, "ExpandOnHover", true, "Открывать у края", "Курсор к самому верху над чёлкой"),
                flag(
                    MONITOR,
                    "HideInFullscreen",
                    true,
                    "Прятать в полноэкранных",
                    "Игры и видео — курсор вверх, и он выглянет",
                ),
                flag(
                    NOTCH,
                    "NotchMode",
                    false,
                    "Режим выреза",
                    "Чёрная полоса вверху экрана — окна начинаются под чёлкой",
                ),
                flag(EYE, "ShowInCaptures", false, "Виден на снимках и записи", "Обычно остров на них не попадает"),
                group("ЗАПУСК"),
                row(Kind::Autostart, BOLT, "Запуск с Windows", "Isle появится сразу после входа в систему"),
                group("ПОГОДА"),
                row(Kind::Text("City", "Например, Шымкент"), MAP_PIN, "Город", "Напиши и нажми Enter"),
            ],
        ),
        section("Игры", "Где показывать нагрузку ПК", GAMEPAD, games(0)),
        section(
            "Внешний вид",
            "Размер, прозрачность и плавность",
            CONTRAST,
            vec![
                row(Kind::Preview, "", "", ""),
                group("ЦВЕТ"),
                seg(
                    MOON,
                    "Theme",
                    "dark",
                    &[("dark", "Чёрная"), ("sunset", "Закат")],
                    "Тема панели",
                    "«Закат» — неон и пальмы за стеклом",
                ),
                row(Kind::Accent, SPARK, "Акцент", ""),
                flag(DISC, "CoverTint", true, "Цвет обложки на острове", "Под музыку низ чёлки чуть подкрашивается"),
                flag(WAVE, "EdgeDance", true, "Живой край", "Нижний край чёлки пляшет под музыку"),
                group("РАЗМЕР И ПРОЗРАЧНОСТЬ"),
                row(Kind::Slide("Scale", 70, 200), RESIZE, "Размер", "На 4K — крупнее"),
                row(Kind::Slide("IslandOpacity", 50, 100), DROP, "Непрозрачность", "Меньше — виден стол"),
                group("ЗАЩИТА ЭКРАНА"),
                flag(MOON, "OledMode", false, "Режим OLED", "Чёлка прячется и выезжает к курсору у края"),
                Row {
                    kind: Kind::Seg {
                        key: "OledRevealSeconds",
                        def: "10",
                        opts: &[("5", "5 с"), ("10", "10 с"), ("30", "30 с"), ("60", "Минута")],
                        num: true,
                    },
                    ..row(Kind::Note, CLOCK, "Прятать через", "Когда ничего не происходит")
                }
                .under("OledMode"),
                group("ПЛАВНОСТЬ"),
                Row {
                    kind: Kind::Seg {
                        key: "MaxFps",
                        def: "60",
                        opts: &[("30", "30"), ("60", "60"), ("120", "120"), ("0", "Как монитор")],
                        num: true,
                    },
                    ..row(Kind::Note, GAUGE, "Кадров в секунду", "Движение чёлки и Клоди")
                },
            ],
        ),
        section(
            "Персонаж",
            "Кто живёт в чёлке",
            FACE,
            vec![
                row(Kind::Buddy, "", "", ""),
                group("ПЕРСОНАЖ"),
                seg(
                    FACE,
                    "Character",
                    "pixel",
                    &[("pixel", "Клоди"), ("eyes", "Глаза"), ("none", "Никого")],
                    "Кто в чёлке",
                    "Танцует под музыку, спит ночью",
                ),
                row(Kind::Outfits, SHIRT, "Наряд Клоди", ""),
            ],
        ),
        section(
            "Праздники",
            "Снег и гирлянда на острове",
            SNOW,
            vec![
                group("НОВЫЙ ГОД"),
                seg(
                    SNOW,
                    "WinterSnow",
                    "auto",
                    &[("auto", "По датам"), ("on", "Всегда"), ("off", "Никогда")],
                    "Когда украшать",
                    "Снег идёт и когда он за окном",
                ),
                text(CLOCK, "SnowFrom", "С какого числа", "День и месяц", "15.12"),
                text(CLOCK, "SnowTo", "По какое", "День и месяц", "15.01"),
                group("СНЕГ"),
                flag(SNOW, "SnowEnabled", true, "Снег из-под чёлки", "Тает, не долетая до низа"),
                Row {
                    kind: Kind::Seg {
                        key: "SnowAmount",
                        def: "100",
                        opts: &[("100", "Обычно"), ("200", "Густо"), ("300", "Метель")],
                        num: true,
                    },
                    ..row(Kind::Note, LAYERS, "Сколько снега", "Сильный снег за окном — ещё гуще")
                }
                .under("SnowEnabled"),
                group("ГИРЛЯНДА"),
                seg(
                    BULB,
                    "GarlandMode",
                    "blink",
                    &[("off", "Нет"), ("blink", "Мигает"), ("wave", "Волна"), ("music", "Под музыку")],
                    "Огоньки по краю",
                    "Без музыки просто мигают",
                ),
            ],
        ),
        section("Чёлка", "Вкладки и свёрнутый вид", NOTCH, tabs),
        section(
            "Музыка",
            "Плеер и текст песен",
            WAVE,
            vec![
                group("ПЛЕЕР"),
                flag(WAVE, "MediaEnabled", true, "Музыка в свёрнутой", "Обложка и полоски, пока играет"),
                seg(
                    NOTCH,
                    "MusicPill",
                    "title",
                    &[("bars", "Обычная"), ("title", "С названием"), ("mini", "Мини"), ("lyrics", "С текстом")],
                    "Вид чёлки",
                    "Когда играет музыка",
                )
                .under("MediaEnabled"),
                seg(
                    LAYERS,
                    "HomePlayer",
                    "glow",
                    &[("glow", "Свечение"), ("mirror", "Зеркало"), ("fill", "Заливка"), ("compact", "Компакт")],
                    "Плеер на Главной",
                    "Свечение — живой фон",
                ),
                group("ТЕКСТ ПЕСНИ"),
                flag(TEXT, "LyricsEnabled", true, "Текст песни", "Строки в такт музыке"),
                flag(LAYERS, "LyricsOnHome", true, "На Главной", "Справа от обложки").under("LyricsEnabled"),
                text(
                    KEY,
                    "SpicyKeyProtected",
                    "Ключ Spicy Lyrics",
                    "Запасной источник, можно без него",
                    "Вставь ключ",
                )
                .under("LyricsEnabled"),
                group("SPOTIFY · ПО ЖЕЛАНИЮ"),
                text(KEY, "SpotifyClientId", "Client ID", "Из своего приложения Spotify", "Вставь Client ID"),
                press(Press::SpotifyUri),
                press(Press::Spotify),
            ],
        ),
        section(
            "Уведомления",
            "Что всплывает в чёлке",
            BELL,
            vec![
                group("СИСТЕМНЫЕ СОБЫТИЯ"),
                flag(KEYBOARD, "LayoutToasts", true, "Смена раскладки", "Короткая подсказка RU / EN"),
                flag(CAPS, "CapsToasts", true, "Caps Lock", "Включился или выключился"),
                flag(SOUND, "VolumeToasts", true, "Громкость", "Полоска при смене громкости"),
                flag(BATTERY, "BatteryToasts", true, "Зарядка и низкий заряд", "Подключили зарядку, ноутбук садится"),
                flag(
                    crate::controls::MOUSE,
                    "DeviceBatteryToasts",
                    true,
                    "Мышь и наушники садятся",
                    "Bluetooth и Logitech G HUB: на 20, 10 и 5 %",
                ),
                flag(MIC, "MicToasts", true, "Кто слушает микрофон", "Программа взяла микрофон — покажем какая"),
                flag(SHIELD, "VpnStatus", true, "VPN и страна", "При подключении VPN и смене страны"),
                group("КАЛЕНДАРЬ"),
                flag(
                    crate::calendar::CAL,
                    "CalendarReminders",
                    true,
                    "Напоминать о событиях",
                    "Заранее и в момент начала",
                ),
                flag(SOUND, "CalendarSound", true, "Звук в начале события", "Короткий сигнал «Календаря»").under("CalendarReminders"),
                group("УВЕДОМЛЕНИЯ ПРИЛОЖЕНИЙ"),
                flag(
                    BELL,
                    "NotificationToasts",
                    true,
                    "Уведомления приложений",
                    "Мессенджеры, почта и другие программы",
                ),
                flag(NOTCH, "NotificationsOnlyInIsland", false, "Только в острове", "Без баннеров Windows").under("NotificationToasts"),
                flag(
                    BELL,
                    "ClaudeCode",
                    false,
                    "Отвечать Claude Code из острова",
                    "Вопросы и разрешения — кнопками в чёлке",
                ),
                flag(MOON, "DoNotDisturb", false, "Не беспокоить", "Не показывать уведомления, пока включено"),
                press(Press::NotifyAccess),
            ],
        ),
        section(
            "Буфер обмена",
            "История скопированного",
            CLIPBOARD,
            vec![
                group("ИСТОРИЯ"),
                flag(CLIPBOARD, "ClipboardHistory", true, "История", "Всё, что копируешь, — под рукой"),
                flag(IMAGE, "ClipboardImages", true, "Сохранять картинки", "Пароли не сохраняются никогда").under("ClipboardHistory"),
            ],
        ),
        section(
            "Снимки и запись",
            "Снимки и запись экрана",
            RECORD,
            vec![
                group("СНИМКИ"),
                flag(SCAN, "PrintScreenIsle", false, "PrintScreen через Isle", "Вместо «Ножниц» Windows"),
                flag(FOLDER, "SaveScreenshots", true, "Сохранять в файл", "Изображения\\Isle · иначе только в буфер"),
                flag(
                    LAYERS,
                    "ShotsByApp",
                    false,
                    "Папка каждому приложению",
                    "Изображения\\Isle\\Игра — снимки не вперемешку",
                )
                .under("SaveScreenshots"),
                row(
                    Kind::Note,
                    CLIPBOARD,
                    "Папки буфера",
                    "Правый клик по папке в «Буфере» → «Снимки из приложений»",
                ),
                group("ЗАПИСЬ"),
                flag(HEADPHONES, "RecordSystemAudio", true, "Звук компьютера", "Музыка, игры, видео"),
                flag(MIC, "RecordMic", false, "Микрофон", "Можно включить и во время записи"),
                group("OBS"),
                flag(RECORD, "ObsStatus", true, "REC в чёлке", "Пока OBS пишет или вещает"),
                text(PLUG, "ObsPort", "Порт", "В OBS: Инструменты → WebSocket", "4455"),
                text(LOCK, "ObsPasswordProtected", "Пароль", "Если он включён в OBS", "Вставь пароль"),
                text(FOLDER, "ObsRecordFolder", "Папка записей", "Пусто — как настроено в OBS", "D:\\Видео"),
                press(Press::ObsTest),
            ],
        ),
        section(
            "ИИ",
            "Сервис для чата и команд",
            CHAT,
            vec![
                group("СЕРВИС"),
                pick(Pick::Service),
                text(KEY, "AiKeyProtected", "Ключ", "Вставь и нажми Enter", "Вставь ключ"),
                group("ПОДКЛЮЧЕНИЕ"),
                text(CUBE, "AiModel", "Модель", "Имя, как у сервиса", "модель"),
                text(GLOBE, "AiBaseUrl", "Адрес", "Меняй только для своего", "https://…/v1"),
                press(Press::Test),
            ],
        ),
        section(
            "Диктовка",
            "Голос в текст и голосовые команды",
            MIC,
            vec![
                group("РЕЗУЛЬТАТ"),
                pick(Pick::Lang),
                flag(LINES, "VoicePunctuate", true, "Знаки препинания", "Расставит ИИ, слова не меняются"),
                flag(CLIPBOARD, "VoiceAutoPaste", true, "Вставлять сразу", "Туда, где курсор; в буфере тоже"),
                group("СЕРВИС"),
                pick(Pick::Voice),
                text(KEY, "VoiceKeyProtected", "Свой ключ", "Пусто — берётся из «ИИ»", "Вставь ключ"),
                text(CUBE, "VoiceModel", "Модель", "Имя, как у сервиса", "модель"),
                text(GLOBE, "VoiceBaseUrl", "Адрес", "Меняй только для своего", "https://…/v1"),
                press(Press::VoiceTest),
            ],
        ),
        section(
            "Клавиши",
            "Нажми на сочетание, чтобы сменить",
            KEYBOARD,
            vec![
                group("СОЧЕТАНИЯ"),
                hotkey(NOTCH, "Hotkey", hotkeys::HK_TOGGLE, "Ctrl+Alt+Space", "Остров", "Открыть или свернуть"),
                hotkey(
                    CLIPBOARD,
                    "HotkeyClipboard",
                    hotkeys::HK_CLIPBOARD,
                    "Ctrl+Alt+V",
                    "Буфер обмена",
                    "Открыть историю",
                ),
                shot_key(),
                record_key(),
                voice_key(),
                hotkey(
                    CHAT,
                    "HotkeyVoiceCommand",
                    hotkeys::HK_COMMAND,
                    "Ctrl+Alt+A",
                    "Голосовая команда",
                    "Зажми и скажи: «открой телеграм»",
                ),
                group("КОМАНДНАЯ СТРОКА"),
                flag(PROMPT, "CommandBarHotkey", true, "Alt+Пробел", "Приложения, файлы, калькулятор и поиск"),
                hotkey(
                    KEYBOARD,
                    "HotkeyCommand",
                    hotkeys::HK_BAR,
                    "Ctrl+Alt+K",
                    "Ещё одно сочетание",
                    "Открывает ту же строку",
                ),
            ],
        ),
        section("Обновления", "Версия и что нового", DOWN, news),
        section(
            "О программе",
            "Приветствие, данные и журнал",
            INFO,
            vec![
                group("ПРОГРАММА"),
                press(Press::Welcome),
                group("ДАННЫЕ И ЖУРНАЛ"),
                press(Press::DataDir),
                flag(LINES, "DebugLog", true, "Журнал для отладки", "Без буфера, клавиш и паролей"),
            ],
        ),
    ]
}

/// Наряды: сначала те, что были в C#-версии, потом новые: (имя в `BuddyOutfit`, подпись).
pub const OUTFITS: [(&str, &str); 32] = [
    ("auto", "По погоде"),
    ("None", "Без наряда"),
    ("Cowboy", "Ковбой"),
    ("Crown", "Корона"),
    ("Wizard", "Волшебник"),
    ("Pirate", "Пират"),
    ("Chef", "Повар"),
    ("Party", "Праздник"),
    ("Viking", "Викинг"),
    ("Detective", "Детектив"),
    ("Ninja", "Ниндзя"),
    ("Flowers", "Венок"),
    ("Graduate", "Выпускник"),
    ("Frost", "Ушанка"),
    ("Autumn", "Берет"),
    ("Storm", "Дождевик"),
    ("Heat", "Панама"),
    ("Winter", "Шапка и шарф"),
    ("Sunny", "Кепка"),
    ("Summer", "Очки"),
    ("Astronaut", "Космонавт"),
    ("Hero", "Супергерой"),
    ("Knight", "Рыцарь"),
    ("Dino", "Динозавр"),
    ("Bee", "Пчёлка"),
    ("Bunny", "Зайчик"),
    ("Mushroom", "Мухомор"),
    ("Hoodie", "Худи"),
    ("Gentleman", "Джентльмен"),
    ("Punk", "Панк"),
    ("Fire", "Пожарный"),
    ("Sailor", "Моряк"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// «Что нового» и README не отстают от кода. Разошлись больше чем на 3 % — поправь число в тексте.
    #[test]
    fn цифры_переезда_свежие() {
        // число сразу после `before`
        let near = |text: &str, before: &str, real: u32| {
            let from = text.find(before).expect(before) + before.len();
            let said = text[from..].chars().take_while(|c| c.is_ascii_digit() || c.is_whitespace());
            let said: u32 = said.filter(char::is_ascii_digit).collect::<String>().parse().unwrap();
            assert!(said.abs_diff(real) * 100 <= real * 3, "в тексте {said}, в коде {real}");
        };
        let readme = include_str!("../../../README.md");
        near(NOTES, "C# заменены на ", code::LINES);
        near(NOTES, "строк Rust в ", code::FILES);
        near(NOTES, "Автоматических проверок на каждую сборку: ", code::TESTS);
        near(readme, "55 335 строк | **", code::LINES);
        near(readme, "Каждая сборка проходит ", code::TESTS);
    }

    #[test]
    fn даты_праздников() {
        assert_eq!(day_month("15.12"), Some((15, 12)));
        assert_eq!(day_month(" 5/1 "), Some((5, 1)));
        assert!(["", "31.02", "5", "5.13", "0.1", "зима"].iter().all(|t| day_month(t).is_none()));
        let m = serde_json::json!({"SnowFromDay": 1});
        assert_eq!(snow_date(m.as_object().unwrap(), "SnowFrom"), "01.12");
        assert_eq!(snow_date(m.as_object().unwrap(), "SnowTo"), "15.01");
    }

    #[test]
    fn наряды_знакомы_клоди() {
        for (id, _) in &OUTFITS[1..] {
            assert!(crate::character::Outfit::parse(id).is_some(), "{id}");
        }
    }

    #[test]
    fn первая_строка_раздела_начинает_карточку() {
        for s in sections() {
            assert!(!s.rows.is_empty(), "{}", s.title);
            // две подписи подряд — пустая карточка
            let g: Vec<bool> = s.rows.iter().map(|r| matches!(r.kind, Kind::Group)).collect();
            assert!(g.windows(2).all(|w| !(w[0] && w[1])) && g.last() == Some(&false), "{}", s.title);
        }
    }
}
