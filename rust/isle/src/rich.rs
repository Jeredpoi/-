//! Форматированный текст заметки: абзацы, списки, жирный/курсив/зачёркнутый. Без рисования и без Windows (рисует `richedit.rs`).
//! Хранится там же, где у C#-версии, — XAML внутри `notes.json` (`RichTextBox`), поэтому заметки открываются обеими версиями.
//! Свойства, которых на экране нет (шрифт, цвет из Word), переносятся как есть и при сохранении не теряются.

use std::collections::BTreeMap;

use crate::textbuf as tb;

pub const NL: u16 = b'\n' as u16;
/// перенос строки внутри абзаца (Shift+Enter)
pub const BR: u16 = 0x2028;
const UNDO_MAX: usize = 100;
/// больше стольких знаков в истории отмены не держим
const UNDO_UNITS: usize = 4_000_000;
const NS: &str = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";

/// Свойства куска текста, как в XAML: `FontWeight` → `Bold`.
pub type Style = BTreeMap<String, String>;

const INLINE_ATTRS: [&str; 9] = [
    "FontWeight",
    "FontStyle",
    "TextDecorations",
    "Foreground",
    "Background",
    "FontSize",
    "FontFamily",
    "FontStretch",
    "BaselineAlignment",
];
const PARA_ATTRS: [&str; 3] = ["Margin", "TextAlignment", "TextIndent"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Underline,
}

impl Mark {
    pub fn on(self, s: &Style) -> bool {
        let has = |k: &str, v: &str| s.get(k).is_some_and(|x| x.split(',').any(|p| p.trim() == v));
        match self {
            Mark::Bold => has("FontWeight", "Bold"),
            Mark::Italic => has("FontStyle", "Italic"),
            Mark::Strike => has("TextDecorations", "Strikethrough"),
            Mark::Underline => has("TextDecorations", "Underline"),
        }
    }

