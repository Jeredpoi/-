//! Инструменты «Главной» над снятым куском экрана: текст, QR-код, цвет — как `Tools` и `ScreenTools` в C#.
//! Работают в потоке снимка, итог возвращают словами для плашки.

use std::time::Duration;

use crate::clip;
use crate::media::wait;
use crate::shots::{Said, Shot};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::HWND;
use windows::core::Result;

pub const SCAN: &str =
    "M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16M8.5 9h7M12 9v7";
const QR: &str = "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h2.5v2.5H14zM17.5 17.5H20V20h-2.5zM7 7h.01M17 7h.01M7 17h.01";
const PIPETTE: &str = "M14.5 6.5l3-3a2.1 2.1 0 0 1 3 3l-3 3M12.5 5.5l6 6M14 8.5L5.5 17v1.5H7l8.5-8.5M5.5 18.5L4 20";

fn said(ok: bool, icon: &'static str, title: &str, sub: impl Into<String>) -> Said {
    Said {
        title: title.into(),
        sub: sub.into(),
        icon,
        ok,
        swatch: None,
    }
}

/// Текст с экрана → в буфер.
pub fn ocr(main: HWND, shot: &Shot) -> Said {
    let readers = readers();
    if readers.is_empty() {
        return said(
            false,
            SCAN,
            "Нет языка для распознавания",
            "Добавь язык в Параметры Windows → Язык, чтобы текст читался с экрана",
        );
    }
    let text = match recognize(&readers, shot) {
        Ok(t) => t,
        Err(e) => {
            crate::journal::warn("ocr", &format!("не распознано ({})", e.code()));
            return said(false, SCAN, "Не удалось распознать текст", "Попробуй выделить область поменьше");
        }
    };
    if text.trim().is_empty() {
        return said(false, SCAN, "Текст не найден", "Выдели текст целиком, с небольшим полем вокруг");
    }
    let n = text.chars().count();
    if !clip::copy_text(main, &text) {
        return said(false, SCAN, "Текст не скопировался", "Буфер обмена занят другой программой — попробуй ещё раз");
    }
    let flat = text.replace(['\r', '\n'], " ");
    said(true, SCAN, "Текст распознан", format!("Скопировано · {n} симв. · {flat}"))
}

/// Распознаватели: русский читает и латиницу, но хуже, поэтому английский — вторым мнением.
fn readers() -> Vec<(bool, OcrEngine)> {
    let mut out: Vec<(bool, OcrEngine)> = Vec::new();
    let mut tags = Vec::new();
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        for l in &list {
            let tag = l.LanguageTag().map(|t| t.to_string_lossy().to_lowercase()).unwrap_or_default();
            tags.push(tag.clone());
            let ru = tag.starts_with("ru");
            if (ru || tag.starts_with("en"))
                && !out.iter().any(|o| o.0 == ru)
                && let Ok(e) = OcrEngine::TryCreateFromLanguage(&l)
            {
                out.push((ru, e));
            }
        }
    }
    out.sort_by_key(|o| !o.0);
    if out.is_empty()
        && let Ok(e) = OcrEngine::TryCreateFromUserProfileLanguages()
    {
        out.push((false, e));
    }
    crate::journal::debug("ocr", &format!("языки: {}", tags.join(", ")));
    out
}

/// Строка текста и где она стоит, в точках снимка.
struct Line {
    text: String,
    top: f64,
    bottom: f64,
    left: f64,
    right: f64,
}

/// Высота слов, при которой Windows читает лучше всего.
const WORD_H: f64 = 34.0;

fn recognize(readers: &[(bool, OcrEngine)], shot: &Shot) -> Result<String> {
    let max = OcrEngine::MaxImageDimension().unwrap_or(10_000) as f64;
    let side = shot.w.max(shot.h) as f64;
    // больше 14 млн точек не читаем: долго, а лучше уже не станет
    let limit = (max / side).min((14e6 / (shot.w as f64 * shot.h as f64)).sqrt());
    let page = clean(shot);
    let main = &readers[0].1;
    let k = 2f64.min(limit);
    let (mut lines, high) = read(main, &page, k)?;
    let mut best = k;
    // первый проход показал, какого размера буквы, — второй читает их в удобном размере
    let want = if high > 0.0 { (k * WORD_H / high).clamp(0.5, 6.0) } else { 4.0 }.min(limit);
    if !(0.8..1.25).contains(&(want / k)) {
        let (again, _) = read(main, &page, want)?;
        if weight(&again) >= weight(&lines) {
            (lines, best) = (again, want);
        }
    }
    // пусто — пробуем исходную картинку: цветной текст мог слиться с фоном
    if lines.is_empty() {
        (lines, _) = read(main, shot, best)?;
    }
    if let (true, Some((false, en))) = (readers[0].0, readers.get(1)) {
        let other = read(en, &page, best).map(|r| r.0).unwrap_or_default();
        lines = agree(lines, other);
    }
    crate::journal::debug(
        "ocr",
        &format!("{}×{}, буквы {high:.0}, увеличение {best:.1}, строк {}", shot.w, shot.h, lines.len()),
    );
    let text: Vec<String> = lines.iter().map(|l| tidy(&l.text)).collect();
    Ok(text.join("\r\n").trim().to_string())
}

