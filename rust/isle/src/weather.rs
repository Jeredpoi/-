//! Погода: прогноз Open-Meteo для города из настроек (`City`, `Latitude`, `Longitude` в `settings.json`, как в C#-версии).
//! Всё общение с сетью — в отдельном потоке (WinRT `HttpClient`): интерфейс не ждёт. Поток кладёт снимок в общую ячейку
//! и будит окно сообщением. Повторы при ошибке — 15 с, 30 с, 1, 2, потом каждые 5 минут; вернулась сеть — пробуем сразу.
//! Сырой ответ хранится целиком: «сейчас» и почасовой список пересчитываются от текущего времени без нового запроса.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::journal;
use serde_json::Value;
use windows::Foundation::{AsyncStatus, Uri};
use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Web::Http::HttpClient;
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Error, HSTRING, Result};

/// Как часто ходить в сеть за свежим прогнозом.
const FETCH_EVERY: Duration = Duration::from_secs(30 * 60);
/// Как часто пересчитывать «сейчас» и часы из уже скачанного ответа.
const REPARSE_EVERY: Duration = Duration::from_secs(5 * 60);
/// Сеть упала, но прогноз есть — показываем его и пробуем снова через 10 минут.
const RETRY_WITH_CACHE: Duration = Duration::from_secs(10 * 60);
const RETRY_STEPS: [u64; 5] = [15, 30, 60, 120, 300];
const TIMEOUT: Duration = Duration::from_secs(15);

/// Час почасового прогноза.
#[derive(Clone, Debug)]
pub struct Hour {
    pub label: String,
    pub temp: String,
    pub kind: &'static str,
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
    pub humidity: i32,
    pub code: i32,
    pub is_day: bool,
    pub today_min: f64,
    pub today_max: f64,
    pub sunrise: Option<String>,
    pub sunset: Option<String>,
    /// Ближайшее явление или сводка об осадках: «Около 02:00 начнётся дождь, до 04:00».
    pub summary: String,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
}

/// Что сейчас знает сервис.
#[derive(Clone, Default)]
pub struct Snap {
    pub city: String,
    pub data: Option<Arc<Data>>,
    /// Загрузка не удалась, а показать нечего.
    pub error: bool,
}

pub enum Cmd {
    Refresh,
    Network,
}

pub struct Weather {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Snap>>,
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
        Self { tx, shared }
    }

    pub fn snap(&self) -> Snap {
        self.shared.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

/// Город из настроек C#-версии: основной (`City`, `Latitude`, `Longitude`) и формат часов (`Use24h`).
#[derive(Clone, PartialEq)]
struct Place {
    city: String,
    lat: f64,
    lon: f64,
    h24: bool,
}

fn place() -> Place {
    let s = crate::settings::load();
    let num = |k: &str, d: f64| s.rest.get(k).and_then(Value::as_f64).unwrap_or(d);
    Place {
        city: s.rest.get("City").and_then(Value::as_str).unwrap_or("Москва").to_string(),
        lat: (num("Latitude", 55.7558) * 1e4).round() / 1e4,
        lon: (num("Longitude", 37.6173) * 1e4).round() / 1e4,
        h24: s.rest.get("Use24h").and_then(Value::as_bool).unwrap_or(true),
    }
}

struct Worker {
    client: HttpClient,
    shared: Arc<Mutex<Snap>>,
    hwnd: isize,
    msg: u32,
    place: Option<Place>,
    json: Option<Value>,
    /// Когда скачан последний ответ.
    fetched: Option<Instant>,
    /// Когда идти в сеть в следующий раз (`None` — при ближайшем шаге).
    due: Option<Instant>,
    failures: usize,
}

impl Worker {
    fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, shared: Arc<Mutex<Snap>>, hwnd: isize, msg: u32) -> Result<()> {
        let client = HttpClient::new()?;
        client.DefaultRequestHeaders()?.UserAgent()?.TryParseAdd(&HSTRING::from(concat!(
            "Isle/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/Jeredpoi/-)"
        )))?;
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
            place: None,
            json: None,
            fetched: None,
            due: None,
            failures: 0,
        };
        let mut next = Instant::now();
        loop {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Cmd::Refresh) => {
                    // ручное обновление: свежий (моложе минуты) ответ просто пересчитываем
                    if w.fetched.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                        w.due = None;
                    }
                    next = Instant::now();
                }
                Ok(Cmd::Network) => {
                    if w.failures > 0 {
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
        let p = place();
        if self.place.as_ref().is_none_or(|old| old.lat != p.lat || old.lon != p.lon) {
            // сменили город — старый прогноз больше не годится
            self.json = None;
            self.fetched = None;
            self.due = None;
            self.failures = 0;
        }
        self.place = Some(p.clone());
        if self.json.is_none() && self.failures == 0 {
            // первая загрузка: сразу показать город и «Загружаю погоду…»
            self.publish(Snap {
                city: p.city.clone(),
                data: None,
                error: false,
            });
        }
        let mut wait = REPARSE_EVERY;
        if self.due.is_none_or(|d| Instant::now() >= d) {
            // название города в журнал не пишем (это пользовательский текст), только координаты
            journal::debug("weather", &format!("запрос ({:.3},{:.3})", p.lat, p.lon));
            match fetch(&self.client, p.lat, p.lon) {
                Ok(v) => {
                    self.json = Some(v);
                    self.fetched = Some(Instant::now());
                    self.due = Some(Instant::now() + FETCH_EVERY);
                    self.failures = 0;
                }
                Err(e) => {
                    journal::warn("weather", &format!("Open-Meteo недоступен: {}", e.code()));
                    if self.json.is_some() {
                        // показываем уже скачанный прогноз и пробуем позже
                        self.due = Some(Instant::now() + RETRY_WITH_CACHE);
                    } else {
                        self.failures += 1;
                        wait = Duration::from_secs(RETRY_STEPS[self.failures.min(RETRY_STEPS.len()) - 1]);
                    }
                }
            }
        }
        let data = self.json.as_ref().and_then(|j| parse(j, now_utc(), p.h24)).map(Arc::new);
        if self.json.is_some() && data.is_none() {
            journal::warn("weather", "ответ Open-Meteo не разобрался");
        }
        let error = data.is_none() && self.failures > 0;
        self.publish(Snap { city: p.city, data, error });
        match self.due {
            Some(d) => wait.min(d.saturating_duration_since(Instant::now())),
            None => wait,
        }
    }

    /// Положить снимок и разбудить окно.
    fn publish(&self, snap: Snap) {
        if let Ok(mut s) = self.shared.lock() {
            *s = snap;
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, WPARAM(0), LPARAM(0));
        }
    }
}

