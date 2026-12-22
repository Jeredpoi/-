//! Таймер — как `TimerService` в C#-версии: идёт в фоне, время видно в свёрнутой чёлке.

use std::time::{Duration, Instant};

const DAY: f64 = 24.0 * 3600.0;

pub struct Timer {
    pub total: Duration,
    /// сколько оставалось на момент старта или паузы; ноль — таймер не заведён
    left0: Duration,
    /// идёт с этого момента
    since: Option<Instant>,
}

impl Timer {
    pub fn new() -> Self {
        Self {
            total: Duration::from_secs(300),
            left0: Duration::ZERO,
            since: None,
        }
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn paused(&self) -> bool {
        self.since.is_none() && !self.left0.is_zero()
    }

    /// Заведён: идёт или на паузе.
    pub fn active(&self) -> bool {
        self.running() || self.paused()
    }

    pub fn left(&self) -> Duration {
        match self.since {
            Some(t) => self.left0.saturating_sub(t.elapsed()),
            None if self.paused() => self.left0,
            None => self.total,
        }
    }

    pub fn fraction(&self) -> f64 {
        self.left().as_secs_f64() / self.total.as_secs_f64()
    }

    /// Старт или продолжение после паузы. Уже идущий отсчёт не сбрасывает.
    pub fn start(&mut self) {
        if self.running() {
            return;
        }
        if !self.paused() {
            self.left0 = self.total;
        }
        self.since = Some(Instant::now());
    }

    pub fn start_new(&mut self, total: Duration) {
        if total.is_zero() {
            return;
        }
        self.reset();
        self.total = total;
        self.start();
    }

    pub fn pause(&mut self) {
        let left = self.left();
        // время уже вышло — пусть сработает звонок, а не пауза на нуле
        if self.running() && !left.is_zero() {
            self.left0 = left;
            self.since = None;
        }
    }

    pub fn reset(&mut self) {
        self.since = None;
        self.left0 = Duration::ZERO;
    }

    /// Чтобы пережить перезапуск: всего, осталось и время конца (секунды; у паузы — 0).
    pub fn park(&self, now: u64) -> Option<(u64, u64, u64)> {
        let left = self.secs_up();
        self.active().then(|| (self.total.as_secs(), left, if self.running() { now + left } else { 0 }))
    }

    /// Обратно после перезапуска. Время вышло, пока Isle не работал, — звоним сразу, если это было недавно.
    pub fn unpark(&mut self, (total, left, end): (u64, u64, u64), now: u64) {
        if self.active() || total == 0 || left == 0 || left > total || end > now + total {
            return;
        }
        let left = match end {
            0 => left,
            _ if now > end + 3600 => return,
            _ => end.saturating_sub(now).max(1),
        };
        self.total = Duration::from_secs(total);
        self.left0 = Duration::from_secs(left);
        self.since = (end > 0).then(Instant::now);
    }

    /// `true` — время только что вышло (один раз).
    pub fn finished(&mut self) -> bool {
        let done = self.running() && self.left().is_zero();
        if done {
            self.reset();
        }
        done
    }

    /// Сколько секунд показывать в чёлке: с округлением вверх, 0:00 — только когда время вышло.
    pub fn secs_up(&self) -> u64 {
        self.left().as_secs_f64().ceil() as u64
    }
}

/// «4:59», «1:02:05».
pub fn format(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// «5» = 5 минут, «30с», «90 сек», «1:30», «2м», «1ч 20м», «1.5ч». Меньше суток.
pub fn parse(text: &str) -> Option<Duration> {
    let t = text.trim().to_lowercase().replace(',', ".");
    let secs = if t.contains(':') { colon(&t)? } else { units(&t)? };
    (secs > 0.0 && secs < DAY).then(|| Duration::from_secs_f64(secs))
}

fn colon(t: &str) -> Option<f64> {
    let p: Vec<&str> = t.split(':').collect();
    if !(2..=3).contains(&p.len()) || p.iter().any(|x| x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let n: Vec<f64> = p.iter().map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if p[1..].iter().any(|x| x.len() > 2) || n[1..].iter().any(|&x| x >= 60.0) {
        return None;
    }
    Some(if n.len() == 3 {
        n[0] * 3600.0 + n[1] * 60.0 + n[2]
    } else {
        n[0] * 60.0 + n[1]
    })
}

fn units(t: &str) -> Option<f64> {
    let (mut rest, mut total) = (t, 0.0);
    while !rest.is_empty() {
        let cut = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        let (num, tail) = rest.split_at(cut);
        // «.5» и «5.» числами не считаем, как и в C#
        if num.starts_with('.') || num.ends_with('.') {
            return None;
        }
        let n: f64 = num.parse().ok()?;
        if !n.is_finite() || n <= 0.0 {
            return None;
        }
        let tail = tail.trim_start();
        let cut = tail
            .find(|c: char| !(c.is_ascii_lowercase() || ('а'..='я').contains(&c) || c == 'ё'))
            .unwrap_or(tail.len());
        let (unit, tail) = tail.split_at(cut);
        total += n * match unit.chars().next() {
            None | Some('м' | 'm') => 60.0,
            Some('с' | 's') => 1.0,
            Some('ч' | 'h') => 3600.0,
            _ => return None,
        };
        rest = tail.trim_start();
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn разбор_времени() {
        let s = |t| parse(t).map(|d| d.as_secs());
        for (t, want) in [
            ("5", 300),
            ("30с", 30),
            ("90 сек", 90),
            ("1:30", 90),
            ("2м", 120),
            ("1ч 20м", 4800),
            ("1.5ч", 5400),
            ("1,5 часа", 5400),
            ("1:02:03", 3723),
            ("10 min", 600),
        ] {
            assert_eq!(s(t), Some(want), "{t}");
        }
        for t in [
            "",
            "  ",
            "0",
            "-5",
            "24ч",
            "1:75",
            "1:2:3:4",
            "abc",
            "5 попугаев",
            "1:",
            "99999999999999999999",
            "5!",
            "1..5",
        ] {
            assert_eq!(s(t), None, "{t}");
        }
    }

    #[test]
    fn вид_времени() {
        assert_eq!(format(299), "4:59");
        assert_eq!(format(3725), "1:02:05");
        assert_eq!(format(0), "0:00");
    }

    #[test]
    fn ход_таймера() {
        let mut t = Timer::new();
        assert!(!t.active());
        t.start_new(Duration::from_millis(40));
        assert!(t.running() && !t.finished());
        t.pause();
        let left = t.left();
        std::thread::sleep(Duration::from_millis(5));
        assert!(t.paused() && t.left() == left);
        t.start();
        std::thread::sleep(Duration::from_millis(50));
        assert!(t.finished());
        assert!(!t.finished() && !t.active());
        assert_eq!(t.left(), Duration::from_millis(40));
    }

    #[test]
    fn переживает_перезапуск() {
        let mut t = Timer::new();
        assert_eq!(t.park(1000), None);
        t.start_new(Duration::from_secs(300));
        let p = t.park(1000).unwrap();
        assert_eq!(p, (300, 300, 1300));
        let back = |p, now| {
            let mut t = Timer::new();
            t.unpark(p, now);
            t
        };
        assert_eq!(back(p, 1100).secs_up(), 200);
        assert_eq!(back(p, 1400).secs_up(), 1, "вышел без нас — звонит сразу");
        assert!(!back(p, 9000).active(), "давно прошло — молчим");
        t.pause();
        let p = t.park(1000).unwrap();
        assert!(p.2 == 0 && back(p, 99_000).paused());
        assert!(!back((0, 5, 0), 1).active() && !back((10, 50, 0), 1).active());
    }
}
