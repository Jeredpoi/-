//! Погода: прогноз MET Norway для города из настроек (`City`, `Latitude`, `Longitude` в `settings.json`, как в C#-версии).
//! Всё общение с сетью — в отдельном потоке (WinHTTP, см. `http.rs`): интерфейс не ждёт. Поток кладёт снимок в общую ячейку
//! и будит окно сообщением. Повторы при ошибке — 15 с, 30 с, 1, 2, потом каждые 5 минут; вернулась сеть — пробуем сразу.
//! Сырой ответ хранится целиком: «сейчас» и почасовой список пересчитываются от текущего времени без нового запроса.
//! Городов до шести (`Cities`): первый — основной, его погода и в чёлке; остальные грузятся, когда их открыли.
//! Ответ MET Norway приводим к виду Open-Meteo: разбор один. Сам Open-Meteo — запасной источник, а ещё от него
//! часовой пояс города и границы температуры за весь сегодняшний день: у MET Norway их нет.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::http::Session;
use crate::journal;
use serde_json::{Map, Value, json};
use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Error, Result};

/// Как часто ходить в сеть за свежим прогнозом.
const FETCH_EVERY: Duration = Duration::from_secs(30 * 60);
/// Как часто пересчитывать «сейчас» и часы из уже скачанного ответа.
const REPARSE_EVERY: Duration = Duration::from_secs(5 * 60);
/// Сеть упала, но прогноз есть — показываем его и пробуем снова через 10 минут.
const RETRY_WITH_CACHE: Duration = Duration::from_secs(10 * 60);
const RETRY_STEPS: [u64; 5] = [15, 30, 60, 120, 300];
const TIMEOUT: Duration = Duration::from_secs(15);
/// Погода неосновного города старше этого — при показе скачиваем заново.
const CITY_FRESH: Duration = Duration::from_secs(15 * 60);
pub const MAX_CITIES: usize = 6;
/// На сколько часов вперёд график осадков.
const RAIN_HOURS: usize = 24;

/// Час почасового прогноза.
#[derive(Clone, Debug)]
pub struct Hour {
    pub label: String,
    pub temp: String,
    pub kind: &'static str,
    pub mm: f64,
}

/// День прогноза.
#[derive(Clone, Debug)]
pub struct Day {
    pub name: String,
    pub date: String,
    pub kind: &'static str,
    pub min: f64,
    pub max: f64,
    pub precip: f64,
    pub prob: i32,
}

/// Час графика осадков.
#[derive(Clone, Debug, PartialEq)]
pub struct Rain {
    pub label: String,
    pub hour: i64,
    pub mm: f64,
    pub prob: i32,
    pub snow: bool,
}

/// Явление, о котором стоит предупредить заранее.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub kind: &'static str,
    /// «Гроза около 14:00»
    pub title: String,
    /// час начала — чтобы не предупреждать об одном и том же дважды
    pub at: i64,
    /// минут до начала
    pub left: i64,
}

impl Alert {
    /// Гроза, град и гололёд — за два часа, остальное — за час.
    pub fn severe(&self) -> bool {
        matches!(self.kind, "thunder" | "hail" | "sleet")
    }

    pub fn due(&self) -> bool {
        self.left > 0 && self.left <= if self.severe() { 120 } else { 60 }
    }
}

/// Погода «сейчас» с прогнозом — всё уже посчитано для показа.
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub temp: f64,
    pub feels: f64,
    pub wind: f64,
    pub wind_deg: f64,
    pub gust: f64,  // −1 — нет данных
    pub cloud: f64, // −1 — нет данных
    pub precip: f64,
    pub pressure: f64,
    pub uv: f64, // −1 — нет данных
    /// давление растёт (1), падает (−1) или стоит
    pub trend: i32,
    /// самый большой УФ-индекс за завтра; −1 — нет данных
    pub uv_next: f64,
    /// точка росы
    pub dew: f64,
    pub humidity: i32,
    pub code: i32,
    pub is_day: bool,
    /// минуты суток в городе: сейчас, восход, закат
    pub sun: (i64, Option<i64>, Option<i64>),
    pub today_min: f64,
    pub today_max: f64,
    pub sunrise: Option<String>,
    pub sunset: Option<String>,
    /// Ближайшее явление или сводка об осадках: «Около 02:00 начнётся дождь, до 04:00».
    pub summary: String,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
    /// Осадки по часам на сутки вперёд.
    pub rain: Vec<Rain>,
    pub alert: Option<Alert>,
    /// Прогноз MET Norway, а не запасного источника.
    pub met: bool,
}

/// Город из списка `Cities`.
#[derive(Clone, PartialEq, Debug)]
pub struct City {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

/// Координаты до 4 знаков — по ним различаем города.
type Key = (i64, i64);

impl City {
    pub fn key(&self) -> Key {
        ((self.lat * 1e4).round() as i64, (self.lon * 1e4).round() as i64)
    }
}

/// Что известно о погоде одного города.
#[derive(Clone, Default)]
pub struct State {
    pub data: Option<Arc<Data>>,
    /// Загрузка не удалась, а показать нечего.
    pub error: bool,
}

/// Что сейчас знает сервис.
#[derive(Clone, Default)]
pub struct Snap {
    primary: Option<Key>,
    states: HashMap<Key, State>,
}

impl Snap {
    pub fn of(&self, c: &City) -> State {
        self.states.get(&c.key()).cloned().unwrap_or_default()
    }

    /// Погода основного города — она же в чёлке.
    pub fn primary(&self) -> Option<Arc<Data>> {
        self.states.get(&self.primary?)?.data.clone()
    }

