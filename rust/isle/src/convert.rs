//! «5 км в милях», «100$ в рублях»: перевод единиц и валют для строки Alt+Пробел.
//! Курсы — раз в полдня одним общим запросом: что человек набрал, наружу не уходит.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};

use crate::{http, journal, storage};
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SINTLSYMBOL};
use windows::core::PCWSTR;

const FILE: &str = "rates.json";
const URL: &str = "https://open.er-api.com/v6/latest/USD";
const FRESH: Duration = Duration::from_secs(12 * 3600);

/// Ответ: «100 $» → «8 043,5 ₽».
#[derive(Debug, PartialEq)]
pub struct Answer {
    pub from: String,
    pub to: String,
    /// число без единицы и пробелов — в буфер
    pub copy: String,
    pub money: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Length,
    Mass,
    Volume,
    Area,
    Speed,
    Time,
    Data,
    Power,
    Energy,
    Pressure,
    Heat,
}
use Kind::*;

/// Единица: род, знак, сколько в ней основных и её имена. Имя с «*» — основа слова, к ней подходит любое окончание.
struct Unit(Kind, &'static str, f64, &'static str);

const UNITS: &[Unit] = &[
    Unit(Length, "мм", 0.001, "мм mm миллиметр*"),
    Unit(Length, "см", 0.01, "см cm сантиметр*"),
    Unit(Length, "дм", 0.1, "дм дециметр*"),
    Unit(Length, "м", 1.0, "м m метр*"),
    Unit(Length, "км", 1000.0, "км km километр*"),
    Unit(Length, "дюйм.", 0.0254, "in inch inches \" дюйм*"),
    Unit(Length, "фут.", 0.3048, "ft foot feet фут*"),
    Unit(Length, "ярд.", 0.9144, "yd yard yards ярд*"),
    Unit(Length, "мор. миль", 1852.0, "nmi морск*мил*"),
    Unit(Length, "миль", 1609.344, "mi mile miles мил*"),
    Unit(Mass, "мг", 1e-6, "мг mg миллиграмм*"),
    Unit(Mass, "г", 0.001, "г гр g грамм*"),
    Unit(Mass, "кг", 1.0, "кг kg кило килограмм*"),
    Unit(Mass, "ц", 100.0, "ц центнер*"),
    Unit(Mass, "т", 1000.0, "т t тонн*"),
    Unit(Mass, "фунт.", 0.453_592_37, "lb lbs pound pounds фунт*"),
    Unit(Mass, "унц.", 0.028_349_523_125, "oz унци*"),
    Unit(Mass, "карат", 0.0002, "ct карат*"),
    Unit(Mass, "пуд.", 16.380_496_4, "пуд*"),
    Unit(Volume, "мл", 0.001, "мл ml миллилитр*"),
    Unit(Volume, "л", 1.0, "л l литр*"),
    Unit(Volume, "м³", 1000.0, "м3 м³ m3 куб*метр*"),
    Unit(Volume, "см³", 0.001, "см3 см³ cm3 куб*сантиметр*"),
    Unit(Volume, "галлон.", 3.785_411_784, "gal галлон*"),
    Unit(Volume, "пинт.", 0.473_176_473, "пинт*"),
    Unit(Volume, "стакан.", 0.25, "стакан*"),
    Unit(Volume, "ст. л.", 0.015, "столов*лож*"),
    Unit(Volume, "ч. л.", 0.005, "чайн*лож*"),
    Unit(Area, "см²", 1e-4, "см2 см² cm2 квадратн*сантиметр*"),
    Unit(Area, "м²", 1.0, "м2 м² m2 квм квадратн*метр*"),
    Unit(Area, "км²", 1e6, "км2 км² km2 квкм квадратн*километр*"),
    Unit(Area, "сот.", 100.0, "сотк* соток"),
    Unit(Area, "га", 1e4, "га ha гектар*"),
    Unit(Area, "акр.", 4_046.856_422_4, "акр* acre acres"),
    Unit(Area, "фут²", 0.092_903_04, "ft2 sqft квадратн*фут*"),
    Unit(Speed, "км/ч", 1.0 / 3.6, "км/ч кмч km/h kmh километр*/ч"),
    Unit(Speed, "м/с", 1.0, "м/с m/s метр*/с"),
    Unit(Speed, "миль/ч", 0.44704, "mph миль/ч мил*/ч"),
    Unit(Speed, "узл.", 1852.0 / 3600.0, "kn узел узл*"),
    Unit(Time, "мс", 0.001, "мс ms миллисекунд*"),
    Unit(Time, "с", 1.0, "сек s sec секунд*"),
    Unit(Time, "мин", 60.0, "мин min минут*"),
    Unit(Time, "ч", 3600.0, "ч h час*"),
    Unit(Time, "дн.", 86400.0, "дн день дня дней дни днях сут сутк* суток"),
    Unit(Time, "нед.", 604_800.0, "нед недел*"),
    Unit(Time, "мес.", 2_629_746.0, "мес месяц*"),
    Unit(Time, "лет", 31_556_952.0, "год год* лет"),
    Unit(Data, "бит", 0.125, "бит бит* bit"),
    Unit(Data, "Б", 1.0, "б байт байт* b"),
    Unit(Data, "КБ", 1024.0, "кб kb килобайт*"),
    Unit(Data, "МБ", 1_048_576.0, "мб mb мегабайт*"),
    Unit(Data, "ГБ", 1_073_741_824.0, "гб gb гигабайт* гиг*"),
    Unit(Data, "ТБ", 1_099_511_627_776.0, "тб tb терабайт*"),
    Unit(Data, "Мбит", 131_072.0, "мбит mbit мегабит*"),
    Unit(Data, "Гбит", 134_217_728.0, "гбит gbit гигабит*"),
    Unit(Power, "Вт", 1.0, "вт w ватт*"),
    Unit(Power, "кВт", 1000.0, "квт kw киловатт*"),
    Unit(Power, "л. с.", 735.498_75, "лс hp лошадин*сил*"),
    Unit(Energy, "Дж", 1.0, "дж j джоул*"),
    Unit(Energy, "кДж", 1000.0, "кдж kj килоджоул*"),
    Unit(Energy, "кал", 4.1868, "кал cal калори*"),
    Unit(Energy, "ккал", 4186.8, "ккал kcal килокалори*"),
    Unit(Energy, "кВт·ч", 3.6e6, "квтч квт/ч kwh"),
    Unit(Pressure, "Па", 1.0, "па pa паскал*"),
    Unit(Pressure, "гПа", 100.0, "гпа hpa гектопаскал*"),
    Unit(Pressure, "кПа", 1000.0, "кпа kpa килопаскал*"),
    Unit(Pressure, "бар", 1e5, "бар бар* bar"),
    Unit(Pressure, "атм", 101_325.0, "атм atm атмосфер*"),
    Unit(Pressure, "мм рт. ст.", 133.322_387_415, "ммртст mmhg"),
    Unit(Pressure, "psi", 6_894.757_293_168, "psi"),
    // у градусов не множитель, а своя формула
    Unit(Heat, "°C", 0.0, "°c °с c с цельси* градус* градус*цельси*"),
    Unit(Heat, "°F", 1.0, "°f f фаренгейт* градус*фаренгейт*"),
    Unit(Heat, "K", 2.0, "кельвин*"),
];

