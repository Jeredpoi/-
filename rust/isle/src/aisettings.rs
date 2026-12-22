//! Разделы «ИИ» и «Диктовка» окна настроек: сервисы, их подсказки, проверка ключа и список моделей.

use std::sync::Mutex;

use serde_json::{Map, Value, json};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::settings::{self, Settings};
use crate::{ai, voice};

/// Окну настроек: фоновая проверка или список моделей готовы.
pub const WM_READY: u32 = WM_APP + 1;

pub struct Service {
    pub id: &'static str,
    pub title: &'static str,
    pub base: &'static str,
    pub model: &'static str,
    pub keys: &'static str,
    pub note: &'static str,
}

const fn service(id: &'static str, title: &'static str, base: &'static str, model: &'static str, keys: &'static str, note: &'static str) -> Service {
    Service {
        id,
        title,
        base,
        model,
        keys,
        note,
    }
}

pub const SERVICES: [Service; 7] = [
    service(
        "groq",
        "Groq · бесплатно",
        "https://api.groq.com/openai/v1",
        "llama-3.3-70b-versatile",
        "https://console.groq.com/keys",
        "Быстро, без карты. Ключ годится и диктовке",
    ),
    service(
        "gemini",
        "Google Gemini · бесплатно",
        "https://generativelanguage.googleapis.com/v1beta/openai",
        "gemini-2.5-flash",
        "https://aistudio.google.com/apikey",
        "Бесплатный лимит, хорошо понимает русский",
    ),
    service(
        "openrouter",
        "OpenRouter · бесплатно",
        "https://openrouter.ai/api/v1",
        "meta-llama/llama-3.3-70b-instruct:free",
        "https://openrouter.ai/keys",
        "Сотни моделей через один ключ, бесплатные — с «:free»",
    ),
    service(
        "polza",
        "Polza.ai",
        "https://polza.ai/api/v1",
        "openai/gpt-4o-mini",
        "https://polza.ai",
        "Сотни моделей, оплата в рублях, без VPN",
    ),
    service(
        "openai",
        "OpenAI",
        "https://api.openai.com/v1",
        "gpt-4o-mini",
        "https://platform.openai.com/api-keys",
        "Платно, по факту использования",
    ),
    service(
        "anthropic",
        "Claude",
        "https://api.anthropic.com/v1",
        "claude-haiku-5-5",
        "https://console.anthropic.com/settings/keys",
        "Модели Claude. Платно, по факту использования",
    ),
    service(
        "ollama",
        "Ollama (на этом ПК)",
        "http://localhost:11434/v1",
        "llama3.2",
        "https://ollama.com/download",
        "Работает прямо на компьютере, ключ не нужен",
    ),
];

/// Распознавание речи: (id, название, адрес, модель).
const VOICES: [(&str, &str, &str, &str); 4] = [
    ("groq", "Groq · бесплатно", "https://api.groq.com/openai/v1", "whisper-large-v3"),
    ("polza", "Polza.ai", "https://polza.ai/api/v1", "openai/whisper-1"),
    ("openai", "OpenAI", "https://api.openai.com/v1", "whisper-1"),
    ("custom", "Свой", "", ""),
];

const LANGS: [(&str, &str); 3] = [("", "Определять самому"), ("ru", "Русский"), ("en", "English")];

/// Список на выбор.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    Service,
    Voice,
    Lang,
}

fn get<'a>(m: &'a Map<String, Value>, key: &str, or: &'a str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or(or)
}

fn current(m: &Map<String, Value>) -> Option<&'static Service> {
    let id = get(m, "AiPreset", "groq");
    SERVICES.iter().find(|s| s.id == id)
}

impl Pick {
    /// (значение, подпись)
    pub fn options(self) -> Vec<(&'static str, &'static str)> {
        match self {
            Pick::Service => SERVICES.iter().map(|s| (s.id, s.title)).collect(),
            Pick::Voice => VOICES.iter().map(|v| (v.0, v.1)).collect(),
            Pick::Lang => LANGS.to_vec(),
        }
    }

    fn key(self) -> (&'static str, &'static str) {
        match self {
            Pick::Service => ("AiPreset", "groq"),
            Pick::Voice => ("VoicePreset", "groq"),
            Pick::Lang => ("VoiceLanguage", ""),
        }
    }

    pub fn value(self, m: &Map<String, Value>) -> &str {
        let (k, or) = self.key();
        get(m, k, or)
    }

