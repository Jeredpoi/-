//! Инструменты «Главной» над снятым куском экрана: текст, QR-код, цвет — как `Tools` и `ScreenTools` в C#.
//! Работают в потоке снимка, итог возвращают словами для плашки.

use crate::clip;
use crate::ocr::{Pic, Reader};
use crate::shots::{Said, Shot};
use windows::Win32::Foundation::HWND;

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
    let began = std::time::Instant::now();
    let pic = Pic {
        w: shot.w as usize,
        h: shot.h as usize,
        bgra: &shot.bgra,
    };
    // модели живут в памяти, только пока читают
    let text = match Reader::new().and_then(|r| r.read(&pic)) {
        Ok(t) => {
            let (ms, lines) = (began.elapsed().as_millis(), t.lines().count());
            crate::journal::debug("ocr", &format!("{}×{}, строк {lines}, {ms} мс", shot.w, shot.h));
            t
        }
        Err(e) => {
            crate::journal::warn("ocr", &format!("не распознано ({e})"));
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
    fn пустая_картинка_без_кода() {
        let s = Shot {
            w: 40,
            h: 40,
            bgra: vec![255; 40 * 40 * 4],
        };
        assert_eq!(read_qr(&s), None);
    }
}