    fn set(self, s: &mut Style, on: bool) {
        let mut put = |k: &str, v: &str| {
            if on {
                s.insert(k.into(), v.into());
            } else {
                s.remove(k);
            }
        };
        match self {
            Mark::Bold => put("FontWeight", "Bold"),
            Mark::Italic => put("FontStyle", "Italic"),
            // подчёркивание и зачёркивание живут в одном свойстве — второе не трогаем
            Mark::Strike | Mark::Underline => {
                let name = if self == Mark::Strike { "Strikethrough" } else { "Underline" };
                let old = s.remove("TextDecorations").unwrap_or_default();
                let mut v: Vec<&str> = old.split(',').map(str::trim).filter(|x| !x.is_empty() && *x != name).collect();
                if on {
                    v.push(name);
                }
                if !v.is_empty() {
                    s.insert("TextDecorations".into(), v.join(", "));
                }
            }
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct List {
    /// вид метки из XAML: `Disc`, `Decimal`…
    pub marker: String,
    /// вложенность, 0 — верхний список
    pub level: usize,
    /// первый пункт нового списка (нумерация заново)
    pub start: bool,
    /// продолжение пункта — ещё один абзац без метки
    pub cont: bool,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Para {
    pub list: Option<List>,
    pub attrs: Style,
}

/// Кусок документа: столько абзацев, сколько переводов строки, плюс один.
#[derive(Clone, PartialEq, Debug)]
pub struct Piece {
    pub text: Vec<u16>,
    /// номер стиля для каждого знака
    pub st: Vec<u16>,
    pub paras: Vec<Para>,
}

impl Piece {
    fn empty() -> Self {
        Self {
            text: Vec::new(),
            st: Vec::new(),
            paras: vec![Para::default()],
        }
    }
}

/// Скопированный кусок вместе со стилями, на которые он ссылается.
pub type Fragment = (Piece, Vec<Style>);

struct Snap {
    piece: Piece,
    caret: usize,
    anchor: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Last {
    Typing,
    Erasing,
    Other,
}

pub struct Doc {
    p: Piece,
    styles: Vec<Style>,
    /// стиль для следующего набранного знака, если его выбрали кнопкой
    pending: Option<u16>,
    pub caret: usize,
    pub anchor: usize,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    last: Last,
    /// растёт при каждой правке текста или оформления
    pub rev: u64,
}

impl Doc {
    pub fn new() -> Self {
        Self {
            p: Piece::empty(),
            styles: vec![Style::new()],
            pending: None,
            caret: 0,
            anchor: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            last: Last::Other,
            rev: 0,
        }
    }

    /// Открыть заметку: XAML, а если его нет или он не читается — простой текст. История отмены начинается заново.
    pub fn load(xaml: &str, text: &str) -> Self {
        let mut d = Self::new();
        let read = !xaml.is_empty() && d.read_xaml(xaml);
        if !read {
            d = Self::new();
            d.p = d.plain_piece(text, 0);
        }
        d
    }

    pub fn units(&self) -> &[u16] {
        &self.p.text
    }

    pub fn paras(&self) -> &[Para] {
        &self.p.paras
    }

    pub fn is_empty(&self) -> bool {
        self.p.text.is_empty()
    }

    /// Границы абзацев: (начало, конец без перевода строки).
    pub fn bounds(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::with_capacity(self.p.paras.len());
        let mut a = 0;
        for (i, &u) in self.p.text.iter().enumerate() {
            if u == NL {
                out.push((a, i));
                a = i + 1;
            }
        }
        out.push((a, self.p.text.len()));
        out
    }

    /// Номер абзаца, в котором стоит позиция.
    pub fn para_of(&self, pos: usize) -> usize {
        self.p.text[..pos.min(self.p.text.len())].iter().filter(|&&u| u == NL).count()
    }

    fn para_bounds(&self, pos: usize) -> (usize, usize) {
        let t = &self.p.text;
        let a = t[..pos].iter().rposition(|&u| u == NL).map_or(0, |i| i + 1);
        let b = t[pos..].iter().position(|&u| u == NL).map_or(t.len(), |i| pos + i);
        (a, b)
    }

    /// Куски одного стиля внутри `a..b`: (начало, конец, стиль).
    pub fn runs(&self, a: usize, b: usize) -> Vec<(usize, usize, &Style)> {
        let mut out = Vec::new();
        let mut i = a;
        while i < b {
            let id = self.p.st[i];
            let e = (i..b).find(|&k| self.p.st[k] != id).unwrap_or(b);
            out.push((i, e, &self.styles[id as usize]));
            i = e;
        }
        out
    }

    /// Метка пункта у каждого абзаца: «•», «3.» или пусто.
    pub fn labels(&self) -> Vec<String> {
        let mut nums: Vec<u32> = Vec::new();
        self.p
            .paras
            .iter()
            .map(|p| {
                let Some(l) = &p.list else {
                    nums.clear();
                    return String::new();
                };
                nums.truncate(l.level + 1);
                nums.resize(l.level + 1, 0);
                if l.cont {
                    return String::new();
                }
                let n = &mut nums[l.level];
                *n = if l.start { 1 } else { *n + 1 };
                label(&l.marker, *n, l.level)
            })
            .collect()
    }

    /// Простой текст — как `TextRange.Text` в WPF: `\r\n` между абзацами, метка и табуляция у пунктов.
    pub fn plain(&self) -> String {
        self.plain_of(0, self.p.text.len()).trim_end_matches(['\r', '\n']).to_string()
    }

    fn plain_of(&self, a: usize, b: usize) -> String {
        let labels = self.labels();
        let mut out = String::new();
        for (i, (s, e)) in self.bounds().into_iter().enumerate() {
            if e < a || s > b {
                continue;
            }
            if !out.is_empty() || s > a {
                out += "\r\n";
            }
            // метка — только если пункт взят с начала
            if !labels[i].is_empty() && s >= a {
                out += &labels[i];
                out.push('\t');
            }
            let part = String::from_utf16_lossy(&self.p.text[s.max(a)..e.min(b)]);
            out += &part.replace('\u{2028}', "\r\n");
        }
        out
    }

    pub fn sel(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> String {
        let (a, b) = self.sel();
        if a == b { String::new() } else { self.plain_of(a, b) }
    }

    /// Выделенный кусок с оформлением — для вставки внутри заметок.
    pub fn copy(&self) -> Fragment {
        let (a, b) = self.sel();
        let (from, to) = (self.para_of(a), self.para_of(b));
        let piece = Piece {
            text: self.p.text[a..b].to_vec(),
            st: self.p.st[a..b].to_vec(),
            paras: self.p.paras[from..=to].to_vec(),
        };
        (piece, self.styles.clone())
    }

    /// Текст текущей строки без галочки — для «Напомнить».
    pub fn line(&self) -> String {
        let (a, b) = self.para_bounds(self.caret);
        let s = String::from_utf16_lossy(&self.p.text[a..b]).replace('\u{2028}', " ");
        s.trim().trim_start_matches(['☐', '☑']).trim().to_string()
    }

    // ---------- отмена ----------

    fn snap(&self) -> Snap {
        Snap {
            piece: self.p.clone(),
            caret: self.caret,
            anchor: self.anchor,
        }
    }

    /// Запомнить состояние перед правкой. Набор подряд — одна отмена, а не по букве.
    fn remember(&mut self, kind: Last) {
        self.redo.clear();
        if kind == Last::Other || kind != self.last {
            self.undo.push(self.snap());
            let mut size: usize = self.undo.iter().map(|s| s.piece.text.len()).sum();
            while self.undo.len() > UNDO_MAX || (size > UNDO_UNITS && self.undo.len() > 1) {
                size -= self.undo.remove(0).piece.text.len();
            }
        }
        self.last = kind;
    }

    fn restore(&mut self, s: Snap) {
        self.p = s.piece;
        self.caret = s.caret;
        self.anchor = s.anchor;
        self.last = Last::Other;
        self.pending = None;
        self.rev += 1;
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(self.snap());
        self.restore(s);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(self.snap());
        self.restore(s);
        true
    }

    // ---------- правка ----------

    fn intern(&mut self, s: Style) -> u16 {
        if let Some(i) = self.styles.iter().position(|x| *x == s) {
            return i as u16;
        }
        if self.styles.len() >= u16::MAX as usize {
            return 0;
        }
        self.styles.push(s);
        (self.styles.len() - 1) as u16
    }

    /// Заменить `a..b` куском. Первый абзац куска вливается в абзац, где стоит `a`.
    fn splice(&mut self, a: usize, b: usize, new: Piece) {
        let (from, to) = (self.para_of(a), self.para_of(b));
        let at_start = a == 0 || self.p.text[a - 1] == NL;
        let mut paras = new.paras;
        // вставка в пустое место строки приносит и вид первого абзаца, иначе он остаётся прежним
        let alone = at_start && (b == self.p.text.len() || self.p.text[b] == NL);
        if !(alone && paras[0].list.is_some()) {
            paras[0] = self.p.paras[from].clone();
        }
        self.p.paras.splice(from..=to, paras);
        self.p.text.splice(a..b, new.text.iter().copied());
        self.p.st.splice(a..b, new.st);
        self.caret = a + new.text.len();
        self.anchor = self.caret;
        self.pending = None;
        self.rev += 1;
        self.fix_lists();
    }

    /// Первый пункт после обычного абзаца всегда начинает список; продолжение без пункта невозможно.
    fn fix_lists(&mut self) {
        let mut prev: Option<List> = None;
        for p in &mut self.p.paras {
            if let Some(l) = &mut p.list {
                l.start |= prev.as_ref().is_none_or(|b| l.level > b.level);
                l.cont &= !l.start;
            }
            prev = p.list.clone();
        }
    }

    /// Стиль, которым ляжет набранный знак.
    fn typing(&self) -> u16 {
        if let Some(s) = self.pending {
            return s;
        }
        let (a, _) = self.sel();
        let t = &self.p.text;
        if self.caret != self.anchor {
            return self.p.st[a];
        }
        if a > 0 && t[a - 1] != NL {
            self.p.st[a - 1]
        } else if a < t.len() && t[a] != NL {
            self.p.st[a]
        } else {
            0
        }
    }

    fn piece(&self, s: &str, st: u16) -> Piece {
        let text: Vec<u16> = s.encode_utf16().collect();
        Piece {
            st: vec![st; text.len()],
            paras: vec![Para::default(); 1 + text.iter().filter(|&&u| u == NL).count()],
            text,
        }
    }

    fn plain_piece(&self, s: &str, st: u16) -> Piece {
        self.piece(&s.replace("\r\n", "\n").replace('\r', "\n"), st)
    }

    /// Набранный символ (вместо выделения). Enter — новый абзац, в списке — новый пункт.
    pub fn typed(&mut self, c: char) {
        let st = self.typing();
        let (a, b) = self.sel();
        if c == '\r' || c == '\n' {
            let i = self.para_of(a);
            let s = self.para_bounds(a).0;
            // Enter всегда даёт следующий пункт, даже после пустого; список заканчивает Backspace в пустом пункте
            let boxed = a >= s + 2 && self.boxed(s).is_some();
            self.remember(Last::Other);
            let mut p = self.piece(if boxed { "\n☐ " } else { "\n" }, st);
            let mut next = self.p.paras[i].clone();
            if let Some(l) = &mut next.list {
                l.start = false;
                l.cont = false;
            }
            p.paras[1] = next;
            self.splice(a, b, p);
            self.pending = Some(st); // новый абзац продолжает оформление
            return;
        }
        let fresh = a != b || c.is_whitespace();
        self.remember(if fresh { Last::Other } else { Last::Typing });
        self.last = Last::Typing;
        let p = self.piece(&c.to_string(), st);
        self.splice(a, b, p);
    }

    pub fn line_break(&mut self) {
        let st = self.typing();
        let (a, b) = self.sel();
        self.remember(Last::Other);
        let p = self.piece("\u{2028}", st);
        self.splice(a, b, p);
        self.pending = Some(st);
    }

    pub fn insert(&mut self, s: &str) {
        let st = self.typing();
        let (a, b) = self.sel();
        self.remember(Last::Other);
        let mut p = self.plain_piece(s, st);
        // многострочная вставка в пункт списка — пунктами
        let here = Para {
            list: self.p.paras[self.para_of(a)].list.clone().map(|l| List { start: false, ..l }),
            ..Default::default()
        };
        for x in p.paras.iter_mut().skip(1) {
            *x = here.clone();
        }
        self.splice(a, b, p);
    }

    /// Вставить кусок с оформлением, взятый `copy` (возможно, из другой заметки).
    pub fn paste(&mut self, (mut piece, styles): Fragment) {
        let ids: Vec<u16> = styles.into_iter().map(|s| self.intern(s)).collect();
        for s in &mut piece.st {
            *s = ids[*s as usize];
        }
        let (a, b) = self.sel();
        self.remember(Last::Other);
        self.splice(a, b, piece);
    }

    /// Backspace / Delete; с Ctrl — по слову. `false` — удалять нечего.
    pub fn erase(&mut self, forward: bool, word: bool) -> bool {
        let (mut a, mut b) = self.sel();
        let had = a != b;
        if !had {
            let t = &self.p.text;
            // Backspace в начале пункта сначала убирает метку
            if !forward && (a == 0 || t[a - 1] == NL) && self.p.paras[self.para_of(a)].list.is_some() {
                self.outdent();
                return true;
            }
            // Backspace сразу после кружка убирает его целиком, а не один пробел за ним
            let s = self.para_bounds(a).0;
            if !forward && a == s + 2 && self.boxed(s).is_some() {
                self.uncheck();
                return true;
            }
            match (forward, word) {
                (false, false) => a = tb::prev(t, a),
                (false, true) => a = tb::word_left(t, a).max(if self.boxed(s).is_some() { s + 2 } else { 0 }),
                // Delete в конце строки подтягивает следующее дело без его кружка
                (true, _) if t.get(b) == Some(&NL) && self.boxed(b + 1).is_some() => b += 3,
                (true, false) => b = tb::next(t, b),
                (true, true) => b = tb::word_right(t, b),
            }
        }
        if a == b {
            return false;
        }
        self.remember(if had || word { Last::Other } else { Last::Erasing });
        let keep = self.p.st[a];
        self.splice(a, b, Piece::empty());
        // стёрли всё слово — следующее набирается тем же оформлением
        self.pending = Some(keep);
        true
    }

    // ---------- курсор ----------

    pub fn go(&mut self, pos: usize, keep: bool) {
        self.place(self.past_box(pos.min(self.p.text.len())), keep);
    }

    /// Место для курсора: внутрь и левее кружка он не встаёт.
    fn past_box(&self, pos: usize) -> usize {
        let s = self.para_bounds(pos).0;
        if self.boxed(s).is_some() { pos.max(s + 2) } else { pos }
    }

    /// Куда ведёт стрелка влево: от начала дела — в конец строки выше.
    pub fn left(&self, word: bool) -> usize {
        let (t, s) = (&self.p.text, self.para_bounds(self.caret).0);
        if self.boxed(s).is_some() && self.caret <= s + 2 {
            return s.saturating_sub(1);
        }
        if word { tb::word_left(t, self.caret) } else { tb::prev(t, self.caret) }
    }

    fn place(&mut self, pos: usize, keep: bool) {
        self.caret = pos;
        if !keep {
            self.anchor = self.caret;
        }
        self.last = Last::Other;
        self.pending = None;
    }

    pub fn select(&mut self, a: usize, b: usize) {
        let n = self.p.text.len();
        self.place(a.min(n), false);
        self.place(b.min(n), true);
    }

    // ---------- оформление ----------

    /// Есть ли оформление у всего выделения (или у того, что сейчас наберут).
    pub fn has(&self, m: Mark) -> bool {
        let (a, b) = self.sel();
        if a == b {
            return m.on(&self.styles[self.typing() as usize]);
        }
        (a..b).filter(|&i| self.p.text[i] != NL).all(|i| m.on(&self.styles[self.p.st[i] as usize]))
    }

    pub fn toggle(&mut self, m: Mark) {
        let on = !self.has(m);
        let (a, b) = self.sel();
        if a == b {
            let mut s = self.styles[self.typing() as usize].clone();
            m.set(&mut s, on);
            self.pending = Some(self.intern(s));
            return;
        }
        self.remember(Last::Other);
        let mut done: BTreeMap<u16, u16> = BTreeMap::new();
        for i in a..b {
            let old = self.p.st[i];
            let id = match done.get(&old) {
                Some(&n) => n,
                None => {
                    let mut s = self.styles[old as usize].clone();
                    m.set(&mut s, on);
                    let n = self.intern(s);
                    done.insert(old, n);
                    n
                }
            };
            self.p.st[i] = id;
        }
        self.rev += 1;
    }

    fn sel_paras(&self) -> std::ops::RangeInclusive<usize> {
        let (a, b) = self.sel();
        self.para_of(a)..=self.para_of(b)
    }

    /// Включить или убрать список у выделенных абзацев.
    pub fn toggle_list(&mut self, marker: &str) {
        self.remember(Last::Other);
        let r = self.sel_paras();
        let same = |p: &Para| p.list.as_ref().is_some_and(|l| l.marker == marker);
        let off = self.p.paras[r.clone()].iter().all(same);
        // сразу под таким же списком — продолжаем его, а не начинаем новый
        let mut join = *r.start() > 0 && same(&self.p.paras[*r.start() - 1]);
        if !off {
            // точка или номер вместо кружка, а не рядом с ним
            self.boxes(false);
        }
        for p in &mut self.p.paras[r] {
            if off {
                p.list = None;
            } else {
                let level = p.list.as_ref().map_or(0, |l| l.level);
                p.list = Some(List {
                    marker: marker.into(),
                    level,
                    start: !join,
                    cont: false,
                });
                join = true;
            }
        }
        self.fix_lists();
        self.rev += 1;
    }

    /// Сдвинуть пункт глубже. `false` — курсор не в списке или глубже некуда.
    pub fn indent(&mut self) -> bool {
        let r = self.sel_paras();
        let first = *r.start();
        let above = if first == 0 { None } else { self.p.paras[first - 1].list.as_ref() };
        let room = |l: &List| above.is_some_and(|b| l.level <= b.level);
        if !self.p.paras[first].list.as_ref().is_some_and(room) {
            return false;
        }
        self.remember(Last::Other);
        for l in self.p.paras[r].iter_mut().filter_map(|p| p.list.as_mut()) {
            l.level += 1;
            l.start = false;
        }
        self.fix_lists();
        self.rev += 1;
        true
    }

    /// Поднять пункт на уровень, с верхнего — убрать из списка.
    pub fn outdent(&mut self) -> bool {
        let r = self.sel_paras();
        if self.p.paras[r.clone()].iter().all(|p| p.list.is_none()) {
            return false;
        }
        self.remember(Last::Other);
        for p in &mut self.p.paras[r] {
            p.list = p.list.take().filter(|l| l.level > 0).map(|l| List {
                level: l.level - 1,
                start: false,
                ..l
            });
        }
        self.fix_lists();
        self.rev += 1;
        true
    }

    /// Курсор в самом начале абзаца или выделено несколько абзацев — Tab сдвигает пункт, а не вставляет табуляцию.
    pub fn tab_indents(&self) -> bool {
        let (a, b) = self.sel();
        a == 0 || self.p.text[a - 1] == NL || self.p.text[a..b].contains(&NL)
    }

    pub fn align(&mut self, how: &str) {
        self.remember(Last::Other);
        let r = self.sel_paras();
        for p in &mut self.p.paras[r] {
            if how == "Left" {
                p.attrs.remove("TextAlignment");
            } else {
                p.attrs.insert("TextAlignment".into(), how.into());
            }
        }
        self.rev += 1;
    }

    /// Чек-лист у выделенных строк: поставить кружки или убрать. Курсор остаётся на своём месте в тексте.
    pub fn toggle_check(&mut self) {
        self.remember(Last::Other);
        let bounds = self.bounds();
        let r = self.sel_paras();
        let on = !bounds[r.clone()].iter().all(|b| self.boxed(b.0).is_some());
        if on {
            for p in &mut self.p.paras[r] {
                p.list = None;
            }
            self.fix_lists();
        }
        self.boxes(on);
        self.rev += 1;
    }

    /// Убрать кружок у строки с курсором.
    fn uncheck(&mut self) {
        self.remember(Last::Other);
        self.boxes(false);
    }

    /// Кружки у выделенных строк: поставить там, где их нет, или убрать все.
    fn boxes(&mut self, on: bool) {
        let (mut caret, mut anchor) = (self.caret, self.anchor);
        let bounds = self.bounds();
        // снизу вверх: места строк выше не сдвигаются
        for &(a, b) in bounds[self.sel_paras()].iter().rev() {
            if self.boxed(a).is_some() == on {
                continue;
            }
            if on {
                let st = if a < b { self.p.st[a] } else { self.typing() };
                let p = self.piece("☐ ", st);
                self.splice(a, a, p);
            } else {
                self.splice(a, a + 2, Piece::empty());
            }
            for p in [&mut caret, &mut anchor] {
                if *p >= a {
                    *p = if on { *p + 2 } else { a.max(p.saturating_sub(2)) };
                }
            }
        }
        self.caret = caret;
        self.anchor = anchor;
    }

    /// Строка с галочкой, которая начинается в `a`: сделано ли дело.
    fn boxed(&self, a: usize) -> Option<bool> {
        let t = self.p.text.get(a..a + 2)?;
        (is_box(t[0]) && t[1] == b' ' as u16).then_some(t[0] == 0x2611)
    }

    /// Отметить дело в абзаце `i` или снять отметку. `true` — переключили.
    pub fn check(&mut self, i: usize) -> bool {
        let Some(&(a, _)) = self.bounds().get(i) else { return false };
        let Some(done) = self.boxed(a) else { return false };
        self.remember(Last::Other);
        self.p.text[a] = if done { 0x2610 } else { 0x2611 };
        self.rev += 1;
        true
    }

    // ---------- XAML ----------

    pub fn xaml(&self) -> String {
        let mut out = format!("<Section xmlns=\"{NS}\" xml:space=\"preserve\">");
        // открытые списки: у каждого последний пункт ещё не закрыт
        let mut open: Vec<String> = Vec::new();
        for ((a, b), p) in self.bounds().into_iter().zip(&self.p.paras) {
            let depth = p.list.as_ref().map_or(0, |l| l.level + 1);
            while open.len() > depth {
                open.pop();
                out += "</ListItem></List>";
            }
            if let Some(l) = &p.list {
                if open.len() == depth && (l.start || open[depth - 1] != l.marker) {
                    open.pop();
                    out += "</ListItem></List>";
                } else if open.len() == depth && !l.cont {
                    out += "</ListItem><ListItem>";
                }
                while open.len() < depth {
                    out += "<List MarkerStyle=\"";
                    escape(&mut out, &l.marker);
                    out += "\"><ListItem>";
                    open.push(l.marker.clone());
                }
            }
            out += "<Paragraph";
            attrs(&mut out, &p.attrs);
            out.push('>');
            for (s, e, st) in self.runs(a, b) {
                for (i, part) in self.p.text[s..e].split(|&u| u == BR).enumerate() {
                    if i > 0 {
                        out += "<LineBreak />";
                    }
                    if !part.is_empty() {
                        out += "<Run";
                        attrs(&mut out, st);
                        out.push('>');
                        escape(&mut out, &String::from_utf16_lossy(part));
                        out += "</Run>";
                    }
                }
            }
            out += "</Paragraph>";
        }
        for _ in open {
            out += "</ListItem></List>";
        }
        out + "</Section>"
    }

    /// `false` — не XAML или разметка сломана.
    fn read_xaml(&mut self, src: &str) -> bool {
        let Some(tags) = tokens(src) else { return false };
        let mut r = Reader {
            stack: Vec::new(),
            lists: Vec::new(),
            text: Vec::new(),
            st: Vec::new(),
            paras: Vec::new(),
            in_para: false,
        };
        for t in tags {
            if !r.feed(self, t) {
                return false;
            }
        }
        if !r.stack.is_empty() {
            return false;
        }
        if !r.paras.is_empty() {
            self.p = Piece {
                text: r.text,
                st: r.st,
                paras: r.paras,
            };
            self.fix_lists();
        }
        true
    }
}

pub fn is_box(u: u16) -> bool {
    u == 0x2610 || u == 0x2611
}

fn label(marker: &str, n: u32, level: usize) -> String {
    let letter = |base: u8| {
        let (mut n, mut s) = (n, String::new());
        while n > 0 {
            n -= 1;
            s.insert(0, (base + (n % 26) as u8) as char);
            n /= 26;
        }
        s
    };
    match marker {
        "None" => String::new(),
        "Decimal" => format!("{n}."),
        "LowerLatin" => letter(b'a') + ".",
        "UpperLatin" => letter(b'A') + ".",
        "LowerRoman" => roman(n).to_lowercase() + ".",
        "UpperRoman" => roman(n) + ".",
        "Circle" => "○".into(),
        "Square" => "□".into(),
        "Box" => "■".into(),
        // вложенные точки — полые, чтобы уровни различались
        _ if level % 2 == 1 => "○".into(),
        _ => "•".into(),
    }
}

fn roman(mut n: u32) -> String {
    let mut s = String::new();
    for (v, r) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= v {
            s += r;
            n -= v;
        }
    }
    s
}

fn attrs(out: &mut String, s: &Style) {
    for (k, v) in s {
        *out += &format!(" {k}=\"");
        escape(out, v);
        out.push('"');
    }
}

fn escape(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '<' => *out += "&lt;",
            '>' => *out += "&gt;",
            '&' => *out += "&amp;",
            '"' => *out += "&quot;",
            // в XML такие знаки запрещены — C# не открыл бы заметку
            c if (c < ' ' && c != '\t') || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => out.push(c),
        }
    }
}

// ---------- разбор XML ----------

enum Token {
    Open(String, Vec<(String, String)>, bool),
    Close(String),
    Text(String),
}

fn unescape(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out += &rest[..i];
        let end = rest[i..].find(';')? + i;
        let c = match &rest[i + 1..end] {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            n => {
                let n = n.strip_prefix('#')?;
                let code = match n.strip_prefix('x') {
                    Some(h) => u32::from_str_radix(h, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(code)?
            }
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    Some(out + rest)
}

fn tokens(src: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut rest = src.trim_start_matches('\u{feff}');
    while !rest.is_empty() {
        let Some(tail) = rest.strip_prefix('<') else {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push(Token::Text(unescape(&rest[..end])?));
            rest = &rest[end..];
            continue;
        };
        if let Some(t) = tail.strip_prefix("!--") {
            rest = &t[t.find("-->")? + 3..];
        } else if let Some(t) = tail.strip_prefix("![CDATA[") {
            let e = t.find("]]>")?;
            out.push(Token::Text(t[..e].into()));
            rest = &t[e + 3..];
        } else if tail.starts_with('?') || tail.starts_with('!') {
            rest = &tail[tail.find('>')? + 1..];
        } else if let Some(t) = tail.strip_prefix('/') {
            let e = t.find('>')?;
            out.push(Token::Close(t[..e].trim().into()));
            rest = &t[e + 1..];
        } else {
            let (tag, r) = open_tag(tail)?;
            out.push(tag);
            rest = r;
        }
    }
    Some(out)
}

fn open_tag(s: &str) -> Option<(Token, &str)> {
    let stop = |c: char| c.is_whitespace() || matches!(c, '/' | '>' | '=');
    let e = s.find(stop)?;
    let (name, mut rest) = s.split_at(e);
    if name.is_empty() {
        return None;
    }
    let mut list = Vec::new();
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("/>") {
            return Some((Token::Open(name.into(), list, true), r));
        }
        if let Some(r) = rest.strip_prefix('>') {
            return Some((Token::Open(name.into(), list, false), r));
        }
        let e = rest.find(stop)?;
        let (key, r) = rest.split_at(e);
        let r = r.trim_start().strip_prefix('=')?.trim_start();
        let q = r.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let r = &r[1..];
        let e = r.find(q)?;
        if key.is_empty() {
            return None;
        }
        list.push((key.into(), unescape(&r[..e])?));
        rest = &r[e + 1..];
    }
}

struct Frame {
    name: String,
    style: Style,
}

struct OpenList {
    marker: String,
    /// в списке ещё не было пунктов
    fresh: bool,
    /// в пункте ещё не было абзацев
    head: bool,
}

struct Reader {
    stack: Vec<Frame>,
    lists: Vec<OpenList>,
    text: Vec<u16>,
    st: Vec<u16>,
    paras: Vec<Para>,
    in_para: bool,
}

impl Reader {
    fn feed(&mut self, d: &mut Doc, t: Token) -> bool {
        match t {
            Token::Text(s) => {
                let property = self.stack.last().is_none_or(|f| f.name.contains('.'));
                if self.in_para && !property {
                    let id = d.intern(self.stack.last().map(|f| f.style.clone()).unwrap_or_default());
                    let s = s.replace("\r\n", " ").replace(['\r', '\n'], " ");
                    self.put(&s, id);
                }
            }
            Token::Open(name, list, closed) => {
                self.open(d, &name, list);
                if closed {
                    self.close(&name);
                }
            }
            Token::Close(name) => {
                if self.stack.last().is_none_or(|f| f.name != name) {
                    return false;
                }
                self.close(&name);
            }
        }
        true
    }

    fn put(&mut self, s: &str, id: u16) {
        self.text.extend(s.encode_utf16());
        self.st.resize(self.text.len(), id);
    }

    fn open(&mut self, d: &mut Doc, name: &str, list: Vec<(String, String)>) {
        // свойства корня — это вид самого поля, а не заметки
        let mut style = self.stack.last().map(|f| f.style.clone()).unwrap_or_default();
        match name {
            "Bold" => Mark::Bold.set(&mut style, true),
            "Italic" => Mark::Italic.set(&mut style, true),
            "Underline" => Mark::Underline.set(&mut style, true),
            _ => {}
        }
        if !self.stack.is_empty() && !name.contains('.') {
            for (k, v) in &list {
                if !INLINE_ATTRS.contains(&k.as_str()) {
                    continue;
                }
                let usual = matches!(
                    (k.as_str(), v.as_str()),
                    ("FontWeight" | "FontStyle" | "FontStretch", "Normal")
                        | ("FontSize", "13")
                        | ("TextDecorations", "" | "None")
                        | ("BaselineAlignment", "Baseline")
                );
                if usual {
                    style.remove(k);
                } else {
                    style.insert(k.clone(), v.clone());
                }
            }
        }
        let attr = |k: &str| list.iter().find(|a| a.0 == k).map(|a| a.1.clone());
        match name {
            "Paragraph" => {
                if !self.paras.is_empty() {
                    self.put("\n", 0);
                }
                let level = self.lists.len();
                let item = self.lists.last_mut().map(|l| List {
                    marker: l.marker.clone(),
                    level: level - 1,
                    start: std::mem::take(&mut l.fresh),
                    cont: !std::mem::take(&mut l.head),
                });
                let attrs = list.iter().filter(|a| PARA_ATTRS.contains(&a.0.as_str())).cloned().collect();
                self.paras.push(Para { list: item, attrs });
                self.in_para = true;
            }
            "List" => self.lists.push(OpenList {
                marker: attr("MarkerStyle").unwrap_or("Disc".into()),
                fresh: true,
                head: true,
            }),
            "ListItem" => {
                if let Some(l) = self.lists.last_mut() {
                    l.head = true;
                }
            }
            "LineBreak" if self.in_para => {
                let id = d.intern(style.clone());
                self.put("\u{2028}", id);
            }
            "Run" if self.in_para => {
                if let Some(t) = attr("Text") {
                    let id = d.intern(style.clone());
                    self.put(&t, id);
                }
            }
            // <Run.TextDecorations><TextDecoration Location="Strikethrough"/>…
            "TextDecoration" => {
                let mark = match attr("Location").as_deref() {
                    Some("Strikethrough") => Some(Mark::Strike),
                    None | Some("Underline") => Some(Mark::Underline),
                    _ => None,
                };
                let n = self.stack.iter().rposition(|f| !f.name.contains('.') && !f.name.starts_with("TextDecoration"));
                if let (Some(m), Some(n)) = (mark, n) {
                    m.set(&mut self.stack[n].style, true);
                }
            }
            _ => {}
        }
        self.stack.push(Frame { name: name.into(), style });
    }

    fn close(&mut self, name: &str) {
        self.stack.pop();
        match name {
            "Paragraph" => self.in_para = false,
            "List" => {
                self.lists.pop();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(s: &str) -> Doc {
        Doc::load("", s)
    }

    fn typed(d: &mut Doc, s: &str) {
        for c in s.chars() {
            d.typed(c);
        }
    }

    /// Согласованность: стилей столько же, сколько знаков, абзацев — на один больше переводов строки.
    fn check(d: &Doc) {
        assert_eq!(d.p.text.len(), d.p.st.len());
        assert_eq!(d.p.paras.len(), d.bounds().len());
    }

    #[test]
    fn xaml_из_wpf() {
        let src = "<Section xmlns=\"http://schemas.microsoft.com/winfx/2006/xaml/presentation\" xml:space=\"preserve\" TextAlignment=\"Left\" FontSize=\"13\" Foreground=\"#FFEDEDF2\">\
            <Paragraph Margin=\"0,0,0,4\"><Run>Обычный </Run><Run FontWeight=\"Bold\">жир&amp;ный</Run><Run> </Run><Span FontStyle=\"Italic\"><Run Foreground=\"#FFFF0000\">крас\tный</Run></Span></Paragraph>\
            <List MarkerStyle=\"Decimal\"><ListItem><Paragraph><Run>раз</Run></Paragraph>\
            <List MarkerStyle=\"Disc\"><ListItem><Paragraph><Run>внутри</Run></Paragraph></ListItem></List></ListItem>\
            <ListItem><Paragraph><Run>два<Run.TextDecorations><TextDecoration Location=\"Strikethrough\" /></Run.TextDecorations></Run></Paragraph><Paragraph>ещё</Paragraph></ListItem></List>\
            <Paragraph><Run>а</Run><LineBreak /><Run>б</Run></Paragraph><Paragraph /></Section>";
        let d = Doc::load(src, "не читается");
        check(&d);
        assert_eq!(d.plain(), "Обычный жир&ный крас\tный\r\n1.\tраз\r\n○\tвнутри\r\n2.\tдва\r\nещё\r\nа\r\nб");
        let (a, b) = d.bounds()[0];
        let runs = d.runs(a, b);
        assert!(runs[0].2.is_empty() && Mark::Bold.on(runs[1].2));
        assert_eq!(runs[3].2.get("Foreground").map(String::as_str), Some("#FFFF0000"));
        assert!(Mark::Italic.on(runs[3].2));
        // туда и обратно — без потерь
        let again = Doc::load(&d.xaml(), "не читается");
        assert_eq!(again.p.text, d.p.text);
        assert_eq!(again.p.paras, d.p.paras);
        assert_eq!(again.xaml(), d.xaml());
    }

    #[test]
    fn сломанный_xaml() {
        for s in [
            "<Section>",
            "<Section><Paragraph></Section>",
            "просто & текст",
            "<a b=c/>",
            "<Section></Sect",
            "&#xZZ;",
            "<",
        ] {
            assert_eq!(Doc::load(s, "запас").plain(), "запас", "{s}");
        }
        assert_eq!(Doc::load("", "раз\r\nдва\n").plain(), "раз\r\nдва");
    }

    #[test]
    fn набор_и_оформление() {
        let mut d = Doc::new();
        d.toggle(Mark::Bold);
        typed(&mut d, "жир");
        assert!(d.has(Mark::Bold));
        d.typed('\r');
        typed(&mut d, "тоже");
        assert!(d.has(Mark::Bold), "новый абзац продолжает оформление");
        d.toggle(Mark::Bold);
        d.typed('!');
        assert!(!d.has(Mark::Bold));
        d.select(0, 3);
        d.toggle(Mark::Strike);
        d.toggle(Mark::Underline);
        assert!(d.has(Mark::Strike) && d.has(Mark::Underline) && d.has(Mark::Bold));
        d.toggle(Mark::Strike);
        assert!(!d.has(Mark::Strike) && d.has(Mark::Underline));
        // выделение частью жирное — первое нажатие делает жирным всё
        d.select(0, d.units().len());
        assert!(!d.has(Mark::Bold));
        d.toggle(Mark::Bold);
        assert!(d.has(Mark::Bold));
        check(&d);
        assert!(d.undo() && !d.has(Mark::Bold));
        assert!(d.redo() && d.has(Mark::Bold));
    }

    #[test]
    fn списки() {
        let mut d = doc("раз\nдва\nтри");
        d.select(0, d.units().len());
        d.toggle_list("Decimal");
        assert_eq!(d.labels(), ["1.", "2.", "3."]);
        d.go(d.units().len(), false);
        d.typed('\r');
        assert_eq!(d.labels().last().unwrap(), "4.");
        assert!(d.indent());
        assert_eq!(d.labels().last().unwrap(), "1.");
        assert!(!d.indent(), "глубже одного уровня под пунктом нельзя");
        // Enter в пустом пункте — ещё один пункт; Backspace — на уровень выше, потом конец списка
        d.typed('\r');
        assert_eq!(d.labels().last().unwrap(), "2.");
        assert_eq!(d.paras().len(), 5);
        d.erase(false, false);
        assert_eq!(d.labels().last().unwrap(), "4.");
        d.erase(false, false);
        assert_eq!(d.labels().last().unwrap(), "");
        d.erase(false, false);
        assert_eq!(d.paras().len(), 4);
        // пустой вложенный пункт: метка, ещё метка, сама строка
        (0..3).for_each(|_| assert!(d.erase(false, false)));
        assert_eq!(d.paras().len(), 3);
        // Backspace в начале пункта убирает метку, но не текст
        d.go(0, false);
        assert!(d.erase(false, false));
        assert_eq!(d.plain(), "раз\r\n1.\tдва\r\n2.\tтри");
        d.toggle_list("Disc");
        assert_eq!(d.labels()[0], "•");
        d.toggle_list("Disc");
        assert_eq!(d.labels()[0], "");
        check(&d);
        let again = Doc::load(&d.xaml(), "");
        assert_eq!(again.p.paras, d.p.paras);
    }

    #[test]
    fn правка_через_абзацы() {
        let mut d = doc("раз\nдва\nтри");
        d.select(1, 9);
        assert!(d.erase(true, false));
        assert_eq!(d.plain(), "рри");
        check(&d);
        d.insert("a\r\nb\rc");
        assert_eq!(d.plain(), "рa\r\nb\r\ncри");
        check(&d);
        assert!(d.undo());
        assert_eq!(d.plain(), "рри");
        d.line_break();
        assert_eq!(d.paras().len(), 1);
        assert_eq!(d.plain(), "р\r\nри");
    }

    #[test]
    fn копия_с_оформлением() {
        let mut a = doc("один два\nтри");
        a.select(5, 12);
        a.toggle(Mark::Italic);
        assert_eq!(a.selected(), "два\r\nтри");
        let part = a.copy();
        let mut b = doc("[]");
        b.go(1, false);
        b.paste(part);
        assert_eq!(b.plain(), "[два\r\nтри]");
        b.select(1, 4);
        assert!(b.has(Mark::Italic));
        check(&b);
    }

    #[test]
    fn галочки() {
        let mut d = doc("хлеб\nмолоко");
        d.go(7, false);
        d.toggle_check();
        assert_eq!((d.plain().as_str(), d.caret), ("хлеб\r\n☐ молоко", 9));
        assert_eq!(d.line(), "молоко");
        assert!(d.check(1) && d.plain().contains('☑'));
        assert!(!d.check(0) && !d.check(7));
        d.toggle_check();
        assert_eq!((d.plain().as_str(), d.caret), ("хлеб\r\nмолоко", 7));
        // Enter продолжает список дел и после пустого; Backspace убирает кружок целиком
        d.toggle_check();
        d.go(13, false);
        d.typed('\n');
        assert_eq!(d.plain(), "хлеб\r\n☐ молоко\r\n☐ ");
        d.typed('\n');
        assert_eq!(d.plain(), "хлеб\r\n☐ молоко\r\n☐ \r\n☐ ");
        d.erase(false, false);
        // последняя строка пуста — в простом тексте её не видно
        assert_eq!((d.plain().as_str(), d.paras().len()), ("хлеб\r\n☐ молоко\r\n☐ ", 4));
        // курсор не встаёт внутрь и левее кружка; влево от начала дела — конец строки выше
        d.go(5, false);
        assert_eq!((d.caret, d.left(false), d.left(true)), (7, 4, 4));
        // Delete в конце строки не затаскивает кружок в середину
        d.go(4, false);
        d.erase(true, false);
        assert_eq!(d.plain(), "хлебмолоко\r\n☐ ");
        // несколько строк сразу; точка вместо кружка
        let mut d = doc("раз\nдва");
        d.select(0, 7);
        d.toggle_check();
        assert_eq!((d.plain().as_str(), d.sel()), ("☐ раз\r\n☐ два", (2, 11)));
        d.toggle_list("Disc");
        assert_eq!((d.labels(), d.units().len()), (vec!["•".to_string(), "•".to_string()], 7));
        d.toggle_check();
        assert_eq!(d.labels(), ["", ""]);
        check(&d);
    }

    #[test]
    fn метки() {
        assert_eq!(label("LowerLatin", 28, 0), "ab.");
        assert_eq!(label("UpperRoman", 1994, 0), "MCMXCIV.");
    }
}