    pub fn label(self, m: &Map<String, Value>) -> &'static str {
        let v = self.value(m);
        self.options().iter().find(|o| o.0 == v).map_or("Свой", |o| o.1)
    }

    pub fn title(self) -> &'static str {
        if self == Pick::Lang { "Язык речи" } else { "Сервис" }
    }

    pub fn hint(self, m: &Map<String, Value>) -> &'static str {
        match self {
            Pick::Service => current(m).map_or("Любой сервис, совместимый с OpenAI", |s| s.note),
            Pick::Voice => "Распознавание Whisper",
            Pick::Lang => "Точнее, если говоришь всегда на одном",
        }
    }

    /// Выбор меняет и связанные поля: у каждого сервиса свой адрес и модель.
    pub fn set(self, m: &mut Map<String, Value>, v: &str) {
        m.insert(self.key().0.into(), json!(v));
        let (base, model, keys) = match self {
            Pick::Service => match SERVICES.iter().find(|s| s.id == v) {
                Some(s) => (s.base, s.model, ["AiBaseUrl", "AiModel"]),
                None => return,
            },
            Pick::Voice => match VOICES.iter().find(|x| x.0 == v && !x.2.is_empty()) {
                Some(x) => (x.2, x.3, ["VoiceBaseUrl", "VoiceModel"]),
                None => return,
            },
            Pick::Lang => return,
        };
        m.insert(keys[0].into(), json!(base));
        m.insert(keys[1].into(), json!(model));
    }
}

/// Что действует, пока поле в настройках пустое.
pub fn default_of(key: &str) -> &'static str {
    match key {
        "AiModel" => SERVICES[0].model,
        "VoiceModel" => VOICES[0].3,
        "ObsPort" => "4455",
        "City" => "Москва",
        "AiBaseUrl" | "VoiceBaseUrl" => SERVICES[0].base,
        _ => "",
    }
}

/// Кнопка в строке.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Press {
    GetKey,
    DropKey,
    Models,
    Test,
    VoiceDropKey,
    VoiceModels,
    VoiceTest,
    ObsTest,
    /// найти город из поля
    City,
    /// страница Windows «Доступ к уведомлениям»
    NotifyAccess,
    Releases,
    /// проверить обновления, а нашлось — установить
    Update,
    /// приветствие ещё раз
    Welcome,
    DataDir,
    /// игры: выбрать файл, выбрать из запущенных, поискать снова
    GameFile,
    GameRunning,
    GameScan,
    /// свой ключ Spicy Lyrics: где взять и убрать
    SpicyKey,
    SpicyDropKey,
    /// Spotify: привязать или отвязать, страница разработчика, адрес возврата
    Spotify,
    SpotifyApp,
    SpotifyUri,
    /// перезапустить Steam с доступом к загрузкам
    Steam,
}

impl Press {
    pub fn label(self) -> &'static str {
        match self {
            Press::GetKey | Press::SpicyKey => "Получить",
            Press::Spotify if crate::spotify::linking() => "Отменить",
            Press::Spotify if crate::spotify::linked() => "Отвязать",
            Press::Spotify => "Привязать",
            Press::SpotifyUri => "Скопировать",
            Press::City => "Найти",
            Press::GameFile | Press::GameRunning => "Выбрать",
            Press::GameScan => "Искать",
            Press::Steam => "Подключить",
            Press::Welcome => "Показать",
            Press::Update if crate::update::loading() => "Скачиваю",
            Press::Update if crate::update::found() => "Обновить",
            Press::Update => "Проверить",
            Press::NotifyAccess | Press::Releases | Press::DataDir | Press::SpotifyApp => "Открыть",
            Press::DropKey | Press::VoiceDropKey | Press::SpicyDropKey => "Удалить",
            Press::Models | Press::VoiceModels => "Список",
            Press::Test | Press::VoiceTest | Press::ObsTest => "Проверить",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Press::NotifyAccess => "Доступ к уведомлениям",
            Press::Releases => "Все версии",
            Press::Update => "Обновление",
            Press::Welcome => "Приветствие",
            Press::DataDir => "Папка данных",
            Press::Test | Press::VoiceTest => "Проверка",
            Press::ObsTest => "Связь с OBS",
            Press::GameFile => "Добавить файл",
            Press::GameRunning => "Добавить из запущенных",
            Press::GameScan => "Поискать снова",
            Press::Steam => "Подключить Steam",
            Press::Spotify => "Вход в Spotify",
            Press::SpotifyUri => "Адрес для Spotify",
            // эти кнопки стоят рядом с полем, своей строки у них нет
            _ => "",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Press::Test => "Короткий вопрос выбранной модели",
            Press::VoiceTest => "Отправит секунду тишины",
            Press::ObsTest => "Сервер WebSocket включается в самом OBS",
            Press::NotifyAccess => "Без него Windows не отдаёт уведомления",
            Press::GameFile => "Программа .exe, которой нет в списке",
            Press::GameRunning => "Запусти игру и выбери её здесь",
            Press::Steam => "Один раз закроет и откроет Steam",
            Press::Spotify => "Откроется вход в браузере",
            Press::SpotifyUri => "Вставь в Redirect URIs приложения",
            Press::GameScan => "Steam, Epic, GOG, Ubisoft, Riot, EA, Xbox…",
            Press::Welcome => "Рассказ о переезде ещё раз",
            Press::Releases => "Изменения и установщики на GitHub",
            Press::Update if crate::update::found() => "Скачаю, поставлю и перезапущусь сам. Данные останутся",
            Press::Update => "Данные и настройки останутся на месте",
            Press::DataDir => "Настройки, заметки, история и журнал",
            _ => "",
        }
    }

    /// Кнопка рядом с полем ввода.
    pub fn beside(key: &str, m: &Map<String, Value>) -> Option<Press> {
        let has = |k| !get(m, k, "").is_empty();
        Some(match key {
            "AiKeyProtected" if has(key) => Press::DropKey,
            "AiKeyProtected" => Press::GetKey,
            "VoiceKeyProtected" if has(key) => Press::VoiceDropKey,
            "SpicyKeyProtected" if has(key) => Press::SpicyDropKey,
            "SpicyKeyProtected" => Press::SpicyKey,
            "SpotifyClientId" => Press::SpotifyApp,
            "AiModel" => Press::Models,
            "VoiceModel" => Press::VoiceModels,
            "City" => Press::City,
            _ => return None,
        })
    }

    pub fn site(m: &Map<String, Value>) -> &'static str {
        current(m).map_or("https://console.groq.com/keys", |s| s.keys)
    }
}