/// Единица без «во что»: переводим в самую ожидаемую.
const USUAL: &[(&str, &str)] = &[
    ("миль", "км"),
    ("км", "миль"),
    ("дюйм.", "см"),
    ("см", "дюйм."),
    ("фут.", "м"),
    ("ярд.", "м"),
    ("мор. миль", "км"),
    ("фунт.", "кг"),
    ("кг", "фунт."),
    ("унц.", "г"),
    ("пуд.", "кг"),
    ("галлон.", "л"),
    ("пинт.", "л"),
    ("акр.", "га"),
    ("га", "сот."),
    ("миль/ч", "км/ч"),
    ("км/ч", "м/с"),
    ("м/с", "км/ч"),
    ("узл.", "км/ч"),
    ("л. с.", "кВт"),
    ("кВт", "л. с."),
    ("ккал", "кДж"),
    ("°F", "°C"),
    ("K", "°C"),
];

/// Валюты, которые называют словами или знаком; остальные — трёхбуквенным кодом.
const MONEY: &[(&str, &str, &str)] = &[
    ("USD", "$", "$ usd доллар* бакс*"),
    ("EUR", "€", "€ eur евро"),
    ("RUB", "₽", "₽ rub р руб рубл*"),
    ("KZT", "₸", "₸ kzt тг тенге"),
    ("UAH", "₴", "₴ uah грн гривн* гривен"),
    ("BYN", "Br", "byn"),
    ("GBP", "£", "£ gbp фунт* фунт*стерлинг*"),
    ("CNY", "CN¥", "cny юан*"),
    ("JPY", "¥", "¥ jpy иен* йен*"),
    ("TRY", "₺", "₺ try лир*"),
    ("GEL", "₾", "₾ gel лари"),
    ("AMD", "֏", "amd драм*"),
    ("UZS", "сум", "uzs сум*"),
    ("KGS", "сом", "kgs сом*"),
    ("PLN", "zł", "pln злот*"),
    ("CZK", "Kč", "czk крон*"),
    ("CHF", "₣", "chf франк*"),
    ("KRW", "₩", "₩ krw вон*"),
    ("INR", "₹", "₹ inr рупи*"),
    ("THB", "฿", "฿ thb бат*"),
    ("AED", "AED", "aed дирхам*"),
    ("ILS", "₪", "₪ ils шекел*"),
    ("VND", "₫", "₫ vnd донг*"),
];

