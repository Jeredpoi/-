//! Чтение текста с картинки своей нейросетью (PP-OCRv5, Apache 2.0): одна модель находит строки,
//! вторая читает русский и латиницу. Всё на этом компьютере, без интернета и языков Windows.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rten::{Model, ModelOptions, OpRegistry, RunError, RunOptions, ThreadPool, ValueOrView, op_types as op};
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

static DET: &[u8] = include_bytes!("../assets/ocr/det.bin");
static REC: &[u8] = include_bytes!("../assets/ocr/rec.bin");
static DICT: &str = include_str!("../assets/ocr/dict.txt");

/// Высота строки, на которой училась читающая модель.
const LINE_H: usize = 48;

/// Картинка BGRA.
pub struct Pic<'a> {
    pub w: usize,
    pub h: usize,
    pub bgra: &'a [u8],
}

/// Строка на картинке, в её точках.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Area {
    fn h(&self) -> f32 {
        self.y1 - self.y0
    }
}

impl Pic<'_> {
    /// Цвет между точками; за краем — крайняя точка.
    fn at(&self, x: f32, y: f32, c: usize) -> f32 {
        let (x, y) = (x.clamp(0.0, self.w as f32 - 1.0), y.clamp(0.0, self.h as f32 - 1.0));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let p = |x: usize, y: usize| self.bgra[(y * self.w + x) * 4 + c] as f32;
        (p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx) * (1.0 - ty) + (p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx) * ty
    }

    /// Кусок картинки размером `w`×`h` точек; при уменьшении соседние точки усредняются.
    fn cut(&self, a: Area, w: usize, h: usize, norm: impl Fn(f32, usize) -> f32) -> NdTensor<f32, 4> {
        let (kx, ky) = ((a.x1 - a.x0) / w as f32, (a.y1 - a.y0) / h as f32);
        let (nx, ny) = ((kx.ceil() as usize).clamp(1, 4), (ky.ceil() as usize).clamp(1, 4));
        let mut out = vec![0f32; 3 * w * h];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let mut sum = 0.0;
                    for j in 0..ny {
                        for i in 0..nx {
                            let fx = a.x0 + (x as f32 + (i as f32 + 0.5) / nx as f32) * kx - 0.5;
                            let fy = a.y0 + (y as f32 + (j as f32 + 0.5) / ny as f32) * ky - 0.5;
                            sum += self.at(fx, fy, c);
                        }
                    }
                    out[(c * h + y) * w + x] = norm(sum / (nx * ny) as f32 / 255.0, c);
                }
            }
        }
        NdTensor::from_data([1, 3, h, w], out)
    }
}

/// Модель из `assets/ocr`: веса лежат вдвое короче (`pack.py`), здесь возвращаются к полному виду.
fn unpack(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() * 2);
    let mut rest = b;
    let mut raw = true;
    while let Some((n, tail)) = rest.split_first_chunk::<4>() {
        let n = u32::from_le_bytes(*n) as usize * if raw { 1 } else { 2 };
        let (part, tail) = tail.split_at(n.min(tail.len()));
        if raw {
            out.extend_from_slice(part);
        } else {
            out.extend(part.as_chunks::<2>().0.iter().flat_map(|h| half(u16::from_le_bytes(*h)).to_le_bytes()));
        }
        rest = tail;
        raw = !raw;
    }
    out
}

