//! Переводчик с экрана: выделил область — перевод ложится прямо поверх исходного текста. Слова читает нейросеть на
//! компьютере (`ocr`), переводит выбранный в чате ИИ, а если он не подключён — бесплатный MyMemory.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use crate::gfx::{self, Gfx};
use crate::media::Cover;
use crate::ocr::{Area, Pic, Reader, cyrillic};
use crate::settings::Settings;
use crate::shots::{Said, Shot};
use crate::theme::{self, Rgba};
use crate::ui::{self, Kit};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

pub const ICON: &str = crate::chatlife::TRANSLATE;
const PANEL: Rgba = (0.07, 0.07, 0.086, 0.97);
const WHITE: Rgba = (1.0, 1.0, 1.0, 1.0);
const BAR: (f32, f32) = (372.0, 42.0);
/// Зазор между областью и панелью, поле для рамки.
const GAP: f32 = 8.0;
const EDGE: f32 = 2.0;
const WM_READY: u32 = WM_APP + 1;
/// Больше за раз не переводим: выделен целый экран мелкого текста.
const MOST: usize = 12_000;

// ---------- что на картинке ----------

/// Абзац: строки, которые читаются подряд.
#[derive(Clone, Debug)]
pub struct Block {
    pub at: Area,
    /// высота одной строки
    line: f32,
    lines: usize,
    pub text: String,
    /// самая длинная строка и её ширина — по ним узнаётся размер букв
    long: (String, f32),
}

/// Строки → абзацы: одна под другой, похожей высоты, с общим левым краем или серединой, одного цвета.
fn group(mut got: Vec<(Area, String)>, ink: &dyn Fn(&Area) -> (Bgr, Bgr)) -> Vec<Block> {
    let h = |a: &Area| a.y1 - a.y0;
    // куски одной строки, стоящие рядом, — одно целое
    got.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
    let mut lines: Vec<(Area, String)> = Vec::new();
    for (a, t) in got {
        let near = lines.iter_mut().find(|(b, _)| {
            let low = h(&a).min(h(b));
            let level = ((a.y0 + a.y1) - (b.y0 + b.y1)).abs() / 2.0 < low * 0.4;
            level && a.x0 - b.x1 < low * 1.2 && a.x0 - b.x1 > -low
        });
        match near {
            Some((b, s)) => {
                *b = join(b, &a);
                s.push(' ');
                s.push_str(&t);
            }
            None => lines.push((a, t)),
        }
    }
    lines.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
    // столбики: строки одна под другой. Ширина столбика известна только целиком, поэтому абзацы — вторым проходом
    let mut piles: Vec<Vec<(Area, String)>> = Vec::new();
    for (a, t) in lines {
        let next = piles.iter_mut().find(|p| {
            let last = &p[p.len() - 1].0;
            let line = h(last).max(1.0);
            let gap = a.y0 - last.y1;
            let left = (a.x0 - last.x0).abs() < line;
            let mid = ((a.x0 + a.x1) - (last.x0 + last.x1)).abs() < line;
            (0.7..1.4).contains(&(h(&a) / line)) && gap < line * 0.75 && gap > -line * 0.5 && (left || mid)
        });
        match next {
            Some(p) => p.push((a, t)),
            None => piles.push(vec![(a, t)]),
        }
    }
    let mut out: Vec<Block> = Vec::new();
    for p in piles {
        let right = p.iter().map(|l| l.0.x1).fold(f32::MIN, f32::max);
        // несколько строк, и каждая с большой буквы и без точки — это список
        let item = |t: &str| t.starts_with(char::is_uppercase) && !t.ends_with(['.', ',', '!', '?', ':', ';', '-']);
        let list = p.len() > 2 && p.iter().all(|l| item(&l.1));
        let mut last: Option<(Area, String)> = None;
        for (a, t) in p {
            let goes = !list && last.as_ref().is_some_and(|l| follows(l, &(a, t.clone()), right) && alike(ink(&l.0), ink(&a)));
            match out.last_mut().filter(|_| goes) {
                Some(b) => {
                    b.line = (b.line * b.lines as f32 + h(&a)) / (b.lines + 1) as f32;
                    b.lines += 1;
                    b.at = join(&b.at, &a);
                    if a.x1 - a.x0 > b.long.1 {
                        b.long = (t.clone(), a.x1 - a.x0);
                    }
                    // слово, разорванное переносом
                    let torn = b.text.ends_with('-') && t.starts_with(char::is_lowercase);
                    if torn {
                        b.text.pop();
                    } else {
                        b.text.push(' ');
                    }
                    b.text.push_str(&t);
                }
                None => out.push(Block {
                    at: a,
                    line: h(&a).max(1.0),
                    lines: 1,
                    text: t.clone(),
                    long: (t.clone(), a.x1 - a.x0),
                }),
            }
            last = Some((a, t));
        }
    }
    out.sort_by(|a, b| a.at.y0.total_cmp(&b.at.y0));
    out
}

/// Один цвет букв и фона: ссылка, имя или подсказка другого цвета — уже не тот абзац.
fn alike(a: (Bgr, Bgr), b: (Bgr, Bgr)) -> bool {
    let far = |a: Bgr, b: Bgr| (0..3).map(|c| (a[c] as i32 - b[c] as i32).pow(2)).sum::<i32>();
    far(a.0, b.0) < 40 * 40 && far(a.1, b.1) < 110 * 110
}