    #[cfg(test)]
    pub fn fake(list: Vec<(&City, State)>) -> Self {
        Self {
            primary: list.first().map(|c| c.0.key()),
            states: list.into_iter().map(|(c, s)| (c.key(), s)).collect(),
        }
    }
}

pub enum Cmd {
    Refresh,
    /// Показывают этот город (`None` — основной).
    Show(Option<City>),
    Network,
}

/// Чем кончился поиск города: `Ok(None)` — такого нет, `Err` — нет связи.
pub type Found = std::result::Result<Option<City>, ()>;

pub struct Weather {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Snap>>,
    found: Arc<Mutex<Option<Found>>>,
    hwnd: isize,
    msg: u32,
}

impl Weather {
    /// Запустить поток. `msg` придёт окну `hwnd`, когда погода изменилась.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Snap::default()));
        let (s, t, h) = (shared.clone(), tx.clone(), hwnd.0 as isize);
        let _ = std::thread::Builder::new().name("weather".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = Worker::run(rx, t, s, h, msg) {
                journal::warn("weather", &format!("сервис погоды остановился: {e}"));
            }
        });
        Self {
            tx,
            shared,
            found: Default::default(),
            hwnd: hwnd.0 as isize,
            msg,
        }
    }

    /// Искать город по названию — в своём потоке; ответ заберёт `take_found`. Само название в журнал не пишем.
    pub fn find(&self, name: String) {
        let (found, hwnd, msg) = (self.found.clone(), self.hwnd, self.msg);
        std::thread::spawn(move || {
            let r = Session::new(AGENT, TIMEOUT.as_millis() as i32).and_then(|h| find_city(&h, &name));
            if let Err(e) = &r {
                journal::warn("weather", &format!("поиск города: {}", e.code()));
            }
            *found.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.map_err(|_| ()));
            post(hwnd, msg);
        });
    }

    pub fn take_found(&self) -> Option<Found> {
        self.found.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn snap(&self) -> Snap {
        self.shared.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

const AGENT: &str = concat!("Isle/", env!("CARGO_PKG_VERSION"), " (+https://github.com/Jeredpoi/-)");

fn post(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// Найти город по названию (Open-Meteo, как в C#-версии).
pub fn find_city(http: &Session, name: &str) -> Result<Option<City>> {
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?count=1&language=ru&name={}",
        crate::lyrics::enc(name)
    );
    Ok(parse_city(&http.get(&url)?))
}

fn parse_city(json: &str) -> Option<City> {
    let v: Value = serde_json::from_str(json).ok()?;
    let r = v.get("results")?.get(0)?;
    Some(City {
        name: r.get("name")?.as_str()?.to_string(),
        lat: r.get("latitude")?.as_f64()?,
        lon: r.get("longitude")?.as_f64()?,
    })
}

/// Города из настроек по порядку: первый всегда равен основному (`City`, `Latitude`, `Longitude`), без повторов — как `SyncCities`.
pub fn cities(m: &Map<String, Value>) -> Vec<City> {
    let num = |v: Option<&Value>, d: f64| v.and_then(Value::as_f64).unwrap_or(d);
    let mut out = vec![City {
        name: m.get("City").and_then(Value::as_str).unwrap_or("Москва").to_string(),
        lat: num(m.get("Latitude"), 55.7558),
        lon: num(m.get("Longitude"), 37.6173),
    }];
    for c in m.get("Cities").and_then(Value::as_array).into_iter().flatten().skip(1) {
        let Some(name) = c.get("Name").and_then(Value::as_str) else { continue };
        if out.len() < MAX_CITIES && !out.iter().any(|o| same_name(&o.name, name)) {
            out.push(City {
                name: name.to_string(),
                lat: num(c.get("Latitude"), 0.0),
                lon: num(c.get("Longitude"), 0.0),
            });
        }
    }
    out
}

pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Список городов для `settings.json` — в том же виде, что пишет C#-версия.
pub fn cities_json(list: &[City]) -> Value {
    list.iter()
        .map(|c| serde_json::json!({"Name": c.name, "Latitude": c.lat, "Longitude": c.lon}))
        .collect()
}

/// Скачанное для одного города.
#[derive(Default)]
struct Slot {
    json: Option<Value>,
    /// Когда скачан последний ответ.
    fetched: Option<Instant>,
    /// Когда идти в сеть в следующий раз (`None` — при ближайшем шаге).
    due: Option<Instant>,
    failures: usize,
}

struct Worker {
    client: Session,
    shared: Arc<Mutex<Snap>>,
    hwnd: isize,
    msg: u32,
    /// Открытый неосновной город.
    shown: Option<City>,
    slots: HashMap<Key, Slot>,
}

impl Worker {
    fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, shared: Arc<Mutex<Snap>>, hwnd: isize, msg: u32) -> Result<()> {
        let client = Session::new(AGENT, TIMEOUT.as_millis() as i32)?;
        // вернулась сеть (или ПК проснулся) — если погода в ошибке, повторяем через несколько секунд: событий обычно пачка
        let net_tx = Mutex::new(tx);
        let token = NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(move |_| {
            if let Ok(t) = net_tx.lock() {
                let _ = t.send(Cmd::Network);
            }
            Ok(())
        }))
        .ok();
        let mut w = Worker {
            client,
            shared,
            hwnd,
            msg,
            shown: None,
            slots: HashMap::new(),
        };
        let mut next = Instant::now();
        loop {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Cmd::Refresh) => {
                    // ручное обновление: свежий (моложе минуты) ответ просто пересчитываем
                    for s in w.slots.values_mut() {
                        if s.fetched.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                            s.due = None;
                        }
                    }
                    next = Instant::now();
                }
                Ok(Cmd::Show(c)) => {
                    if let Some(c) = &c {
                        let s = w.slots.entry(c.key()).or_default();
                        if s.fetched.is_none_or(|t| t.elapsed() > CITY_FRESH) {
                            s.due = None;
                        }
                    }
                    w.shown = c;
                    next = Instant::now();
                }
                Ok(Cmd::Network) => {
                    if w.slots.values().any(|s| s.failures > 0) {
                        next = next.min(Instant::now() + Duration::from_secs(4));
                    }
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if Instant::now() < next {
                continue;
            }
            next = Instant::now() + w.cycle();
        }
        if let Some(t) = token {
            let _ = NetworkInformation::RemoveNetworkStatusChanged(t);
        }
        Ok(())
    }

    /// Один шаг: скачать (если пора) и пересчитать. Возвращает паузу до следующего шага.
    fn cycle(&mut self) -> Duration {
        let set = crate::settings::load();
        let list = cities(&set.rest);
        let h24 = set.rest.get("Use24h").and_then(Value::as_bool).unwrap_or(true);
        // открытый город — первым: его ждут на экране
        self.shown = self.shown.take().filter(|c| list.contains(c));
        let mut todo: Vec<City> = self.shown.iter().cloned().collect();
        if !todo.contains(&list[0]) {
            todo.push(list[0].clone());
        }
        // города, которых больше нет в списке, забываем
        let keys: Vec<Key> = list.iter().map(City::key).collect();
        self.slots.retain(|k, _| keys.contains(k));
        if let Ok(mut s) = self.shared.lock() {
            s.primary = Some(keys[0]);
            s.states.retain(|k, _| keys.contains(k));
        }
        let mut wait = REPARSE_EVERY;
        for c in todo {
            wait = wait.min(self.update(&c, h24));
        }
        wait
    }

    fn update(&mut self, c: &City, h24: bool) -> Duration {
        let key = c.key();
        let slot = self.slots.entry(key).or_default();
        let mut wait = REPARSE_EVERY;
        if slot.due.is_none_or(|d| Instant::now() >= d) {
            // ни города, ни координат: журнал люди присылают нам, а это место, где они живут
            let (lat, lon) = (key.0 as f64 / 1e4, key.1 as f64 / 1e4);
            journal::debug("weather", "запрос");
            let mut got = fetch_met(&self.client, lat, lon);
            if let Err(e) = &got {
                journal::warn("weather", &format!("MET Norway недоступен: {}", e.code()));
                if slot.json.is_none() {
                    got = fetch(&self.client, lat, lon);
                    match &got {
                        Ok(_) => journal::info("weather", "прогноз из запасного источника Open-Meteo"),
                        Err(e) => journal::warn("weather", &format!("Open-Meteo недоступен: {}", e.code())),
                    }
                }
            }
            let now = Instant::now();
            match got {
                Ok(v) => {
                    // запасной прогноз держим недолго
                    let met = v["met"] == true;
                    slot.json = Some(v);
                    slot.fetched = Some(now);
                    slot.due = Some(now + if met { FETCH_EVERY } else { RETRY_WITH_CACHE });
                    slot.failures = 0;
                }
                // показываем уже скачанный прогноз и пробуем позже
                Err(_) if slot.json.is_some() => slot.due = Some(now + RETRY_WITH_CACHE),
                Err(_) => {
                    slot.failures += 1;
                    let pause = Duration::from_secs(RETRY_STEPS[slot.failures.min(RETRY_STEPS.len()) - 1]);
                    wait = pause;
                }
            }
        }
        let data = slot.json.as_ref().and_then(|j| parse(j, now_utc(), h24)).map(Arc::new);
        if slot.json.is_some() && data.is_none() {
            journal::warn("weather", "прогноз не разобрался");
        }
        let error = data.is_none() && (slot.failures > 0 || slot.json.is_some());
        if let Some(d) = slot.due {
            wait = wait.min(d.saturating_duration_since(Instant::now()));
        }
        if let Ok(mut s) = self.shared.lock() {
            s.states.insert(key, State { data, error });
        }
        post(self.hwnd, self.msg);
        wait
    }
}