/// Прочитать картинку, увеличенную в `k` раз: строки и обычная высота слова.
fn read(engine: &OcrEngine, shot: &Shot, k: f64) -> Result<(Vec<Line>, f64)> {
    let big;
    let s = if (k - 1.0).abs() < 0.01 {
        shot
    } else {
        big = scale(shot, k);
        &big
    };
    let w = DataWriter::new()?;
    w.WriteBytes(&s.bgra)?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&w.DetachBuffer()?, BitmapPixelFormat::Bgra8, s.w as i32, s.h as i32)?;
    let res = wait(&engine.RecognizeAsync(&bmp)?, Duration::from_secs(20))?;
    let (mut lines, mut high) = (Vec::new(), Vec::new());
    for l in res.Lines()? {
        let mut line = Line {
            text: l.Text()?.to_string_lossy(),
            top: f64::MAX,
            bottom: 0.0,
            left: f64::MAX,
            right: 0.0,
        };
        for w in l.Words()? {
            let r = w.BoundingRect()?;
            let (x, y, w, h) = (r.X as f64 / k, r.Y as f64 / k, r.Width as f64 / k, r.Height as f64 / k);
            high.push(h * k);
            line.top = line.top.min(y);
            line.bottom = line.bottom.max(y + h);
            line.left = line.left.min(x);
            line.right = line.right.max(x + w);
        }
        lines.push(line);
    }
    high.sort_by(f64::total_cmp);
    let mid = high.get(high.len() / 2).copied().unwrap_or(0.0);
    Ok((lines, mid))
}

/// Сколько букв и цифр прочитано.
fn weight(lines: &[Line]) -> usize {
    lines.iter().map(|l| l.text.chars().filter(|c| c.is_alphanumeric()).count()).sum()
}

fn cyrillic(c: char) -> bool {
    matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')
}

/// Строку без русских букв берём у английского распознавателя.
fn agree(ru: Vec<Line>, en: Vec<Line>) -> Vec<Line> {
    ru.into_iter()
        .map(|mut l| {
            let all = l.text.chars().filter(|c| c.is_alphabetic()).count();
            let own = l.text.chars().filter(|c| cyrillic(*c)).count();
            if all == 0 || own * 5 > all {
                return l;
            }
            let same = en.iter().find(|e| {
                let lap = |a0: f64, a1: f64, b0: f64, b1: f64| (a1.min(b1) - a0.max(b0)) / (a1 - a0).max(b1 - b0).max(1.0);
                lap(l.top, l.bottom, e.top, e.bottom) > 0.6 && lap(l.left, l.right, e.left, e.right) > 0.8
            });
            if let Some(e) = same {
                l.text.clone_from(&e.text);
            }
            l
        })
        .collect()
}

const LOOKS: [(char, char); 21] = [
    ('a', 'а'),
    ('c', 'с'),
    ('e', 'е'),
    ('o', 'о'),
    ('p', 'р'),
    ('x', 'х'),
    ('y', 'у'),
    ('k', 'к'),
    ('A', 'А'),
    ('B', 'В'),
    ('C', 'С'),
    ('E', 'Е'),
    ('H', 'Н'),
    ('K', 'К'),
    ('M', 'М'),
    ('O', 'О'),
    ('P', 'Р'),
    ('T', 'Т'),
    ('X', 'Х'),
    ('Y', 'У'),
    ('u', 'и'),
];

