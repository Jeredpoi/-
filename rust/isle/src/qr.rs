//! QR-код для ссылки: байтовый режим, уровень L, версии 1–5 (до 106 байт) — больше для адреса не нужно.

/// Сторона в клетках и сами клетки по строкам, `true` — тёмная.
#[derive(Clone, PartialEq, Debug)]
pub struct Code {
    pub size: usize,
    pub dark: Vec<bool>,
}

/// (байт данных, байт для исправления ошибок) по версиям; блок один.
const SPACE: [(usize, usize); 5] = [(19, 7), (34, 10), (55, 15), (80, 20), (108, 26)];

pub fn encode(text: &str) -> Option<Code> {
    let b = text.as_bytes();
    // 4 бита режима и 8 бит длины
    let v = SPACE.iter().position(|s| b.len() + 2 <= s.0)?;
    let (room, ecc) = SPACE[v];
    let mut data = Vec::with_capacity(room + ecc);
    let mut last = 4u8; // режим «байты»
    for &x in [b.len() as u8].iter().chain(b) {
        data.push(last << 4 | x >> 4);
        last = x & 15;
    }
    data.push(last << 4);
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if data.len() >= room {
            break;
        }
        data.push(pad);
    }
    let fix = remainder(&data, ecc);
    data.extend(fix);
    // маска, с которой узор ровнее всего
    (0..8).map(|m| draw(v + 1, &data, m)).min_by_key(penalty)
}

fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1D } else { 0 };
        b >>= 1;
    }
    r
}

/// Байты Рида — Соломона.
fn remainder(data: &[u8], n: usize) -> Vec<u8> {
    let mut poly = vec![0u8; n];
    poly[n - 1] = 1;
    let mut root = 1;
    for _ in 0..n {
        for i in 0..n {
            poly[i] = mul(poly[i], root) ^ poly.get(i + 1).copied().unwrap_or(0);
        }
        root = mul(root, 2);
    }
    let mut r = vec![0u8; n];
    for d in data {
        let k = d ^ r.remove(0);
        r.push(0);
        for (x, p) in r.iter_mut().zip(&poly) {
            *x ^= mul(*p, k);
        }
    }
    r
}

fn draw(version: usize, data: &[u8], mask: u32) -> Code {
    let n = 17 + version * 4;
    let mut c = Code {
        size: n,
        dark: vec![false; n * n],
    };
    let mut fixed = vec![false; n * n];
    let mut set = |c: &mut Code, x: usize, y: usize, on: bool| {
        c.dark[y * n + x] = on;
        fixed[y * n + x] = true;
    };
    for i in 0..n {
        set(&mut c, 6, i, i % 2 == 0);
        set(&mut c, i, 6, i % 2 == 0);
    }
    // три больших квадрата с белым полем и один маленький
    for (cx, cy) in [(3i32, 3i32), (n as i32 - 4, 3), (3, n as i32 - 4)] {
        for (dx, dy) in (-4..=4).flat_map(|y| (-4..=4).map(move |x| (x, y))) {
            let (x, y) = (cx + dx, cy + dy);
            if (0..n as i32).contains(&x) && (0..n as i32).contains(&y) {
                let d = dx.abs().max(dy.abs());
                set(&mut c, x as usize, y as usize, d != 2 && d != 4);
            }
        }
    }
    if version > 1 {
        for (dx, dy) in (0..5usize).flat_map(|y| (0..5usize).map(move |x| (x, y))) {
            let d = dx.abs_diff(2).max(dy.abs_diff(2));
            set(&mut c, n - 9 + dx, n - 9 + dy, d != 1);
        }
    }
    // уровень L и маска — дважды, с защитой от ошибок
    let kind = 1 << 3 | mask;
    let mut rem = kind;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    let bits = (kind << 10 | rem) ^ 0x5412;
    for i in 0..15usize {
        let on = bits >> i & 1 != 0;
        let (x, y) = match i {
            0..=5 => (8, i),
            6 => (8, 7),
            7 => (8, 8),
            8 => (7, 8),
            _ => (14 - i, 8),
        };
        set(&mut c, x, y, on);
        let (x, y) = if i < 8 { (n - 1 - i, 8) } else { (8, n - 15 + i) };
        set(&mut c, x, y, on);
    }
    set(&mut c, 8, n - 8, true);

    // данные — змейкой по два столбца снизу вверх и обратно
    let mut k = 0;
    let mut right = n as i32 - 1;
    let mut up = true;
    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for i in 0..n {
            let y = if up { n - 1 - i } else { i };
            for x in [right as usize, right as usize - 1] {
                if fixed[y * n + x] {
                    continue;
                }
                let bit = data.get(k / 8).is_some_and(|b| b >> (7 - k % 8) & 1 != 0);
                k += 1;
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                c.dark[y * n + x] = bit ^ flip;
            }
        }
        up = !up;
        right -= 2;
    }
    c
}

/// Чем больше одноцветных пятен и ложных «углов», тем хуже читается.
fn penalty(c: &Code) -> i32 {
    let n = c.size;
    let at = |x: usize, y: usize| c.dark[y * n + x];
    let mut p = 0;
    for turn in [false, true] {
        let get = |a: usize, b: usize| if turn { at(b, a) } else { at(a, b) };
        for b in 0..n {
            let (mut run, mut bits) = (0, 0u32);
            for a in 0..n {
                run = if a > 0 && get(a, b) == get(a - 1, b) { run + 1 } else { 1 };
                p += match run {
                    5 => 3,
                    6.. => 1,
                    _ => 0,
                };
                bits = (bits << 1 | get(a, b) as u32) & 0x7FF;
                if a >= 10 && matches!(bits, 0b10111010000 | 0b00001011101) {
                    p += 40;
                }
            }
        }
    }
    for (x, y) in (1..n).flat_map(|y| (1..n).map(move |x| (x, y))) {
        let v = at(x, y);
        if v == at(x - 1, y) && v == at(x, y - 1) && v == at(x - 1, y - 1) {
            p += 3;
        }
    }
    let share = c.dark.iter().filter(|d| **d).count() * 100 / (n * n);
    p + share.abs_diff(50) as i32 / 5 * 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn читается_обратно() {
        for text in [
            "http://a",
            "http://192.168.1.5:47123/0123456789abcdef/",
            &"https://192-168-100-100.local-ip.sh/".repeat(2),
        ] {
            let c = encode(text).unwrap();
            let (k, m) = (4, 4);
            let side = (c.size + m * 2) * k;
            let mut img = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
                let (x, y) = ((x / k).wrapping_sub(m), (y / k).wrapping_sub(m));
                if x < c.size && y < c.size && c.dark[y * c.size + x] { 0 } else { 255 }
            });
            let grids = img.detect_grids();
            assert_eq!(grids[0].decode().unwrap().1, text);
        }
        assert!(encode(&"a".repeat(107)).is_none());
    }
}
