//! Режим OLED: свёрнутая чёлка уезжает за край экрана, чтобы неподвижная картинка не выжигала пиксели.
//! Здесь только решение «спрятать или показать»; саму езду ведёт `Island::slide`.

use std::time::{Duration, Instant};

/// только что закрыли панель или включили режим
const SOON: Duration = Duration::from_millis(1200);

#[derive(Default)]
pub struct Oled {
    on: bool,
    stay: Duration,
    /// когда уезжать; `None` — чёлка занята или уже спрятана
    due: Option<Instant>,
    pub hidden: bool,
    /// вызвана плашкой: уведомила — и сразу обратно
    guest: bool,
    /// была раскрыта панель
    open: bool,
}

/// Что сейчас с островом.
#[derive(Clone, Copy, PartialEq)]
pub enum Now {
    /// панель раскрыта
    Open,
    Toast,
    /// свёрнут; `true` — на нём курсор или курсор упёрся в край над ним
    Pill(bool),
}

impl Oled {
    pub fn apply(&mut self, on: bool, secs: f64, now: Instant) {
        self.stay = Duration::from_secs_f64(secs.clamp(2.0, 600.0));
        if on && !self.on {
            self.due = Some(now + Duration::from_secs(3));
        }
        self.on = on;
    }

    /// Каждый такт. `true` — спрятать или показать.
    pub fn tick(&mut self, now: Instant, what: Now) -> bool {
        let was = self.hidden;
        match what {
            _ if !self.on => {
                *self = Self {
                    stay: self.stay,
                    ..Self::default()
                }
            }
            Now::Open => (self.hidden, self.guest, self.open, self.due) = (false, false, true, None),
            Now::Toast => {
                self.guest |= self.hidden;
                (self.hidden, self.due) = (false, None);
            }
            Now::Pill(true) => (self.hidden, self.guest, self.open, self.due) = (false, false, false, Some(now + self.stay)),
            Now::Pill(false) if self.hidden => {}
            Now::Pill(false) => {
                let wait = if self.open { SOON } else { self.stay };
                let due = *self.due.get_or_insert(now + wait);
                self.open = false;
                self.hidden = self.guest || now >= due;
                if self.hidden {
                    (self.guest, self.due) = (false, None);
                }
            }
        }
        was != self.hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: Instant, s: f64) -> Instant {
        t + Duration::from_secs_f64(s)
    }

    #[test]
    fn прячется_и_выезжает_к_курсору() {
        let t = Instant::now();
        let mut o = Oled::default();
        assert!(!o.tick(t, Now::Pill(false)), "выключен — ничего не делает");
        o.apply(true, 10.0, t);
        assert!(!o.tick(at(t, 2.0), Now::Pill(false)));
        assert!(o.tick(at(t, 3.1), Now::Pill(false)) && o.hidden);
        assert!(!o.tick(at(t, 60.0), Now::Pill(false)), "спрятана — и не мигает");
        assert!(o.tick(at(t, 61.0), Now::Pill(true)) && !o.hidden);
        assert!(!o.tick(at(t, 70.0), Now::Pill(false)));
        assert!(o.tick(at(t, 71.1), Now::Pill(false)) && o.hidden);
        o.apply(false, 10.0, at(t, 72.0));
        assert!(o.tick(at(t, 72.0), Now::Pill(false)) && !o.hidden, "выключили — вернулась");
    }

    #[test]
    fn плашка_показывается_и_сразу_уходит() {
        let t = Instant::now();
        let mut o = Oled::default();
        o.apply(true, 10.0, t);
        o.tick(at(t, 4.0), Now::Pill(false));
        assert!(o.tick(at(t, 5.0), Now::Toast) && !o.hidden);
        assert!(o.tick(at(t, 9.0), Now::Pill(false)) && o.hidden);
        // плашка при видимой чёлке её не прячет раньше срока
        o.tick(at(t, 10.0), Now::Pill(true));
        o.tick(at(t, 11.0), Now::Toast);
        assert!(!o.tick(at(t, 15.0), Now::Pill(false)));
        assert!(o.tick(at(t, 25.1), Now::Pill(false)));
    }

    #[test]
    fn после_панели_уходит_быстро() {
        let t = Instant::now();
        let mut o = Oled::default();
        o.apply(true, 30.0, t);
        o.tick(at(t, 1.0), Now::Open);
        assert!(!o.tick(at(t, 50.0), Now::Pill(false)));
        assert!(o.tick(at(t, 51.3), Now::Pill(false)));
    }
}