fn now_utc() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn fetch(client: &Session, lat: f64, lon: f64) -> Result<Value> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,cloud_cover,surface_pressure,uv_index\
         &hourly=temperature_2m,relative_humidity_2m,apparent_temperature,precipitation_probability,precipitation,snowfall,weather_code,is_day,wind_speed_10m,wind_direction_10m,surface_pressure,dew_point_2m,uv_index\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,precipitation_probability_max,sunrise,sunset\
         &timezone=auto&wind_speed_unit=ms&forecast_days=7"
    );
    let text = client.get(&url)?;
    serde_json::from_str(&text).map_err(|_| Error::new(E_FAIL, "неверный JSON"))
}

/// Прогноз MET Norway, приведённый к виду ответа Open-Meteo: дальше разбор один.
fn fetch_met(client: &Session, lat: f64, lon: f64) -> Result<Value> {
    let bad = || Error::new(E_FAIL, "неверный JSON");
    let text = client.get(&format!("https://api.met.no/weatherapi/locationforecast/2.0/complete?lat={lat}&lon={lon}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    let more: Value = client
        .get(&format!(
            "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}&daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1"
        ))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    // не узнали пояс города — берём пояс компьютера
    let offset = more["utc_offset_seconds"].as_i64().map_or_else(local_offset, |s| s / 60);
    let day = day_of(now_utc().div_euclid(60) + offset);
    let sign = if offset < 0 { "-" } else { "%2B" };
    let (h, m) = (offset.abs() / 60, offset.abs() % 60);
    let sun = client
        .get(&format!(
            "https://api.met.no/weatherapi/sunrise/3.0/sun?lat={lat}&lon={lon}&date={}&offset={sign}{h:02}:{m:02}",
            iso(day * 1440).split('T').next().unwrap_or_default()
        ))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let mut out = from_met(&v, &sun, offset).ok_or_else(bad)?;
    // прогноз начинается с этого часа, а «сегодня» — это весь день
    for (k, low) in [("temperature_2m_min", true), ("temperature_2m_max", false)] {
        if let (Some(a), Some(b)) = (arr(&more["daily"][k], 0), arr(&out["daily"][k], 0)) {
            out["daily"][k][0] = json!(if low { a.min(b) } else { a.max(b) });
        }
    }
    Ok(out)
}

/// Как ощущается: температура с поправкой на влажность и ветер (формула Стедмана).
fn feels(t: f64, humidity: f64, wind: f64) -> f64 {
    let e = humidity / 100.0 * 6.105 * (17.27 * t / (237.7 + t)).exp();
    t + 0.33 * e - 0.7 * wind - 4.0
}

/// Давление на высоте города из давления на уровне моря.
fn on_ground(sea: f64, t: f64, height: f64) -> f64 {
    let k = 0.0065 * height;
    sea * (1.0 - k / (t + k + 273.15)).powf(5.257)
}

/// Точка росы по температуре и влажности.
fn dew_point(t: f64, humidity: f64) -> f64 {
    let g = (humidity.max(1.0) / 100.0).ln() + 17.62 * t / (243.12 + t);
    243.12 * g / (17.62 - g)
}

/// Сдвиг пояса компьютера от UTC, минуты.
fn local_offset() -> i64 {
    let mins = |t: SYSTEMTIME| days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 1440 + t.wHour as i64 * 60 + t.wMinute as i64;
    let (utc, local) = unsafe { (GetSystemTime(), GetLocalTime()) };
    // между двумя вопросами могла смениться минута; пояса кратны четверти часа
    ((mins(local) - mins(utc)) as f64 / 15.0).round() as i64 * 15
}

/// Код погоды WMO по названию значка MET Norway.
fn code_for(symbol: &str) -> i32 {
    let s = symbol.split('_').next().unwrap_or_default().to_lowercase();
    let has = |w: &str| s.contains(w);
    match () {
        _ if has("thunder") && has("hail") => 99,
        _ if has("thunder") => 95,
        _ if has("hail") => 96,
        _ if has("snowshowers") => 85,
        _ if has("heavysnow") => 75,
        _ if has("sleet") => 67,
        _ if has("snow") => 73,
        _ if has("showers") => 80,
        _ if has("heavyrain") => 65,
        _ if has("rain") || has("drizzle") => 61,
        _ if has("fog") => 45,
        _ if has("partlycloudy") => 2,
        _ if has("cloudy") => 3,
        _ if has("fair") => 1,
        _ if has("clearsky") => 0,
        _ => 3,
    }
}

fn from_met(v: &Value, sun: &Value, offset: i64) -> Option<Value> {
    struct Day {
        day: i64,
        min: f64,
        max: f64,
        mm: f64,
        prob: f64,
        /// (насколько далеко от 13:00, код)
        noon: (i64, i32),
    }
    let height = v["geometry"]["coordinates"][2].as_f64().unwrap_or(0.0);
    let mut cols: [Vec<Value>; 15] = Default::default();
    let mut days: Vec<Day> = Vec::new();
    for item in v["properties"]["timeseries"].as_array()? {
        let Some(at) = item["time"].as_str().and_then(parse_time).map(|t| t + offset) else {
            continue;
        };
        let data = &item["data"];
        let now = &data["instant"]["details"];
        let next = ["next_1_hours", "next_6_hours", "next_12_hours"]
            .iter()
            .map(|k| &data[*k])
            .find(|p| p.is_object());
        let next = next.unwrap_or(&Value::Null);
        let symbol = next["summary"]["symbol_code"].as_str().unwrap_or_default();
        let num = |v: &Value, k: &str, d: f64| v[k].as_f64().unwrap_or(d);
        let (det, code) = (&next["details"], code_for(symbol));
        let temp = num(now, "air_temperature", 0.0);
        let mm = num(det, "precipitation_amount", 0.0).max(0.0);
        let prob = num(det, "probability_of_precipitation", 0.0);
        let light = symbol.contains("_day") || symbol.contains("polartwilight");
        let row = [
            json!(iso(at)),
            json!(temp),
            json!(num(now, "relative_humidity", 0.0)),
            json!(num(now, "wind_speed", 0.0)),
            json!(num(now, "wind_from_direction", 0.0)),
            json!(mm),
            json!(prob),
            json!(code),
            json!(light as i32),
            json!(feels(temp, num(now, "relative_humidity", 0.0), num(now, "wind_speed", 0.0))),
            json!(now["air_pressure_at_sea_level"].as_f64().map(|p| on_ground(p, temp, height))),
            json!(now["dew_point_temperature"].as_f64()),
            json!(now["ultraviolet_index_clear_sky"].as_f64()),
            json!(now["wind_speed_of_gust"].as_f64()),
            json!(now["cloud_area_fraction"].as_f64()),
        ];
        cols.iter_mut().zip(row).for_each(|(c, x)| c.push(x));
        let (min, max) = (num(det, "air_temperature_min", temp), num(det, "air_temperature_max", temp));
        let noon = ((at.rem_euclid(1440) - 13 * 60).abs(), code);
        match days.last_mut().filter(|d| d.day == day_of(at)) {
            Some(d) => {
                d.min = d.min.min(min);
                d.max = d.max.max(max);
                d.mm += mm;
                d.prob = d.prob.max(prob);
                if noon.0 < d.noon.0 {
                    d.noon = noon;
                }
            }
            None => days.push(Day {
                day: day_of(at),
                min,
                max,
                mm,
                prob,
                noon,
            }),
        }
    }
    if days.is_empty() {
        return None;
    }
    days.truncate(7);
    // «2026-12-22T09:01+03:00» — местное время уже в строке
    let sun_at = |k: &str| match sun["properties"][k]["time"].as_str().and_then(|t| t.get(..16)) {
        Some(t) => json!([t]),
        None => json!([]),
    };
    let col = |f: &dyn Fn(&Day) -> Value| days.iter().map(f).collect::<Value>();
    let [time, temp, hum, wind, deg, mm, prob, code, light, feel, press, dew, uv, gust, cloud] = cols;
    Some(json!({
        "met": true,
        "utc_offset_seconds": offset * 60,
        "current": {},
        "hourly": {
            "time": time, "temperature_2m": temp, "relative_humidity_2m": hum, "wind_speed_10m": wind, "wind_direction_10m": deg,
            "precipitation": mm, "precipitation_probability": prob, "weather_code": code, "is_day": light,
            "apparent_temperature": feel, "surface_pressure": press, "dew_point_2m": dew, "uv_index": uv, "wind_gusts_10m": gust, "cloud_cover": cloud
        },
        "daily": {
            "time": col(&|d| json!(iso(d.day * 1440)[..10])),
            "temperature_2m_min": col(&|d| json!(d.min)),
            "temperature_2m_max": col(&|d| json!(d.max)),
            "precipitation_sum": col(&|d| json!(d.mm)),
            "precipitation_probability_max": col(&|d| json!(d.prob)),
            "weather_code": col(&|d| json!(d.noon.1)),
            "sunrise": sun_at("sunrise"),
            "sunset": sun_at("sunset")
        }
    }))
}

// ===================== разбор ответа =====================

/// Минуты от 1970-01-01 в местном времени города (часовой пояс уже учтён в строках Open-Meteo).
type Mins = i64;

/// Дни от 1970-01-01 по григорианскому календарю.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// (год, месяц, день) по номеру дня от 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + z.div_euclid(146097) * 400 + (m <= 2) as i64;
    (y, m, d)
}

/// Минуты → «2026-12-21T14:00».
fn iso(t: Mins) -> String {
    let ((y, m, d), t) = (civil(day_of(t)), t.rem_euclid(1440));
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}", t / 60, t % 60)
}

