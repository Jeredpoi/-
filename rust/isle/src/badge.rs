//! Значки типов файлов — `FileBadge` C#-версии: «лист с загнутым уголком» в цвете типа и подпись или фигура.
//! Рисунки свои, векторные, в сетке 40×40.

use crate::gfx::{self, Gfx};
use crate::svgpath;
use crate::theme::{Rgba, hex};
use crate::ui::Kit;
use crate::weather_view::linear;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;
use windows_numerics::Matrix3x2;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Text,
    Zip,
    Note,
    Play,
    Generic,
}
use Kind::*;

/// Расширения через пробел, цвет, подпись (для расширений длиннее четырёх букв), фигура.
const SPECS: &[(&str, u32, &str, Kind)] = &[
    ("js mjs cjs", 0xF7DF1E, "JS", Text),
    ("ts", 0x3178C6, "TS", Text),
    ("jsx", 0x61DAFB, "JSX", Text),
    ("tsx", 0x61DAFB, "TSX", Text),
    ("json", 0x8BC34A, "{ }", Text),
    ("html htm", 0xE34F26, "</>", Text),
    ("css", 0x1572B6, "CSS", Text),
    ("py", 0x3776AB, "PY", Text),
    ("cs", 0x9B4F96, "C#", Text),
    ("cpp cc cxx hpp", 0x00599C, "C++", Text),
    ("c", 0x00599C, "C", Text),
    ("h", 0x00599C, "H", Text),
    ("java", 0xE76F00, "JAVA", Text),
    ("rs", 0xDEA584, "RS", Text),
    ("go", 0x00ADD8, "GO", Text),
    ("kt kts", 0x7F52FF, "KT", Text),
    ("php", 0x777BB4, "PHP", Text),
    ("rb", 0xCC342D, "RB", Text),
    ("sh ps1 bat cmd", 0x4EAA25, ">_", Text),
    ("md", 0x42A5F5, "MD", Text),
    ("txt log", 0x78909C, "TXT", Text),
    ("pdf", 0xE53935, "PDF", Text),
    ("doc docx", 0x2B579A, "W", Text),
    ("xls xlsx csv", 0x217346, "X", Text),
    ("ppt pptx", 0xD24726, "P", Text),
    ("zip rar 7z tar gz tgz bz2 xz", 0xF9A825, "", Zip),
    ("exe msi", 0x607D8B, "EXE", Text),
    ("iso img", 0x8D6E63, "ISO", Text),
    ("apk", 0x3DDC84, "APK", Text),
    ("mp3 flac wav ogg m4a aac opus", 0xEC407A, "", Note),
    ("mp4 mkv avi mov webm wmv", 0x7E57C2, "", Play),
    ("png jpg jpeg gif webp svg bmp", 0x26A69A, "IMG", Text),
    ("ttf otf woff woff2", 0x5C6BC0, "Aa", Text),
    ("torrent", 0x2E7D32, "TOR", Text),
    ("xml", 0xFF6D00, "XML", Text),
    ("yaml yml toml ini cfg conf", 0x6D4C41, "CFG", Text),
    ("sql db sqlite", 0x00838F, "DB", Text),
    ("rtf odt", 0x2B579A, "W", Text),
    ("ods", 0x217346, "X", Text),
    ("odp key", 0xD24726, "P", Text),
    ("epub mobi fb2 djvu", 0x8E24AA, "BOOK", Text),
    ("psd", 0x31A8FF, "PSD", Text),
    ("ai", 0xFF9A00, "AI", Text),
    ("fig sketch xd", 0xA259FF, "UI", Text),
    ("blend fbx obj stl glb gltf", 0xEA7600, "3D", Text),
    ("heic avif tif tiff", 0x26A69A, "IMG", Text),
    ("raw cr2 cr3 nef arw dng", 0x00897B, "RAW", Text),
    ("dmg pkg", 0x90A4AE, "DMG", Text),
    ("deb rpm appimage", 0xE95420, "PKG", Text),
    ("jar", 0xE76F00, "JAR", Text),
    ("dll sys bin", 0x546E7A, "BIN", Text),
    ("reg vbs lua", 0x4EAA25, ">_", Text),
    ("ipynb", 0xF37626, "NB", Text),
    ("srt ass vtt", 0x78909C, "SUB", Text),
    ("crx xpi vsix nupkg whl", 0x455A64, "EXT", Text),
    ("flv 3gp mpg mpeg m4v", 0x7E57C2, "", Play),
    ("wma aiff aif mid midi", 0xEC407A, "", Note),
    ("zst lz lzma cab", 0xF9A825, "", Zip),
];