const ENDINGS: &str =
    " а я и ы у ю е о ь ов ев ей ой ый ые ая ое ую ого ых ым ыми ой ом ем ам ям ах ях ами ями ии ия ий ию иях иям иями ок ка ки ку ке кам ках ";

#[derive(Clone, PartialEq, Debug)]
enum Side {
    Unit(usize),
    Money(String),
}

/// Слово подходит под имя с основами: «квадратн*метр*» ~ «квадратныхметрах».
fn fits(name: &str, w: &str) -> bool {
    let Some((stem, rest)) = name.split_once('*') else { return name == w };
    let Some(tail) = w.strip_prefix(stem) else { return false };
    (0..=tail.len().min(8))
        .filter(|&i| tail.is_char_boundary(i))
        .any(|i| (i == 0 || ENDINGS.contains(&format!(" {} ", &tail[..i]))) && fits(rest, &tail[i..]))
}

/// Всё, чем может быть это слово: «фунт» — и вес, и деньги.
fn sides(words: &[String]) -> Vec<Side> {
    let w: String = words.concat().trim_end_matches('.').replace('.', "");
    if w.is_empty() {
        return Vec::new();
    }
    let any = |names: &str| names.split(' ').any(|n| fits(n, &w));
    let mut out: Vec<Side> = UNITS.iter().enumerate().filter(|(_, u)| any(u.3)).map(|(i, _)| Side::Unit(i)).collect();
    out.extend(MONEY.iter().filter(|m| any(m.2)).map(|m| Side::Money(m.0.into())));
    if out.is_empty() && w.len() == 3 && w.bytes().all(|b| b.is_ascii_lowercase()) {
        let code = w.to_uppercase();
        if rates().is_some_and(|r| r.1.contains_key(&code)) {
            out.push(Side::Money(code));
        }
    }
    out
}