/// «2026-12-21» или «2026-12-21T14:00» → минуты.
fn parse_time(s: &str) -> Option<Mins> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let days = days_from_civil(n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, m) = if s.len() >= 16 { (n(11, 13)?, n(14, 16)?) } else { (0, 0) };
    Some(days * 1440 + h * 60 + m)
}

fn day_of(t: Mins) -> i64 {
    t.div_euclid(1440)
}

fn clock(t: Mins, h24: bool) -> String {
    let m = t.rem_euclid(1440);
    let (h, mi) = (m / 60, m % 60);
    if h24 {
        format!("{h:02}:{mi:02}")
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12}:{mi:02} {}", if h < 12 { "AM" } else { "PM" })
    }
}

fn ddmm(day: i64) -> String {
    let (_, m, d) = civil(day);
    format!("{d:02}.{m:02}")
}

const WEEKDAYS: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];

fn weekday(day: i64) -> &'static str {
    // 1970-01-01 — четверг
    WEEKDAYS[(day + 3).rem_euclid(7) as usize]
}

/// Градусы без «-0»: округляем до целого, минус — типографский.
pub fn deg(v: f64) -> String {
    let r = v.round() as i64;
    if r < 0 { format!("−{}", -r) } else { r.to_string() }
}

/// Число с одним знаком после запятой, как «0.#» в русской культуре: «4,2», «3».
pub fn num1(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    let s = if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r:.1}") };
    s.replace('.', ",")
}