/// Расширение без точки строчными: «.JPG» → «jpg»; нет расширения — пусто.
pub fn ext_of(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or("");
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// Нужна ли плашка вместо системного значка: у программ и ярлыков значок свой.
pub fn prefers(path: &str) -> bool {
    !matches!(ext_of(path).as_str(), "exe" | "lnk" | "url" | "ico" | "msi" | "scr")
}

/// Цвет, подпись и фигура для расширения.
fn spec(ext: &str) -> (u32, String, Kind) {
    if ext.is_empty() {
        return (0x78909C, String::new(), Generic);
    }
    let n = ext.chars().count();
    let upper = ext.to_uppercase();
    match SPECS.iter().find(|s| s.0.split(' ').any(|e| e == ext)) {
        // на плашке — настоящее расширение, длинные — условной подписью
        Some(s) => (s.1, if n <= 4 { upper } else { s.2.into() }, s.3),
        None => (0x546E7A, upper.chars().take(4).collect(), Text),
    }
}

pub struct Badges {
    page: ID2D1PathGeometry,
    fold: ID2D1PathGeometry,
    shine: ID2D1PathGeometry,
    tail: ID2D1PathGeometry,
    play: ID2D1PathGeometry,
    round: ID2D1StrokeStyle1,
    back: ID2D1PathGeometry,
    front: ID2D1PathGeometry,
}

impl Badges {
    pub fn new(g: &Gfx) -> Result<Self> {
        let geo = |d: &str| svgpath::geometry(&g.factory, &svgpath::parse(d), 1.0, 0.0, 0.0, true);
        let props = D2D1_STROKE_STYLE_PROPERTIES1 {
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            ..Default::default()
        };
        Ok(Self {
            page: geo("M8,2 H26 L34,10 V36 A2,2 0 0 1 32,38 H8 A2,2 0 0 1 6,36 V4 A2,2 0 0 1 8,2 Z")?,
            fold: geo("M26,2 V8 A2,2 0 0 0 28,10 H34 Z")?,
            shine: geo("M26,2 L34,10 H28 A2,2 0 0 1 26,8 Z")?,
            tail: geo("M21.5,14 C26,15 27.5,17.5 26.5,22 C26,19.5 24,18.5 21.5,18.5 Z")?,
            play: geo("M16,16 L27.5,24 L16,32 Z")?,
            back: geo("M5,7 H14.5 L18.5,11 H35 A2.5,2.5 0 0 1 37.5,13.5 V31 A3,3 0 0 1 34.5,34 H5.5 A3,3 0 0 1 2.5,31 V9.5 A2.5,2.5 0 0 1 5,7 Z")?,
            front: geo("M5.5,15.5 H34.5 A3,3 0 0 1 37.5,18.5 V31 A3,3 0 0 1 34.5,34 H5.5 A3,3 0 0 1 2.5,31 V18.5 A3,3 0 0 1 5.5,15.5 Z")?,
            round: unsafe { g.factory.CreateStrokeStyle(&props, None)? },
        })
    }

    /// Нарисовать значок файла `path` размером `size` с углом в (x, y).
    pub fn draw(&self, g: &Gfx, k: &Kit, path: &str, x: f32, y: f32, size: f32, a: f32) {
        let (rgb, label, kind) = spec(&ext_of(path));
        let c = hex(rgb, 1.0);
        let dark = 0.299 * c.0 + 0.587 * c.1 + 0.114 * c.2 > 0.62;
        let ink = if dark { hex(0x1A1A1A, 1.0) } else { hex(0xFFFFFF, 1.0) };
        let light: Rgba = (c.0 + (1.0 - c.0) * 0.18, c.1 + (1.0 - c.1) * 0.18, c.2 + (1.0 - c.2) * 0.18, 1.0);
        let s = size / 40.0;
        unsafe {
            let mut old = Matrix3x2::default();
            g.ctx.GetTransform(&mut old);
            let base = scale(s, x, y) * old;
            g.ctx.SetTransform(&base);
            if let Ok(b) = linear(g, &[(0.0, light, a), (1.0, c, a)], (0.0, 2.0), (0.0, 38.0)) {
                g.ctx.FillGeometry(&self.page, &b, None);
            }
            g.ctx.FillGeometry(&self.fold, k.color(g, hex(0, 70.0 / 255.0), a), None);
            g.ctx.FillGeometry(&self.shine, k.color(g, hex(0xFFFFFF, 60.0 / 255.0), a), None);
            match kind {
                Text => self.label(g, k, &label, ink, 25.5, 15.0, a),
                Generic => {
                    for i in 0..3 {
                        k.fill_round(g, 12.0, 18.0 + i as f32 * 5.0, if i == 2 { 10.0 } else { 16.0 }, 2.0, 1.0, ink, a);
                    }
                }
                _ => {
                    // у архивов, музыки и видео — уменьшенная фигура сверху и расширение под ней
                    g.ctx.SetTransform(&(scale(0.6, 20.0 * 0.4, 5.0 * 0.4) * base));
                    self.figure(g, k, kind, c, ink, a);
                    g.ctx.SetTransform(&base);
                    self.label(g, k, &label, ink, 30.0, 11.0, a);
                }
            }
            g.ctx.SetTransform(&old);
        }
    }

    /// Папка — когда системного значка нет.
    pub fn folder(&self, g: &Gfx, k: &Kit, x: f32, y: f32, size: f32, a: f32) {
        unsafe {
            let mut old = Matrix3x2::default();
            g.ctx.GetTransform(&mut old);
            g.ctx.SetTransform(&(scale(size / 40.0, x, y) * old));
            g.ctx.FillGeometry(&self.back, k.color(g, hex(0xE0A126, 1.0), a), None);
            if let Ok(b) = linear(g, &[(0.0, hex(0xFFDC7C, 1.0), a), (1.0, hex(0xF6BE3F, 1.0), a)], (0.0, 15.0), (0.0, 34.0)) {
                g.ctx.FillGeometry(&self.front, &b, None);
            }
            g.ctx.SetTransform(&old);
        }
    }

    fn figure(&self, g: &Gfx, k: &Kit, kind: Kind, c: Rgba, ink: Rgba, a: f32) {
        match kind {
            Zip => {
                // «молния»: дорожка из шашечек от верха листа и язычок
                let dark = hex(0x1A1A1A, 200.0 / 255.0);
                for i in 0..6 {
                    let even = i % 2 == 0;
                    let (x, c) = if even { (17.5, dark) } else { (20.5, ink) };
                    k.fill_round(g, x, 3.0 + i as f32 * 3.0, 3.0, 3.0, 0.0, c, a);
                }
                k.fill_round(g, 16.5, 22.0, 7.0, 8.0, 2.0, dark, a);
                k.fill_round(g, 18.5, 24.0, 3.0, 4.0, 1.0, c, a);
            }
            Note => unsafe {
                let head = D2D1_ELLIPSE {
                    point: gfx::pt(16.5, 29.0),
                    radiusX: 4.0,
                    radiusY: 3.2,
                };
                g.ctx.FillEllipse(&head, k.color(g, ink, a));
                g.ctx.FillRectangle(&gfx::rect(19.6, 14.0, 21.5, 29.0), k.color(g, ink, a));
                g.ctx.FillGeometry(&self.tail, k.color(g, ink, a), None);
            },
            _ => unsafe {
                g.ctx.FillGeometry(&self.play, k.color(g, ink, a), None);
                g.ctx.DrawGeometry(&self.play, k.color(g, ink, a), 2.4, &self.round);
            },
        }
    }

    /// Подпись по центру точки (20, cy); не влезает в 27 — буквы мельче, но не меньше 6.
    fn label(&self, g: &Gfx, k: &Kit, text: &str, ink: Rgba, cy: f32, mut size: f32, a: f32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        let make = |size: f32| -> Result<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
            unsafe {
                let f = g.text_format(size, DWRITE_FONT_WEIGHT_BOLD)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let l = g.dwrite.CreateTextLayout(&wide, &f, 200.0, 40.0)?;
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                Ok((l, m))
            }
        };
        while let Ok((l, m)) = make(size) {
            if m.widthIncludingTrailingWhitespace > 27.0 && size > 6.0 {
                size -= 0.5;
                continue;
            }
            let at = gfx::pt(20.0 - m.width / 2.0, cy - m.height / 2.0);
            unsafe {
                g.ctx.DrawTextLayout(at, &l, k.color(g, ink, a), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            return;
        }
    }
}

fn scale(s: f32, x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 {
        m11: s,
        m12: 0.0,
        m21: 0.0,
        m22: s,
        m31: x,
        m32: y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn подписи_типов() {
        assert_eq!(ext_of(r"C:\Папка.x\Отчёт.PDF"), "pdf");
        assert_eq!(ext_of(r"C:\Папка.x\файл"), "");
        assert_eq!(spec("docx"), (0x2B579A, "DOCX".into(), Text));
        assert_eq!(spec("torrent").1, "TOR");
        assert_eq!(spec("абвгдеж").1, "АБВГ");
        assert_eq!(spec("").2, Generic);
        assert!(!prefers("a.LNK"));
        assert!(prefers("a.zip"));
    }
}