/// Готовое из фона.
pub enum Ready {
    Said(Press, String),
    Models(Press, Vec<String>),
    City(crate::weather::City),
}

static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());

pub fn take() -> Vec<Ready> {
    std::mem::take(&mut *READY.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Проверка или список моделей — в фоне; о готовности узнаёт окно.
pub fn run(p: Press, hwnd: HWND) {
    let hwnd = hwnd.0 as isize;
    std::thread::spawn(move || {
        let s = settings::load();
        let r = work(p, &s);
        READY.lock().unwrap_or_else(|e| e.into_inner()).push(r);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_READY, WPARAM(0), LPARAM(0));
        }
    });
}

/// Найти город по названию. Само название в журнал не пишем.
pub fn find_city(name: String, hwnd: HWND) {
    let hwnd = hwnd.0 as isize;
    std::thread::spawn(move || {
        let http = crate::http::Session::new(concat!("Isle/", env!("CARGO_PKG_VERSION")), 12_000);
        let r = match http.and_then(|h| crate::weather::find_city(&h, &name)) {
            Ok(Some(c)) => Ready::City(c),
            Ok(None) => Ready::Said(Press::City, "Город не найден".into()),
            Err(e) => {
                crate::journal::warn("settings", &format!("поиск города: {}", e.code()));
                Ready::Said(Press::City, "Нет связи с сервисом погоды".into())
            }
        };
        READY.lock().unwrap_or_else(|e| e.into_inner()).push(r);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_READY, WPARAM(0), LPARAM(0));
        }
    });
}

fn work(p: Press, s: &Settings) -> Ready {
    let said = |r: std::result::Result<String, String>| Ready::Said(p, r.unwrap_or_else(|e| format!("Ошибка: {e}")));
    match p {
        Press::Test => said(ai::test(s)),
        Press::Update => said(crate::update::check_said()),
        Press::Steam => said(crate::steamlive::connect()),
        Press::Spotify => said(crate::spotify::link(ai::text(s, "SpotifyClientId", "").trim())),
        Press::VoiceTest => said(voice::test(s)),
        Press::ObsTest => said(crate::obs::test(s)),
        _ => {
            let list = if p == Press::Models { ai::models(s) } else { ai::voice_models(s) };
            match list {
                Ok(l) if l.is_empty() => said(Err("подходящих моделей в списке нет".into())),
                Ok(l) => Ready::Models(p, l),
                Err(e) => said(Err(e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn сервис_меняет_адрес_и_модель() {
        let mut m = Map::new();
        assert_eq!(Pick::Service.label(&m), "Groq · бесплатно");
        Pick::Service.set(&mut m, "openai");
        assert_eq!(get(&m, "AiBaseUrl", ""), "https://api.openai.com/v1");
        assert_eq!(get(&m, "AiModel", ""), "gpt-4o-mini");
        // «Свой» адрес не трогает
        Pick::Voice.set(&mut m, "groq");
        Pick::Voice.set(&mut m, "custom");
        assert_eq!(get(&m, "VoiceModel", ""), "whisper-large-v3");
        assert_eq!(Pick::Voice.label(&m), "Свой");
    }
}