/// «5 · умеренный»
pub fn uv_text(v: f64) -> String {
    format!("{} · {}", v.round(), uv_word(v))
}

pub fn uv_word(v: f64) -> &'static str {
    match v {
        v if v < 3.0 => "низкий",
        v if v < 6.0 => "умеренный",
        v if v < 8.0 => "высокий",
        v if v < 11.0 => "очень высокий",
        _ => "экстремальный",
    }
}

pub fn describe(c: i32) -> &'static str {
    match c {
        0 => "Ясно",
        1 => "Преимущественно ясно",
        2 => "Переменная облачность",
        3 => "Пасмурно",
        45 | 48 => "Туман",
        51 | 53 | 55 => "Морось",
        56 | 57 => "Ледяная морось",
        61 | 63 => "Дождь",
        65 => "Сильный дождь",
        66 | 67 => "Ледяной дождь",
        71 | 73 => "Снег",
        75 => "Сильный снег",
        77 => "Снежные зёрна",
        80..=82 => "Ливень",
        85 | 86 => "Снегопад",
        95 => "Гроза",
        96 | 99 => "Гроза с градом",
        _ => "—",
    }
}

/// Откуда дует ветер: С, СВ, В, ЮВ, Ю, ЮЗ, З, СЗ.
pub fn wind_from(d: f64) -> &'static str {
    ["С", "СВ", "В", "ЮВ", "Ю", "ЮЗ", "З", "СЗ"][((d.rem_euclid(360.0) / 45.0).round() as usize) % 8]
}

/// Вид рисованного значка: sun, moon, partly, partly-night, cloud, rain, shower, thunder, hail, snow, sleet, fog, wind, frost, heat.
pub fn kind_for(code: i32, day: bool, temp: f64, wind: f64) -> &'static str {
    match code {
        96 | 99 => "hail",
        c if c >= 95 => "thunder",
        66 | 67 => "sleet",
        71..=77 | 85 | 86 => "snow",
        80..=82 | 65 => "shower",
        51..=64 => "rain",
        45 | 48 => "fog",
        _ if wind >= 12.0 => "wind",
        c if !(0..=2).contains(&c) => "cloud",
        1 | 2 => {
            if day {
                "partly"
            } else {
                "partly-night"
            }
        }
        _ if temp >= 30.0 && day => "heat",
        _ if temp <= -15.0 => "frost",
        _ => {
            if day {
                "sun"
            } else {
                "moon"
            }
        }
    }
}

fn is_snow(c: i32) -> bool {
    matches!(c, 71 | 73 | 75 | 77 | 85 | 86)
}

fn is_wet(c: i32, precip: f64) -> bool {
    precip >= 0.1 || (51..=67).contains(&c) || (80..=86).contains(&c) || c >= 95
}

#[derive(Clone, Copy)]
struct Point {
    at: Mins,
    temp: f64,
    humidity: f64,
    wind: f64,
    wind_deg: f64,
    precip: f64,
    prob: f64,
    code: i32,
    is_day: bool,
}

/// Явление: (вид, название). Название — для строки «Гроза сегодня около 14:00».
fn hazard(code: i32, temp: f64, wind: f64) -> Option<(&'static str, String)> {
    Some(match code {
        96 | 99 => ("hail", "Гроза с градом".into()),
        95 => ("thunder", "Гроза".into()),
        67 => ("sleet", "Мокрый снег, возможен гололёд".into()),
        75 => ("snow", "Сильный снег".into()),
        73 | 85 => ("snow", "Снег".into()),
        65 => ("rain", "Сильный дождь".into()),
        80 => ("rain", "Ливень".into()),
        61 => ("rain", "Дождь".into()),
        45 => ("fog", "Туман".into()),
        _ if wind >= 12.0 => ("wind", format!("Сильный ветер {} м/с", wind.round())),
        _ if temp <= -15.0 => ("frost", format!("Сильный мороз {}°", deg(temp))),
        _ if temp >= 30.0 => ("heat", format!("Жара {}°", deg(temp))),
        _ => return None,
    })
}

/// «сегодня» / «завтра» / «24.12».
fn when(at: Mins, now: Mins) -> String {
    match day_of(at) - day_of(now) {
        0 => "сегодня".into(),
        1 => "завтра".into(),
        _ => ddmm(day_of(at)),
    }
}

/// Первое явление в ближайшие 12 часов, которого нет прямо сейчас (дождь, который уже идёт, — не новость).
fn find_alert(points: &[Point], cur: &Point, now: Mins) -> Option<(Mins, &'static str, String)> {
    let now_kind = hazard(cur.code, cur.temp, cur.wind).map(|h| h.0);
    points
        .iter()
        .filter(|p| p.at > now && p.at <= now + 12 * 60)
        .find_map(|p| hazard(p.code, p.temp, p.wind).filter(|h| Some(h.0) != now_kind).map(|h| (p.at, h.0, h.1)))
}