/// Разобранный запрос: сколько, из чего и во что.
fn parse(q: &str) -> Option<(f64, Side, Side)> {
    let low = q
        .to_lowercase()
        .replace('ё', "е")
        .replace(" в час", "/ч")
        .replace(" в секунду", "/с")
        .replace('−', "-");
    let mut s = low.trim();
    for p in ["сколько будет ", "сколько ", "переведи ", "перевести ", "convert "] {
        s = s.strip_prefix(p).unwrap_or(s).trim_start();
    }
    // знак денег бывает и перед числом: «$100»
    let first = s.chars().next()?;
    let sign = MONEY.iter().any(|m| m.2.starts_with(first)) && !first.is_alphanumeric();
    if sign {
        s = s[first.len_utf8()..].trim_start();
    }
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\u{a0}') || (i == 0 && c == '-')))
        .map_or(s.len(), |c| c.0);
    let mut n = number(&s[..end])?;
    let mut rest = s[end..].trim_start();
    for (w, k) in [("тыс", 1e3), ("млн", 1e6), ("млрд", 1e9), ("к", 1e3), ("k", 1e3)] {
        let Some(tail) = rest.strip_prefix(w) else { continue };
        let tail = tail.strip_prefix('.').unwrap_or(tail);
        // «100к» и «5 тыс рублей», но не «5 км»
        if !tail.starts_with(|c: char| c.is_alphanumeric()) && (w.len() > 2 || sign || !s[..end].ends_with(' ') && !tail.trim().is_empty()) {
            (n, rest) = (n * k, tail.trim_start());
            break;
        }
    }
    let mut words: Vec<String> = Vec::new();
    if sign {
        words.push(first.to_string());
    }
    for w in rest.split_whitespace() {
        // «100$в» и «$» слитно со словом
        for part in w.split_inclusive(['$', '€', '₽', '₸', '₴', '£', '=', '→']) {
            words.push(part.into());
        }
    }
    if words.is_empty() || words.len() > 8 {
        return None;
    }
    let link = |w: &String| ["в", "во", "to", "in", "into", "на", "=", "→", "это"].contains(&w.as_str());
    for i in 1..words.len() {
        let from = sides(&words[..i]);
        if from.is_empty() {
            continue;
        }
        for skip in [i + usize::from(link(&words[i])), i] {
            for to in sides(&words[skip..]) {
                let same = |f: &&Side| match (f, &to) {
                    (Side::Unit(a), Side::Unit(b)) => UNITS[*a].0 == UNITS[*b].0,
                    (Side::Money(_), Side::Money(_)) => true,
                    _ => false,
                };
                if let Some(f) = from.iter().find(same)
                    && *f != to
                {
                    return Some((n, f.clone(), to));
                }
            }
        }
    }
    // «во что» не сказали: или ещё не дописали
    let bare = words.iter().position(link).filter(|&i| i > 0 && i + 1 >= words.len()).unwrap_or(words.len());
    let from = sides(&words[..bare]).into_iter().next()?;
    let to = match &from {
        Side::Unit(i) => {
            let to = USUAL.iter().find(|u| u.0 == UNITS[*i].1)?.1;
            Side::Unit(UNITS.iter().position(|u| u.1 == to)?)
        }
        Side::Money(c) => {
            let own = own_money();
            Side::Money(if *c == own {
                if own == "USD" { "EUR".into() } else { "USD".into() }
            } else {
                own
            })
        }
    };
    Some((n, from, to))
}

/// «1 500,5», «1,500.50», «0.5».
fn number(s: &str) -> Option<f64> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let point = s.rfind(['.', ',']);
    let mixed = s.contains('.') && s.contains(',');
    let many = s.matches(['.', ',']).count() > 1;
    let clean: String = s
        .char_indices()
        .filter_map(|(i, c)| match c {
            // последний знак — дробь, прежние — разряды; одинаковых несколько — все разряды
            '.' | ',' => (Some(i) == point && (mixed || !many)).then_some('.'),
            c => Some(c),
        })
        .collect();
    clean.parse::<f64>().ok().filter(|n| n.is_finite() && n.abs() < 1e15)
}

/// Своя валюта — из настроек Windows.
fn own_money() -> String {
    let mut b = [0u16; 16];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SINTLSYMBOL, Some(&mut b)) };
    let s = String::from_utf16_lossy(&b[..(n.max(1) as usize - 1).min(3)]);
    if s.len() == 3 { s } else { "RUB".into() }
}