/// Строка `next` продолжает абзац, а не начинает новый пункт меню, списка или кода. `right` — правый край столбика.
fn follows(last: &(Area, String), next: &(Area, String), right: f32) -> bool {
    let ((la, lt), (a, t)) = (last, next);
    let line = la.y1 - la.y0;
    if bullet(t) || crate::ocr::code(lt) || crate::ocr::code(t) || a.y0 - la.y1 > line * 0.6 {
        return false;
    }
    // время под сообщением, число под подписью
    let word = |t: &str| t.chars().any(char::is_alphabetic);
    if word(lt) != word(t) {
        return false;
    }
    // короткие строки с большой буквы — меню или кнопки
    let short = |t: &str| t.split(' ').count() <= 3;
    let ended = lt.ends_with([',', '-', '–', '—', '(']);
    if short(lt) && short(t) && !ended && t.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit()) {
        return false;
    }
    let shift = a.x0 - la.x0;
    let mid = ((a.x0 + a.x1) - (la.x0 + la.x1)).abs() < line;
    // у пункта списка вторая строка начинается под текстом, а не под точкой
    let left = shift.abs() < line * 0.45 || bullet(lt) && (0.0..line * 1.5).contains(&shift);
    // первое слово не влезло бы в прошлую строку — значит, это перенос
    let first = t.split(' ').next().map_or(0, |w| w.chars().count()) as f32 / t.chars().count().max(1) as f32;
    let full = la.x1 + (a.x1 - a.x0) * first + line * 0.6 >= right;
    if left { full } else { mid }
}