fn now_utc() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn fetch(client: &HttpClient, lat: f64, lon: f64) -> Result<Value> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,cloud_cover,surface_pressure,uv_index\
         &hourly=temperature_2m,relative_humidity_2m,apparent_temperature,precipitation_probability,precipitation,snowfall,weather_code,is_day,wind_speed_10m,wind_direction_10m\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,precipitation_probability_max,sunrise,sunset\
         &timezone=auto&wind_speed_unit=ms&forecast_days=7"
    );
    let text = get(client, &url)?;
    serde_json::from_str(&text).map_err(|_| Error::new(E_FAIL, "неверный JSON"))
}

/// GET со сроком: у WinRT `HttpClient` нет своего тайм-аута, поэтому ждём сами и отменяем.
fn get(client: &HttpClient, url: &str) -> Result<String> {
    let op = client.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?;
    wait(|| op.Status(), || op.Cancel())?;
    let resp = op.GetResults()?;
    if !resp.IsSuccessStatusCode()? {
        return Err(Error::new(E_FAIL, format!("HTTP {}", resp.StatusCode()?.0)));
    }
    let read = resp.Content()?.ReadAsStringAsync()?;
    wait(|| read.Status(), || read.Cancel())?;
    Ok(read.GetResults()?.to_string_lossy())
}

fn wait(status: impl Fn() -> Result<AsyncStatus>, cancel: impl Fn() -> Result<()>) -> Result<()> {
    let start = Instant::now();
    while status()? == AsyncStatus::Started {
        if start.elapsed() > TIMEOUT {
            let _ = cancel();
            return Err(Error::new(E_FAIL, "тайм-аут"));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok(())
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

/// (месяц, день) по номеру дня от 1970-01-01.
fn civil_md(days: i64) -> (i64, i64) {
    let z = days + 719468;
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (m, d)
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
    let (m, d) = civil_md(day);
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
fn find_alert(points: &[Point], cur: &Point, now: Mins, h24: bool) -> Option<String> {
    let now_kind = hazard(cur.code, cur.temp, cur.wind).map(|h| h.0);
    points
        .iter()
        .filter(|p| p.at > now && p.at <= now + 12 * 60)
        .find_map(|p| hazard(p.code, p.temp, p.wind).filter(|h| Some(h.0) != now_kind).map(|h| (p.at, h.1)))
        .map(|(at, title)| format!("{title} {} около {}", when(at, now), clock(at, h24)))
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
        return "Осадков в ближайшие 24 часа не ожидается".into();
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
            code: h("weather_code", i, 0.0) as i32,
            is_day: h("is_day", i, if (6..20).contains(&hour) { 1.0 } else { 0.0 }) > 0.0,
        });
    }
    let nearest = *points.iter().min_by_key(|p| (p.at - now).abs())?;

    let c = |k: &str, d: f64| cur[k].as_f64().unwrap_or(d);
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
        cloud: c("cloud_cover", -1.0),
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
            });
        }
    }
    let alert = find_alert(&points, &nearest, now, h24);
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
                let sun = |k: &str| daily[k].get(i).and_then(Value::as_str).and_then(parse_time).map(|t| clock(t, h24));
                w.sunrise = sun("sunrise");
                w.sunset = sun("sunset");
            }
        }
    }
    Some(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn даты() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        let d = days_from_civil(2026, 12, 21);
        assert_eq!(civil_md(d), (12, 21));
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
        assert_eq!(kind_for(0, true, 10.0, 0.0), "sun");
        assert_eq!(kind_for(3, false, 10.0, 0.0), "cloud");
    }
}