pub fn answer(q: &str) -> Option<Answer> {
    let (n, from, to) = parse(q)?;
    let (v, a, b, money) = match (&from, &to) {
        (Side::Unit(a), Side::Unit(b)) => {
            let (a, b) = (&UNITS[*a], &UNITS[*b]);
            let v = if a.0 == Heat {
                let c = [n, (n - 32.0) / 1.8, n - 273.15][a.2 as usize];
                [c, c * 1.8 + 32.0, c + 273.15][b.2 as usize]
            } else {
                n * a.2 / b.2
            };
            (v, a.1, b.1, false)
        }
        (Side::Money(a), Side::Money(b)) => {
            let r = rates()?.1;
            (n / r.get(a)? * r.get(b)?, sign(a), sign(b), true)
        }
        _ => return None,
    };
    // деньги — до копеек, остальное — до четырёх значащих цифр
    let digits = match v.abs() {
        x if money && x >= 1.0 => 2,
        x if x >= 1000.0 => 1,
        x if x >= 100.0 => 2,
        x if x >= 1.0 || x == 0.0 => 3,
        x => (3 - x.log10().floor() as i32).clamp(3, 12) as usize,
    };
    let copy = plain(v, digits);
    Some(Answer {
        from: format!("{}\u{a0}{}", spaced(&plain(n, 6)), worded(a, &plain(n, 6))),
        to: format!("{}\u{a0}{}", spaced(&copy), worded(b, &copy)),
        copy,
        money,
    })
}

/// Единицы, которые пишем словом, склоняются: «1 миля», «3,107 мили», «5 миль».
fn worded<'a>(unit: &'a str, n: &str) -> &'a str {
    let [one, few, many] = match unit {
        "миль" => ["миля", "мили", "миль"],
        "мор. миль" => ["мор. миля", "мор. мили", "мор. миль"],
        "миль/ч" => ["миля/ч", "мили/ч", "миль/ч"],
        "карат" => ["карат", "карата", "карат"],
        "лет" => ["год", "года", "лет"],
        _ => return unit,
    };
    // у дробей — как у «двух»
    n.trim_start_matches('-').parse().map_or(few, |n| crate::texttools::plural(n, one, few, many))
}

fn sign(code: &str) -> &str {
    MONEY.iter().find(|m| m.0 == code).map_or(code, |m| m.1)
}

fn plain(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.replace('.', ",") }
}

/// «8043,5» → «8 043,5».
fn spaced(s: &str) -> String {
    let (int, frac) = s.split_once(',').map_or((s, None), |(a, b)| (a, Some(b)));
    let (minus, int) = int.strip_prefix('-').map_or(("", int), |i| ("−", i));
    let mut out = String::from(minus);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push(',');
        out.push_str(f);
    }
    out
}

// ---------- курсы ----------

type Rates = (Option<SystemTime>, HashMap<String, f64>);
static RATES: Mutex<Option<Rates>> = Mutex::new(None);

/// Курсы к доллару: из памяти или с диска.
fn rates() -> Option<Rates> {
    let mut r = RATES.lock().unwrap_or_else(|e| e.into_inner());
    if r.is_none() && !cfg!(test) {
        let m: HashMap<String, f64> = storage::load(FILE);
        *r = (!m.is_empty()).then(|| (storage::mtime(FILE), m));
    }
    r.clone()
}

/// Спросили про деньги, а курсов нет или они старые — скачать и позвать `done`.
pub fn prepare(q: &str, done: impl FnOnce() + Send + 'static) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    static TRIED: Mutex<Option<Instant>> = Mutex::new(None);
    if !matches!(parse(q), Some((_, Side::Money(_), _))) {
        return;
    }
    let old = |t: Option<SystemTime>| t.and_then(|t| t.elapsed().ok()).is_none_or(|a| a > FRESH);
    if !rates().is_none_or(|r| old(r.0)) {
        return;
    }
    let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
    if tried.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) || BUSY.swap(true, Relaxed) {
        return;
    }
    *tried = Some(Instant::now());
    std::thread::spawn(move || {
        let got = http::Session::new("Isle", 6000).and_then(|s| s.get(URL)).ok().and_then(|b| read(&b));
        journal::debug(
            "convert",
            if got.is_some() {
                "курсы валют обновлены"
            } else {
                "курсы валют не пришли"
            },
        );
        if let Some(m) = got {
            storage::save(FILE, &m);
            *RATES.lock().unwrap_or_else(|e| e.into_inner()) = Some((Some(SystemTime::now()), m));
            done();
        }
        BUSY.store(false, Relaxed);
    });
}