/// Число половинной точности.
fn half(h: u16) -> f32 {
    let (e, m) = ((h >> 10 & 31) as i32, (h & 1023) as f32);
    let v = if e == 0 { m * 2f32.powi(-24) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
    if h >> 15 == 1 { -v } else { v }
}

pub struct Reader {
    det: Model,
    rec: Model,
    dict: Vec<char>,
}

impl Reader {
    pub fn new() -> Result<Reader, String> {
        // только нужные действия: со всеми Isle толще
        let ops = OpRegistry::with_ops(&[
            &op::Add,
            &op::AveragePool,
            &op::BatchNormalization,
            &op::Concat,
            &op::Conv,
            &op::ConvTranspose,
            &op::Div,
            &op::GlobalAveragePool,
            &op::HardSigmoid,
            &op::Identity,
            &op::MatMul,
            &op::Mul,
            &op::Pow,
            &op::ReduceMean,
            &op::Relu,
            &op::Reshape,
            &op::Resize,
            &op::Shape,
            &op::Sigmoid,
            &op::Slice,
            &op::Softmax,
            &op::Sqrt,
            &op::Squeeze,
            &op::Sub,
            &op::Transpose,
            &op::Unsqueeze,
        ]);
        let opt = ModelOptions::with_ops(ops);
        let load = |m: &[u8]| opt.load(unpack(m)).map_err(|e| e.to_string());
        Ok(Reader {
            det: load(DET)?,
            rec: load(REC)?,
            dict: DICT.lines().filter_map(|l| l.chars().next()).collect(),
        })
    }

    fn run(m: &Model, x: &NdTensor<f32, 4>, thread_pool: Option<Arc<ThreadPool>>) -> Result<(Vec<usize>, Vec<f32>), String> {
        let bad = |e: RunError| e.to_string();
        let mut opt = RunOptions::default();
        opt.thread_pool = thread_pool;
        let v = m.run_one(ValueOrView::from(x.view()), Some(opt)).map_err(bad)?;
        let t: rten_tensor::Tensor<f32> = v.try_into().map_err(|_| "не тот ответ модели".to_string())?;
        Ok((t.shape().to_vec(), t.to_vec()))
    }

    /// Где на картинке строки текста.
    pub fn find(&self, p: &Pic) -> Result<Vec<Area>, String> {
        // мелкие куски увеличиваем: буквы ниже 10 точек модель пропускает
        let side = p.w.max(p.h) as f32;
        let k = (1920.0 / side).clamp(0.5, 2.0);
        let snap = |v: usize| (((v as f32 * k) / 32.0).round().max(1.0) as usize) * 32;
        let (w, h) = (snap(p.w), snap(p.h));
        let (mean, std) = ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        let all = Area {
            x0: 0.0,
            y0: 0.0,
            x1: p.w as f32,
            y1: p.h as f32,
        };
        let x = p.cut(all, w, h, |v, c| (v - mean[c]) / std[c]);
        let (_, map) = Self::run(&self.det, &x, None)?;
        let (kx, ky) = (p.w as f32 / w as f32, p.h as f32 / h as f32);
        Ok(join(areas(&map, w, h))
            .into_iter()
            .map(|a| Area {
                x0: (a.x0 * kx).max(0.0),
                y0: (a.y0 * ky).max(0.0),
                x1: (a.x1 * kx).min(p.w as f32),
                y1: (a.y1 * ky).min(p.h as f32),
            })
            .collect())
    }

    /// Прочитать одну строку: текст и уверенность от 0 до 1.
    fn line(&self, p: &Pic, a: Area, pool: &Arc<ThreadPool>) -> Result<(String, f32), String> {
        let mut words = self.words(p, a, pool)?;
        // неуверенно — ещё раз с рамкой чуть теснее и чуть просторнее: бледную строку это часто спасает
        if mean(&words) < 0.7 {
            for d in [-0.12, 0.12] {
                let d = a.h() * d;
                let near = Area {
                    y0: (a.y0 - d).max(0.0),
                    y1: (a.y1 + d).min(p.h as f32),
                    ..a
                };
                let again = self.words(p, near, pool)?;
                if mean(&again) > mean(&words) + 0.02 && letters(&again) >= letters(&words) {
                    words = again;
                }
            }
        }
        // русское слово посреди английской строки модель пишет латиницей — такие перечитываем без соседей
        let mut i = 0;
        while i < words.len() {
            let run = words[i..].iter().take_while(|w| w.shaky()).count();
            if run > 0 && run < words.len() {
                let (x0, x1) = (words[i].x0 - a.h() * 0.3, words[i + run - 1].x1 + a.h() * 0.3);
                let again = self.words(
                    p,
                    Area {
                        x0: x0.max(a.x0),
                        x1: x1.min(a.x1),
                        ..a
                    },
                    pool,
                )?;
                let old = &words[i..i + run];
                if mean(&again) > mean(old) + 0.04 && letters(&again) >= letters(old) && again.len() <= run {
                    let n = again.len();
                    words.splice(i..i + run, again);
                    i += n;
                    continue;
                }
            }
            i += run.max(1);
        }
        let ru = words.iter().any(|w| w.text.chars().any(cyrillic));
        let text: Vec<String> = words.iter().map(|w| digits(&lone(&w.text, ru))).collect();
        Ok((text.join(" "), mean(&words)))
    }

    /// Слова куска картинки и где они стоят.
    fn words(&self, p: &Pic, a: Area, pool: &Arc<ThreadPool>) -> Result<Vec<Word>, String> {
        let w = ((a.x1 - a.x0) / a.h().max(1.0) * LINE_H as f32).ceil().clamp(16.0, 3200.0) as usize;
        let x = p.cut(a, w, LINE_H, |v, _| (v - 0.5) / 0.5);
        let (shape, v) = Self::run(&self.rec, &x, Some(pool.clone()))?;
        let mut out = self.spell(&v, *shape.last().unwrap_or(&1));
        let k = (a.x1 - a.x0) / (v.len() / shape.last().unwrap_or(&1).max(&1)).max(1) as f32;
        for w in &mut out {
            (w.x0, w.x1) = (a.x0 + w.x0 * k, a.x0 + w.x1 * k);
        }
        Ok(out)
    }

    /// Ответ модели — буквы по шагам: повторы и пустые места убираются.
    fn spell(&self, v: &[f32], n: usize) -> Vec<Word> {
        let steps: Vec<&[f32]> = v.chunks_exact(n.max(1)).collect();
        let space = self.dict.len() + 1;
        let mut out = Vec::new();
        let mut from = 0;
        for to in 0..=steps.len() {
            if to < steps.len() && best(steps[to], |_| true).0 != space {
                continue;
            }
            let part = &steps[from..to];
            // в слове одна азбука: похожие буквы («с» и «c») модель путает, а слово целиком — нет
            let a = self.word(part, |c| !c.is_alphabetic() || matches!(c, '\u{400}'..='\u{4ff}'));
            let b = self.word(part, |c| !c.is_alphabetic() || c.is_ascii());
            let mut w = if a.score >= b.score { a } else { b };
            if !w.text.is_empty() {
                (w.x0, w.x1) = (from as f32 + w.x0, from as f32 + w.x1);
                out.push(w);
            }
            from = to + 1;
        }
        out
    }

    /// Слово из шагов модели, где годятся только подходящие буквы.
    fn word(&self, steps: &[&[f32]], fits: impl Fn(char) -> bool) -> Word {
        let fits = |i: usize| i == 0 || self.dict.get(i - 1).is_some_and(|c| fits(*c));
        let mut w = Word {
            text: String::new(),
            score: 0.0,
            sure: 0.0,
            x0: -1.0,
            x1: 0.0,
        };
        let mut last = 0;
        for (at, s) in steps.iter().enumerate() {
            let (i, p) = best(s, fits);
            w.score += p.max(1e-6).ln();
            if i != 0 && i != last {
                w.text.push(self.dict[i - 1]);
                w.sure += p;
            }
            if i != 0 {
                w.x0 = if w.x0 < 0.0 { at as f32 } else { w.x0 };
                w.x1 = at as f32 + 1.0;
            }
            last = i;
        }
        w
    }

    /// Весь текст картинки сверху вниз, слева направо.
    pub fn read(&self, p: &Pic) -> Result<String, String> {
        Ok(rows(self.lines(p)?))
    }

    /// Строки как есть: где стоит и что написано.
    pub fn lines(&self, p: &Pic) -> Result<Vec<(Area, String)>, String> {
        let all = self.find(p)?;
        let next = AtomicUsize::new(0);
        let n = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8).min(all.len().max(1));
        // строки читаются одновременно: по одной на поток
        let work = || -> Result<Vec<(Area, String)>, String> {
            let pool = Arc::new(ThreadPool::with_num_threads(1));
            let mut got = Vec::new();
            while let Some(a) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                let (t, sure) = self.line(p, *a, &pool)?;
                if sure > 0.5 && !t.is_empty() {
                    got.push((*a, t));
                }
            }
            Ok(got)
        };
        let got: Result<Vec<_>, String> = std::thread::scope(|s| {
            let jobs: Vec<_> = (0..n).map(|_| s.spawn(work)).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Err("поток чтения упал".into()))).collect()
        });
        let mut got: Vec<_> = got?.into_iter().flatten().collect();
        // точки и чёрточки мельче букв — соринки и маркеры, а не текст
        let mut high: Vec<f32> = got.iter().map(|g| g.0.h()).collect();
        high.sort_by(f32::total_cmp);
        let usual = high.get(high.len() / 2).copied().unwrap_or(0.0);
        got.retain(|(a, t)| a.h() > usual * 0.5 || t.chars().any(char::is_alphanumeric));
        bullets(&mut got);
        Ok(got)
    }
}

