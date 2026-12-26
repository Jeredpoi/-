//! Инструменты вкладки «Текст» — `TextTools` C#-версии. Без обращений к Windows: проверяется тестами где угодно.
//! Длины и позиции считаются в единицах UTF-16, как в C# (и как в DirectWrite).

use serde_json::Value;

const EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./~QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>?@#$^&";
const RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю.ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ,\"№;:?";

/// «ghbdtn» → «привет» и обратно (направление — по большинству букв).
pub fn switch_layout(s: &str) -> String {
    let lat = s.chars().filter(char::is_ascii_alphabetic).count();
    let cyr = s.chars().filter(|c| ('\u{400}'..='\u{4FF}').contains(c)).count();
    let (from, to) = if lat >= cyr { (EN, RU) } else { (RU, EN) };
    s.chars()
        .map(|c| from.chars().position(|f| f == c).and_then(|i| to.chars().nth(i)).unwrap_or(c))
        .collect()
}

/// Регистр по одному символу, как в C#: «ß» остаётся «ß», а не превращается в «SS».
fn up(c: char) -> char {
    let mut u = c.to_uppercase();
    if u.len() == 1 { u.next().unwrap_or(c) } else { c }
}

fn low(c: char) -> char {
    let mut u = c.to_lowercase();
    if u.len() == 1 { u.next().unwrap_or(c) } else { c }
}

pub fn upper(s: &str) -> String {
    s.chars().map(up).collect()
}

pub fn lower(s: &str) -> String {
    s.chars().map(low).collect()
}

pub fn title_case(s: &str) -> String {
    let mut start = true;
    s.chars()
        .map(low)
        .map(|c| {
            let r = if start { up(c) } else { c };
            start = c.is_whitespace() || "-«\"'([".contains(c);
            r
        })
        .collect()
}

pub fn sentence_case(s: &str) -> String {
    // буква начинает предложение: перед ней только пробелы или «.!?…» и хотя бы один пробел
    #[derive(PartialEq)]
    enum At {
        Start,
        Mark,
        Gap,
        Inside,
    }
    let mut at = At::Start;
    s.chars()
        .map(low)
        .map(|c| {
            let r = if matches!(at, At::Start | At::Gap) { up(c) } else { c };
            at = if ".!?…".contains(c) {
                At::Mark
            } else if c.is_whitespace() {
                match at {
                    At::Start => At::Start,
                    At::Mark | At::Gap => At::Gap,
                    At::Inside => At::Inside,
                }
            } else {
                At::Inside
            };
            r
        })
        .collect()
}

fn tr(c: char) -> Option<&'static str> {
    Some(match c {
        'а' | 'ә' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'д' => "d",
        'е' | 'э' => "e",
        'ё' => "yo",
        'ж' => "zh",
        'з' => "z",
        'и' | 'і' => "i",
        'й' | 'ы' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' | 'ө' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' | 'ұ' | 'ү' => "u",
        'ф' => "f",
        'х' => "kh",
        'ц' => "ts",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "shch",
        'ъ' | 'ь' => "",
        'ю' => "yu",
        'я' => "ya",
        'ї' => "yi",
        'є' => "ye",
        'ғ' => "gh",
        'қ' => "q",
        'ң' => "ng",
        'һ' => "h",
        _ => return None,
    })
}

pub fn translit(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let l = low(c);
        match tr(l) {
            Some(t) if c != l => {
                let mut it = t.chars();
                out.extend(it.next().map(up));
                out.push_str(it.as_str());
            }
            Some(t) => out.push_str(t),
            None => out.push(c),
        }
    }
    out
}

/// Каждый кусок пробелов, где есть перенос строки, — в один пробел.
pub fn remove_line_breaks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = String::new();
    for c in s.chars() {
        if c.is_whitespace() {
            gap.push(c);
            continue;
        }
        if gap.contains('\n') {
            out.push(' ');
        } else {
            out.push_str(&gap);
        }
        gap.clear();
        out.push(c);
    }
    out.trim().into()
}