/// Осадки по часам на сутки вперёд.
fn rain_hours(points: &[Point], now: Mins, h24: bool) -> Vec<Rain> {
    points
        .iter()
        .filter(|p| p.at > now - 60)
        .take(RAIN_HOURS)
        .filter(|p| p.at <= now + RAIN_HOURS as i64 * 60)
        .map(|p| Rain {
            label: clock(p.at, h24),
            hour: p.at.rem_euclid(1440) / 60,
            mm: p.precip,
            prob: p.prob.round() as i32,
            snow: is_snow(p.code),
        })
        .collect()
}

/// «Около 02:00 начнётся дождь, до 04:00» / «Дождь закончится около 03:00» — из почасовых данных на сутки вперёд.
fn rain_summary(points: &[Point], now: Mins, code: i32, precip: f64, h24: bool) -> String {
    let hours: Vec<&Point> = points.iter().filter(|p| p.at >= now - 30 && p.at <= now + 24 * 60).collect();
    if hours.is_empty() {
        return String::new();
    }
    let noun = |ps: &[&Point]| {
        if ps.iter().any(|p| is_snow(p.code)) {
            "снег"
        } else if ps.iter().any(|p| p.code >= 95) {
            "гроза"
        } else {
            "дождь"
        }
    };
    if is_wet(code, precip) {
        let dry = hours.iter().position(|p| p.at > now && !is_wet(p.code, p.precip));
        let n = noun(&hours[..dry.unwrap_or(hours.len())]);
        return match dry {
            None => format!("Сейчас {n}, в ближайшие сутки не закончится"),
            Some(i) => {
                let mut c = n.chars();
                let cap: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
                format!("{cap} закончится около {}", clock(hours[i].at, h24))
            }
        };
    }
    let Some(wet) = hours.iter().position(|p| p.at > now && is_wet(p.code, p.precip)) else {
        return "Сутки без осадков".into();
    };
    let after = hours[wet + 1..].iter().position(|p| !is_wet(p.code, p.precip)).map(|i| i + wet + 1);
    let start = format!(
        "Около {} начнётся {}",
        clock(hours[wet].at, h24),
        noun(&hours[wet..after.unwrap_or(hours.len())])
    );
    match after {
        None => format!("{start}, надолго"),
        Some(i) => format!("{start}, до {}", clock(hours[i].at, h24)),
    }
}

fn arr(v: &Value, i: usize) -> Option<f64> {
    v.get(i).and_then(Value::as_f64)
}

/// Разобрать ответ Open-Meteo от текущего момента `utc` (секунды). Нет почасовых данных — `None`.
fn parse(root: &Value, utc: i64, h24: bool) -> Option<Data> {
    let cur = &root["current"];
    let hourly = &root["hourly"];
    let daily = &root["daily"];
    let offset = root["utc_offset_seconds"].as_i64().unwrap_or(0);
    let now: Mins = (utc + offset).div_euclid(60);
    let today = day_of(now);

    let h = |k: &str, i: usize, d: f64| arr(&hourly[k], i).unwrap_or(d);
    let times = hourly["time"].as_array()?;
    let mut points = Vec::with_capacity(times.len());
    for (i, t) in times.iter().enumerate() {
        let Some(at) = t.as_str().and_then(parse_time) else { continue };
        let hour = at.rem_euclid(1440) / 60;
        points.push(Point {
            at,
            temp: h("temperature_2m", i, 0.0),
            humidity: h("relative_humidity_2m", i, 0.0),
            wind: h("wind_speed_10m", i, 0.0),
            wind_deg: h("wind_direction_10m", i, 0.0),
            precip: h("precipitation", i, 0.0),
            prob: h("precipitation_probability", i, 0.0),
            code: h("weather_code", i, 0.0) as i32,
            is_day: h("is_day", i, if (6..20).contains(&hour) { 1.0 } else { 0.0 }) > 0.0,
        });
    }
    let nearest = *points.iter().min_by_key(|p| (p.at - now).abs())?;
    // чего нет в «сейчас», берём из ближайшего часа
    let near = times.iter().position(|t| t.as_str().and_then(parse_time) == Some(nearest.at)).unwrap_or(0);
    let c = |k: &str, d: f64| cur[k].as_f64().or_else(|| arr(&hourly[k], near)).unwrap_or(d);
    let code = c("weather_code", nearest.code as f64) as i32;
    let precip = c("precipitation", nearest.precip);
    let mut w = Data {
        temp: c("temperature_2m", nearest.temp),
        feels: c("apparent_temperature", nearest.temp),
        humidity: c("relative_humidity_2m", nearest.humidity).round() as i32,
        code,
        wind: c("wind_speed_10m", nearest.wind),
        wind_deg: c("wind_direction_10m", nearest.wind_deg),
        gust: c("wind_gusts_10m", -1.0),
        precip,
        pressure: c("surface_pressure", 0.0),
        uv: c("uv_index", -1.0),
        cloud: c("cloud_cover", -1.0),
        uv_next: times
            .iter()
            .enumerate()
            .filter(|(_, t)| t.as_str().and_then(parse_time).is_some_and(|t| day_of(t) == today + 1))
            .filter_map(|(i, _)| arr(&hourly["uv_index"], i))
            .fold(-1.0, f64::max),
        trend: match (arr(&hourly["surface_pressure"], near), arr(&hourly["surface_pressure"], near + 3)) {
            (Some(a), Some(b)) if b - a >= 1.0 => 1,
            (Some(a), Some(b)) if a - b >= 1.0 => -1,
            _ => 0,
        },
        dew: c(
            "dew_point_2m",
            dew_point(c("temperature_2m", nearest.temp), c("relative_humidity_2m", nearest.humidity)),
        ),
        sun: (now.rem_euclid(1440), None, None),
        is_day: c("is_day", if nearest.is_day { 1.0 } else { 0.0 }) > 0.0,
        ..Default::default()
    };

    let mut next_snow = None;
    for p in points.iter().filter(|p| p.at >= now - 60) {
        if next_snow.is_none() && p.at > now && is_snow(p.code) {
            next_snow = Some(p.at);
        }
        if w.hours.len() < 8 {
            w.hours.push(Hour {
                label: if w.hours.is_empty() { "Сейчас".into() } else { clock(p.at, h24) },
                temp: format!("{}°", deg(p.temp)),
                kind: kind_for(p.code, p.is_day, p.temp, p.wind),
                mm: p.precip,
            });
        }
    }
    let alert = find_alert(&points, &nearest, now);
    w.alert = alert.as_ref().map(|(at, kind, title)| Alert {
        kind,
        title: format!("{title} около {}", clock(*at, h24)),
        at: at.div_euclid(60),
        left: at - now,
    });
    let alert = alert.map(|(at, _, title)| format!("{title} {} около {}", when(at, now), clock(at, h24)));
    w.rain = rain_hours(&points, now, h24);
    w.met = root["met"] == true;
    let rain = rain_summary(&points, now, code, precip, h24);
    // ближайшее явление важнее сводки об осадках; нет ни того, ни другого — про снег
    w.summary = match (alert, rain.is_empty()) {
        (Some(a), _) => a,
        (None, false) => rain,
        (None, true) => match next_snow {
            Some(at) => format!("Снег ожидается {} около {}", when(at, now), clock(at, h24)),
            None => "Снег в прогнозе не ожидается".into(),
        },
    };

    // ближайшая ночь: насколько похолодает
    let night = |p: &&Point| p.at > now && p.at <= now + 24 * 60 && p.at.rem_euclid(1440) < 7 * 60;
    let low = points.iter().filter(night).map(|p| p.temp).fold(f64::INFINITY, f64::min);
    if low.is_finite() {
        w.summary += &format!(", ночью до {}°", deg(low));
    }

    let d = |k: &str, i: usize| arr(&daily[k], i).unwrap_or(0.0);
    if let Some(dt) = daily["time"].as_array() {
        for (i, t) in dt.iter().enumerate() {
            let Some(day) = t.as_str().and_then(parse_time).map(day_of) else { continue };
            let (min, max) = (d("temperature_2m_min", i), d("temperature_2m_max", i));
            w.days.push(Day {
                name: if day == today { "Сегодня".into() } else { weekday(day).into() },
                date: ddmm(day),
                kind: kind_for(d("weather_code", i) as i32, true, (min + max) / 2.0, nearest.wind),
                min,
                max,
                precip: d("precipitation_sum", i),
                prob: d("precipitation_probability_max", i).round() as i32,
            });
            if day == today {
                w.today_min = min;
                w.today_max = max;
                // у MET Norway солнце только на сегодня
                let sun = |k: &str| daily[k].get(if w.met { 0 } else { i }).and_then(Value::as_str).and_then(parse_time);
                let (up, down) = (sun("sunrise"), sun("sunset"));
                (w.sun.1, w.sun.2) = (up.map(|t| t.rem_euclid(1440)), down.map(|t| t.rem_euclid(1440)));
                w.sunrise = up.map(|t| clock(t, h24));
                w.sunset = down.map(|t| clock(t, h24));
            }
        }
    }
    Some(w)
}

