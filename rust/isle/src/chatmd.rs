//! Разметка ответов ИИ: из Markdown — куски для ленты чата (абзацы, списки, код), в них — жирный, курсив, код, ссылки.

/// Что за кусок.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Head,
    Item,
    Quote,
    Code,
    /// «✓ Напомню завтра» — остров что-то сделал; «✗ …» — не вышло
    Done,
    Fail,
    /// «==2 + 2 = 4==» — итог, ради которого спрашивали
    Final,
    Rule,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
    Link(String),
}

/// Начертание участка: начало и конец — в единицах UTF-16, как считает DirectWrite.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Span {
    pub a: usize,
    pub b: usize,
    pub mark: Mark,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Block {
    pub kind: Kind,
    /// «•» или «1.» у пункта, язык у кода
    pub sign: String,
    /// вложенность пункта
    pub level: u8,
    pub text: String,
    pub spans: Vec<Span>,
}

impl Block {
    /// Как есть, без разметки.
    pub fn plain(text: &str) -> Self {
        Self {
            kind: Kind::Text,
            sign: String::new(),
            level: 0,
            text: text.into(),
            spans: Vec::new(),
        }
    }

    fn rich(kind: Kind, sign: &str, level: u8, src: &str) -> Self {
        let mut b = Self {
            kind,
            sign: sign.into(),
            level,
            ..Self::plain("")
        };
        let mut n = 0;
        inline(src.trim(), &mut b.text, &mut n, &mut b.spans);
        b
    }
}

/// Ответ ИИ по кускам.
pub fn parse(md: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut para = String::new();
    let mut lines = md.lines().peekable();
    // строки абзаца собраны — превратить в кусок
    let flush = |para: &mut String, out: &mut Vec<Block>| {
        if !para.trim().is_empty() {
            out.push(Block::rich(Kind::Text, "", 0, para));
        }
        para.clear();
    };
    while let Some(line) = lines.next() {
        let t = line.trim();
        if let Some(fence) = ["```", "~~~"].into_iter().find(|f| t.starts_with(f)) {
            flush(&mut para, &mut out);
            let lang = t.trim_start_matches(['`', '~']).trim();
            let mut code: Vec<&str> = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with(fence) {
                    break;
                }
                code.push(l);
            }
            out.push(Block {
                kind: Kind::Code,
                sign: lang.split_whitespace().next().unwrap_or("").into(),
                ..Block::plain(&dedent(&code))
            });
            continue;
        }
        if t.is_empty() {
            flush(&mut para, &mut out);
            continue;
        }
        if t.starts_with('|') && t.len() > 2 && lines.peek().is_some_and(|l| is_divider(l)) {
            flush(&mut para, &mut out);
            let mut rows = vec![cells(t)];
            lines.next();
            while let Some(l) = lines.peek().filter(|l| l.trim().starts_with('|')) {
                rows.push(cells(l));
                lines.next();
            }
            out.push(Block {
                kind: Kind::Code,
                sign: "таблица".into(),
                ..Block::plain(&table(&rows))
            });
            continue;
        }
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush(&mut para, &mut out);
            out.push(Block::rich(Kind::Head, "", 0, t[hashes..].trim().trim_end_matches('#')));
            continue;
        }
        if t.len() >= 3 && ["-", "*", "_"].iter().any(|c| t.replace(' ', "").replace(c, "").is_empty()) {
            flush(&mut para, &mut out);
            out.push(Block {
                kind: Kind::Rule,
                ..Block::plain("")
            });
            continue;
        }
        if let Some(q) = t.strip_prefix('>') {
            flush(&mut para, &mut out);
            out.push(Block::rich(Kind::Quote, "", 0, q));
            continue;
        }
        if let Some((kind, rest)) = t
            .strip_prefix('✓')
            .map(|r| (Kind::Done, r))
            .or_else(|| t.strip_prefix('✗').map(|r| (Kind::Fail, r)))
        {
            flush(&mut para, &mut out);
            // текст пишет сам остров: звёздочки в нём — не разметка
            out.push(Block {
                kind,
                ..Block::plain(rest.trim())
            });
            continue;
        }
        if let Some(x) = answer(t) {
            flush(&mut para, &mut out);
            // итог один; остальное, что модель пометила, — просто жирным
            let kind = if out.iter().any(|b| b.kind == Kind::Final) { Kind::Text } else { Kind::Final };
            let mut b = Block::rich(kind, "", 0, x);
            if kind == Kind::Text {
                let end = b.text.encode_utf16().count();
                b.spans.push(Span {
                    a: 0,
                    b: end,
                    mark: Mark::Bold,
                });
            }
            out.push(b);
            continue;
        }
        if let Some((sign, rest)) = item(t) {
            flush(&mut para, &mut out);
            let pad = line
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum::<usize>();
            out.push(Block::rich(Kind::Item, &sign, (pad / 2).min(3) as u8, rest));
            continue;
        }
        // продолжение пункта, перенесённое на свою строку с отступом
        if para.is_empty()
            && line.starts_with("  ")
            && let Some(b) = out.last_mut().filter(|b| b.kind == Kind::Item)
        {
            let more = Block::rich(Kind::Item, "", 0, t);
            b.text.push('\n');
            let n = b.text.encode_utf16().count();
            b.text += &more.text;
            b.spans.extend(more.spans.into_iter().map(|s| Span { a: s.a + n, b: s.b + n, ..s }));
            continue;
        }
        if !para.is_empty() {
            para.push('\n');
        }
        para += line.trim_end();
    }
    flush(&mut para, &mut out);
    out
}