/// Пробелы подряд — в один, пробелы по краям строк убрать.
pub fn collapse_spaces(s: &str) -> String {
    let mut one = String::with_capacity(s.len());
    for c in s.chars() {
        let sp = matches!(c, ' ' | '\t' | '\u{a0}');
        if sp {
            if !one.ends_with(' ') {
                one.push(' ');
            }
        } else {
            one.push(c);
        }
    }
    let one = one.replace("\r\n", "\n");
    let lines: Vec<&str> = one.split('\n').map(|l| l.trim_matches(' ')).collect();
    lines.join("\n").trim().into()
}

type Res = Result<String, ()>;

/// Строка JSON с экранированием. `strict` — как `JsonSerializer` по умолчанию: всё, кроме латиницы, — `\uXXXX`.
fn json_str(s: &str, strict: bool) -> String {
    let mut o = String::from("\"");
    let esc = |o: &mut String, c: char| {
        for u in c.encode_utf16(&mut [0; 2]) {
            o.push_str(&format!("\\u{u:04X}"));
        }
    };
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            '"' if !strict => o.push_str("\\\""),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => esc(&mut o, c),
            c if strict && (!c.is_ascii() || "\"&'+<>`".contains(c)) => esc(&mut o, c),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Перезаписать JSON, не трогая порядок полей и вид чисел (через `Value` терялось бы и то, и другое).
fn json_rewrite(s: &str, pretty: bool, strict: bool) -> Res {
    serde_json::from_str::<serde::de::IgnoredAny>(s).map_err(|_| ())?;
    let b = s.as_bytes();
    let mut o = String::with_capacity(s.len() * 2);
    let (mut i, mut depth) = (0, 0usize);
    let nl = |o: &mut String, d: usize| {
        if pretty {
            o.push_str("\r\n");
            o.extend(std::iter::repeat_n("  ", d));
        }
    };
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'"' => {
                let t = i;
                i += 1;
                while b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                let v: String = serde_json::from_str(&s[t..i]).map_err(|_| ())?;
                o.push_str(&json_str(&v, strict));
            }
            open @ (b'{' | b'[') => {
                o.push(open as char);
                i += 1;
                while b[i].is_ascii_whitespace() {
                    i += 1;
                }
                if matches!(b[i], b'}' | b']') {
                    o.push(b[i] as char);
                    i += 1;
                } else {
                    depth += 1;
                    nl(&mut o, depth);
                }
            }
            close @ (b'}' | b']') => {
                depth -= 1;
                nl(&mut o, depth);
                o.push(close as char);
                i += 1;
            }
            b',' => {
                o.push(',');
                nl(&mut o, depth);
                i += 1;
            }
            b':' => {
                o.push_str(if pretty { ": " } else { ":" });
                i += 1;
            }
            c => {
                // число, true, false, null — как есть
                o.push(c as char);
                i += 1;
            }
        }
    }
    Ok(o)
}

pub fn json_pretty(s: &str) -> Res {
    json_rewrite(s, true, false)
}

/// Текст → JSON-строка с экранированием (удобно вставлять в код). JSON сначала сжимается в одну строку.
pub fn json_to_string(s: &str) -> String {
    let t = s.trim();
    if t.starts_with(['{', '['])
        && let Ok(v) = json_rewrite(t, false, true)
    {
        return json_str(&v, false);
    }
    json_str(s, false)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn to_base64(s: &str) -> String {
    let mut o = String::new();
    for c in s.as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            o.push(if k > c.len() { '=' } else { B64[(n >> (18 - 6 * k)) as usize & 63] as char });
        }
    }
    o
}