fn read(body: &str) -> Option<HashMap<String, f64>> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let m: HashMap<String, f64> = v["rates"]
        .as_object()?
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_f64().filter(|v| *v > 0.0)?)))
        .collect();
    m.contains_key("USD").then_some(m)
}

/// Выдуманные курсы: в тестах сети нет.
#[cfg(test)]
pub fn sample() {
    let body = r#"{"rates":{"USD":1,"RUB":80,"EUR":0.8,"KZT":500,"GBP":0.75,"MXN":20,"BAD":0}}"#;
    *RATES.lock().unwrap() = Some((Some(SystemTime::now()), read(body).unwrap()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(q: &str) -> String {
        answer(q).map_or("—".into(), |a| a.to.replace('\u{a0}', " "))
    }

    #[test]
    fn единицы() {
        for (q, a) in [
            ("5 км в милях", "3,107 мили"),
            ("5км в мили", "3,107 мили"),
            ("5 километров в милях", "3,107 мили"),
            ("сколько 10 миль в километрах", "16,093 км"),
            ("10 in to cm", "25,4 см"),
            ("6 футов в см", "182,88 см"),
            ("1 500,6 г в кг", "1,501 кг"),
            ("100 f в c", "37,778 °C"),
            ("-40 градусов цельсия в фаренгейтах", "−40 °F"),
            ("36,6 °c в °f", "97,88 °F"),
            ("90 км/ч в м/с", "25 м/с"),
            ("60 миль в час в км/ч", "96,561 км/ч"),
            ("2 часа в минутах", "120 мин"),
            ("100 квадратных метров в сотках", "1 сот."),
            ("1 гб в мб", "1 024 МБ"),
            ("150 л.с. в квт", "110,32 кВт"),
            ("3 столовые ложки в мл", "45 мл"),
            ("0,5 мм в км", "0,0000005 км"),
            // «во что» не сказали
            ("5 км", "3,107 мили"),
            ("5 км в", "3,107 мили"),
            ("1609,344 м в милях", "1 миля"),
            ("365,2425 дней в годах", "1 год"),
            ("70 кг", "154,32 фунт."),
        ] {
            assert_eq!(to(q), a, "{q}");
        }
        // это не перевод
        for q in ["5", "блокнот", "5 км в кг", "7 zip", "2+2", "", "$", "км в милях", "15%*2000", "3 к"] {
            assert_eq!(answer(q), None, "{q}");
        }
    }

    #[test]
    fn деньги() {
        sample();
        for (q, a) in [
            ("100$ в рублях", "8 000 ₽"),
            ("$100 в рублях", "8 000 ₽"),
            ("100 долларов в рублях", "8 000 ₽"),
            ("100$ в руб", "8 000 ₽"),
            ("1000 руб в тенге", "6 250 ₸"),
            ("5 тыс рублей в долларах", "62,5 $"),
            ("$2k в евро", "1 600 €"),
            ("15 евро в usd", "18,75 $"),
            ("10 фунтов в рублях", "1 066,67 ₽"),
            ("10 фунтов в кг", "4,536 кг"),
            ("100 mxn в usd", "5 $"),
        ] {
            assert_eq!(to(q), a, "{q}");
        }
        let a = answer("1,500.50 $ в евро").unwrap();
        assert_eq!((a.copy.as_str(), a.money), ("1200,4", true));
        assert_eq!(read("{}"), None);
    }
}