/// Ответ простым текстом: для плашки и буфера обмена.
pub fn plain(md: &str) -> String {
    join(&parse(md))
}

pub fn join(blocks: &[Block]) -> String {
    let mut out = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            let tight = b.kind == blocks[i - 1].kind && matches!(b.kind, Kind::Item | Kind::Quote | Kind::Done | Kind::Fail);
            out += if tight { "\n" } else { "\n\n" };
        }
        match b.kind {
            Kind::Item => {
                out += &"  ".repeat(b.level as usize);
                out += &format!("{} ", b.sign);
            }
            Kind::Done => out += "✓ ",
            Kind::Fail => out += "✗ ",
            Kind::Rule => out += "—",
            _ => {}
        }
        out += &b.text;
    }
    out
}

/// Строка целиком в «==…==» и недлинная — итог ответа.
fn answer(t: &str) -> Option<&str> {
    let t = t.strip_prefix("**").and_then(|t| t.strip_suffix("**")).unwrap_or(t);
    let x = t.strip_prefix("==")?.strip_suffix("==")?.trim();
    (!x.is_empty() && !x.contains("==") && x.chars().count() <= 120).then_some(x)
}

/// Общий отступ кода убираем: он остался от списка, внутри которого стоял код.
fn dedent(lines: &[&str]) -> String {
    let pad = |l: &str| l.len() - l.trim_start_matches(' ').len();
    let cut = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| pad(l)).min().unwrap_or(0);
    let all: Vec<String> = lines.iter().map(|l| l.get(cut..).unwrap_or("").trim_end().replace('\t', "    ")).collect();
    all.join("\n").trim_matches('\n').into()
}

/// «- пункт», «* пункт», «3. пункт», «3) пункт».
fn item(t: &str) -> Option<(String, &str)> {
    for s in ["- ", "* ", "+ ", "• "] {
        if let Some(r) = t.strip_prefix(s) {
            // задача с галочкой
            for (b, sign) in [("[ ] ", "☐"), ("[x] ", "☑"), ("[X] ", "☑")] {
                if let Some(r) = r.strip_prefix(b) {
                    return Some((sign.into(), r));
                }
            }
            return Some(("•".into(), r));
        }
    }
    let n = t.chars().take_while(char::is_ascii_digit).count();
    let r = t.get(n..)?;
    let r = r.strip_prefix(". ").or_else(|| r.strip_prefix(") "))?;
    (1..=3).contains(&n).then(|| (format!("{}.", &t[..n]), r))
}

fn cells(l: &str) -> Vec<String> {
    let l = l.trim().trim_start_matches('|').trim_end_matches('|');
    l.split('|').map(|c| Block::rich(Kind::Text, "", 0, c).text).collect()
}