pub fn from_base64(s: &str) -> Res {
    let c: Vec<u8> = s.bytes().filter(|b| !b" \t\r\n".contains(b)).collect();
    if !c.len().is_multiple_of(4) {
        return Err(());
    }
    let pad = c.iter().rev().take_while(|&&b| b == b'=').count();
    if pad > 2 {
        return Err(());
    }
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for b in &c[..c.len() - pad] {
        let v = B64.iter().position(|x| x == b).ok_or(())? as u32;
        acc = (acc << 6 | v) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `%D0%BF` → «п»; то, что не складывается в UTF-8, остаётся как было.
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |i: usize| -> Option<u8> {
        if b.get(i) != Some(&b'%') {
            return None;
        }
        let h = (*b.get(i + 1)? as char).to_digit(16)?;
        let l = (*b.get(i + 2)? as char).to_digit(16)?;
        Some((h * 16 + l) as u8)
    };
    let mut o = String::new();
    let mut i = 0;
    while i < b.len() {
        let mut run = Vec::new();
        while let Some(v) = hex(i + run.len() * 3) {
            run.push(v);
        }
        if run.is_empty() {
            let c = s[i..].chars().next().unwrap_or(' ');
            o.push(c);
            i += c.len_utf8();
            continue;
        }
        let mut k = 0;
        for part in run.utf8_chunks() {
            o.push_str(part.valid());
            k += part.valid().len();
            for _ in part.invalid() {
                o.push_str(&s[i + k * 3..i + k * 3 + 3]);
                k += 1;
            }
        }
        i += run.len() * 3;
    }
    o
}

/// Символ продолжает предыдущий: надстрочные знаки, модификаторы эмодзи, склейка.
fn extends(c: char) -> bool {
    matches!(c as u32,
        0x300..=0x36F | 0x483..=0x489 | 0x591..=0x5BD | 0x610..=0x61A | 0x64B..=0x65F | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF | 0x200D | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F
        | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

/// Разбить на видимые символы: эмодзи, флаги, буквы со знаками и «\r\n» — целиком.
pub fn clusters(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    let mut flags = 0; // сколько букв флага уже подряд
    for (i, c) in s.char_indices() {
        let flag = ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
        let glue = match prev {
            None => true,
            Some('\r') => c == '\n',
            Some('\n') => false,
            Some('\u{200D}') if c as u32 >= 0x2190 => true,
            _ => extends(c) || (flag && flags % 2 == 1),
        };
        if !glue {
            out.push(&s[start..i]);
            start = i;
        }
        flags = if flag { flags + 1 } else { 0 };
        prev = Some(c);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Задом наперёд по видимым символам: эмодзи и буквы со знаками не разваливаются.
pub fn reverse(s: &str) -> String {
    clusters(s).into_iter().rev().collect()
}

/// Строки по алфавиту; порядок букв задаёт `cmp` (в приложении — правила языка Windows).
pub fn sort_lines(s: &str, cmp: impl FnMut(&&str, &&str) -> std::cmp::Ordering) -> String {
    let s = s.replace('\r', "");
    let mut v: Vec<&str> = s.split('\n').collect();
    v.sort_by(cmp);
    v.join("\n")
}

/// Убрать пустые строки.
pub fn drop_blank(s: &str) -> String {
    let s = s.replace('\r', "");
    s.split('\n').filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

pub fn unique_lines(s: &str) -> String {
    let s = s.replace('\r', "");
    let mut seen = std::collections::HashSet::new();
    s.split('\n').filter(|l| seen.insert(*l)).collect::<Vec<_>>().join("\n")
}

pub fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    match (n % 100, n % 10) {
        (11..=19, _) => many,
        (_, 1) => one,
        (_, 2..=4) => few,
        _ => many,
    }
}

pub fn stats(s: &str) -> String {
    let len = |f: &dyn Fn(char) -> bool| s.chars().filter(|&c| f(c)).map(char::len_utf16).sum::<usize>();
    let chars = len(&|_| true);
    let solid = len(&|c| !c.is_whitespace());
    let mut words = 0;
    let mut inside = false;
    for c in s.chars() {
        if c.is_alphanumeric() {
            words += usize::from(!inside);
            inside = true;
        } else if !(inside && matches!(c, '-' | '\'')) {
            inside = false;
        }
    }
    let lines = if s.is_empty() { 0 } else { s.split('\n').count() };
    format!(
        "{chars} симв. · {solid} без пробелов · {words} {} · {lines} стр.",
        plural(words, "слово", "слова", "слов")
    )
}

/// Пути из `{"Paths":[…]}` полки.
pub fn paths_of(v: &Value) -> Vec<String> {
    v.get("Paths")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn раскладка() {
        assert_eq!(EN.chars().count(), RU.chars().count());
        assert_eq!(switch_layout("ghbdtn"), "привет");
        assert_eq!(switch_layout("руддщ"), "hello");
    }

    #[test]
    fn регистр() {
        assert_eq!(upper("привет ß"), "ПРИВЕТ ß");
        assert_eq!(title_case("иван-иваныч «пётр» o'neil"), "Иван-Иваныч «Пётр» O'Neil");
        assert_eq!(sentence_case("  ПРИВЕТ. как ДЕЛА? хорошо.нет"), "  Привет. Как дела? Хорошо.нет");
        assert_eq!(translit("Щука ёж Объём"), "Shchuka yozh Obyom");
    }

    #[test]
    fn пробелы() {
        assert_eq!(remove_line_breaks("а  б \r\n\r\n в\n"), "а  б в");
        assert_eq!(collapse_spaces("  а \t\u{a0} б  \r\n  в "), "а б\nв");
    }

    #[test]
    fn json() {
        assert_eq!(
            json_pretty(r#"{"b":1.50,"a":[true,"п\u0438"],"c":{}, "d" : [ ]}"#).unwrap(),
            "{\r\n  \"b\": 1.50,\r\n  \"a\": [\r\n    true,\r\n    \"пи\"\r\n  ],\r\n  \"c\": {},\r\n  \"d\": []\r\n}"
        );
        assert!(json_pretty("{нет}").is_err());
        assert!(json_pretty("").is_err());
        assert_eq!(json_to_string("а\"б\n"), r#""а\"б\n""#);
        assert_eq!(json_to_string("{ \"a\": \"я\" }"), r#""{\"a\":\"\\u044F\"}""#);
    }

    #[test]
    fn кодировки() {
        for s in ["", "a", "ab", "abc", "привет, мир"] {
            assert_eq!(from_base64(&to_base64(s)).unwrap(), s);
        }
        assert_eq!(to_base64("ab"), "YWI=");
        assert!(from_base64("abc").is_err());
        assert!(from_base64("a=bc").is_err());
        assert_eq!(url_encode("а b~"), "%D0%B0%20b~");
        assert_eq!(url_decode("%D0%B0%20b%zz%FF+"), "а b%zz%FF+");
    }

    #[test]
    fn строки_и_счёт() {
        assert_eq!(reverse("аб👨‍👩‍👧é🇷🇺🇰🇿"), "🇰🇿🇷🇺é👨‍👩‍👧ба");
        assert_eq!(sort_lines("б\r\nа\nв", |a, b| a.cmp(b)), "а\nб\nв");
        assert_eq!(unique_lines("а\nб\nа"), "а\nб");
        assert_eq!(drop_blank("а\r\n\r\n  \nб\n"), "а\nб");
        assert_eq!(stats(""), "0 симв. · 0 без пробелов · 0 слов · 0 стр.");
        assert_eq!(stats("кто-то o'k\n1"), "12 симв. · 10 без пробелов · 3 слова · 2 стр.");
        assert_eq!(plural(11, "а", "б", "в"), "в");
        assert_eq!(plural(22, "а", "б", "в"), "б");
    }
}