/// Буквы-двойники внутри слова: «Пpивет» с латинской «p» и «1О0» с буквой вместо нуля.
fn tidy(line: &str) -> String {
    let fix = |w: &str| -> String {
        let ru = w.chars().filter(|c| cyrillic(*c)).count();
        let en = w.chars().filter(char::is_ascii_alphabetic).count();
        let num = w.chars().filter(char::is_ascii_digit).count();
        let zero = |c: char| "оОoO".contains(c);
        if num > 0 && w.chars().all(|c| !c.is_alphabetic() || zero(c)) {
            return w.chars().map(|c| if zero(c) { '0' } else { c }).collect();
        }
        if ru == 0 || en == 0 || ru == en {
            return w.into();
        }
        w.chars()
            .map(|c| {
                let twin = LOOKS.iter().find(|l| if ru > en { l.0 == c } else { l.1 == c });
                twin.map_or(c, |l| if ru > en { l.1 } else { l.0 })
            })
            .collect()
    };
    // «Wi-Fi-роутер»: части через дефис смотрим отдельно
    let word = |w: &str| w.split('-').map(fix).collect::<Vec<_>>().join("-");
    line.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

/// Серая картинка: тёмные буквы на светлом, контраст растянут на всю шкалу.
fn clean(s: &Shot) -> Shot {
    let mut g = Gray::of(s);
    let mut n = [0usize; 256];
    g.px.iter().for_each(|v| n[*v as usize] += 1);
    let cut = g.px.len() / 200;
    let edge = |mut it: Box<dyn Iterator<Item = usize>>| {
        let mut sum = 0;
        it.find(|&i| {
            sum += n[i];
            sum > cut
        })
        .unwrap_or(0) as f32
    };
    let (lo, hi) = (edge(Box::new(0..256)), edge(Box::new((0..256).rev())));
    let t = g.split(0, 255);
    // букв на странице меньше, чем фона: тёмного больше — значит, фон тёмный
    let dark = g.px.iter().filter(|v| **v <= t).count() * 2 > g.px.len();
    if hi - lo > 8.0 {
        g.px.iter_mut().for_each(|v| {
            let x = ((*v as f32 - lo) / (hi - lo) * 255.0).clamp(0.0, 255.0) as u8;
            *v = if dark { 255 - x } else { x };
        });
    }
    Shot {
        w: s.w,
        h: s.h,
        bgra: g.px.iter().flat_map(|&v| [v, v, v, 255]).collect(),
    }
}

/// Масштаб: вверх — плавно, вниз — среднее по соседям.
fn scale(s: &Shot, k: f64) -> Shot {
    let (w, h) = (((s.w as f64 * k) as u32).max(1), ((s.h as f64 * k) as u32).max(1));
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    let at = |x: u32, y: u32, c: usize| s.bgra[((y * s.w + x) * 4) as usize + c] as f32;
    for y in 0..h {
        let fy = ((y as f64 + 0.5) / k - 0.5).clamp(0.0, s.h as f64 - 1.0);
        let (y0, ty) = (fy as u32, fy.fract() as f32);
        let y1 = (y0 + 1).min(s.h - 1);
        for x in 0..w {
            let fx = ((x as f64 + 0.5) / k - 0.5).clamp(0.0, s.w as f64 - 1.0);
            let (x0, tx) = (fx as u32, fx.fract() as f32);
            let x1 = (x0 + 1).min(s.w - 1);
            for c in 0..3 {
                let top = at(x0, y0, c) * (1.0 - tx) + at(x1, y0, c) * tx;
                let bot = at(x0, y1, c) * (1.0 - tx) + at(x1, y1, c) * tx;
                bgra.push((top * (1.0 - ty) + bot * ty).round() as u8);
            }
            bgra.push(255);
        }
    }
    Shot { w, h, bgra }
}

/// QR-код → в буфер.
pub fn qr(main: HWND, shot: &Shot) -> Said {
    let Some(text) = read_qr(shot) else {
        return said(false, QR, "QR-код не найден", "Выдели код целиком, с небольшим полем");
    };
    if !clip::copy_text(main, &text) {
        return said(
            false,
            QR,
            "QR прочитан, но не скопировался",
            "Буфер обмена занят другой программой — попробуй ещё раз",
        );
    }
    let url = text.starts_with("http://") || text.starts_with("https://");
    let title = if url {
        "Ссылка из QR скопирована"
    } else {
        "QR прочитан и скопирован"
    };
    said(true, QR, title, text)
}

/// Серая картинка: один байт на точку.
struct Gray {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Gray {
    fn of(s: &Shot) -> Self {
        let px = |p: &[u8; 4]| ((p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8) as u8;
        Self {
            w: s.w as usize,
            h: s.h as usize,
            px: s.bgra.as_chunks::<4>().0.iter().map(px).collect(),
        }
    }

    fn map(&self, f: impl Fn(u8) -> u8) -> Self {
        Self {
            w: self.w,
            h: self.h,
            px: self.px.iter().map(|v| f(*v)).collect(),
        }
    }

    /// Порог Оцу среди точек яркости `lo..=hi`: всё, что не ярче, — тёмное.
    fn split(&self, lo: u8, hi: u8) -> u8 {
        let mut n = [0f64; 256];
        for v in self.px.iter().filter(|v| (lo..=hi).contains(*v)) {
            n[*v as usize] += 1.0;
        }
        let all: f64 = n.iter().sum();
        let sum: f64 = n.iter().enumerate().map(|(i, c)| i as f64 * c).sum();
        let (mut best, mut at, mut wb, mut sb) = (0.0, 0u8, 0.0, 0.0);
        for (i, c) in n.iter().enumerate() {
            wb += c;
            sb += i as f64 * c;
            if wb > 0.0 && wb < all {
                let d = sb / wb - (sum - sb) / (all - wb);
                let v = wb * (all - wb) * d * d;
                if v > best {
                    (best, at) = (v, i as u8);
                }
            }
        }
        at
    }

    /// Белое поле вокруг: код бывает выделен впритык.
    fn padded(&self, p: usize) -> Self {
        let (w, h) = (self.w + 2 * p, self.h + 2 * p);
        let mut px = vec![255u8; w * h];
        for (y, row) in self.px.chunks_exact(self.w).enumerate() {
            let from = (y + p) * w + p;
            px[from..from + self.w].copy_from_slice(row);
        }
        Self { w, h, px }
    }

    /// Среднее по квадрату со стороной 2r+1.
    fn blurred(&self, r: usize) -> Self {
        // проход по строкам с поворотом; два поворота возвращают картинку на место
        let pass = |w: usize, h: usize, px: &[u8]| {
            let mut out = vec![0u8; w * h];
            for (y, row) in px.chunks_exact(w).enumerate() {
                let at = |i: isize| row[i.clamp(0, w as isize - 1) as usize] as u32;
                let r = r as isize;
                let mut sum: u32 = (-r..=r).map(at).sum();
                for x in 0..w {
                    out[x * h + y] = (sum / (2 * r as u32 + 1)) as u8;
                    let x = x as isize;
                    sum = sum + at(x + r + 1) - at(x - r);
                }
            }
            out
        };
        let turned = pass(self.w, self.h, &self.px);
        Self {
            w: self.w,
            h: self.h,
            px: pass(self.h, self.w, &turned),
        }
    }

    fn scaled(&self, k: f64) -> Self {
        let (w, h) = (((self.w as f64 * k) as usize).max(1), ((self.h as f64 * k) as usize).max(1));
        let at = |x: isize, y: isize| {
            let (x, y) = (x.clamp(0, self.w as isize - 1) as usize, y.clamp(0, self.h as isize - 1) as usize);
            self.px[y * self.w + x] as f32
        };
        // вниз — усредняем, иначе тонкие клетки пропадут
        let r = (0.5 / k - 0.5).max(0.0).ceil() as isize;
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let fy = ((y as f64 + 0.5) / k - 0.5).max(0.0);
            for x in 0..w {
                let fx = ((x as f64 + 0.5) / k - 0.5).max(0.0);
                let (x0, y0) = (fx as isize, fy as isize);
                let v = if r > 0 {
                    let sum: f32 = (-r..=r).flat_map(|j| (-r..=r).map(move |i| (i, j))).map(|(i, j)| at(x0 + i, y0 + j)).sum();
                    sum / ((2 * r + 1) * (2 * r + 1)) as f32
                } else {
                    let (tx, ty) = (fx.fract() as f32, fy.fract() as f32);
                    let row = |y: isize| at(x0, y) * (1.0 - tx) + at(x0 + 1, y) * tx;
                    row(y0) * (1.0 - ty) + row(y0 + 1) * ty
                };
                px.push(v as u8);
            }
        }
        Self { w, h, px }
    }

    fn code(&self) -> Option<String> {
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(self.w, self.h, |x, y| self.px[y * self.w + x]);
        img.detect_grids().iter().find_map(|g| g.decode().ok().map(|d| d.1).filter(|t| !t.is_empty()))
    }
}

/// Код бывает светлым на тёмном, цветным, мелким, с круглыми точками и без поля вокруг — перебираем, пока не прочтётся.
fn read_qr(s: &Shot) -> Option<String> {
    let g = Gray::of(s);
    if let Some(t) = g.code().or_else(|| g.map(|v| 255 - v).code()) {
        return Some(t);
    }
    let side = g.w.min(g.h) as f64;
    for want in [500.0, 300.0, 800.0, 1200.0] {
        // весь экран не раздуваем, крошечный код не увеличиваем без меры
        let k = want / side;
        if k > 8.0 || g.w.max(g.h) as f64 * k > 4000.0 {
            continue;
        }
        let big = g.scaled(k);
        for invert in [false, true] {
            let base = if invert { big.map(|v| 255 - v) } else { big.map(|v| v) };
            for r in [0, 2] {
                let soft = if r > 0 { base.blurred(r) } else { base.map(|v| v) };
                // фон окна, поле кода и сами клетки — три яркости: порог нужен между двумя последними
                let t = soft.split(0, 255);
                for t in [t, soft.split(t.saturating_add(1), 255), soft.split(0, t)] {
                    if let Some(s) = soft.map(|v| if v > t { 255 } else { 0 }).padded(24).code() {
                        return Some(s);
                    }
                }
                if let Some(s) = soft.padded(24).code() {
                    return Some(s);
                }
            }
        }
    }
    None
}

/// Цвет под пипеткой → в буфер.
pub fn color(main: HWND, shot: &Shot) -> Said {
    let (b, g, r) = (shot.bgra[0], shot.bgra[1], shot.bgra[2]);
    let hex = crate::capture::hex(b, g, r);
    if !clip::copy_text(main, &hex) {
        return said(
            false,
            PIPETTE,
            "Цвет не скопировался",
            "Буфер обмена занят другой программой — попробуй ещё раз",
        );
    }
    Said {
        swatch: Some((r, g, b)),
        ..said(true, PIPETTE, &hex, format!("rgb({r}, {g}, {b}) · скопировано"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn масштаб() {
        let s = Shot {
            w: 2,
            h: 1,
            bgra: vec![0, 0, 0, 255, 200, 200, 200, 255],
        };
        let b = scale(&s, 2.0);
        assert_eq!((b.w, b.h), (4, 2));
        assert_eq!([b.bgra[0], b.bgra[4], b.bgra[8], b.bgra[12]], [0, 50, 150, 200]);
    }

    /// Цветной код без поля вокруг на тёмном окне: раньше не читался.
    #[test]
    fn трудный_код() {
        let text = "https://t.me/isle_app";
        let m = crate::qr::encode(text).unwrap();
        let n = m.size;
        let (cell, pad) = (4usize, 30usize);
        let side = (n + 2) * cell + pad * 2;
        let mut bgra = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let at = |v: usize| (v >= pad && v < side - pad).then(|| (v - pad) / cell);
                let c: [u8; 3] = match (at(x), at(y)) {
                    (Some(x), Some(y)) if (1..=n).contains(&x) && (1..=n).contains(&y) && m.dark[(y - 1) * n + x - 1] => [220, 120, 70],
                    (Some(_), Some(_)) => [255, 240, 235],
                    _ => [30, 24, 24],
                };
                bgra.extend([c[0], c[1], c[2], 255]);
            }
        }
        let (w, h) = (side as u32, side as u32);
        assert_eq!(read_qr(&Shot { w, h, bgra }).as_deref(), Some(text));
    }

    #[test]
    fn двойники_букв() {
        assert_eq!(tidy("Пpивет, Wi-Fi 1О0 руб"), "Привет, Wi-Fi 100 руб");
        assert_eq!(tidy("sоme text и ещё"), "some text и ещё");
    }

    #[test]
    fn светлый_текст_на_тёмном() {
        let mut bgra = vec![30u8; 20 * 20 * 4];
        bgra[..40].fill(200);
        let c = clean(&Shot { w: 20, h: 20, bgra });
        assert_eq!((c.bgra[0], c.bgra[4 * 399]), (0, 255));
    }

    #[test]
    fn пустая_картинка_без_кода() {
        let s = Shot {
            w: 40,
            h: 40,
            bgra: vec![255; 40 * 40 * 4],
        };
        assert_eq!(read_qr(&s), None);
    }
}