fn join(a: &Area, b: &Area) -> Area {
    Area {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}

/// Строка начинает новый пункт списка.
fn bullet(t: &str) -> bool {
    t.starts_with(['•', '●', '▪', '–', '—', '*', '✓', '·']) || {
        let n = t.chars().take_while(char::is_ascii_digit).count();
        (1..=2).contains(&n) && t[n..].starts_with(['.', ')'])
    }
}

/// Сколько букв кириллицы и всех остальных.
fn letters(t: &str) -> (usize, usize) {
    let all = t.chars().filter(|c| c.is_alphabetic()).count();
    let ours = t.chars().filter(|c| cyrillic(*c)).count();
    (ours, all - ours)
}

/// Переводить на русский? Русский текст — на английский, любой другой — на русский.
fn to_russian(all: &[Block]) -> bool {
    let (ours, other) = all.iter().map(|b| letters(&b.text)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    ours <= other
}

/// Есть что переводить: числа, значки и то, что уже на нужном языке, не трогаем.
fn wants(t: &str, russian: bool) -> bool {
    let (ours, other) = letters(t);
    if russian { other > ours } else { ours > 0 }
}

// ---------- перевод ----------

/// Кто перевёл и что вышло; `None` — кусок остаётся как есть.
type Out = (Vec<Option<String>>, &'static str);

fn translate(s: &Settings, blocks: &[Block], russian: bool) -> std::result::Result<Out, String> {
    let mut left = MOST;
    let at: Vec<usize> = (0..blocks.len())
        .filter(|&i| wants(&blocks[i].text, russian))
        .take_while(|&i| {
            let n = blocks[i].text.chars().count();
            let ok = n <= left;
            left = left.saturating_sub(n);
            ok
        })
        .collect();
    let src: Vec<&str> = at.iter().map(|&i| blocks[i].text.as_str()).collect();
    let mut out = vec![None; blocks.len()];
    if src.is_empty() {
        return Ok((out, ""));
    }
    let mut who = "MyMemory";
    let done = if crate::ai::ready(s) {
        match crate::ai::translate(s, &src, russian) {
            Ok(v) => {
                who = crate::ai::service(s);
                v
            }
            Err(e) => {
                crate::journal::warn("translate", "ИИ не перевёл — пробую MyMemory");
                memory(&src, russian).map_err(|_| e)?
            }
        }
    } else {
        memory(&src, russian)?
    };
    for (i, t) in at.into_iter().zip(done) {
        // вернулось то же самое — исходный вид лучше нашего
        out[i] = Some(t.trim().to_string()).filter(|t| !t.is_empty() && *t != blocks[i].text);
    }
    Ok((out, who))
}

/// Бесплатный перевод без ключа: до 500 байт за запрос.
fn memory(src: &[&str], russian: bool) -> std::result::Result<Vec<String>, String> {
    let http = crate::ai::session(15_000)?;
    let pair = if russian { "Autodetect%7Cru" } else { "ru%7Cen" };
    let one = |t: &str| {
        let url = format!(
            "https://api.mymemory.translated.net/get?q={}&langpair={pair}",
            crate::texttools::url_encode(t).replace('+', "%20")
        );
        let r = http.send("GET", &url, &[], &[]).map_err(crate::ai::offline)?;
        memory_text(&r.body)
    };
    partly(src, |t| {
        let parts: std::result::Result<Vec<String>, String> = pieces(t, 450).into_iter().map(one).collect();
        parts.map(|p| p.join(" "))
    })
}

/// Перевести по куску. Сервис отказал на полпути — готовое не выбрасываем: остальные куски пустые, они останутся как есть.
fn partly(src: &[&str], one: impl Fn(&str) -> std::result::Result<String, String>) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(src.len());
    for t in src {
        match one(t) {
            Ok(x) => out.push(x),
            Err(e) if out.is_empty() => return Err(e),
            Err(_) => {
                crate::journal::warn("translate", &format!("переведено кусков: {} из {}", out.len(), src.len()));
                break;
            }
        }
    }
    out.resize(src.len(), String::new());
    Ok(out)
}

fn memory_text(body: &str) -> std::result::Result<String, String> {
    let bad = || "Сервис перевода ответил непонятно".to_string();
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| bad())?;
    // код бывает и числом, и строкой
    let code = v["responseStatus"].as_u64().or_else(|| v["responseStatus"].as_str()?.parse().ok()).unwrap_or(0);
    match code {
        200 => {}
        429 => return Err("Бесплатный перевод на сегодня кончился — подключи ИИ в чате".into()),
        _ => return Err(format!("Сервис перевода не смог (код {code})")),
    }
    let t = v["responseData"]["translatedText"].as_str().ok_or_else(bad)?;
    Ok(t.replace("&#39;", "'")
        .replace("&#10;", " ")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&"))
}

/// Текст кусками не длиннее `max` байт: по концам предложений, иначе по словам.
fn pieces(t: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = t.trim();
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let head = &rest[..end];
        let stop = [". ", "! ", "? ", "; "].iter().filter_map(|s| head.rfind(s)).max().map(|i| i + 1);
        let cut = stop.filter(|i| *i > max / 3).or_else(|| head.rfind(' ')).filter(|i| *i > 0).unwrap_or(end);
        out.push(rest[..cut].trim());
        rest = rest[cut..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

// ---------- цвета исходного места ----------

type Bgr = [u8; 3];

/// Фон вокруг текста — середина цветов по краю места; буквы — то, что от фона дальше всего.
fn colours(s: &Shot, a: &Area) -> (Bgr, Bgr) {
    let (w, h) = (s.w as i32, s.h as i32);
    let px = |x: i32, y: i32| {
        let i = ((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4) as usize;
        [s.bgra[i], s.bgra[i + 1], s.bgra[i + 2]]
    };
    let (l, t, r, b) = (a.x0 as i32 - 1, a.y0 as i32 - 1, a.x1 as i32 + 1, a.y1 as i32 + 1);
    let mut rim: Vec<Bgr> = Vec::new();
    (l..=r).step_by(2).for_each(|x| rim.extend([px(x, t), px(x, b)]));
    (t..=b).step_by(2).for_each(|y| rim.extend([px(l, y), px(r, y)]));
    let mid: Bgr = std::array::from_fn(|c| {
        let mut v: Vec<u8> = rim.iter().map(|p| p[c]).collect();
        v.sort_unstable();
        v[v.len() / 2]
    });
    let far = |p: &Bgr| (0..3).map(|c| (p[c] as i32 - mid[c] as i32).pow(2)).sum::<i32>();
    let step = (((r - l) * (b - t)) / 20_000).max(1) as usize;
    let mut all: Vec<Bgr> = (t..b).flat_map(|y| (l..r).map(move |x| (x, y))).step_by(step).map(|(x, y)| px(x, y)).collect();
    all.sort_by_key(|p| std::cmp::Reverse(far(p)));
    let top = &all[..(all.len() / 25).max(1).min(all.len())];
    let ink: Bgr = std::array::from_fn(|c| (top.iter().map(|p| p[c] as u32).sum::<u32>() / top.len().max(1) as u32) as u8);
    // буквы почти не отличаются от фона — берём чёрный или белый, лишь бы читалось
    if far(&ink) < 60 * 60 {
        let light = mid.iter().map(|v| *v as u32).sum::<u32>() > 382;
        return (mid, if light { [20; 3] } else { [240; 3] });
    }
    (mid, ink)
}

fn rgba(c: Bgr) -> Rgba {
    (c[2] as f32 / 255.0, c[1] as f32 / 255.0, c[0] as f32 / 255.0, 1.0)
}

// ---------- окно поверх места ----------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Btn {
    Copy,
    Swap,
    Close,
}

/// Переведённый кусок на своём месте (DIP от угла области).
struct Put {
    lay: IDWriteTextLayout,
    at: (f32, f32),
    /// закрашенное место: слева, сверху, ширина, высота
    fill: [f32; 4],
    bg: Rgba,
    fg: Rgba,
}

enum News {
    Done(Vec<Block>, Vec<Option<String>>, &'static str, bool),
    Fail(String, String),
}

struct Over {
    g: Gfx,
    k: Kit,
    pic: ID2D1Bitmap1,
    shot: Arc<Shot>,
    /// масштаб экрана; место области и панели в окне (DIP)
    s: f32,
    area: [f32; 4],
    bar: (f32, f32),
    text: IDWriteTextFormat,
    mid: IDWriteTextFormat,
    close: ID2D1PathGeometry,
    rx: Receiver<News>,
    puts: Vec<Put>,
    /// весь перевод — для буфера
    all: String,
    label: String,
    /// показать исходный текст
    raw: bool,
    copied: bool,
    since: Instant,
    ready: Option<Instant>,
    hover: Option<Btn>,
    fail: Option<(String, String)>,
    end: bool,
}

thread_local! {
    static OVER: RefCell<Option<Over>> = const { RefCell::new(None) };
}

/// Показать перевод поверх `at` (пиксели экрана). Крутит свой цикл сообщений; `Some` — не вышло, показать плашкой.
pub fn run(shot: Arc<Shot>, at: RECT) -> Option<Said> {
    let bad = |title: String, sub: String| Said {
        title,
        sub,
        icon: ICON,
        ok: false,
        swatch: None,
    };
    let broke = || bad("Не удалось показать перевод".into(), "Попробуй ещё раз".into());
    unsafe {
        let mon = MonitorFromRect(&at, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let dpi = dx.max(96) as f32;
        let place = Place::new(at, mi.rcMonitor, dpi / 96.0);
        let Ok(hinst) = GetModuleHandleW(None) else { return Some(broke()) };
        let class = w!("IsleTranslate");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc); // второй раз класс уже есть — это не ошибка
        let win = place.win;
        let made = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            class,
            w!("Isle — перевод"),
            WS_POPUP,
            win.left,
            win.top,
            win.right - win.left,
            win.bottom - win.top,
            None,
            None,
            Some(hinst.into()),
            None,
        );
        let Ok(hwnd) = made else { return Some(broke()) };
        let (tx, rx) = channel();
        match Over::new(hwnd, &place, dpi, crate::hdr::sdr_white(mon), shot.clone(), rx) {
            Ok(o) => {
                o.show();
                OVER.with(|c| *c.borrow_mut() = Some(o));
            }
            Err(e) => {
                crate::journal::error("translate", &format!("окно перевода не создано ({})", e.code()));
                let _ = DestroyWindow(hwnd);
                return Some(broke());
            }
        }
        let to = hwnd.0 as isize;
        let _ = std::thread::Builder::new().name("isle-translate".into()).spawn(move || {
            let _ = tx.send(work(&shot));
            let _ = PostMessageW(Some(HWND(to as *mut _)), WM_READY, WPARAM(0), LPARAM(0));
        });
        let prev = GetForegroundWindow();
        let _ = ShowWindow(hwnd, SW_SHOW);
        crate::capture::force_foreground(hwnd);
        SetTimer(Some(hwnd), 1, 16, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let o = OVER.with(|c| c.borrow_mut().take());
        // закрыли сами — вернуть фокус; щёлкнули в другое окно — он уже там
        let ours = GetForegroundWindow() == hwnd;
        let _ = DestroyWindow(hwnd);
        if ours && !prev.is_invalid() {
            let _ = SetForegroundWindow(prev);
        }
        o.and_then(|o| o.fail).map(|(t, s)| bad(t, s))
    }
}

/// Прочитать и перевести. В журнал — только размеры и время.
fn work(shot: &Shot) -> News {
    let began = Instant::now();
    let pic = Pic {
        w: shot.w as usize,
        h: shot.h as usize,
        bgra: &shot.bgra,
    };
    let lines = match Reader::new().and_then(|r| r.lines(&pic)) {
        Ok(l) => l,
        Err(e) => {
            crate::journal::warn("translate", &format!("не распознано ({e})"));
            return News::Fail("Не удалось распознать текст".into(), "Попробуй выделить область поменьше".into());
        }
    };
    let read = began.elapsed().as_millis();
    let blocks = group(lines, &|a| colours(shot, a));
    if blocks.iter().all(|b| letters(&b.text) == (0, 0)) {
        return News::Fail("Текст не найден".into(), "Выдели текст целиком, с небольшим полем вокруг".into());
    }
    let russian = to_russian(&blocks);
    match translate(&crate::settings::load(), &blocks, russian) {
        Ok((out, who)) => {
            let ms = began.elapsed().as_millis();
            crate::journal::debug(
                "translate",
                &format!("{}×{}, кусков {}, чтение {read} мс, всего {ms} мс, {who}", shot.w, shot.h, blocks.len()),
            );
            News::Done(blocks, out, who, russian)
        }
        Err(e) => News::Fail("Не получилось перевести".into(), e),
    }
}

/// Где на экране окно: область и панель под ней (не влезла — над ней, область во весь экран — внутри).
struct Place {
    win: RECT,
    /// область и панель в окне, DIP
    area: [f32; 4],
    bar: (f32, f32),
}

impl Place {
    fn new(at: RECT, mon: RECT, s: f32) -> Self {
        let px = |v: f32| (v * s).ceil() as i32;
        let (bw, bh, gap, edge) = (px(BAR.0), px(BAR.1), px(GAP), px(EDGE));
        let x = (at.right - bw).clamp(mon.left, (mon.right - bw).max(mon.left));
        let y = if at.bottom + gap + bh <= mon.bottom {
            at.bottom + gap
        } else if at.top - gap - bh >= mon.top {
            at.top - gap - bh
        } else {
            at.bottom - gap - bh
        };
        let win = RECT {
            left: x.min(at.left - edge),
            top: y.min(at.top - edge),
            right: (x + bw).max(at.right + edge),
            bottom: (y + bh).max(at.bottom + edge),
        };
        let d = |v: i32| v as f32 / s;
        Self {
            area: [d(at.left - win.left), d(at.top - win.top), d(at.right - at.left), d(at.bottom - at.top)],
            bar: (d(x - win.left), d(y - win.top)),
            win,
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let done = OVER.with(|c| {
        let mut c = c.try_borrow_mut().ok()?;
        let o = c.as_mut()?;
        let used = o.on(hwnd, msg, wp, lp);
        used.then_some(o.end)
    });
    match done {
        Some(end) => unsafe {
            if end {
                PostQuitMessage(0);
            }
            LRESULT(0)
        },
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

impl Over {
    fn new(hwnd: HWND, p: &Place, dpi: f32, white: f32, shot: Arc<Shot>, rx: Receiver<News>) -> Result<Self> {
        let (w, h) = (p.win.right - p.win.left, p.win.bottom - p.win.top);
        let mut g = Gfx::new(hwnd, w.max(1) as u32, h.max(1) as u32, dpi)?;
        g.white = white;
        let mut bgra = shot.bgra.clone();
        // экран непрозрачен, что бы ни лежало в четвёртом байте
        bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        let cover = Cover { w: shot.w, h: shot.h, bgra };
        Ok(Self {
            k: Kit::new(&g)?,
            pic: crate::home::cover_bitmap(&g, &cover)?,
            shot,
            s: dpi / 96.0,
            area: p.area,
            bar: p.bar,
            text: ui::one_line(&g, 12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            mid: ui::one_line(&g, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            close: ui::geo(&g, crate::notesview::CLOSE)?,
            g,
            rx,
            puts: Vec::new(),
            all: String::new(),
            label: String::new(),
            raw: false,
            copied: false,
            since: Instant::now(),
            ready: None,
            hover: None,
            fail: None,
            end: false,
        })
    }

    fn on(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let x = (lp.0 & 0xFFFF) as u16 as i16 as f32 / self.s;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / self.s;
        match msg {
            WM_SETCURSOR => {
                unsafe {
                    let c = if self.hover.is_some() { IDC_HAND } else { IDC_ARROW };
                    SetCursor(LoadCursorW(None, c).ok());
                }
                return true;
            }
            WM_READY => match self.rx.try_recv() {
                Ok(News::Done(blocks, out, who, russian)) => self.put(&blocks, out, who, russian),
                Ok(News::Fail(t, s)) => (self.fail, self.end) = (Some((t, s)), true),
                Err(_) => {}
            },
            WM_TIMER => {
                // всё проявилось — дальше кадры только по делу
                if self.ready.is_some_and(|t| t.elapsed().as_millis() > 400) {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), 1);
                    }
                }
            }
            WM_MOUSEMOVE => {
                let h = self.hit(x, y);
                if h == self.hover {
                    return true;
                }
                self.hover = h;
            }
            WM_LBUTTONDOWN => match self.hit(x, y) {
                Some(Btn::Close) => self.end = true,
                Some(Btn::Swap) => self.raw = !self.raw,
                Some(Btn::Copy) => self.copied = crate::clip::copy_text(hwnd, &self.all),
                None => {}
            },
            WM_RBUTTONDOWN | WM_CLOSE => self.end = true,
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => self.end = true,
            WM_KEYDOWN if wp.0 as u16 == b'C' as u16 && self.ready.is_some() && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                self.copied = crate::clip::copy_text(hwnd, &self.all);
            }
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => self.end = true,
            _ => return false,
        }
        if !self.end {
            self.show();
        }
        true
    }

    /// Разложить перевод по местам исходного текста.
    fn put(&mut self, blocks: &[Block], out: Vec<Option<String>>, who: &str, russian: bool) {
        let k = self.area[2] / self.shot.w.max(1) as f32;
        let sizes = self.sizes(blocks, k);
        for (i, b) in blocks.iter().enumerate() {
            let Some(t) = &out[i] else { continue };
            // место до соседей справа и снизу: русский текст длиннее английского
            let row = |o: &Block| o.at.y0 < b.at.y1 && o.at.y1 > b.at.y0;
            let col = |o: &Block| o.at.x0 < b.at.x1 && o.at.x1 > b.at.x0;
            let others = || blocks.iter().enumerate().filter(|o| o.0 != i).map(|o| o.1);
            let right = others()
                .filter(|o| row(o) && o.at.x0 >= b.at.x1)
                .map(|o| o.at.x0 - b.line * 0.5)
                .fold(self.shot.w as f32 - b.line * 0.2, f32::min)
                .max(b.at.x1);
            let below = others()
                .filter(|o| col(o) && o.at.y0 >= b.at.y1)
                .map(|o| o.at.y0 - b.line * 0.1)
                .fold(self.shot.h as f32, f32::min)
                .max(b.at.y1);
            // рамка чуть шире самих букв
            let pad = b.line * 0.12;
            // абзац держит свою ширину, одиночная строка тянется вправо
            let w = if b.lines > 1 { (b.at.x1 - b.at.x0) * 1.04 } else { right - b.at.x0 };
            let w = (w.min(right - b.at.x0) - pad) * k;
            let tall = (b.at.y1 - b.at.y0) * k;
            let room = if b.lines > 1 { ((below - b.at.y0) * k).min(tall * 1.25) } else { tall };
            let Some((lay, mut m)) = self.fit(t, w, room.max(tall).max(sizes[i] * 1.4), sizes[i]) else {
                continue;
            };
            let mut row = m.height / m.lineCount.max(1) as f32;
            if b.lines > 1 && m.lineCount as usize <= b.lines {
                // строк не больше, чем было, — держим прежний шаг между ними
                let step = (b.at.y1 - b.at.y0 - b.line) / (b.lines - 1) as f32 * k;
                if (row * 0.8..row * 2.0).contains(&step)
                    && unsafe { lay.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, step, step * 0.5 + row * 0.3).is_ok() }
                {
                    let _ = unsafe { lay.GetMetrics(&mut m) };
                    row = step;
                }
            }
            let (bg, fg) = colours(&self.shot, &b.at);
            let (x, y) = (b.at.x0 * k, b.at.y0 * k);
            let wide = m.width.max((b.at.x1 - b.at.x0) * k);
            // середина первой строки — там же, где была
            let top = y + (b.line * k - row) / 2.0;
            let fill = y.min(top) - 1.0;
            self.puts.push(Put {
                lay,
                at: (x + pad * k, top),
                fill: [x - 2.0, fill, wide + 4.0, (y + tall).max(top + m.height) + 1.0 - fill],
                bg: rgba(bg),
                fg: rgba(fg),
            });
        }
        let texts: Vec<&str> = blocks.iter().zip(&out).map(|(b, t)| t.as_deref().unwrap_or(&b.text)).collect();
        self.all = texts.join("\r\n");
        self.label = match (self.puts.is_empty(), russian) {
            (true, _) => "Переводить нечего".into(),
            (_, true) => format!("На русский · {who}"),
            (_, false) => format!("На английский · {who}"),
        };
        self.ready = Some(Instant::now());
    }

    /// Размер букв каждого куска. Высота рамки гуляет от строки к строке, поэтому меряем по ширине исходной строки,
    /// а почти одинаковые размеры сводим к одному — иначе соседние пункты меню вышли бы разными.
    fn sizes(&self, blocks: &[Block], k: f32) -> Vec<f32> {
        let one = |b: &Block| {
            let rough = b.line * k / 1.25;
            let (t, w) = &b.long;
            let wide: Vec<u16> = t.encode_utf16().collect();
            let mut m = DWRITE_TEXT_METRICS::default();
            let ok = self.g.text_format(20.0, DWRITE_FONT_WEIGHT_NORMAL).is_ok_and(|f| unsafe {
                let l = self.g.dwrite.CreateTextLayout(&wide, &f, 1e5, 1e5);
                l.is_ok_and(|l| l.GetMetrics(&mut m).is_ok())
            });
            if !ok || wide.len() < 3 || m.width < 1.0 {
                return rough;
            }
            (20.0 * (w - b.line * 0.25) * k / m.width).clamp(rough * 0.8, rough * 1.3)
        };
        let raw: Vec<f32> = blocks.iter().map(one).collect();
        raw.iter()
            .map(|a| {
                let near = raw.iter().zip(blocks).filter(|(b, _)| (*b / a - 1.0).abs() < 0.12);
                // длинной строке веры больше
                let (sum, n) = near.fold((0.0, 0.0), |s, (v, b)| (s.0 + v * b.long.1, s.1 + b.long.1));
                if n > 0.0 { sum / n } else { *a }
            })
            .collect()
    }

    /// Самый крупный кегль не больше исходного, при котором текст помещается.
    fn fit(&self, t: &str, w: f32, h: f32, size: f32) -> Option<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let wide: Vec<u16> = t.encode_utf16().collect();
        let mut size = size.max(7.0);
        loop {
            let f = self.g.text_format(size, DWRITE_FONT_WEIGHT_NORMAL).ok()?;
            let mut m = DWRITE_TEXT_METRICS::default();
            let lay = unsafe {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK).ok()?;
                let l = self.g.dwrite.CreateTextLayout(&wide, &f, w.max(8.0), 1e5).ok()?;
                l.GetMetrics(&mut m).ok()?;
                l
            };
            if m.height <= h + 1.0 || size <= 7.0 {
                return Some((lay, m));
            }
            size = (size * 0.94).max(7.0);
        }
    }

    /// Кнопки: место в панели и ширина.
    const BTNS: [(Btn, f32, f32); 3] = [(Btn::Copy, 156.0, 98.0), (Btn::Swap, 258.0, 74.0), (Btn::Close, 335.0, 32.0)];

    fn hit(&self, x: f32, y: f32) -> Option<Btn> {
        let (bx, by) = self.bar;
        let on = |b: &&(Btn, f32, f32)| (bx + b.1..bx + b.1 + b.2).contains(&x) && (by..by + BAR.1).contains(&y);
        let b = Self::BTNS.iter().find(on)?.0;
        (b == Btn::Close || !self.puts.is_empty()).then_some(b)
    }

    fn show(&self) {
        let r = unsafe {
            self.g.ctx.BeginDraw();
            self.g.ctx.Clear(Some(&gfx::clear()));
            self.paint();
            self.g.ctx.EndDraw(None, None)
        };
        if r.and_then(|_| self.g.present()).is_err() {
            crate::journal::debug("translate", "кадр перевода не нарисован");
        }
    }

    fn paint(&self) {
        let (g, k) = (&self.g, &self.k);
        let [l, t, w, h] = self.area;
        let r = gfx::rect(l, t, l + w, t + h);
        unsafe {
            g.ctx.DrawBitmap(&self.pic, Some(&r), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
        }
        let come = self.ready.map_or(0.0, |t| (t.elapsed().as_secs_f32() / 0.22).min(1.0));
        if !self.raw && come > 0.0 {
            unsafe {
                g.ctx.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            for p in &self.puts {
                let [x, y, w, h] = p.fill;
                g.ground.set(0.2126 * p.bg.0 + 0.7152 * p.bg.1 + 0.0722 * p.bg.2);
                k.fill_round(g, l + x, t + y, w, h, 3.0, p.bg, come);
                unsafe {
                    let ink = k.color(g, p.fg, come);
                    g.ctx
                        .DrawTextLayout(gfx::pt(l + p.at.0, t + p.at.1), &p.lay, ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                }
            }
            g.ground.set(gfx::DARK);
            unsafe { g.ctx.PopAxisAlignedClip() };
        }
        k.stroke_round(g, l - 1.0, t - 1.0, w + 2.0, h + 2.0, 3.0, theme::accent(), 0.9);

        let (x, y) = self.bar;
        k.fill_round(g, x, y, BAR.0, BAR.1, 14.0, PANEL, 1.0);
        k.stroke_round(g, x, y, BAR.0, BAR.1, 14.0, theme::CARD_BORDER, 1.0);
        let line = gfx::rect(x + 14.0, y, x + 154.0, y + BAR.1);
        if self.ready.is_none() {
            k.text(g, "Перевожу", &self.text, line, WHITE, 0.9);
            for n in 0..3 {
                let p = (self.since.elapsed().as_secs_f32() * 5.0 - n as f32 * 0.8).sin() * 0.5 + 0.5;
                k.circle(g, x + 80.0 + n as f32 * 7.0, y + 24.0 - p * 3.0, 1.9, WHITE, 0.35 + 0.6 * p);
            }
        } else {
            k.text(g, &self.label, &self.text, line, WHITE, 0.75);
        }
        for (b, bx, bw) in Self::BTNS {
            let on = b == Btn::Close || !self.puts.is_empty();
            if !on {
                continue;
            }
            let (l, hot) = (x + bx, self.hover == Some(b));
            if hot {
                k.fill_round(g, l, y + 5.0, bw, BAR.1 - 10.0, 10.0, theme::CHIP_HOVER, 1.0);
            }
            let s = match b {
                Btn::Close => {
                    k.icon(g, &self.close, l + 9.5, y + BAR.1 / 2.0 - 6.5, 13.0, 1.8, WHITE, 1.0);
                    continue;
                }
                Btn::Copy if self.copied => "Готово",
                Btn::Copy => "Копировать",
                Btn::Swap if self.raw => "Перевод",
                Btn::Swap => "Оригинал",
            };
            k.text(g, s, &self.mid, gfx::rect(l, y, l + bw, y + BAR.1), WHITE, if hot { 1.0 } else { 0.88 });
        }
    }
}

/// Страница с английским текстом, поверх — перевод: снимок для CI.
#[cfg(test)]
pub fn shoot(dir: &std::path::Path) -> Result<()> {
    let (w, h) = (820i32, 330i32);
    let lines = [
        (40, 26, 44, "Getting started"),
        (40, 96, 26, "The island lives at the top of your screen and shows"),
        (40, 128, 26, "music, timers and notifications. Hover over it to open"),
        (40, 160, 26, "the panel, or press the hotkey."),
        (40, 226, 26, "Download"),
        (240, 226, 26, "Release notes"),
        (40, 272, 26, "Version 0.4"),
    ];
    let dark = 0x0030_2020;
    let lines = lines.map(|(x, y, size, t)| (x, y, size, dark, t));
    let (shot, got) = page(w, h, 0x00F7_F4F2, &[], &lines);
    let blocks = group(got, &|a| colours(&shot, a));
    assert_eq!(blocks.len(), 5, "{blocks:?}");
    let ru = [
        "Начало работы",
        "Остров живёт вверху экрана и показывает музыку, таймеры и уведомления. Наведи на него курсор, чтобы открыть панель, или нажми горячую клавишу.",
        "Скачать",
        "Что нового",
        "Версия 0.4",
    ];
    let out: Vec<Option<String>> = ru.iter().map(|t| Some(t.to_string())).collect();
    over(dir, "translate", w, h, shot, &blocks, out)?;
    app(dir)
}

/// Окно перевода с готовым ответом: ожидание и итог.
#[cfg(test)]
fn over(dir: &std::path::Path, name: &str, w: i32, h: i32, shot: Shot, blocks: &[Block], out: Vec<Option<String>>) -> Result<()> {
    let at = RECT {
        left: 30,
        top: 30,
        right: 30 + w,
        bottom: 30 + h,
    };
    let mon = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let p = Place::new(at, mon, 1.25);
    let ex = WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = unsafe { CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 0, 0, p.win.right, p.win.bottom, None, None, None, None)? };
    let (_tx, rx) = channel();
    let mut o = Over::new(hwnd, &p, 120.0, 1.0, Arc::new(shot), rx)?;
    let pic = |o: &Over, name: &str| {
        crate::snap::picture(&o.g, dir, name, |g| unsafe {
            g.ctx.BeginDraw();
            g.ctx.Clear(Some(&gfx::clear()));
            o.paint();
            g.ctx.EndDraw(None, None)
        })
    };
    pic(&o, &format!("{name}-wait"))?;
    let n = out.iter().flatten().count();
    o.put(blocks, out, "Groq", true);
    assert_eq!(o.puts.len(), n);
    o.ready = Instant::now().checked_sub(std::time::Duration::from_secs(1));
    pic(&o, &format!("{name}-done"))
}

/// Тёмное окно с меню, абзацами, ссылкой и кнопками: текст читает сама нейросеть, как на настоящем экране.
#[cfg(test)]
fn app(dir: &std::path::Path) -> Result<()> {
    let (w, h) = (960i32, 440i32);
    // цвета — BGR, как в GDI
    let (fg, dim, blue, gold) = (0x00E8_E6E6, 0x009A_9696, 0x00FF_B45A, 0x005E_D7FF);
    // место, строка оригинала, цвет, размер и перевод абзаца (у продолжения пусто)
    let all = [
        (28, 30, 21, fg, "File", "Файл"),
        (28, 66, 21, fg, "Recent projects", "Недавние проекты"),
        (28, 102, 21, fg, "Preferences", "Настройки"),
        (28, 138, 21, dim, "Exit", "Выход"),
        (270, 22, 40, gold, "What's new in this version", "Что нового в этой версии"),
        (
            270,
            92,
            23,
            fg,
            "Your projects now open twice as fast, even when they contain",
            "Проекты теперь открываются вдвое быстрее, даже если в них тысячи файлов. Изменения сохраняются автоматически каждые 30 секунд.",
        ),
        (270, 121, 23, fg, "thousands of files. Changes are saved automatically every", ""),
        (270, 150, 23, fg, "30 seconds.", ""),
        (270, 182, 20, blue, "Read the full list of changes", "Полный список изменений"),
        (290, 230, 23, fg, "• Search works inside images", "• Поиск работает внутри картинок"),
        (290, 260, 23, fg, "• Dark theme follows the system", "• Тёмная тема меняется вместе с системой"),
        (290, 290, 23, fg, "• Fixed a crash when printing", "• Исправлен сбой при печати"),
        (300, 362, 22, 0x0020_1408, "Update now", "Обновить"),
        (470, 362, 22, fg, "Remind me later", "Напомнить позже"),
        (690, 364, 18, dim, "Size: 84 MB", "Размер: 84 МБ"),
    ];
    let rects = [
        ([0, 0, 240, h], 0x0026_2222),
        ([276, 352, 430, 396], 0x00FF_B45A),
        ([446, 352, 640, 396], 0x0044_3E3E),
    ];
    let lines = all.map(|(x, y, size, c, t, _)| (x, y, size, c, t));
    let (shot, _) = page(w, h, 0x001C_1818, &rects, &lines);
    let pic = Pic {
        w: w as usize,
        h: h as usize,
        bgra: &shot.bgra,
    };
    let got = Reader::new().and_then(|r| r.lines(&pic)).unwrap();
    let blocks = group(got, &|a| colours(&shot, a));
    // рамка строки бывает и без маркера: тогда точка остаётся на картинке, а перевод встаёт рядом с ней
    let ru = |b: &Block| {
        let bare = |t: &str| t.trim_start_matches("• ").to_string();
        let a = all.iter().find(|a| bare(&b.text).starts_with(&bare(a.4)))?;
        Some(if b.text.starts_with('•') { a.5.to_string() } else { bare(a.5) })
    };
    let out: Vec<Option<String>> = blocks.iter().map(ru).collect();
    let want = all.iter().filter(|a| !a.5.is_empty()).count();
    assert!(out.iter().flatten().count() == want && blocks.len() == want, "{blocks:#?}");
    over(dir, "translate-app", w, h, shot, &blocks, out)
}

/// Страница с прямоугольниками и строками (x, y, высота, цвет, текст) и их местами, как их нашло бы чтение.
#[cfg(test)]
fn page(w: i32, h: i32, paper: u32, rects: &[([i32; 4], u32)], lines: &[(i32, i32, i32, u32, &str)]) -> (Shot, Vec<(Area, String)>) {
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    let mut got = Vec::new();
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(dc, bmp.into());
        let all = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let fill = |r: &RECT, c: u32| {
            let b = CreateSolidBrush(COLORREF(c));
            FillRect(dc, r, b);
            let _ = DeleteObject(b.into());
        };
        fill(&all, paper);
        for ([left, top, right, bottom], c) in rects {
            let r = RECT {
                left: *left,
                top: *top,
                right: *right,
                bottom: *bottom,
            };
            fill(&r, *c);
        }
        SetBkMode(dc, TRANSPARENT);
        for (x, y, size, c, t) in lines {
            SetTextColor(dc, COLORREF(*c));
            let font = CreateFontW(
                *size,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let was = SelectObject(dc, font.into());
            let wide: Vec<u16> = t.encode_utf16().collect();
            let _ = TextOutW(dc, *x, *y, &wide);
            let mut s = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &wide, &mut s);
            got.push((
                Area {
                    x0: *x as f32,
                    y0: *y as f32,
                    x1: (*x + s.cx) as f32,
                    y1: (*y + s.cy) as f32,
                },
                t.to_string(),
            ));
            SelectObject(dc, was);
            let _ = DeleteObject(font.into());
        }
        let _ = GdiFlush();
        std::ptr::copy_nonoverlapping(bits as *const u8, bgra.as_mut_ptr(), bgra.len());
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
    }
    let shot = Shot {
        w: w as u32,
        h: h as u32,
        bgra,
    };
    (shot, got)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x0: f32, y0: f32, x1: f32, y1: f32, t: &str) -> (Area, String) {
        (Area { x0, y0, x1, y1 }, t.into())
    }

    #[test]
    fn абзацы_и_пункты() {
        let texts = |v: Vec<(Area, String)>| group(v, &|_| ([0; 3], [255; 3])).into_iter().map(|b| b.text).collect::<Vec<_>>();
        // перенос строки, слово с дефисом и кусок той же строки рядом
        let v = vec![
            at(10.0, 32.0, 300.0, 52.0, "to read, espe-"),
            at(10.0, 10.0, 150.0, 30.0, "A long line"),
            at(158.0, 10.0, 305.0, 30.0, "of text"),
            at(10.0, 54.0, 120.0, 74.0, "cially now."),
        ];
        assert_eq!(texts(v), ["A long line of text to read, especially now."]);
        // меню и колонки — каждый пункт сам по себе
        let v = vec![
            at(10.0, 10.0, 60.0, 30.0, "File"),
            at(10.0, 32.0, 160.0, 52.0, "Save as copy"),
            at(400.0, 10.0, 460.0, 30.0, "Help"),
            at(10.0, 54.0, 160.0, 74.0, "1. First one"),
        ];
        assert_eq!(texts(v).len(), 4);
        // список без маркеров и время под сообщением
        let v = vec![
            at(10.0, 10.0, 300.0, 30.0, "Open the task manager now"),
            at(10.0, 32.0, 200.0, 52.0, "Go to the startup tab"),
            at(10.0, 54.0, 260.0, 74.0, "Disable what you don't need"),
        ];
        assert_eq!(texts(v).len(), 3);
        let v = vec![at(10.0, 10.0, 300.0, 30.0, "we start at 8:30"), at(10.0, 32.0, 50.0, 52.0, "19:42")];
        assert_eq!(texts(v).len(), 2);
        // заголовок крупнее текста под ним
        let v = vec![at(10.0, 10.0, 300.0, 50.0, "Title"), at(10.0, 55.0, 300.0, 75.0, "Text")];
        assert_eq!(texts(v), ["Title", "Text"]);
    }

    #[test]
    fn на_какой_язык() {
        let b = |t: &str| group(vec![at(0.0, 0.0, 100.0, 20.0, t)], &|_| ([0; 3], [255; 3]));
        assert!(to_russian(&b("Hello, world")));
        assert!(to_russian(&b("今日は")));
        assert!(!to_russian(&b("Привет, как дела в Isle")));
        assert!(wants("Привет", false) && !wants("Привет", true) && !wants("12:30", true) && !wants("OK", false));
    }

    #[test]
    fn куски_для_бесплатного_перевода() {
        let t = "Первое предложение тут. ".repeat(40);
        let p = pieces(&t, 450);
        assert!(p.iter().all(|s| s.len() <= 450 && s.ends_with('.')));
        assert_eq!(p.join(" "), t.trim());
        assert!(pieces(&"я".repeat(900), 450).iter().all(|s| s.len() <= 450));
        assert!(pieces(" ", 450).is_empty());
    }

    #[test]
    fn ответ_бесплатного_перевода() {
        let ok = r#"{"responseData":{"translatedText":"It&#39;s ok"},"responseStatus":200}"#;
        assert_eq!(memory_text(ok).unwrap(), "It's ok");
        assert!(
            memory_text(r#"{"responseData":{"translatedText":"X"},"responseStatus":"429"}"#)
                .unwrap_err()
                .contains("кончился")
        );
        assert!(memory_text("<html>").is_err());
    }

    #[test]
    fn панель_у_края_экрана() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let mon = r(0, 0, 1920, 1080);
        // под областью, над ней, внутри
        assert!(Place::new(r(100, 100, 900, 400), mon, 1.0).bar.1 > 300.0);
        assert_eq!(Place::new(r(100, 700, 900, 1078), mon, 1.0).bar.1, 0.0);
        let p = Place::new(mon, mon, 1.25);
        assert!(p.bar.1 * 1.25 < 1080.0 && p.bar.1 > 700.0);
        // узкая область у левого края: панель не уезжает за экран
        assert_eq!(Place::new(r(0, 0, 40, 30), mon, 1.0).win.left, -2);
    }

    #[test]
    fn цвета_берутся_с_места() {
        let mut s = Shot {
            w: 40,
            h: 20,
            bgra: [200, 210, 220, 255].repeat(800),
        };
        for x in 10..30 {
            let i = (10 * 40 + x) * 4;
            s.bgra[i..i + 3].copy_from_slice(&[10, 20, 30]);
        }
        let a = Area {
            x0: 5.0,
            y0: 5.0,
            x1: 35.0,
            y1: 15.0,
        };
        assert_eq!(colours(&s, &a), ([200, 210, 220], [10, 20, 30]));
    }

    #[test]
    fn лимит_на_полпути_не_выбрасывает_готовое() {
        let one = |t: &str| {
            if t == "стоп" {
                Err("лимит".to_string())
            } else {
                Ok(t.to_uppercase())
            }
        };
        assert_eq!(partly(&["а", "стоп", "б"], one).unwrap(), ["А", "", ""]);
        assert!(partly(&["стоп", "б"], one).is_err());
    }
}
