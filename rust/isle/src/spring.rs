//! Пружины размера острова: полунеявный Эйлер с подшагами не длиннее 1/240 с —
//! тот же расчёт, что в C#-версии (`MainWindow.StepIslandSpring`), поэтому характер движения совпадает.

/// Затухание, при котором пружина перелетает цель не больше чем на `overshoot_px` точек.
/// `delta` — длина пути: на коротком пути перелёт в точках тот же, значит, в долях — больше.
pub fn damping(stiffness: f64, mass: f64, overshoot_px: f64, delta: f64) -> f64 {
    let o = (overshoot_px / delta.abs().max(1.0)).min(0.113);
    let r = -o.ln() / std::f64::consts::PI;
    let zeta = r / (1.0 + r * r).sqrt();
    2.0 * (stiffness * mass).sqrt() * zeta
}

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub x: f64,
    pub v: f64,
    pub target: f64,
    k: f64,
    m: f64,
    c: f64,
}

impl Spring {
    pub fn new(x: f64) -> Self {
        Self {
            x,
            v: 0.0,
            target: x,
            k: 460.0,
            m: 0.85,
            c: 0.0,
        }
    }

    /// Новая цель. Скорость сохраняется: прерванная анимация подхватывается без рывка.
    pub fn retarget(&mut self, target: f64, k: f64, m: f64, overshoot_px: f64) {
        self.k = k;
        self.m = m;
        self.c = damping(k, m, overshoot_px, target - self.x);
        self.target = target;
    }

    pub fn step(&mut self, dt: f64) {
        let n = ((dt * 240.0).ceil() as usize).max(1);
        let h = dt / n as f64;
        for _ in 0..n {
            self.v += (-self.k * (self.x - self.target) - self.c * self.v) / self.m * h;
            self.x += self.v * h;
        }
    }

    pub fn settled(&self) -> bool {
        (self.x - self.target).abs() < 0.2 && self.v.abs() < 2.0
    }

    pub fn snap(&mut self) {
        self.x = self.target;
        self.v = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Spring, secs: f64, fps: f64) -> f64 {
        let mut peak = s.x;
        let up = s.target > s.x;
        let mut t = 0.0;
        while t < secs {
            s.step(1.0 / fps);
            peak = if up { peak.max(s.x) } else { peak.min(s.x) };
            t += 1.0 / fps;
        }
        peak
    }

    #[test]
    fn приходит_к_цели() {
        let mut s = Spring::new(34.0);
        s.retarget(470.0, 760.0, 0.9, 7.0);
        run(&mut s, 2.0, 144.0);
        assert!(s.settled(), "x={} v={}", s.x, s.v);
    }

    #[test]
    fn перелёт_в_пределах_заданного() {
        let mut s = Spring::new(34.0);
        s.retarget(470.0, 760.0, 0.9, 7.0);
        let peak = run(&mut s, 2.0, 240.0);
        assert!(peak > 470.0 && peak < 470.0 + 9.0, "peak={peak}");
    }

    #[test]
    fn не_зависит_от_частоты_кадров() {
        let mut a = Spring::new(0.0);
        let mut b = Spring::new(0.0);
        a.retarget(400.0, 760.0, 0.9, 16.0);
        b.retarget(400.0, 760.0, 0.9, 16.0);
        run(&mut a, 0.25, 60.0);
        run(&mut b, 0.25, 240.0);
        assert!((a.x - b.x).abs() < 2.0, "60 Гц {} против 240 Гц {}", a.x, b.x);
    }

    #[test]
    fn затухание_ограничено() {
        // очень длинный путь — доля перелёта упирается в 0,113
        let c1 = damping(760.0, 0.9, 7.0, 10_000.0);
        let c2 = damping(760.0, 0.9, 7.0, 100_000.0);
        assert!(c1 > 0.0 && c2 > 0.0);
        let short = damping(760.0, 0.9, 7.0, 10.0);
        assert!((short - damping(760.0, 0.9, 7.0, 61.9)).abs() < 1.0);
    }
}