/// «|---|:--:|»
fn is_divider(l: &str) -> bool {
    let l = l.trim();
    l.starts_with('|') && l.contains('-') && l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// Таблица ровными столбцами — рисуется шрифтом кода.
fn table(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let len = |s: &str| s.chars().count();
    let wide: Vec<usize> = (0..cols)
        .map(|c| rows.iter().filter_map(|r| r.get(c)).map(|s| len(s)).max().unwrap_or(0))
        .collect();
    let line = |r: &Vec<String>| {
        let all: Vec<String> = (0..cols)
            .map(|c| {
                let s = r.get(c).map_or("", String::as_str);
                format!("{s}{}", " ".repeat(wide[c] - len(s)))
            })
            .collect();
        all.join("  ").trim_end().to_string()
    };
    let mut out: Vec<String> = rows.iter().map(line).collect();
    if out.len() > 1 {
        out.insert(1, wide.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join("  "));
    }
    out.join("\n")
}

/// Разметка внутри строки: текст — в `out`, участки — в `spans`. `n` — сколько единиц UTF-16 уже в `out`.
fn inline(s: &str, out: &mut String, n: &mut usize, spans: &mut Vec<Span>) {
    let put = |c: char, out: &mut String, n: &mut usize| {
        out.push(c);
        *n += c.len_utf16();
    };
    let mut i = 0;
    let mut prev = ' ';
    while let Some(c) = s[i..].chars().next() {
        let rest = &s[i..];
        if c == '\\'
            && let Some(x) = rest[1..].chars().next().filter(char::is_ascii_punctuation)
        {
            put(x, out, n);
            (i, prev) = (i + 2, x);
            continue;
        }
        if c == '`' {
            let tick = &rest[..rest.len() - rest.trim_start_matches('`').len()];
            if let Some(end) = rest[tick.len()..].find(tick).filter(|e| *e > 0) {
                let a = *n;
                for x in rest[tick.len()..tick.len() + end].trim().chars() {
                    put(x, out, n);
                }
                spans.push(Span { a, b: *n, mark: Mark::Code });
                (i, prev) = (i + 2 * tick.len() + end, '`');
                continue;
            }
        }
        // «2*3*4» и «имя_файла_тут» — не разметка: метка стоит на границе слова
        let pair = [
            ("**", Mark::Bold),
            ("__", Mark::Bold),
            ("==", Mark::Bold),
            ("~~", Mark::Strike),
            ("*", Mark::Italic),
            ("_", Mark::Italic),
        ]
        .into_iter()
        .find_map(|(m, mark)| {
            let body = rest.strip_prefix(m)?;
            if (m != "**" && prev.is_alphanumeric()) || body.starts_with([' ', '\n']) {
                return None;
            }
            let end = close(body, m)?;
            Some((m.len(), end, mark))
        });
        if let Some((m, end, mark)) = pair {
            let a = *n;
            inline(&rest[m..m + end], out, n, spans);
            spans.push(Span { a, b: *n, mark });
            (i, prev) = (i + 2 * m + end, '*');
            continue;
        }
        if c == '['
            && let Some(mid) = rest.find("](")
            && let Some(end) = rest[mid..].find(')')
            && !rest[..mid].contains('\n')
        {
            let a = *n;
            inline(&rest[1..mid], out, n, spans);
            let url = rest[mid + 2..mid + end].split_whitespace().next().unwrap_or("");
            link(url, a, *n, spans);
            (i, prev) = (i + mid + end + 1, ')');
            continue;
        }
        if (rest.starts_with("http://") || rest.starts_with("https://")) && !prev.is_alphanumeric() {
            let len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '«' | '»'))
                .unwrap_or(rest.len());
            let url = rest[..len].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '*']);
            let a = *n;
            url.chars().for_each(|c| put(c, out, n));
            link(url, a, *n, spans);
            (i, prev) = (i + url.len(), 'a');
            continue;
        }
        put(c, out, n);
        (i, prev) = (i + c.len_utf8(), c);
    }
}

/// Открываем только обычные веб-адреса: ссылку на программу или файл ИИ мог подсунуть с чужой страницы.
fn link(url: &str, a: usize, b: usize, spans: &mut Vec<Span>) {
    if a < b && (url.starts_with("https://") || url.starts_with("http://")) {
        let mark = Mark::Link(url.into());
        spans.push(Span { a, b, mark });
    }
}