/// Выдуманная погода для снимков: код, температура и осадки по часам.
#[cfg(test)]
pub fn sample(code: i32, day: bool, temp: f64, wind: f64, rain: &[f64]) -> State {
    let d0 = days_from_civil(2026, 12, 22);
    let start = d0 * 1440 + if day { 10 * 60 } else { 21 * 60 };
    let n = 48;
    let mm = |i: usize| rain.get(i).copied().unwrap_or(0.0);
    let wet = if temp < 1.0 { 73 } else { 61 };
    let list = |f: &dyn Fn(usize) -> Value, n: usize| (0..n).map(f).collect::<Value>();
    let j = json!({
        "utc_offset_seconds": 0,
        "current": {"temperature_2m": temp, "apparent_temperature": temp - 3.0, "weather_code": code, "is_day": day as i32,
            "wind_speed_10m": wind, "wind_direction_10m": 225, "wind_gusts_10m": wind * 1.8, "cloud_cover": 74,
            "surface_pressure": 1001.4, "relative_humidity_2m": 81, "precipitation": mm(0), "uv_index": 1.2},
        "hourly": {
            "time": list(&|i| json!(iso(start + i as i64 * 60)), n),
            "temperature_2m": list(&|i| json!(temp + (i as f64 / 4.0).sin() * 3.0), n),
            "wind_speed_10m": list(&|_| json!(wind), n),
            "surface_pressure": list(&|i| json!(1001.4 - i as f64 * 0.5), n),
            "uv_index": list(&|i| json!(if (8..15).contains(&(i % 24)) { 0.8 } else { 0.0 }), n),
            "precipitation": list(&|i| json!(mm(i)), n),
            "precipitation_probability": list(&|i| json!(if mm(i) > 0.0 { 55.0 + mm(i) * 12.0 } else if rain.is_empty() { 0.0 } else { 12.0 }), n),
            "weather_code": list(&|i| json!(if i == 0 { code } else if mm(i) > 0.0 { wet } else { code.min(3) }), n)
        },
        "daily": {
            "time": list(&|i| json!(iso((d0 + i as i64) * 1440)[..10]), 7),
            "temperature_2m_min": list(&|i| json!(temp - 4.0 - (i as f64 * 1.3).sin() * 3.0), 7),
            "temperature_2m_max": list(&|i| json!(temp + 3.0 + (i as f64 * 1.7).cos() * 3.0), 7),
            "precipitation_sum": list(&|i| json!([rain.iter().sum(), 0.0, 1.4, 0.0, 6.2, 0.3, 0.0][i]), 7),
            "precipitation_probability_max": list(&|i| json!([if rain.is_empty() { 0 } else { 80 }, 5, 45, 0, 90, 20, 0][i]), 7),
            "weather_code": list(&|i| json!([code, 2, wet, 0, wet, 3, 1][i]), 7),
            "sunrise": list(&|i| json!(iso((d0 + i as i64) * 1440 + 8 * 60 + 58)), 7),
            "sunset": list(&|i| json!(iso((d0 + i as i64) * 1440 + 15 * 60 + 58)), 7)
        }
    });
    State {
        data: parse(&j, start * 60 + 300, true).map(|mut d| {
            d.met = true;
            Arc::new(d)
        }),
        error: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn даты() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        let d = days_from_civil(2026, 12, 21);
        assert_eq!(civil(d), (2026, 12, 21));
        assert_eq!(civil(days_from_civil(2028, 2, 29)), (2028, 2, 29));
        assert_eq!(iso(d * 1440 + 14 * 60 + 5), "2026-12-21T14:05");
        assert_eq!(weekday(d), "Пн");
        assert_eq!(parse_time("2026-12-21T14:05"), Some(d * 1440 + 14 * 60 + 5));
        assert_eq!(clock(d * 1440 + 14 * 60 + 5, true), "14:05");
        assert_eq!(clock(d * 1440 + 5, false), "12:05 AM");
    }

    #[test]
    fn числа() {
        assert_eq!(deg(-0.4), "0");
        assert_eq!(deg(-3.6), "−4");
        assert_eq!(num1(4.25), "4,3");
        assert_eq!(num1(3.0), "3");
        assert_eq!(wind_from(225.0), "ЮЗ");
        assert_eq!(wind_from(359.0), "С");
    }

    #[test]
    fn разбор() {
        let j = serde_json::json!({
            "utc_offset_seconds": 0,
            "current": {"temperature_2m": -2.4, "weather_code": 0, "is_day": 1, "precipitation": 0.0},
            "hourly": {
                "time": ["2026-12-21T10:00", "2026-12-21T11:00", "2026-12-21T12:00"],
                "temperature_2m": [-3.0, -2.0, -1.0],
                "weather_code": [0, 61, 61],
                "precipitation": [0.0, 0.5, 0.0]
            },
            "daily": {"time": ["2026-12-21"], "temperature_2m_min": [-5.0], "temperature_2m_max": [0.0],
                      "sunrise": ["2026-12-21T09:00"], "sunset": ["2026-12-21T16:00"], "weather_code": [61]}
        });
        let utc = (days_from_civil(2026, 12, 21) * 1440 + 10 * 60) * 60;
        let w = parse(&j, utc, true).unwrap();
        assert_eq!(w.hours[0].label, "Сейчас");
        assert_eq!(w.hours.len(), 3);
        assert_eq!(w.days[0].name, "Сегодня");
        assert_eq!(w.sunrise.as_deref(), Some("09:00"));
        assert_eq!(w.summary, "Дождь сегодня около 11:00");
        let a = w.alert.unwrap();
        assert_eq!((a.kind, a.title.as_str(), a.left), ("rain", "Дождь около 11:00", 60));
        assert!(a.due() && !a.severe());
        assert_eq!(w.rain.iter().map(|r| r.mm).collect::<Vec<_>>(), [0.0, 0.5, 0.0]);
        assert_eq!(kind_for(0, true, 10.0, 0.0), "sun");
        assert_eq!(kind_for(3, false, 10.0, 0.0), "cloud");
    }

    #[test]
    fn города_из_настроек() {
        let m = json!({"City": "Казань", "Latitude": 55.79, "Longitude": 49.12, "Cities": [
            {"Name": "Старый", "Latitude": 1.0, "Longitude": 2.0},
            {"Name": "КАЗАНЬ", "Latitude": 3.0, "Longitude": 4.0},
            {"Name": "Сочи", "Latitude": 43.6, "Longitude": 39.73}]});
        let list = cities(m.as_object().unwrap());
        assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Казань", "Сочи"]);
        assert_eq!(cities_json(&list)[1], m["Cities"][2]);
        assert_eq!(cities(&Map::new())[0].name, "Москва");
        let found = r#"{"results":[{"name":"Шымкент","latitude":42.3,"longitude":69.6}]}"#;
        assert!(parse_city(found).is_some_and(|c| c.name == "Шымкент" && c.lat == 42.3));
        assert!(parse_city("{}").is_none());
    }

    #[test]
    fn запасной_источник() {
        let step = |time: &str, temp: f64, symbol: &str, mm: f64| {
            json!({"time": time, "data": {
                "instant": {"details": {"air_temperature": temp, "wind_speed": 3.0, "relative_humidity": 80.0}},
                "next_1_hours": {"summary": {"symbol_code": symbol}, "details": {"precipitation_amount": mm}}}})
        };
        let v = json!({"properties": {"timeseries": [
            step("2026-12-21T07:00:00Z", -4.0, "cloudy", 0.0),
            step("2026-12-21T08:00:00Z", -3.0, "heavysnow", 1.5),
            step("2026-12-21T10:00:00Z", -1.0, "clearsky_day", 0.0),
            step("2026-12-21T21:30:00Z", -7.0, "clearsky_night", 0.0)]}});
        let sun = json!({"properties": {"sunrise": {"time": "2026-12-21T08:58+03:00"}, "sunset": {"time": null}}});
        let j = from_met(&v, &sun, 180).unwrap();
        let utc = (days_from_civil(2026, 12, 21) * 1440 + 7 * 60) * 60;
        let w = parse(&j, utc, true).unwrap();
        assert!(w.met && w.temp == -4.0 && w.code == 3 && w.cloud < 0.0);
        assert_eq!(w.summary, "Сильный снег сегодня около 11:00, ночью до −7°");
        assert_eq!((w.today_min, w.today_max, w.days.len()), (-4.0, -1.0, 2));
        assert_eq!((w.days[0].kind, w.days[0].precip, w.days[1].min), ("sun", 1.5, -7.0));
        assert_eq!((w.sunrise.as_deref(), w.sunset), (Some("08:58"), None));
        assert!(w.rain[1].snow);
        assert!(from_met(&json!({}), &Value::Null, 0).is_none());
        assert_eq!(w.sun, (10 * 60, Some(8 * 60 + 58), None));
        // при −4°, ветре 3 м/с холоднее; на высоте 150 м давление ниже, чем у моря
        assert!((-10.0..-7.0).contains(&w.feels));
        assert!((on_ground(1013.0, 0.0, 150.0) - 994.0).abs() < 1.5);
        assert!((dew_point(0.0, 88.0) + 1.7).abs() < 0.3);
    }
}
