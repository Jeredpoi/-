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
const PIPETTE: &str = "M16.5 3.5a2.1 2.1 0 0 1 3 3L17 9l-3-3zM14 6l4 4M13.5 7.5L5 16v3h3l8.5-8.5";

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
    let engine = match OcrEngine::TryCreateFromUserProfileLanguages() {
        Ok(e) => e,
        Err(_) => {
            return said(
                false,
                SCAN,
                "Нет языка для распознавания",
                "Добавь язык в Параметры Windows → Язык, чтобы текст читался с экрана",
            );
        }
    };
    let text = match recognize(&engine, shot) {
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

fn recognize(engine: &OcrEngine, shot: &Shot) -> Result<String> {
    // мелкие куски распознаются плохо — увеличиваем; слишком большие Windows не принимает — уменьшаем
    let max = OcrEngine::MaxImageDimension().unwrap_or(10_000) as f64;
    let mut k = 1.0f64;
    if shot.h < 60 || shot.w < 200 {
        k = (60.0 / shot.h as f64).max(200.0 / shot.w as f64).min(4.0);
    }
    k = k.min(max / shot.w.max(shot.h) as f64);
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
    let mut lines = Vec::new();
    for l in res.Lines()? {
        lines.push(l.Text()?.to_string_lossy());
    }
    Ok(lines.join("\r\n").trim().to_string())
}

/// Масштаб с плавным переходом между пикселями.
fn scale(s: &Shot, k: f64) -> Shot {
    let (w, h) = (((s.w as f64 * k) as u32).max(1), ((s.h as f64 * k) as u32).max(1));
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    let at = |x: u32, y: u32, c: usize| s.bgra[((y * s.w + x) * 4) as usize + c] as f64;
    for y in 0..h {
        let fy = ((y as f64 + 0.5) / k - 0.5).clamp(0.0, s.h as f64 - 1.0);
        let (y0, ty) = (fy as u32, fy.fract());
        let y1 = (y0 + 1).min(s.h - 1);
        for x in 0..w {
            let fx = ((x as f64 + 0.5) / k - 0.5).clamp(0.0, s.w as f64 - 1.0);
            let (x0, tx) = (fx as u32, fx.fract());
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

/// Код бывает светлым на тёмном — тогда пробуем вывернутые цвета.
fn read_qr(s: &Shot) -> Option<String> {
    let gray = |i: usize| {
        let p = &s.bgra[i * 4..i * 4 + 3];
        ((p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8) as u8
    };
    let w = s.w as usize;
    for invert in [false, true] {
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, s.h as usize, |x, y| {
            let v = gray(y * w + x);
            if invert { 255 - v } else { v }
        });
        for g in img.detect_grids() {
            if let Ok((_, text)) = g.decode()
                && !text.is_empty()
            {
                return Some(text);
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