/// Где закрывается метка `m`; метки внутри кода не считаются.
fn close(s: &str, m: &str) -> Option<usize> {
    let mut code = false;
    let mut prev = ' ';
    let mut skip = 0;
    for (i, c) in s.char_indices() {
        if skip > 0 {
            skip -= 1;
            prev = c;
            continue;
        }
        if c == '`' {
            code = !code;
        } else if c == '\\' {
            skip = 1;
        } else if !code && s[i..].starts_with(m) && i > 0 && !prev.is_whitespace() {
            let after = s[i + m.len()..].chars().next();
            // одиночная звёздочка не закрывается половинкой двойной
            let double = m.len() == 1 && after == m.chars().next();
            if double {
                skip = 1;
            } else if m == "**" || !after.is_some_and(char::is_alphanumeric) {
                return Some(i);
            }
        }
        prev = c;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(s: &str) -> (String, Vec<Span>) {
        let b = parse(s).remove(0);
        (b.text, b.spans)
    }

    fn span(a: usize, b: usize, mark: Mark) -> Span {
        Span { a, b, mark }
    }

    #[test]
    fn начертания() {
        assert_eq!(
            one("Это **важно** и `код`"),
            ("Это важно и код".into(), vec![span(4, 9, Mark::Bold), span(12, 15, Mark::Code)])
        );
        assert_eq!(
            one("*косо* и ~~мимо~~"),
            ("косо и мимо".into(), vec![span(0, 4, Mark::Italic), span(7, 11, Mark::Strike)])
        );
        // жирный с курсивом внутри
        assert_eq!(one("**а *б* в**"), ("а б в".into(), vec![span(2, 3, Mark::Italic), span(0, 5, Mark::Bold)]));
        // не разметка
        for s in ["2*3*4 = 24", "имя_файла_тут.txt", "цена * 2", "**без конца", "a ` b"] {
            assert_eq!(one(s), (s.into(), vec![]), "{s}");
        }
        assert_eq!(one(r"\*не косо\*").0, "*не косо*");
        // метки внутри кода остаются
        assert_eq!(one("`a**b**`").0, "a**b**");
    }

    #[test]
    fn места_считаются_в_utf16() {
        assert_eq!(one("😀 **да**").1, [span(3, 5, Mark::Bold)]);
    }

    #[test]
    fn ссылки() {
        let l = |u: &str| Mark::Link(u.into());
        assert_eq!(one("см. [сайт](https://a.ru/x)."), ("см. сайт.".into(), vec![span(4, 8, l("https://a.ru/x"))]));
        assert_eq!(
            one("вот https://a.ru/x, да"),
            ("вот https://a.ru/x, да".into(), vec![span(4, 18, l("https://a.ru/x"))])
        );
        // программу или файл по ссылке не открываем
        assert_eq!(one("[жми](file:///c:/x.exe)"), ("жми".into(), vec![]));
        assert_eq!(one("[жми](calc.exe)"), ("жми".into(), vec![]));
    }

    #[test]
    fn куски() {
        let b = parse("# Заголовок\nПервая\nвторая\n\n- раз\n  - два\n1. три\n\n> цитата\n---\n✓ Готово\n✗ Нет");
        let k: Vec<_> = b.iter().map(|b| (b.kind, b.sign.as_str(), b.level, b.text.as_str())).collect();
        assert_eq!(
            k,
            [
                (Kind::Head, "", 0, "Заголовок"),
                (Kind::Text, "", 0, "Первая\nвторая"),
                (Kind::Item, "•", 0, "раз"),
                (Kind::Item, "•", 1, "два"),
                (Kind::Item, "1.", 0, "три"),
                (Kind::Quote, "", 0, "цитата"),
                (Kind::Rule, "", 0, ""),
                (Kind::Done, "", 0, "Готово"),
                (Kind::Fail, "", 0, "Нет"),
            ]
        );
        assert_eq!(join(&b[2..5]), "• раз\n  • два\n1. три");
    }

    #[test]
    fn итог_отдельной_плашкой() {
        let b = parse("Складываем.\n==2 + 2 = **4**==\n==ещё==");
        let k: Vec<_> = b.iter().map(|b| (b.kind, b.text.as_str())).collect();
        assert_eq!(k, [(Kind::Text, "Складываем."), (Kind::Final, "2 + 2 = 4"), (Kind::Text, "ещё")]);
        assert_eq!(plain("==Рим=="), "Рим");
        // внутри строки — просто жирным, а сравнение в тексте не трогаем
        assert_eq!(one("Это ==важно== тут"), ("Это важно тут".into(), vec![span(4, 9, Mark::Bold)]));
        for s in ["a == b", "====", "a==b==c"] {
            assert_eq!(one(s), (s.into(), vec![]), "{s}");
        }
    }

    #[test]
    fn код_и_таблица() {
        let b = parse("Смотри:\n```rust\n  fn main() {\n    **x**\n  }\n```\nвсё");
        assert_eq!(
            (b[1].kind, b[1].sign.as_str(), b[1].text.as_str()),
            (Kind::Code, "rust", "fn main() {\n  **x**\n}")
        );
        assert_eq!(b[2].text, "всё");
        // блок не закрыт — ответ оборвался
        assert_eq!(parse("```\nа\nб")[0].text, "а\nб");
        let t = parse("| Город | Лет |\n|---|---|\n| Рим | 2700 |");
        assert_eq!(t[0].text, "Город  Лет\n─────  ────\nРим    2700");
    }

    #[test]
    fn пункт_на_двух_строках() {
        let b = parse("- раз\n  и **ещё**");
        assert_eq!((b.len(), b[0].text.as_str()), (1, "раз\nи ещё"));
        assert_eq!(b[0].spans, [span(6, 9, Mark::Bold)]);
    }

    #[test]
    fn простой_текст_для_плашки() {
        assert_eq!(plain("**Да.**\n\n- `a`\n- б"), "Да.\n\n• a\n• б");
        assert_eq!(plain(""), "");
    }
}