/// Точку-маркер списка модель читает как «.»: возвращаем ей вид маркера.
fn bullets(got: &mut [(Area, String)]) {
    let list = got.iter().any(|(_, t)| t.starts_with(['•', '·', '●']) || t.starts_with(". "));
    for (_, t) in got {
        let Some(rest) = t.strip_prefix(['.', '·', '●', '•']) else { continue };
        let mut c = rest.chars();
        // «.Открыть» — маркер, если рядом список; «.NET» и «.gitignore» — нет
        let word = c.next().is_some_and(char::is_uppercase) && c.next().is_some_and(char::is_lowercase);
        if rest.starts_with(' ') || list && word {
            *t = format!("• {}", rest.trim_start());
        }
    }
}

/// Прочитанное слово: сумма логарифмов шансов и сумма уверенностей букв.
struct Word {
    text: String,
    score: f32,
    sure: f32,
    x0: f32,
    x1: f32,
}

impl Word {
    /// Буквы есть, а уверенности мало.
    fn shaky(&self) -> bool {
        self.text.chars().any(char::is_alphabetic) && self.sure < 0.9 * self.text.chars().count() as f32
    }
}

/// Средняя уверенность на букву.
fn mean(w: &[Word]) -> f32 {
    w.iter().map(|w| w.sure).sum::<f32>() / letters(w).max(1) as f32
}

