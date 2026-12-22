//! Текст поля ввода: курсор, выделение, отмена. Без рисования и без Windows (рисует `edit.rs`).
//! Хранится в UTF-16 — позиции совпадают с позициями DirectWrite.

use crate::texttools;

const UNDO_MAX: usize = 100;

#[derive(Clone, PartialEq)]
struct Snap {
    text: Vec<u16>,
    caret: usize,
    anchor: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Last {
    Typing,
    Erasing,
    Other,
}

pub struct TextBuf {
    text: Vec<u16>,
    pub caret: usize,
    pub anchor: usize,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    last: Last,
    /// растёт при каждой правке — по нему видно, что раскладку пора пересобрать
    pub rev: u64,
}

fn space(u: u16) -> bool {
    char::from_u32(u as u32).is_some_and(char::is_whitespace)
}

fn wordy(u: u16) -> bool {
    // половинки эмодзи считаем частью слова
    u == b'_' as u16 || (0xD800..0xE000).contains(&u) || char::from_u32(u as u32).is_some_and(char::is_alphanumeric)
}

/// Следующая граница видимого символа.
pub fn next(text: &[u16], i: usize) -> usize {
    let tail = &text[i..text.len().min(i + 64)];
    let s = String::from_utf16_lossy(tail);
    i + texttools::clusters(&s).first().map_or(0, |c| c.encode_utf16().count())
}

pub fn prev(text: &[u16], i: usize) -> usize {
    let mut from = i.saturating_sub(64);
    // не начинать посреди пары
    if from > 0 && (0xDC00..0xE000).contains(&text[from]) {
        from -= 1;
    }
    let s = String::from_utf16_lossy(&text[from..i]);
    i - texttools::clusters(&s).last().map_or(0, |c| c.encode_utf16().count())
}

pub fn word_left(text: &[u16], mut i: usize) -> usize {
    while i > 0 && space(text[i - 1]) {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let w = wordy(text[i - 1]);
    while i > 0 && !space(text[i - 1]) && wordy(text[i - 1]) == w {
        i -= 1;
    }
    i
}

pub fn word_right(text: &[u16], mut i: usize) -> usize {
    let n = text.len();
    if i < n && !space(text[i]) {
        let w = wordy(text[i]);
        while i < n && !space(text[i]) && wordy(text[i]) == w {
            i += 1;
        }
    }
    while i < n && space(text[i]) {
        i += 1;
    }
    i
}

/// Слово под позицией (двойной клик).
pub fn word_at(text: &[u16], pos: usize) -> (usize, usize) {
    let (mut a, mut b) = (pos.min(text.len()), pos.min(text.len()));
    while a > 0 && wordy(text[a - 1]) {
        a -= 1;
    }
    while b < text.len() && wordy(text[b]) {
        b += 1;
    }
    if a == b {
        b = next(text, b);
    }
    (a, b)
}

impl TextBuf {
    pub fn new() -> Self {
        Self {
            text: Vec::new(),
            caret: 0,
            anchor: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            last: Last::Other,
            rev: 0,
        }
    }

    pub fn units(&self) -> &[u16] {
        &self.text
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn sel(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> String {
        let (a, b) = self.sel();
        String::from_utf16_lossy(&self.text[a..b])
    }

    fn snap(&self) -> Snap {
        Snap {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        }
    }

    /// Запомнить состояние перед правкой. Набор подряд — одна отмена, а не по букве.
    fn remember(&mut self, kind: Last) {
        self.redo.clear();
        if kind == Last::Other || kind != self.last {
            self.undo.push(self.snap());
            if self.undo.len() > UNDO_MAX {
                self.undo.remove(0);
            }
        }
        self.last = kind;
    }

    fn splice(&mut self, a: usize, b: usize, new: &[u16]) {
        self.text.splice(a..b, new.iter().copied());
        self.caret = a + new.len();
        self.anchor = self.caret;
        self.rev += 1;
    }

    /// Набранный символ (вместо выделения).
    pub fn typed(&mut self, c: char) {
        let s = if c == '\r' || c == '\n' { "\r\n".to_string() } else { c.to_string() };
        let (a, b) = self.sel();
        // пробел и перенос заканчивают шаг отмены — отменяется по слову
        let fresh = a != b || c.is_whitespace();
        self.remember(if fresh { Last::Other } else { Last::Typing });
        self.last = Last::Typing;
        let u: Vec<u16> = s.encode_utf16().collect();
        self.splice(a, b, &u);
    }

    /// Вставить текст вместо выделения. `select` — оставить вставленное выделенным.
    pub fn insert(&mut self, s: &str, select: bool) {
        let (a, b) = self.sel();
        self.remember(Last::Other);
        let u: Vec<u16> = s.encode_utf16().collect();
        self.splice(a, b, &u);
        if select {
            self.anchor = a;
        }
    }

    /// Заменить весь текст, курсор — в начало (как `TextBox.Text = …`). Отменяется.
    pub fn set(&mut self, s: &str) {
        self.remember(Last::Other);
        let u: Vec<u16> = s.encode_utf16().collect();
        self.splice(0, self.text.len(), &u);
        self.caret = 0;
        self.anchor = 0;
    }

    /// Backspace / Delete; с Ctrl — по слову. `false` — удалять нечего.
    pub fn erase(&mut self, forward: bool, word: bool) -> bool {
        let (mut a, mut b) = self.sel();
        let had = a != b;
        if !had {
            match (forward, word) {
                (false, false) => a = self.prev(a),
                (false, true) => a = self.word_left(a),
                (true, false) => b = self.next(b),
                (true, true) => b = self.word_right(b),
            }
        }
        if a == b {
            return false;
        }
        self.remember(if had || word { Last::Other } else { Last::Erasing });
        self.splice(a, b, &[]);
        true
    }

    fn restore(&mut self, s: Snap) {
        self.text = s.text;
        self.caret = s.caret;
        self.anchor = s.anchor;
        self.last = Last::Other;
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

    /// Поставить курсор; `keep` — тянуть выделение (Shift, мышь).
    pub fn go(&mut self, pos: usize, keep: bool) {
        self.caret = pos.min(self.text.len());
        if !keep {
            self.anchor = self.caret;
        }
        self.last = Last::Other;
    }

    pub fn select_all(&mut self) {
        self.go(0, false);
        self.go(self.text.len(), true);
    }

    /// Выделить слово под позицией (двойной клик).
    pub fn select_word(&mut self, pos: usize) {
        let (a, b) = word_at(&self.text, pos);
        self.go(a, false);
        self.go(b, true);
    }

    pub fn next(&self, i: usize) -> usize {
        next(&self.text, i)
    }

    pub fn prev(&self, i: usize) -> usize {
        prev(&self.text, i)
    }

    pub fn word_left(&self, i: usize) -> usize {
        word_left(&self.text, i)
    }

    pub fn word_right(&self, i: usize) -> usize {
        word_right(&self.text, i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(s: &str) -> TextBuf {
        let mut b = TextBuf::new();
        for c in s.chars() {
            b.typed(c);
        }
        b
    }

    #[test]
    fn набор_и_отмена_по_словам() {
        let mut b = buf("раз два");
        assert_eq!(b.text(), "раз два");
        b.undo();
        assert_eq!(b.text(), "раз");
        b.undo();
        assert_eq!(b.text(), "");
        assert!(!b.undo());
        b.redo();
        b.redo();
        assert_eq!(b.text(), "раз два");
        assert!(!b.redo());
    }

    #[test]
    fn символы_целиком() {
        let mut b = buf("a👍🏽");
        assert!(b.erase(false, false));
        assert_eq!(b.text(), "a");
        let mut b = buf("а\nб");
        assert_eq!(b.text(), "а\r\nб");
        b.go(1, false);
        assert_eq!(b.next(1), 3);
        assert_eq!(b.prev(3), 1);
        b.erase(true, false);
        assert_eq!(b.text(), "аб");
        assert_eq!(b.next(2), 2);
        assert_eq!(b.prev(0), 0);
    }

    #[test]
    fn выделение() {
        let mut b = buf("один два, три");
        b.select_word(6);
        assert_eq!(b.selected(), "два");
        b.insert("2", true);
        assert_eq!(b.text(), "один 2, три");
        assert_eq!(b.selected(), "2");
        b.go(0, false);
        assert_eq!(b.word_right(0), 5);
        assert_eq!(b.word_left(5), 0);
        b.select_all();
        b.erase(false, false);
        assert!(b.is_empty());
        b.undo();
        assert_eq!(b.text(), "один 2, три");
    }
}