fn letters(w: &[Word]) -> usize {
    w.iter().map(|w| w.text.chars().count()).sum()
}

/// Одинокая буква-двойник в русской строке — предлог: «c» → «с».
fn lone(w: &str, ru: bool) -> String {
    let twin = [
        ("c", "с"),
        ("C", "С"),
        ("o", "о"),
        ("O", "О"),
        ("y", "у"),
        ("Y", "У"),
        ("k", "к"),
        ("K", "К"),
        ("B", "В"),
    ];
    if let Some(hex) = w.strip_prefix("0х") {
        return format!("0x{hex}");
    }
    twin.iter().find(|t| ru && t.0 == w).map_or(w, |t| t.1).into()
}

/// Буква «О» среди цифр — ноль: «О.4» → «0.4».
fn digits(w: &str) -> String {
    let o = |c: char| matches!(c, 'O' | 'О' | 'о' | 'o');
    let number = w.chars().all(|c| o(c) || c.is_ascii_digit() || ".,:%()-+".contains(c));
    if number && w.chars().any(|c| c.is_ascii_digit()) {
        w.chars().map(|c| if o(c) { '0' } else { c }).collect()
    } else {
        w.into()
    }
}

/// Самая вероятная из подходящих букв шага.
fn best(step: &[f32], fits: impl Fn(usize) -> bool) -> (usize, f32) {
    let all = step.iter().copied().enumerate().filter(|(i, _)| fits(*i));
    all.fold((0, f32::MIN), |b, x| if x.1 > b.1 { x } else { b })
}

pub fn cyrillic(c: char) -> bool {
    matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')
}

/// Пятна на карте модели → прямоугольники строк.
fn areas(map: &[f32], w: usize, h: usize) -> Vec<Area> {
    let mut seen = vec![false; w * h];
    let (mut out, mut stack) = (Vec::new(), Vec::new());
    for start in 0..w * h {
        if seen[start] || map[start] <= 0.3 {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1, mut sum, mut n) = (w, h, 0, 0, 0.0, 0usize);
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            sum += map[i];
            n += 1;
            let near = [(x > 0, i.wrapping_sub(1)), (x + 1 < w, i + 1), (y > 0, i.wrapping_sub(w)), (y + 1 < h, i + w)];
            for (ok, j) in near {
                if ok && !seen[j] && map[j] > 0.3 {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        let (bw, bh) = ((x1 + 1 - x0) as f32, (y1 + 1 - y0) as f32);
        if n < 12 || sum / (n as f32) < 0.5 {
            continue;
        }
        // модель метит середину строки — раздвигаем до полной высоты букв
        let d = bw * bh * 1.6 / (2.0 * (bw + bh));
        out.push(Area {
            x0: x0 as f32 - d,
            y0: y0 as f32 - d,
            x1: (x1 + 1) as f32 + d,
            y1: (y1 + 1) as f32 + d,
        });
    }
    out
}

/// Соседние слова одной строки — вместе: по обрывкам модель читает хуже.
fn join(mut all: Vec<Area>) -> Vec<Area> {
    all.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let mut out: Vec<Area> = Vec::new();
    for a in all {
        let near = |o: &&mut Area| {
            let high = o.h().min(a.h());
            let lap = o.y1.min(a.y1) - o.y0.max(a.y0);
            lap > high * 0.6 && o.h().max(a.h()) < high * 1.8 && a.x0 - o.x1 < high * 0.5
        };
        match out.iter_mut().find(near) {
            Some(o) => {
                *o = Area {
                    x0: o.x0,
                    y0: o.y0.min(a.y0),
                    x1: o.x1.max(a.x1),
                    y1: o.y1.max(a.y1),
                }
            }
            None => out.push(a),
        }
    }
    out
}

/// Куски, стоящие на одной высоте, — одна строка; далёкие друг от друга делит табуляция.
fn rows(got: Vec<(Area, String)>) -> String {
    match gutter(&got) {
        // боковое меню и страница рядом с ним — отдельно
        Some(x) => {
            let (l, r) = got.into_iter().partition(|g| g.0.x1 <= x);
            format!("{}\r\n\r\n{}", rows(l), rows(r))
        }
        None => flat(got),
    }
}

/// Пустая полоса сверху донизу, по сторонам которой строки стоят вразнобой: в таблице они были бы на одной высоте.
fn gutter(got: &[(Area, String)]) -> Option<f32> {
    let mut by: Vec<Area> = got.iter().map(|g| g.0).collect();
    by.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let mut edge = f32::MIN;
    for (i, a) in by.iter().enumerate() {
        if i >= 3 && by.len() - i >= 3 && a.x0 - edge > a.h() * 1.5 {
            let (l, r) = by.split_at(i);
            let level = |a: &Area, b: &Area| ((a.y0 + a.y1) - (b.y0 + b.y1)).abs() / 2.0 < a.h().min(b.h()) * 0.3;
            let (few, many) = if l.len() < r.len() { (l, r) } else { (r, l) };
            let paired = few.iter().filter(|a| many.iter().any(|b| level(a, b))).count();
            if paired * 2 <= few.len() {
                return Some(edge);
            }
        }
        edge = edge.max(a.x1);
    }
    None
}

/// Строка кода: по ней видно, что отступы важны.
pub fn code(t: &str) -> bool {
    t.ends_with([';', '{', '}']) || t.starts_with("//") || t.starts_with("/*")
}

fn flat(mut got: Vec<(Area, String)>) -> String {
    got.sort_by(|a, b| (a.0.y0 + a.0.y1).total_cmp(&(b.0.y0 + b.0.y1)));
    let mut rows: Vec<Vec<(Area, String)>> = Vec::new();
    for g in got {
        let mid = (g.0.y0 + g.0.y1) / 2.0;
        match rows.last_mut() {
            Some(r)
                if {
                    let f = r[0].0;
                    (mid - (f.y0 + f.y1) / 2.0).abs() < f.h().min(g.0.h()) * 0.45
                } =>
            {
                r.push(g)
            }
            _ => rows.push(vec![g]),
        }
    }
    for r in &mut rows {
        r.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
    }
    // код копируется с отступами
    let is_code = rows.iter().filter(|r| r.len() == 1 && code(&r[0].1)).count() >= 2;
    let edge = rows.iter().map(|r| r[0].0.x0).fold(f32::MAX, f32::min);
    let (wide, long) = rows.iter().flatten().fold((0.0, 0), |s, (a, t)| (s.0 + a.x1 - a.x0, s.1 + t.chars().count()));
    let letter = (wide / long.max(1) as f32).max(1.0);
    let line = |r: &[(Area, String)]| {
        let mut s = String::new();
        let mut end = f32::MIN;
        if is_code {
            s = " ".repeat(((r[0].0.x0 - edge) / letter).round() as usize);
        }
        for (i, (a, t)) in r.iter().enumerate() {
            if i > 0 {
                s.push(if a.x0 - end > a.h() * 1.5 { '\t' } else { ' ' });
            }
            s.push_str(t);
            end = a.x1;
        }
        s
    };
    // самый тесный шаг строк: заметно шире него — новый абзац
    let step = |i: usize| rows[i][0].0.y0 - rows[i - 1][0].0.y0;
    let tight = (1..rows.len()).map(step).fold(f32::MAX, f32::min);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if i > 0 {
            let (a, b) = (rows[i - 1][0].0, rows[i][0].0);
            if b.y0 - a.y1 > a.h().min(b.h()) * 0.55 && step(i) > tight * 1.35 {
                out.push(String::new());
            }
        }
        let n = columns(&rows[i..]);
        if n > 1 {
            // колонки текста читаются одна за другой, а не поперёк
            for c in 0..rows[i].len() {
                if c > 0 {
                    out.push(String::new());
                }
                out.extend(rows[i..i + n].iter().filter_map(|r| r.get(c)).map(|x| x.1.clone()));
            }
        } else {
            out.push(line(&rows[i]));
        }
        i += n;
    }
    out.join("\r\n")
}

/// Сколько строк подряд — текст в несколько колонок (1 — обычная строка). Таблица с короткими ячейками — не колонки.
fn columns(rows: &[Vec<(Area, String)>]) -> usize {
    let top = &rows[0];
    if top.len() < 2 {
        return 1;
    }
    let same = |r: &&Vec<(Area, String)>| {
        // последняя строка у левой колонки может быть, а у правой уже кончиться
        (2..=top.len()).contains(&r.len())
            && r.iter().zip(top).all(|(a, b)| (a.0.x0 - b.0.x0).abs() < b.0.h())
            && r.windows(2).all(|w| w[1].0.x0 - w[0].0.x1 > w[0].0.h() * 0.8)
    };
    let mut n = rows.iter().take_while(same).count().max(1);
    let words = |c: usize| {
        let mut v: Vec<usize> = rows[..n].iter().filter_map(|r| r.get(c)).map(|x| x.1.split(' ').count()).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    if n < 2 || (0..top.len()).any(|c| words(c) < 4) {
        return 1;
    }
    // хвост одной левой колонки
    while rows.get(n).is_some_and(|r| {
        let (a, b, up) = (r[0].0, top[0].0, rows[n - 1][0].0);
        r.len() == 1 && (a.x0 - b.x0).abs() < b.h() && a.x1 < top[1].0.x0 && a.y0 - up.y1 < b.h() * 0.55
    }) {
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn половинные_числа() {
        assert_eq!(
            [half(0x3C00), half(0xC000), half(0x3555), half(0), half(1)],
            [1.0, -2.0, 0.333_251_95, 0.0, 5.960_464_5e-8]
        );
    }

    #[test]
    fn порядок_строк() {
        let a = |x0: f32, y0: f32, x1: f32| Area { x0, y0, x1, y1: y0 + 10.0 };
        let got = vec![
            (a(80.0, 1.0, 99.0), "18 %".into()),
            (a(0.0, 30.0, 40.0), "Память".into()),
            (a(0.0, 0.0, 40.0), "Процессор".into()),
        ];
        assert_eq!(rows(got), "Процессор\t18 %\r\nПамять");
        assert_eq!(join(vec![a(0.0, 0.0, 20.0), a(24.0, 1.0, 50.0), a(80.0, 0.0, 90.0)]).len(), 2);
    }

    #[test]
    fn колонки_и_абзацы() {
        let a = |x0: f32, y0: f32, x1: f32, t: &str| (Area { x0, y0, x1, y1: y0 + 10.0 }, t.to_string());
        let got = vec![
            a(0.0, 0.0, 90.0, "раз два три четыре"),
            a(120.0, 0.0, 220.0, "one two three four"),
            a(0.0, 12.0, 90.0, "пять шесть семь восемь"),
            a(120.0, 12.0, 220.0, "five six seven eight"),
            a(0.0, 40.0, 60.0, "Конец"),
        ];
        assert_eq!(
            rows(got),
            "раз два три четыре\r\nпять шесть семь восемь\r\n\r\none two three four\r\nfive six seven eight\r\n\r\nКонец"
        );
    }

    #[test]
    fn мелкие_поправки() {
        assert_eq!([digits("О.4"), digits("1О:3O"), digits("О"), digits("О2б")], ["0.4", "10:30", "О", "О2б"]);
        let z = Area {
            x0: 0.0,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
        };
        let mut v: Vec<_> = [". Раз", ".Два", ".NET"].map(|t| (z, t.to_string())).into();
        bullets(&mut v);
        assert_eq!([&*v[0].1, &*v[1].1, &*v[2].1], ["• Раз", "• Два", ".NET"]);
    }

    /// Мелкий текст на тёмном: русский, латиница и цифры в одной строке.
    #[test]
    fn чтение_снимка() {
        let b = include_bytes!("../assets/ocr/test.gray");
        let (w, h) = (640, b.len() / 640);
        let bgra: Vec<u8> = b.iter().flat_map(|&v| [v, v, v, 255]).collect();
        let t = Reader::new().unwrap().read(&Pic { w, h, bgra: &bgra }).unwrap();
        assert_eq!(t, "Обновление Windows 11: скачано 700 МБ\r\nСъешь ещё этих мягких французских булок");
    }
}
