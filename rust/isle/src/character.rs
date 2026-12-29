//! Клоди — пиксельный оранжевый дружок в чёлке: характер и движения. Рисунок вещей и одежды — в `wardrobe.rs`.
//! Только std, без Windows: по состоянию и времени выдаёт список фигур (`Ink`).
//! Счёт — в клетках спрайта 13×9: ноги стоят на линии y = 9, минус — вверх.
//!
//! Танцы считаются в долях музыки, а не в секундах, поэтому попадают в ритм; смена занятия, танца
//! и настроения всегда идёт через плавное перетекание позы.

use crate::feel::{Eyes, Feel};
use crate::ink::{self, Ink};
use crate::wardrobe;
use std::f32::consts::{PI, TAU};

pub const BODY: u32 = 0xE07A5F;
/// ручка поверх тела — чуть темнее, иначе её не видно
const SHADE: u32 = 0xC4634A;
const EYE: u32 = 0x000000;
const BLUSH: u32 = 0xF2A08C;
/// значки настроения над головой
pub const LIGHT: u32 = 0xFFE9D6;
/// центры глаз: клетки (4, 2) и (8, 2), глаз 1×2
const EYES: [f32; 2] = [4.5, 8.5];

/// Drowsy — ночью, пока ты ещё за компьютером: глаза слипаются, зевает и потягивается.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mood {
    #[default]
    Idle,
    Music,
    Thinking,
    Done,
    Attention,
    Sleep,
    Working,
    Drowsy,
    Listening,
}

/// Одежда: первые — по погоде, остальные — на выбор в настройках.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Outfit {
    #[default]
    None,
    Winter,
    Summer,
    Rain,
    Sunny,
    Autumn,
    Storm,
    Frost,
    Heat,
    Cowboy,
    Crown,
    Wizard,
    Pirate,
    Chef,
    Party,
    Viking,
    Detective,
    Ninja,
    Flowers,
    Graduate,
    /// тема «Закат»: пиджак и очки-авиаторы
    Tropic,
    Astronaut,
    Hero,
    Knight,
    Dino,
    Bee,
    Bunny,
    Mushroom,
    Hoodie,
    Gentleman,
    Punk,
    Fire,
    Sailor,
}

const OUTFITS: [(&str, Outfit); 33] = [
    ("None", Outfit::None),
    ("Winter", Outfit::Winter),
    ("Summer", Outfit::Summer),
    ("Rain", Outfit::Rain),
    ("Sunny", Outfit::Sunny),
    ("Autumn", Outfit::Autumn),
    ("Storm", Outfit::Storm),
    ("Frost", Outfit::Frost),
    ("Heat", Outfit::Heat),
    ("Cowboy", Outfit::Cowboy),
    ("Crown", Outfit::Crown),
    ("Wizard", Outfit::Wizard),
    ("Pirate", Outfit::Pirate),
    ("Chef", Outfit::Chef),
    ("Party", Outfit::Party),
    ("Viking", Outfit::Viking),
    ("Detective", Outfit::Detective),
    ("Ninja", Outfit::Ninja),
    ("Flowers", Outfit::Flowers),
    ("Graduate", Outfit::Graduate),
    ("Tropic", Outfit::Tropic),
    ("Astronaut", Outfit::Astronaut),
    ("Hero", Outfit::Hero),
    ("Knight", Outfit::Knight),
    ("Dino", Outfit::Dino),
    ("Bee", Outfit::Bee),
    ("Bunny", Outfit::Bunny),
    ("Mushroom", Outfit::Mushroom),
    ("Hoodie", Outfit::Hoodie),
    ("Gentleman", Outfit::Gentleman),
    ("Punk", Outfit::Punk),
    ("Fire", Outfit::Fire),
    ("Sailor", Outfit::Sailor),
];

impl Outfit {
    /// Имя наряда из `BuddyOutfit` в settings.json; `None` — «auto» или незнакомое.
    pub fn parse(name: &str) -> Option<Self> {
        OUTFITS.iter().find(|(n, _)| *n == name).map(|&(_, o)| o)
    }

    /// По погоде за окном: код WMO и температура.
    pub fn for_weather(code: i32, temp: f64) -> Self {
        match code {
            95.. => Self::Storm,
            51..=67 | 80..=82 => Self::Rain,
            _ if temp <= -10.0 => Self::Frost,
            71..=77 | 85 | 86 => Self::Winter,
            _ if temp <= 3.0 => Self::Winter,
            _ if temp >= 30.0 => Self::Heat,
            _ if temp >= 25.0 => Self::Summer,
            ..=2 if temp >= 15.0 => Self::Sunny,
            _ if temp <= 12.0 => Self::Autumn,
            _ => Self::None,
        }
    }

    #[cfg(test)]
    pub fn all() -> impl Iterator<Item = (&'static str, Self)> {
        OUTFITS.into_iter()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Holiday {
    NewYear,
    Halloween,
}

/// Праздник по календарю: Новый год — с 20 декабря по 10 января, Хэллоуин — с 25 октября по 1 ноября.
pub fn holiday(month: u16, day: u16) -> Option<Holiday> {
    match (month, day) {
        (12, 20..) | (1, ..=10) => Some(Holiday::NewYear),
        (10, 25..) | (11, 1) => Some(Holiday::Halloween),
        _ => None,
    }
}

/// Занятия в покое.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Stand,
    Sit,
    Look,
    Wave,
    Hop,
    Walk,
    Stretch,
    Ball,
    Book,
    Coffee,
    Wink,
    Phone,
    Game,
    Snack,
    Guitar,
    Bubbles,
    Skate,
    Paint,
    Juggle,
    YoYo,
    Plane,
    Kite,
    Balloon,
    Camera,
    Drum,
    Sweep,
    Water,
    Binoculars,
    IceCream,
    Cube,
    Dumbbell,
}

#[cfg(test)]
impl Act {
    pub const ALL: [(&'static str, Act); 31] = [
        ("стоит", Act::Stand),
        ("сидит", Act::Sit),
        ("оглядывается", Act::Look),
        ("машет", Act::Wave),
        ("прыгает", Act::Hop),
        ("гуляет", Act::Walk),
        ("потягивается", Act::Stretch),
        ("чеканит мяч", Act::Ball),
        ("читает", Act::Book),
        ("пьёт кофе", Act::Coffee),
        ("подмигивает", Act::Wink),
        ("в телефоне", Act::Phone),
        ("играет", Act::Game),
        ("ест печенье", Act::Snack),
        ("гитара", Act::Guitar),
        ("пузыри", Act::Bubbles),
        ("скейт", Act::Skate),
        ("рисует", Act::Paint),
        ("жонглирует", Act::Juggle),
        ("йо-йо", Act::YoYo),
        ("самолётик", Act::Plane),
        ("воздушный змей", Act::Kite),
        ("шарик", Act::Balloon),
        ("фотографирует", Act::Camera),
        ("барабан", Act::Drum),
        ("подметает", Act::Sweep),
        ("поливает цветок", Act::Water),
        ("бинокль", Act::Binoculars),
        ("мороженое", Act::IceCream),
        ("кубик Рубика", Act::Cube),
        ("гантели", Act::Dumbbell),
    ];
}

pub const DANCES: u8 = 42;

#[cfg(test)]
pub const DANCE_NAMES: [&str; DANCES as usize] = [
    "прыжки",
    "покачивание",
    "присед",
    "робот",
    "хедбэнг",
    "кружится",
    "диско",
    "лунная походка",
    "брейк-данс",
    "волна",
    "хлопки",
    "твист",
    "флосс",
    "чарльстон",
    "макарена",
    "джампинг-джек",
    "наездник",
    "шаффл",
    "тектоник",
    "сальто",
    "дэб",
    "колесо",
    "пого",
    "разбрызгиватель",
    "цыплёнок",
    "воздушная гитара",
    "диджей",
    "вог",
    "пропеллер",
    "прыжок с поворотом",
    "лезгинка",
    "присядка",
    "пируэт",
    "триллер",
    "лимбо",
    "хула-хуп",
    "светящиеся палочки",
    "маракасы",
    "лента",
    "скакалка",
    "чечётка с тростью",
    "помпоны",
];

/// Что Клоди знает об окружающем мире в этот кадр.
#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub mood: Mood,
    pub outfit: Outfit,
    pub holiday: Option<Holiday>,
    /// ночь: спит в колпаке
    pub night: bool,
    pub snowing: bool,
    /// сила удара сейчас, 0..1
    pub beat: f32,
    /// темп (0 — не понят), плотность музыки 0..1, секунд с последнего удара
    pub bpm: f64,
    pub energy: f64,
    pub since_beat: f64,
    /// громкость голоса при диктовке, 0..1
    pub voice: f32,
    /// курсор относительно Клоди и размер экрана — в одних единицах
    pub cursor: Option<(f32, f32)>,
    pub screen: (f32, f32),
    pub hour: u16,
    /// идёт таймер: сколько секунд осталось
    pub clock: Option<f32>,
    /// занят вопросом: что всплывает над головой
    pub signs: Option<[char; 2]>,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            mood: Mood::Idle,
            outfit: Outfit::None,
            holiday: None,
            night: false,
            snowing: false,
            beat: 0.0,
            bpm: 0.0,
            energy: 0.0,
            since_beat: 99.0,
            voice: 0.0,
            cursor: None,
            screen: (1920.0, 1080.0),
            hour: 14,
            clock: None,
            signs: None,
        }
    }
}

/// Простой генератор случайных чисел (xorshift).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        // размешать: соседние зёрна не должны давать одинаковое начало
        Self((seed ^ 0x9E37_79B9_7F4A_7C15).wrapping_mul(0xBF58_476D_1CE4_E5B9) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// 0..1
    pub fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[(self.f() * of.len() as f64) as usize % of.len()]
    }
}

/// Поза: всё, что плавно перетекает при смене занятия.
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub dx: f32,
    /// минус — в воздухе, плюс — присел (ножки короче, ступни на месте)
    pub dy: f32,
    /// наклон от ступней, градусы
    pub tilt: f32,
    /// кувырок вокруг середины тела, градусы
    pub turn: f32,
    /// поворот вокруг вертикали, градусы: 180 — спиной
    pub yaw: f32,
    /// сжатие к полу: плюс — приплюснут, минус — вытянут
    pub squash: f32,
    /// ручки: (наружу, по вертикали; минус — выше)
    pub arm: [(f32, f32); 2],
    /// ступни: (вправо, приподнята)
    pub foot: [(f32, f32); 4],
}

pub const STILL: Pose = Pose {
    dx: 0.0,
    dy: 0.0,
    tilt: 0.0,
    turn: 0.0,
    yaw: 0.0,
    squash: 0.0,
    arm: [(0.0, 0.0); 2],
    foot: [(0.0, 0.0); 4],
};

pub fn lerp(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn lerp2(a: (f32, f32), b: (f32, f32), k: f32) -> (f32, f32) {
    (lerp(a.0, b.0, k), lerp(a.1, b.1, k))
}

/// Тот же угол, но в пределах полуоборота от `to` — чтобы не раскручиваться обратно через весь круг.
fn near(from: f32, to: f32) -> f32 {
    from + 360.0 * ((to - from) / 360.0).round()
}

impl Pose {
    fn mix(self, to: Pose, k: f32) -> Pose {
        Pose {
            dx: lerp(self.dx, to.dx, k),
            dy: lerp(self.dy, to.dy, k),
            tilt: lerp(self.tilt, to.tilt, k),
            turn: lerp(near(self.turn, to.turn), to.turn, k),
            yaw: lerp(near(self.yaw, to.yaw), to.yaw, k),
            squash: lerp(self.squash, to.squash, k),
            arm: [0, 1].map(|i| lerp2(self.arm[i], to.arm[i], k)),
            foot: [0, 1, 2, 3].map(|i| lerp2(self.foot[i], to.foot[i], k)),
        }
    }

    /// Шаги на месте: пары ножек по очереди. `x` — шагов, `h` — как высоко.
    fn walk(&mut self, x: f32, h: f32) {
        let a = wave(x);
        for (i, f) in self.foot.iter_mut().enumerate() {
            f.1 = (if i % 2 == 0 { a } else { -a }).max(0.0) * h;
        }
    }

    pub fn both(&mut self, out: f32, y: f32) {
        self.arm = [(out, y); 2];
    }

    /// Ступни врозь (плюс) — крайние пары в свою сторону.
    pub fn apart(&mut self, d: f32) {
        for (f, s) in self.foot.iter_mut().zip([-1.0, -0.4, 0.4, 1.0]) {
            f.0 = s * d;
        }
    }

    fn tuck(&mut self, h: f32) {
        self.foot.iter_mut().for_each(|f| f.1 = h);
    }
}

/// Синус в оборотах: полный цикл на 1.
pub fn wave(x: f32) -> f32 {
    (x.rem_euclid(1.0) * TAU).sin()
}

/// Прыжок на каждую единицу: 0 на целых, 1 посередине.
pub fn hop(x: f32) -> f32 {
    (x.rem_euclid(1.0) * PI).sin()
}

/// Почти меандр −1..1 с мягкими фронтами — рывки в ритм без скачков.
fn snap(x: f32) -> f32 {
    let v = (wave(x) * 2.6).clamp(-1.0, 1.0);
    v * (1.5 - 0.5 * v * v)
}

/// То же от 0 до 1.
fn on(x: f32) -> f32 {
    0.5 + 0.5 * snap(x)
}

/// Мягкая ступенька 0..1.
pub fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Быстрое начало, мягкая остановка.
pub fn out(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

/// Позы по очереди: на каждую единицу `x` — следующее значение, переход занимает треть шага.
fn steps(x: f32, of: &[f32]) -> f32 {
    let n = of.len() as i32;
    let i = x.floor() as i32;
    let at = |i: i32| of[i.rem_euclid(n) as usize];
    lerp(at(i - 1), at(i), smooth(x.rem_euclid(1.0) / 0.34))
}

/// Приземление: коротко приплюснуться, когда прыжок `h` у пола.
fn land(h: f32) -> f32 {
    (1.0 - h).powi(4) * 0.45
}

/// Насколько поднять тело 9×9, повёрнутое на угол, чтобы оно касалось пола углом, а не проваливалось.
fn roll_lift(deg: f32) -> f32 {
    let (s, c) = deg.to_radians().sin_cos();
    4.5 * (s.abs() + c.abs() - 1.0)
}

/// Танец в долях: `b` — доля от начала танца, `e` — сила удара 0..1.
fn dance(n: u8, b: f32, e: f32) -> Pose {
    let mut p = STILL;
    let jump = hop(b);
    match n {
        // покачивание из стороны в сторону
        1 => {
            let s = wave(b / 4.0);
            p.dx = s * 1.7;
            p.tilt = s * 11.0;
            p.dy = -(jump * 0.4 + e * 0.6);
            p.arm = [(0.3, -1.6 * smooth(-s) - 0.2), (0.3, -1.6 * smooth(s) - 0.2)];
            p.walk(b / 4.0, 0.7);
        }
        // присед и прыжок на сильную долю
        2 => {
            let ph = (b / 2.0).fract();
            if ph < 0.55 {
                let k = (ph / 0.55 * PI).sin();
                p.dy = k * 1.3;
                p.squash = k * 0.35;
                p.both(0.3 * k, 0.4 * k);
            } else {
                let k = ((ph - 0.55) / 0.45 * PI).sin();
                p.dy = -k * (2.2 + e * 0.8);
                p.squash = -k * 0.3;
                p.both(0.2, -3.0 * smooth(k * 1.6));
                p.tuck(k * 0.6);
            }
        }
        // робот: чёткие позы
        3 => {
            p.dx = steps(b, &[0.0, 1.1, 0.0, -1.1]);
            p.tilt = steps(b, &[0.0, 6.0, 0.0, -6.0]);
            p.yaw = steps(b / 2.0, &[-26.0, 26.0]);
            p.arm = [
                (steps(b, &[0.0, 0.5]), steps(b, &[-2.4, 0.8, 0.8, -2.4])),
                (steps(b, &[0.5, 0.0]), steps(b, &[0.8, -2.4, -2.4, 0.8])),
            ];
            p.dy = -e * 0.4;
            p.foot[0].1 = steps(b, &[0.0, 0.8]);
            p.foot[3].1 = steps(b, &[0.8, 0.0]);
        }
        // хедбэнг: резкие кивки в бит
        4 => {
            let k = (1.0 - jump).powi(2);
            p.tilt = k * 15.0 + e * 4.0;
            p.dy = k * 0.9;
            p.squash = k * 0.25;
            p.both(0.1, 0.6 + k * 0.4);
            p.apart(0.5);
        }
        // кружится на месте
        5 => {
            p.yaw = b * 90.0;
            p.dy = -(jump * 0.8 + e * 0.5);
            p.both(0.5, -1.6 - 0.8 * wave(b / 2.0));
            p.walk(b / 2.0, 0.9);
        }
        // диско: рука в небо то слева, то справа, бёдрами в бит
        6 => {
            let side = snap(b / 8.0);
            p.dx = wave(b / 2.0) * 0.8;
            p.tilt = side * 7.0;
            p.dy = -e * 0.6 + 0.25 * jump;
            let up = |k: f32| lerp2((-0.4, 0.6), (0.9, -3.4), smooth(k));
            p.arm = [up(-side), up(side)];
            p.walk(b / 2.0, 0.7);
        }
        // лунная походка: скользит спиной вперёд, потом разворачивается и обратно
        7 => {
            let ph = (b / 16.0).fract() * 2.0;
            let (dir, k) = if ph < 1.0 { (1.0, ph) } else { (-1.0, ph - 1.0) };
            p.dx = dir * (1.9 - smooth(k) * 3.8);
            // лицом против движения; разворот в начале каждого прохода
            p.yaw = dir * lerp(-34.0, 34.0, smooth(k / 0.12));
            p.tilt = dir * lerp(-5.0, 5.0, smooth(k / 0.12));
            p.arm = [(0.1, 0.4 * wave(b / 2.0)), (0.1, -0.4 * wave(b / 2.0))];
            let s = wave(b / 2.0);
            for (i, f) in p.foot.iter_mut().enumerate() {
                let a = if i % 2 == 0 { s } else { -s };
                *f = (-dir * a * 0.6, a.max(0.0) * 0.5);
            }
            p.dy = -e * 0.2;
        }
        // брейк-данс, 12 долей: падает → крутится на спине → вскакивает и замирает
        8 => {
            let ph = (b / 12.0).fract();
            let (ang, tuck, up) = if ph < 0.1 {
                let k = ph / 0.1;
                (k * k * 90.0, k, 0.0)
            } else if ph < 0.75 {
                let k = (ph - 0.1) / 0.65;
                (90.0 + (1.0 - (1.0 - k).powf(1.6)) * 1080.0, 1.0, 0.0)
            } else {
                let k = (ph - 0.75) / 0.25;
                let q = 1.0 - out(k * 2.4);
                (90.0 * q, q, smooth(k * 5.0) * smooth((1.0 - k) * 6.0))
            };
            p.turn = -ang;
            p.dy = -roll_lift(ang) - if up > 0.0 { hop(((ph - 0.75) / 0.13).min(1.0)) * 2.2 } else { 0.0 };
            let kick = wave(b * 1.5);
            p.both(lerp(0.4, -1.2, tuck), lerp(-0.2, 0.0, tuck) - 3.2 * up);
            p.foot = [
                (-0.5, 0.5 + kick * 0.5),
                (0.0, 0.5 - kick * 0.5),
                (0.0, 0.5 + kick * 0.5),
                (0.5, 0.5 - kick * 0.5),
            ]
            .map(|(x, y)| (x * tuck - x * 1.6 * up, y * tuck));
        }
        // волна: катится через ручки и тело
        9 => {
            let w = |d: f32| wave(b / 2.0 - d);
            p.arm = [(0.5, -1.2 - 1.5 * w(0.0)), (0.5, -1.2 - 1.5 * w(0.36))];
            p.tilt = w(0.18) * 6.0;
            p.dx = wave(b / 4.0) * 0.7;
            p.dy = -(w(0.18).max(0.0) * 0.6 + e * 0.4);
            p.foot[0].1 = w(0.0).max(0.0) * 0.8;
            p.foot[3].1 = w(0.36).max(0.0) * 0.8;
        }
        // хлопки над головой
        10 => {
            let c = (1.0 - jump).powi(3); // сошлись на долю
            p.both(lerp(0.9, -3.6, c), lerp(-3.2, -6.4, c));
            p.dy = -(jump * 1.2 + e * 0.3);
            p.squash = land(jump);
            p.walk(b / 2.0, 0.6);
        }
        // твист: бёдрами из стороны в сторону, приседая
        11 => {
            let s = wave(b);
            p.yaw = s * 30.0;
            p.tilt = s * 7.0;
            p.dy = 0.4 + 0.6 * hop(b / 4.0);
            p.arm = [(0.3, -s * 1.1), (0.3, s * 1.1)];
            for f in &mut p.foot {
                f.0 = -s * 0.5;
            }
        }
        // флосс: руки и бёдра навстречу
        12 => {
            let s = snap(b);
            p.dx = s * 1.1;
            p.tilt = -s * 5.0;
            p.arm = [(-s * 1.4 + 0.2, 0.9), (s * 1.4 + 0.2, 0.9)];
            p.dy = 0.25 * jump - e * 0.3;
        }
        // чарльстон: выбрасывает ножки
        13 => {
            let s = wave(b / 2.0);
            p.dx = s * 0.9;
            p.tilt = s * 7.0;
            p.dy = -(jump * 0.7 + e * 0.3);
            p.arm = [(0.4, -s * 1.4), (0.4, s * 1.4)];
            let (l, r) = (s.max(0.0), (-s).max(0.0));
            p.foot = [(-1.3 * r, 1.1 * r), (0.0, 0.0), (0.0, 0.0), (1.3 * l, 1.1 * l)];
        }
        // макарена: ладони вперёд, на плечи, за голову, на бёдра — и бёдрами
        14 => {
            let (out, y) = ([0.0, 1.0, 1.0, -2.6, -2.6, -1.4, -1.4, -0.6], [0.0, -0.8, -0.8, 0.0, 0.0, -3.4, -3.4, 0.9]);
            let at = |d: f32| (steps(b - d, &out), steps(b - d, &y));
            p.arm = [at(0.5), at(0.0)];
            let hips = smooth(((b / 8.0).fract() - 0.8) * 9.0);
            p.dx = wave(b * 1.5) * 0.9 * hips;
            p.tilt = wave(b * 1.5) * 6.0 * hips;
            p.dy = 0.3 * jump - e * 0.3;
        }
        // джампинг-джек: ноги врозь, руки вверх
        15 => {
            let k = smooth(0.5 - 0.5 * (b * PI).cos());
            p.both(lerp(0.0, 0.3, k), -3.4 * k + 0.3);
            p.apart(1.2 * k);
            p.dy = -hop(b) * 1.4 - e * 0.3;
            p.squash = land(hop(b)) * 0.6;
        }
        // наездник: скачет и крутит лассо
        16 => {
            p.dy = -(jump * 1.1 + e * 0.3);
            p.dx = wave(b / 8.0) * 1.1;
            p.tilt = wave(b / 2.0) * 4.0;
            let a = b * TAU / 2.0;
            p.arm = [(-1.7, 0.2 + 0.4 * jump), (0.2 + a.cos() * 0.5, -3.2 + a.sin() * 0.4)];
            p.walk(b / 2.0, 1.0);
            p.apart(0.4);
        }
        // шаффл: быстрые шаги, скольжение из стороны в сторону
        17 => {
            let s = wave(b / 2.0);
            p.dx = s * 1.4;
            p.tilt = -s * 4.0;
            p.arm = [(0.1, 0.5 * wave(b)), (0.1, -0.5 * wave(b))];
            p.walk(b, 0.9);
            p.apart(0.5 * hop(b));
            p.dy = -e * 0.3;
        }
        // тектоник: руки по очереди вверх, острые локти
        18 => {
            let s = snap(b);
            p.arm = [(0.4 - 0.8 * on(b), -1.0 - 2.2 * on(b)), (0.4 - 0.8 * on(b + 0.5), -1.0 - 2.2 * on(b + 0.5))];
            p.tilt = s * 4.0;
            p.yaw = snap(b / 4.0) * 24.0;
            p.dy = -(hop(b * 2.0) * 0.4 + e * 0.5);
            p.walk(b, 0.6);
        }
        // сальто, 4 доли: присел → оборот в воздухе → приземлился
        19 => {
            let ph = (b / 4.0).fract();
            if ph < 0.3 {
                let k = (ph / 0.3 * PI / 2.0).sin();
                p.dy = k * 1.4;
                p.squash = k * 0.4;
                p.both(0.2, k);
            } else if ph < 0.75 {
                let k = (ph - 0.3) / 0.45;
                p.turn = -360.0 * smooth(k);
                p.dy = lerp(1.4, 0.0, (k * 6.0).min(1.0)) - (k * PI).sin() * 3.4;
                p.both(-0.6, -0.8);
                p.tuck(0.8 * hop(k));
            } else {
                let k = (ph - 0.75) / 0.25;
                p.dy = (k * PI).sin() * 0.9 * (1.0 - k);
                p.squash = (1.0 - k).powi(2) * 0.5;
                p.both(0.6, -3.2 * smooth((k - 0.1) * 3.0) * smooth((1.0 - k) * 5.0));
            }
        }
        // дэб: пританцовывает — и резкая поза
        20 => {
            let ph = (b / 4.0).fract();
            let k = smooth((ph - 0.5) / 0.05) * smooth((1.0 - ph) / 0.06);
            let mut q = STILL;
            q.dy = -(jump * 0.6 + e * 0.3);
            q.tilt = wave(b / 2.0) * 5.0;
            q.walk(b / 2.0, 0.7);
            q.arm = [(0.2, -on(b / 2.0)), (0.2, -on(b / 2.0 + 0.5))];
            p.tilt = -13.0;
            p.arm = [(1.4, -3.2), (-3.4, -2.2)];
            p.apart(0.6);
            p = q.mix(p, k);
        }
        // колесо, 6 долей: переворот через руки вбок, следующий — в обратную сторону
        21 => {
            let t = b / 6.0;
            let (ph, dir) = (t.fract(), if t.floor() as i32 % 2 == 0 { 1.0 } else { -1.0 });
            let k = smooth((ph - 0.22) / 0.56);
            p.dx = dir * lerp(-2.0, 2.0, k);
            p.turn = dir * 360.0 * k;
            p.dy = -roll_lift(p.turn) - hop(k) * 0.5 + 0.9 * hop((ph / 0.22).min(1.0));
            let air = smooth((ph - 0.12) * 9.0) * smooth((0.88 - ph) * 9.0);
            p.both(0.5 * air, -2.6 * air);
            p.apart(1.0 * hop(k));
        }
        // пого: высокие прыжки солдатиком
        22 => {
            p.dy = -(jump * 2.3 + e * 0.4);
            p.squash = land(jump) - jump * 0.15;
            p.tilt = wave(b / 8.0) * 4.0;
            p.both(-0.3, 0.6);
        }
        // разбрызгиватель: рывками в одну сторону, быстро обратно
        23 => {
            let k = steps(b * 2.0, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 2.5, 0.0]) / 5.0;
            p.yaw = lerp(-42.0, 42.0, k);
            p.tilt = lerp(-5.0, 5.0, k);
            p.arm = [(-1.2, -3.4), (1.0, -1.0 + 0.5 * wave(b * 2.0))];
            p.walk(b, 0.5);
            p.dy = -e * 0.4;
        }
        // цыплёнок: присел, машет «крылышками» и клюёт
        24 => {
            let f = on(b * 2.0);
            p.both(0.5 * f, 0.4 - 1.5 * f);
            p.dy = 0.6 + 0.3 * jump;
            p.tilt = (1.0 - jump).powi(2) * 8.0 * snap(b / 4.0);
            p.walk(b / 2.0, 0.7);
        }
        // воздушная гитара: откинулся назад и пилит соло
        25 => {
            p.tilt = -9.0 + wave(b / 4.0) * 5.0;
            p.dy = 0.4 + 0.3 * jump - e * 0.5;
            p.dx = wave(b / 8.0) * 0.6;
            p.arm = [(0.5, -1.4 + 0.5 * wave(b / 2.0)), (-3.0, 0.9 + 0.6 * wave(b * 2.0))];
            p.apart(0.9);
        }
        // диджей: крутит пластинку, вторая рука качает в бит
        26 => {
            p.dy = -(jump * 0.5 + e * 0.5);
            p.tilt = wave(b / 4.0) * 4.0;
            p.arm = [(-1.2 + 0.6 * wave(b * 1.5), 1.0), (0.3, -2.4 - 0.9 * jump)];
            p.foot[3].1 = 0.8 * jump;
        }
        // вог: руки рамкой у лица
        27 => {
            p.tilt = steps(b, &[-10.0, 10.0, 0.0, -6.0]);
            p.dx = steps(b, &[-1.0, 1.0, 0.0, 0.5]);
            p.yaw = steps(b, &[20.0, -20.0, 0.0, 30.0]);
            p.arm = [
                (steps(b, &[0.4, -1.6, -2.4, 0.6]), steps(b, &[-3.4, -4.6, -1.0, -2.6])),
                (steps(b, &[-1.6, 0.4, -2.4, -2.0]), steps(b, &[-4.6, -3.4, -4.8, 0.8])),
            ];
            p.dy = -e * 0.3;
            p.foot[0].0 = steps(b, &[-0.6, 0.0]);
            p.foot[3].0 = steps(b, &[0.0, 0.6]);
        }
        // пропеллер: руки крутятся по кругу навстречу друг другу
        28 => {
            let a = b * TAU / 2.0;
            p.arm = [(a.cos() * 1.3 + 0.2, -0.8 + a.sin() * 2.4), (-a.cos() * 1.3 + 0.2, -0.8 - a.sin() * 2.4)];
            p.dy = -(jump * 0.5 + e * 0.4);
            p.tilt = wave(b / 4.0) * 5.0;
            p.walk(b / 2.0, 0.7);
        }
        // прыжок с поворотом
        29 => {
            let ph = (b / 2.0).fract();
            if ph < 0.3 {
                let k = (ph / 0.3 * PI / 2.0).sin();
                p.dy = k;
                p.squash = k * 0.35;
                p.both(0.2, 0.8 * k);
            } else if ph < 0.8 {
                let k = (ph - 0.3) / 0.5;
                p.yaw = 360.0 * smooth(k);
                p.dy = lerp(1.0, 0.0, (k * 6.0).min(1.0)) - (k * PI).sin() * 2.7;
                p.both(0.3, 0.8 - 3.8 * smooth(k * 5.0) * smooth((1.0 - k) * 4.0));
                p.tuck(0.6 * hop(k));
            } else {
                let k = (ph - 0.8) / 0.2;
                p.dy = (k * PI).sin() * 0.7;
                p.squash = (k * PI).sin() * 0.3;
            }
        }
        // лезгинка: одна рука в сторону, другая согнута у груди, мелкие быстрые шаги
        30 => {
            let k = on(b / 8.0);
            let (far, near) = ((0.9, -1.6), (-2.6, -0.9));
            p.arm = [lerp2(far, near, k), lerp2(near, far, k)];
            p.dx = -wave(b / 8.0) * 1.7;
            p.tilt = -wave(b / 8.0) * 4.0;
            p.yaw = -snap(b / 8.0) * 22.0;
            p.walk(b, 0.9);
            p.dy = -(hop(b * 2.0) * 0.35 + e * 0.5);
        }
        // присядка: сидит низко, руки на груди, ножки вперёд по очереди
        31 => {
            let s = wave(b / 2.0);
            let (l, r) = (smooth(-s * 1.4), smooth(s * 1.4));
            p.dy = 1.5 - 1.1 * jump;
            p.squash = 0.12 + land(jump) * 0.5;
            p.arm = [(-2.6, -0.5 - 0.2 * jump), (-2.6, -0.2 - 0.2 * jump)];
            p.foot = [(-1.7 * l, 1.0 * l), (0.0, 0.0), (0.0, 0.0), (1.7 * r, 1.0 * r)];
            p.tilt = s * 3.0;
            p.dx = wave(b / 8.0) * 0.8;
        }
        // пируэт, 8 долей: плавно собрался — крутится на одной ножке — поклон
        32 => {
            let ph = (b / 8.0).fract();
            let k = smooth((ph - 0.2) / 0.55);
            let up = smooth((ph - 0.12) * 8.0) * smooth((0.82 - ph) * 8.0);
            p.yaw = 1080.0 * k;
            p.dy = -0.9 * up - e * 0.2;
            p.squash = -0.18 * up;
            p.both(lerp(0.8, -1.4, up), lerp(-1.0, -5.2, up));
            p.foot[2].1 = 1.5 * up;
            p.foot[3] = (-0.8 * up, 1.6 * up);
            let bow = smooth((ph - 0.84) * 12.0) * smooth((1.0 - ph) * 14.0);
            p.tilt = 9.0 * bow;
            p.dy += 0.6 * bow;
        }
        // триллер: лапы вперёд когтями, шаг-шаг в одну сторону, потом в другую
        33 => {
            let s = snap(b / 8.0);
            p.arm = [
                (-0.6 + steps(b, &[0.4, 0.0]), -3.0 - 0.8 * s + 0.5 * jump),
                (-0.6 + steps(b, &[0.0, 0.4]), -3.0 - 0.8 * s + 0.5 * jump),
            ];
            p.yaw = s * 34.0;
            p.tilt = s * 7.0 + steps(b, &[2.5, -2.5]);
            p.dx = steps(b, &[-1.4, -0.5, 0.4, 1.4, 1.4, 0.5, -0.4, -1.4]);
            p.dy = 0.35 - 0.35 * jump;
            p.walk(b / 2.0, 1.1);
        }
        // лимбо, 8 долей: откинулся назад, прошёл под планкой, выпрямился и обрадовался
        34 => {
            let ph = (b / 8.0).fract();
            let low = smooth((ph - 0.06) * 7.0) * smooth((0.74 - ph) * 7.0);
            let joy = smooth((ph - 0.76) * 12.0) * smooth((0.99 - ph) * 12.0);
            p.dx = lerp(-2.0, 2.0, smooth(ph / 0.72)) - 4.0 * smooth((ph - 0.82) / 0.18);
            p.tilt = -17.0 * low;
            p.dy = 1.5 * low - joy * (jump * 1.4);
            p.both(0.7 * low + 0.2 * joy, -0.6 * low - 3.0 * joy);
            p.walk(b, 0.6);
            p.apart(0.6 * low);
        }
        // хула-хуп: бёдра по кругу, руки в стороны
        35 => {
            p.dx = wave(b / 2.0) * 1.1;
            p.tilt = -wave(b / 2.0) * 6.0;
            p.yaw = wave(b / 2.0 + 0.25) * 16.0;
            p.both(0.6, -2.0 + 0.4 * wave(b));
            p.apart(0.5);
            p.dy = 0.2 - e * 0.4;
        }
        // светящиеся палочки: восьмёрки перед собой
        36 => {
            let a = b * TAU / 2.0;
            p.arm = [
                (0.3 + a.cos() * 0.9, -1.6 + (a * 2.0).sin() * 1.1),
                (0.3 + a.cos() * 0.9, -1.6 - (a * 2.0).sin() * 1.1),
            ];
            p.dy = -(jump * 0.9 + e * 0.4);
            p.dx = wave(b / 4.0) * 0.8;
            p.tilt = wave(b / 4.0) * 5.0;
            p.walk(b / 2.0, 0.9);
        }
        // маракасы: трясёт по очереди и вертит бёдрами
        37 => {
            let sh = wave(b * 2.0) * 0.35;
            p.arm = [(0.4, -2.4 * on(b / 2.0) - 0.4 + sh), (0.4, -2.4 * on(b / 2.0 + 0.5) - 0.4 - sh)];
            p.dx = wave(b / 2.0) * 1.0;
            p.tilt = -wave(b / 2.0) * 7.0;
            p.yaw = wave(b / 4.0) * 20.0;
            p.walk(b / 2.0, 0.8);
            p.dy = -e * 0.5 - 0.3 * jump;
        }
        // лента: рисует ею спирали, вытянувшись на носочках
        38 => {
            let a = b * TAU / 2.0;
            p.arm = [(0.7, -1.4 + 0.5 * wave(b / 4.0)), (0.5 + a.cos() * 0.5, -2.6 + a.sin() * 1.1)];
            p.dx = wave(b / 8.0) * 1.3 - 0.8;
            p.tilt = wave(b / 4.0) * 7.0;
            p.dy = -(0.5 + 0.5 * wave(b / 4.0).abs() + e * 0.3);
            p.squash = -0.1;
            let k = smooth(wave(b / 8.0) * 2.0);
            p.foot[0] = (-0.9 * k, 1.2 * k);
        }
        // скакалка: прыжок на каждую долю, верёвка проходит под ножками
        39 => {
            p.dy = -(jump * 2.0 + e * 0.2);
            p.squash = land(jump) * 0.8;
            p.both(0.5 + 0.2 * wave(b), 0.3 + 0.35 * wave(b + 0.25));
            p.tuck(0.7 * jump);
        }
        // чечётка: трость под рукой, носок-пятка
        40 => {
            let s = wave(b);
            let turn = snap(b / 8.0);
            p.arm = [(0.8, -2.2 * on(b / 4.0) - 0.2), (0.9, 0.3)];
            p.foot = [
                (-0.7 * s.max(0.0), 0.9 * s.max(0.0)),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.7 * (-s).max(0.0), 0.9 * (-s).max(0.0)),
            ];
            p.tilt = 5.0 * turn;
            p.dx = turn * 0.9;
            p.dy = -(hop(b * 2.0) * 0.45 + e * 0.3);
        }
        // помпоны: вверх, в стороны, накрест — и прыжок
        41 => {
            let (x, y) = ([0.2, 0.9, -1.8, 0.5], [-3.6, -1.6, -0.8, 0.6]);
            p.both(steps(b, &x), steps(b, &y));
            p.dy = -(jump * 1.0 + e * 0.5);
            p.apart(steps(b, &[0.9, 0.0, 0.4, 0.0]));
            p.squash = land(jump) * 0.6;
            p.tilt = steps(b / 2.0, &[4.0, -4.0]);
        }
        // прыжки — классика, с неё всё начинается
        _ => {
            p.dy = -(jump * 1.5 + e * 0.6);
            p.tilt = wave(b / 2.0) * 8.0;
            p.dx = wave(b / 2.0) * 0.9;
            p.squash = land(jump);
            p.arm = [(0.2, -2.2 * on(b / 2.0)), (0.2, -2.2 * on(b / 2.0 + 0.5))];
            p.walk(b / 2.0, 0.9);
        }
    }
    p
}

/// На сколько долей танец: у трюков — целое число кругов, чтобы не обрывался посреди.
fn dance_len(n: u8, rnd: &mut Rng) -> f64 {
    match n {
        8 => 24.0,
        19 | 21 => 12.0,
        32 | 34 => 16.0,
        7 => 16.0,
        _ => rnd.pick(&[12.0, 16.0, 16.0, 24.0]),
    }
}

/// Танец по музыке: медленная — покачивание и лунная походка, средняя — классика, диско и робот,
/// быстрая — прыжки и присед, очень быстрая и плотная — хедбэнг и брейк-данс. Темп не понят — любой.
/// Один и тот же два раза подряд не идёт.
pub fn pick_dance(bpm: f64, energy: f64, current: u8, rnd: &mut Rng) -> u8 {
    let any: Vec<u8> = (0..DANCES).collect();
    let pool: &[u8] = if bpm <= 0.0 {
        &any
    } else if bpm < 95.0 {
        &[1, 1, 7, 7, 5, 0, 6, 9, 9, 14, 20, 25, 27, 23, 32, 33, 34, 35, 38]
    } else if bpm < 122.0 {
        &[
            0, 0, 6, 6, 3, 3, 1, 5, 7, 9, 10, 12, 13, 14, 16, 20, 21, 23, 24, 26, 27, 28, 32, 33, 34, 35, 36, 37, 38, 40, 41,
        ]
    } else if bpm < 150.0 && energy < 0.55 {
        &[
            0, 0, 2, 2, 6, 3, 4, 8, 10, 11, 11, 12, 12, 13, 15, 16, 17, 18, 21, 22, 24, 26, 28, 29, 30, 31, 35, 36, 37, 38, 39, 40, 41,
        ]
    } else {
        &[4, 4, 2, 2, 8, 8, 0, 11, 11, 10, 15, 17, 18, 19, 22, 22, 25, 26, 29, 30, 31, 36, 39, 41]
    };
    (0..8).map(|_| rnd.pick(pool)).find(|&d| d != current).unwrap_or(current)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Poke {
    Hop,
    Heart,
    Spin,
    Cheer,
    /// вздрогнул: разбудили
    Startle,
}

/// Состояние для рисования вещей (`wardrobe.rs`).
pub struct Scene {
    pub t: f32,
    /// секунд с начала занятия
    pub at: f32,
    /// насколько тело опустилось: пол в клетках тела — на 9 − crouch
    pub crouch: f32,
    pub outfit: Outfit,
    pub holiday: Option<Holiday>,
    pub nightcap: bool,
}

pub struct Character {
    t: f64,
    rnd: Rng,
    inp: Input,

    act: Act,
    at: f64,
    act_until: f64,
    next_act: f64,
    /// прошлое занятие: его вещи тают, пока появляются новые
    old_act: Act,
    old_at: f64,
    next_greet: f64,
    cursor_far: bool,

    dance: u8,
    beats: f64,
    dance_from: f64,
    dance_to: f64,
    seen_beat: f64,
    nudge: f64,

    from: Pose,
    shown: Pose,
    mix: f32,

    look: (f32, f32),
    look_v: f32,
    wander: (f32, f32),
    next_wander: f64,
    last_cursor: (f32, f32),
    cursor_moved: f64,
    blink: f32,
    next_blink: f64,
    blink_until: f64,
    yawn: f32,
    next_yawn: f64,

    cheer: f32,
    poke: f32,
    poke_kind: Poke,
    /// реакция на событие и сколько она уже идёт
    feel: Option<(Feel, f32)>,
    pokes: Vec<f64>,
    dizzy: f32,
    bob: f32,
    voice: f32,
    nod: f64,
    /// кровать, ноутбук, наушники: 0 — нет, 1 — на месте
    bed: f32,
    lap: f32,
    phones: f32,
    /// пляжный зонтик в жару
    shade: f32,
    hat: f32,
    hat_v: f32,
}

/// Занятие, доигранное до позы: сколько кадров в секунду нужно, чтобы движение было гладким.
const CALM_FPS: f64 = 12.0;
const SLEEP_FPS: f64 = 20.0;

/// Знак над головой: «?», «!», «+», «=», лампочка, сердце, строки письма, пар.
fn sign(c: char) -> &'static [&'static str] {
    match c {
        '?' => &["xxx", "..x", ".xx", "...", ".x."],
        '+' => &["...", ".x.", "xxx", ".x."],
        '=' => &["...", "xxx", "...", "xxx"],
        'i' => &[".xxx.", "x...x", "x...x", ".xxx.", ".xxx."],
        'v' => &["xx.xx", "xxxxx", ".xxx.", "..x.."],
        '~' => &["xxxxx", ".....", "xxxx.", ".....", "xxxxx"],
        's' => &[".x", "x.", ".x", "x."],
        _ => &[".x.", ".x.", ".x.", "...", ".x."],
    }
}

impl Character {
    pub fn new(seed: u64) -> Self {
        Self {
            t: 0.0,
            rnd: Rng::new(seed),
            inp: Input::default(),
            act: Act::Stand,
            at: 0.0,
            act_until: f64::MAX,
            next_act: 12.0,
            old_act: Act::Stand,
            old_at: 0.0,
            next_greet: 5.0,
            cursor_far: true,
            dance: 0,
            beats: 0.0,
            dance_from: 0.0,
            dance_to: 0.0,
            seen_beat: 99.0,
            nudge: 0.0,
            from: STILL,
            shown: STILL,
            mix: 1.0,
            look: (0.0, 0.0),
            look_v: 0.0,
            wander: (0.0, 0.0),
            next_wander: 0.0,
            last_cursor: (0.0, 0.0),
            cursor_moved: 0.0,
            blink: 0.0,
            next_blink: 2.0,
            blink_until: 0.0,
            yawn: 0.0,
            next_yawn: 4.0,
            cheer: 0.0,
            poke: 0.0,
            poke_kind: Poke::Hop,
            feel: None,
            pokes: Vec::new(),
            dizzy: 0.0,
            bob: 0.0,
            voice: 0.0,
            nod: 0.0,
            bed: 0.0,
            lap: 0.0,
            phones: 0.0,
            shade: 0.0,
            hat: 0.0,
            hat_v: 0.0,
        }
    }

    /// С этого кадра поза перетекает в новую.
    fn flow(&mut self) {
        self.from = self.shown;
        self.mix = 0.0;
    }

    fn start(&mut self, a: Act, secs: f64) {
        self.act_until = if secs > 0.0 { self.t + secs } else { f64::MAX };
        if a == self.act {
            return;
        }
        self.flow();
        self.old_act = self.act;
        self.old_at = self.at;
        self.act = a;
        self.at = 0.0;
        if a == Act::Look {
            self.next_wander = self.t;
        }
    }

    /// Короткая радость: снимок готов, файл на полке, задача сделана.
    pub fn cheer(&mut self) {
        self.cheer = 1.0;
    }

    /// Что-то случилось — разыграть сценку. Вещи прошлого занятия уходят из рук.
    pub fn feel(&mut self, f: Feel) {
        self.flow();
        if self.act != Act::Stand {
            self.start(Act::Stand, 0.0);
        }
        self.next_act = self.next_act.max(self.t + f.len() as f64 + 4.0);
        self.feel = Some((f, 0.0));
    }

    /// По Клоди кликнули: каждый раз своя реакция; 4 клика за 2,5 с — закружится голова.
    pub fn poke(&mut self) {
        let now = self.t;
        self.pokes.push(now);
        self.pokes.retain(|&t| now - t <= 2.5);
        if self.pokes.len() >= 4 {
            self.dizzy = 1.0;
            self.pokes.clear();
            self.poke = 0.0;
            return;
        }
        if self.dizzy > 0.3 {
            return;
        }
        let kind = if matches!(self.inp.mood, Mood::Sleep | Mood::Drowsy) {
            Poke::Startle
        } else {
            let all = [Poke::Hop, Poke::Heart, Poke::Spin, Poke::Cheer];
            (0..9).map(|_| self.rnd.pick(&all)).find(|&k| k != self.poke_kind).unwrap_or(Poke::Hop)
        };
        self.poke_kind = kind;
        self.poke = 1.0;
        if kind == Poke::Cheer {
            self.cheer();
        }
    }

    /// Держать одно действие (приветствие, снимки).
    pub fn force_act(&mut self, a: Act) {
        self.start(a, 3600.0);
        self.next_act = self.t + 3601.0;
    }

    #[cfg(test)]
    pub fn force_dance(&mut self, n: u8) {
        self.flow();
        self.dance = n;
        self.dance_from = self.beats;
        self.dance_to = f64::MAX;
    }

    #[cfg(test)]
    pub fn is_dizzy(&self) -> bool {
        self.dizzy > 0.0
    }

    /// Сколько кадров в секунду сейчас нужно, чтобы движение было гладким.
    /// Спокойно стоит — хватает двенадцати: он только дышит, меньше точки экрана за кадр.
    pub fn fps(&self, max: f64) -> f64 {
        let rush = self.mix < 1.0
            || self.feel.is_some()
            || self.cheer > 0.0
            || self.poke > 0.0
            || self.dizzy > 0.0
            || self.look_v > 0.35
            || (self.t < self.blink_until + 0.25 && self.inp.mood != Mood::Sleep)
            || self.hat.abs() > 0.02
            || (self.lap > 0.0 && self.lap < 1.0)
            || (self.shade > 0.0 && self.shade < 1.0)
            || (self.bed > 0.0 && self.inp.mood != Mood::Sleep);
        if rush {
            return max;
        }
        match self.inp.mood {
            Mood::Sleep | Mood::Drowsy => SLEEP_FPS,
            Mood::Idle => match self.act {
                Act::Stand | Act::Sit | Act::Look | Act::Wink => CALM_FPS,
                Act::Book | Act::Coffee | Act::Binoculars | Act::Balloon | Act::Paint | Act::Cube => 30.0,
                _ => max,
            },
            Mood::Working | Mood::Thinking | Mood::Done => 30.0,
            _ => max,
        }
        .min(max)
    }

    fn rate(p: f64, dt: f64) -> f32 {
        (1.0 - (1.0 - p).powf(dt * 30.0)) as f32
    }

    pub fn step(&mut self, dt: f64, inp: &Input) {
        let dt = dt.clamp(0.0, 1.0);
        self.t += dt;
        self.at += dt;
        self.old_at += dt;
        let was = std::mem::replace(&mut self.inp, *inp);
        let mood = inp.mood;
        self.feel = self.feel.map(|(f, a)| (f, a + dt as f32)).filter(|(f, a)| *a < f.len());
        if was.mood != mood {
            self.flow();
            // вещи прошлого занятия не остаются в руках: танцует, спит или печатает уже без них
            if !matches!(self.act, Act::Stand | Act::Sit | Act::Look) {
                self.start(Act::Stand, 0.0);
            }
            if mood == Mood::Music {
                self.dance = 0; // первым всегда классический танец
                self.dance_from = self.beats.floor();
                self.dance_to = self.dance_from + 12.0;
            }
            if mood == Mood::Idle {
                self.next_act = self.next_act.max(self.t + 4.0);
            }
        }
        self.mix = (self.mix + dt as f32 / if mood == Mood::Music { 0.28 } else { 0.42 }).min(1.0);
        if mood == Mood::Music {
            self.music(dt);
        }
        if mood == Mood::Idle {
            match (was.clock, inp.clock) {
                // завели таймер — машет: «засёк!»
                (None, Some(_)) => {
                    self.start(Act::Wave, 1.6);
                    self.next_act = self.next_act.max(self.t + 8.0);
                }
                // последняя минута — не до игр: стоит и ждёт
                (_, Some(left)) if left < 60.0 => {
                    if self.act != Act::Stand && self.t >= self.act_until.min(self.at + 1.6) {
                        self.start(Act::Stand, 0.0);
                    }
                }
                _ => self.idle(),
            }
        }
        self.eyes(dt);

        let k = |p: f64| Self::rate(p, dt);
        let fall = |x: &mut f32, per: f64| *x = (*x - (per * dt * 30.0) as f32).max(0.0);
        fall(&mut self.cheer, 0.035);
        fall(&mut self.poke, 0.024); // ~1,4 с
        fall(&mut self.dizzy, 0.012); // ~2,8 с
        let beat = if mood == Mood::Music { (inp.beat * 2.2).min(1.0) } else { 0.0 };
        self.bob += (beat - self.bob) * k(0.4);
        self.voice += (inp.voice - self.voice) * (1.0 - (-dt * if inp.voice > self.voice { 14.0 } else { 4.0 }).exp()) as f32;
        self.nod += dt * (1.1 + 2.25 * self.voice as f64);
        // одеяло натягивается медленно, встаёт Клоди быстро
        self.bed += ((mood == Mood::Sleep) as u8 as f32 - self.bed) * k(if mood == Mood::Sleep { 0.05 } else { 0.16 });
        if self.bed < 0.004 {
            self.bed = 0.0;
        }
        let go = |x: &mut f32, on: bool, secs: f32| {
            *x = if on {
                (*x + dt as f32 / secs).min(1.0)
            } else {
                (*x - dt as f32 / secs).max(0.0)
            }
        };
        go(&mut self.lap, mood == Mood::Working, 0.35);
        go(&mut self.phones, mood == Mood::Music, 0.35);
        // зонтик стоит справа — убирается, когда там что-то занято
        let free = matches!(
            self.act,
            Act::Stand | Act::Sit | Act::Look | Act::Book | Act::Phone | Act::Game | Act::Snack | Act::IceCream | Act::Guitar | Act::Cube
        );
        go(
            &mut self.shade,
            inp.outfit == Outfit::Summer && (mood == Mood::Sleep || mood == Mood::Idle && free),
            0.4,
        );

        let before = self.shown.dy;
        let mut p = self.from.mix(self.pose(), smooth(self.mix));
        // ручки и ножки лёгкие: чуть догоняют тело, поэтому фазы танца переходят без рывков
        let k = 1.0 - (-28.0 * dt as f32).exp();
        p.arm = [0, 1].map(|i| lerp2(self.shown.arm[i], p.arm[i], k));
        p.foot = [0, 1, 2, 3].map(|i| lerp2(self.shown.foot[i], p.foot[i], k));
        p.squash = lerp(self.shown.squash, p.squash, k);
        self.shown = p;
        // шапка на пружинке: в прыжке чуть отстаёт
        let push = ((self.shown.dy - before) / (dt as f32).max(0.004)).clamp(-30.0, 30.0);
        let n = (dt * 240.0).ceil().max(1.0);
        let h = (dt / n) as f32;
        for _ in 0..n as usize {
            self.hat_v += (-420.0 * self.hat - 24.0 * self.hat_v + push * 14.0) * h;
            self.hat += self.hat_v * h;
        }
        self.hat = self.hat.clamp(0.0, 0.9);
        if self.hat < 0.004 && self.hat_v.abs() < 0.05 {
            (self.hat, self.hat_v) = (0.0, 0.0);
        }
    }

    /// Доли музыки: темп даёт скорость, а услышанные удары мягко подтягивают фазу.
    fn music(&mut self, dt: f64) {
        let mut bpm = if self.inp.bpm > 0.0 { self.inp.bpm } else { 116.0 };
        if bpm > 150.0 {
            bpm *= 0.75; // совсем быстро — мельтешит
        }
        self.beats += dt * bpm / 60.0;
        if self.inp.since_beat < self.seen_beat && self.inp.bpm > 0.0 {
            let off = self.beats - self.inp.since_beat * bpm / 60.0;
            self.nudge = (off.round() - off) * 0.35;
        }
        self.seen_beat = self.inp.since_beat;
        let d = self.nudge * Self::rate(0.25, dt) as f64;
        self.nudge -= d;
        self.beats += d;
        if self.beats >= self.dance_to {
            self.flow();
            self.dance = pick_dance(self.inp.bpm, self.inp.energy, self.dance, &mut self.rnd);
            self.dance_from = self.beats.floor();
            self.dance_to = self.dance_from + dance_len(self.dance, &mut self.rnd);
        }
    }

    fn idle(&mut self) {
        if self.t >= self.act_until {
            self.start(Act::Stand, 0.0);
        }
        if self.t < self.next_act {
            return;
        }
        use Act::*;
        let mut pool = vec![
            Stand, Sit, Sit, Look, Look, Wave, Hop, Walk, Walk, Stretch, Ball, Ball, Book, Book, Wink, Phone, Phone, Game, Game, Snack, Guitar, Guitar,
            Bubbles, Skate, Paint, Juggle, Juggle, YoYo, YoYo, Plane, Plane, Kite, Kite, Balloon, Balloon, Camera, Drum, Drum, Sweep, Water, Water, Binoculars,
            Cube, Cube, Dumbbell,
        ];
        match self.inp.hour {
            6..12 => pool.extend([Coffee; 3]),
            12..20 => pool.extend([IceCream; 2]),
            _ => {}
        }
        let mut a = self.rnd.pick(&pool);
        if a == self.act {
            a = Stand;
        }
        let r = self.rnd.f();
        let len = match a {
            Wave => 2.2,
            Hop => 2.0,
            Stretch => 2.4,
            Wink => 0.9,
            Walk => 9.0 + r * 5.0,
            Skate => 8.0 + r * 4.0,
            Snack => 6.0,
            Plane => 9.0 + r * 4.0,
            Camera => 5.0,
            Sweep | IceCream => 8.0,
            Water => 9.0,
            Dumbbell => 7.0,
            _ => 0.0,
        };
        self.start(a, len);
        self.next_act = self.t + if a == Walk { len + 4.0 } else { 14.0 + self.rnd.f() * 22.0 };
    }

    /// Куда смотреть по настроению и занятию: цель и скорость (доля пути за 1/30 с).
    fn look_to(&mut self) -> ((f32, f32), f64) {
        let (t, at) = (self.t as f32, self.at as f32);
        if let Some((f, a)) = self.feel {
            return (f.look(a), 0.35);
        }
        match self.inp.mood {
            Mood::Thinking => return (((t * 1.6).sin() * 0.9, -0.8), 0.28),
            Mood::Sleep => return ((0.0, 0.6), 0.28),
            Mood::Drowsy => return (((t * 0.4).sin() * 0.3, 0.45), 0.28),
            Mood::Working => {
                // бежит по строкам кода: слева направо и быстро обратно
                let line = (t * 0.55).fract();
                let x = if line < 0.85 {
                    lerp(-0.6, 0.6, line / 0.85)
                } else {
                    lerp(0.6, -0.6, (line - 0.85) / 0.15)
                };
                return ((x, 0.5), 0.35);
            }
            Mood::Music if self.dance == 4 => return ((0.0, 0.8), 0.3),
            Mood::Idle => {
                let hit = match self.act {
                    Act::Book => {
                        let line = (at * 0.7).fract();
                        let x = if line < 0.88 {
                            lerp(-0.8, 0.8, line / 0.88)
                        } else {
                            lerp(0.8, -0.8, (line - 0.88) / 0.12)
                        };
                        Some((x, 0.85))
                    }
                    // поглядывает на цифры таймера, под конец не сводит глаз
                    Act::Stand if self.inp.clock.is_some_and(|c| c < 10.0 || t % 7.0 < 2.2) => Some((0.95, 0.0)),
                    Act::Phone | Act::Game => Some(((t * 0.7).sin() * 0.3, 0.75)),
                    Act::Paint => Some((0.45, 0.1)),
                    Act::Ball => Some((0.85, (wardrobe::ball(at).1 - 4.5) / 4.5)),
                    Act::Juggle => Some(((wardrobe::juggle(at, 0).0 - 6.5) / 5.0, -0.9)),
                    Act::YoYo => Some((0.5, (wardrobe::yoyo(at) - 2.0) / 4.0)),
                    Act::Plane => {
                        let (x, y, _) = wardrobe::plane(at);
                        Some(((x - 6.5) / 6.0, (y - 1.0) / 3.0))
                    }
                    Act::Kite => Some(((wardrobe::kite(at).0 - 6.5) / 6.0, -1.0)),
                    Act::Balloon => Some((0.9, -1.0)),
                    Act::Bubbles => Some((-0.9, -0.3 - 0.4 * (at * 0.6).sin().abs())),
                    Act::Sweep => Some(((at * 2.4).sin() * 0.6 + 0.3, 0.8)),
                    Act::Water => Some((0.95, 0.5)),
                    Act::IceCream => Some((-0.7, 0.4)),
                    Act::Cube | Act::Drum => Some((0.3 * (at * 1.3).sin(), 0.85)),
                    Act::Guitar => Some(((at * 0.8).sin() * 0.5, 0.35)),
                    Act::Binoculars => Some(((at * 0.5).sin(), -0.3)),
                    Act::Walk => Some(((at * 0.9).cos() * 0.8, 0.0)),
                    Act::Skate => Some(((at * 0.8).cos() * 0.8, 0.1)),
                    _ => None,
                };
                if let Some((x, y)) = hit {
                    return ((x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)), 0.3);
                }
            }
            _ => {}
        }
        // за курсором; давно стоит — оглядывается сам
        let still = self.t - self.cursor_moved > 6.0;
        if self.inp.cursor.is_none() || still || (self.inp.mood == Mood::Idle && self.act == Act::Look) {
            if self.t >= self.next_wander {
                let quick = if self.act == Act::Look { 0.8 } else { 1.8 };
                self.next_wander = self.t + quick + self.rnd.f() * quick * 1.8;
                self.wander = if self.rnd.f() < 0.3 {
                    (0.0, 0.0)
                } else {
                    ((self.rnd.f() * 2.0 - 1.0) as f32, (self.rnd.f() * 1.2 - 0.5) as f32)
                };
            }
            return (self.wander, 0.3);
        }
        let (dx, dy) = self.last_cursor;
        let far = |d: f32, full: f32| d.signum() * (d.abs() / full).min(1.0).powf(0.6);
        let (sw, sh) = self.inp.screen;
        ((far(dx, sw.max(800.0) * 0.45), far(dy, sh.max(600.0) * 0.5)), 0.28)
    }

    fn eyes(&mut self, dt: f64) {
        if let Some(c) = self.inp.cursor {
            if (c.0 - self.last_cursor.0).abs() + (c.1 - self.last_cursor.1).abs() > 1.5 {
                self.cursor_moved = self.t;
            }
            self.last_cursor = c;
            // курсор подлетел издалека — машет «привет»
            let dist = c.0.hypot(c.1);
            if dist < 160.0 && self.cursor_far && self.feel.is_none() && self.inp.mood == Mood::Idle && self.t >= self.next_greet {
                self.start(Act::Wave, 1.8);
                self.next_greet = self.t + 25.0;
            }
            self.cursor_far = dist > 380.0 || (self.cursor_far && dist >= 160.0);
        }
        let (to, speed) = self.look_to();
        let k = Self::rate(speed, dt);
        let old = self.look;
        self.look = lerp2(self.look, to, k);
        self.look_v = (self.look.0 - old.0).hypot(self.look.1 - old.1) / (dt as f32).max(0.002);

        let mood = self.inp.mood;
        // зевок раз в 7–15 с, длится ~1,6 с
        if mood != Mood::Drowsy {
            self.yawn = 0.0;
        } else if self.yawn > 0.0 {
            self.yawn += dt as f32 * 0.6;
            if self.yawn >= 1.0 {
                self.yawn = 0.0;
                self.next_yawn = self.t + 7.0 + self.rnd.f() * 8.0;
            }
        } else if self.t >= self.next_yawn {
            self.yawn = 0.001;
        }

        if mood != Mood::Sleep && self.t >= self.next_blink {
            let slow = mood == Mood::Drowsy;
            self.blink_until = self.t + if slow { 0.42 } else { 0.12 };
            self.next_blink = self.t
                + if slow {
                    2.0 + self.rnd.f() * 3.0
                } else if self.rnd.f() < 0.2 {
                    0.3 // двойное моргание
                } else {
                    2.2 + self.rnd.f() * 4.5
                };
        }
        let shut = self.t < self.blink_until;
        let (to, speed) = match mood {
            _ if self.poke > 0.3 && self.poke_kind == Poke::Startle => (0.0, 0.8), // разбудили
            Mood::Sleep => (1.0, 0.2),
            Mood::Drowsy if shut || (0.15..0.85).contains(&self.yawn) => (1.0, 0.15),
            Mood::Drowsy => (0.55, 0.15),
            _ => (shut as u8 as f32, 0.7),
        };
        self.blink += (to - self.blink) * Self::rate(speed, dt);
    }

    /// Поза, к которой всё идёт: настроение или занятие, сверху — радость, тычок, головокружение.
    fn pose(&self) -> Pose {
        let t = self.t as f32;
        let mut p = STILL;
        match self.inp.mood {
            Mood::Idle => p = self.idle_pose(),
            Mood::Music => p = dance(self.dance, (self.beats - self.dance_from) as f32, self.bob),
            Mood::Thinking => {
                p.dy = 0.25 + (t * 1.5).sin() * 0.2;
                p.arm[1] = (-2.2, -1.6 + 0.2 * (t * 3.0).sin()); // ручка у подбородка
                p.tilt = (t * 0.8).sin() * 4.0;
                p.foot[3].1 = 0.6 * hop(t * 1.1).powi(3); // притопывает
            }
            Mood::Done => {
                p.dy = 0.2 + (t * 2.2).sin() * 0.15;
                p.both(0.2, -1.2);
            }
            Mood::Listening => {
                // кивает: громче голос — глубже и чаще
                let n = (self.nod as f32 * TAU).sin().max(0.0);
                p.dy = n * n * (0.25 + 1.1 * self.voice);
                p.tilt = n * (2.0 + 7.0 * self.voice);
                p.arm[1] = (0.4, -2.0); // ладошка у «уха»
                // тихо — тянется вперёд, чтобы расслышать
                let hush = 1.0 - smooth(self.voice / 0.25);
                p.dx = 0.45 * hush;
                p.tilt += 5.0 * hush;
                // громко — подпрыгивает и зажимает уши обеими ручками
                let loud = smooth((self.voice - 0.78) / 0.15);
                p.dy -= 1.1 * loud * hop(t * 2.6);
                p.dx += 0.25 * loud * (t * 38.0).sin();
                p.arm[0] = (-1.6 * loud, -2.6 * loud);
                p.arm[1] = lerp2(p.arm[1], (-1.6, -2.6), loud);
            }
            Mood::Attention => {
                p.dx = (t * 34.0).sin() * 0.45;
                p.dy = -0.5 * hop(t * 2.0);
                p.both(0.5, -2.2 - 0.5 * wave(t * 3.0));
            }
            Mood::Sleep => p.dy = 0.7 + (t * 1.2).sin() * 0.35,
            Mood::Working => {
                p.dy = 0.35 + (t * 1.6).sin() * 0.12;
                let tap = |d: f32| (-1.4, 0.7 + 0.45 * (t * 19.0 + d).sin() * hop(t * 0.23 + d));
                p.arm = [tap(0.0), tap(1.7)];
                p.apart(0.5);
            }
            Mood::Drowsy => {
                // покачивается и клюёт носом, на зевке вытягивается вверх с ручками
                let y = (self.yawn * PI).sin();
                let nod = smooth((wave(t * 0.09) - 0.6) * 2.5);
                p.dy = 0.4 + (t * 0.9).sin() * 0.25 + nod * 0.6 - y * 0.9;
                p.tilt = (t * 0.45).sin() * 4.0 + nod * 5.0;
                p.both(0.5 * y, -3.0 * smooth(y * 1.6));
                p.squash = -0.25 * y;
            }
        }
        if let Some((f, a)) = self.feel {
            p = p.mix(f.pose(a), f.weight(a));
        }
        if self.cheer > 0.0 {
            let c = 1.0 - self.cheer;
            let h = hop(c * 3.0);
            let k = smooth(self.cheer * 4.0);
            p.dy = lerp(p.dy, -h * 2.4 * self.cheer.sqrt(), k);
            p.squash = lerp(p.squash, land(h) * self.cheer, k);
            p.arm = [0, 1].map(|i| lerp2(p.arm[i], (0.5 + 0.4 * wave(c * 6.0), -3.0), k));
            p.tuck(0.6 * h * k);
        }
        if self.poke > 0.0 {
            let u = 1.0 - self.poke;
            let arc = |from: f32, len: f32| ((u - from) / len).clamp(0.0, 1.0) * PI;
            match self.poke_kind {
                Poke::Hop => {
                    p.squash += 0.9 * arc(0.0, 0.2).sin() - 0.4 * arc(0.18, 0.5).sin() + 0.5 * arc(0.66, 0.2).sin();
                    p.dy -= arc(0.16, 0.54).sin() * 3.0;
                    let up = arc(0.16, 0.6).sin();
                    p.arm = p.arm.map(|a| lerp2(a, (0.6, -2.6), up));
                }
                Poke::Heart => {
                    p.dy -= hop(u * 3.0) * 1.1 * self.poke;
                    p.tilt += wave(u * 1.5) * 7.0 * self.poke;
                    p.arm = p.arm.map(|a| lerp2(a, (-2.4, -0.4), arc(0.0, 1.0).sin().min(0.5) * 2.0)); // ручки к сердцу
                }
                Poke::Spin => {
                    p.dy -= arc(0.0, 0.8).sin() * 1.7;
                    p.yaw += 360.0 * smooth(u / 0.8);
                    p.arm = p.arm.map(|a| lerp2(a, (0.8, -1.2), arc(0.0, 0.9).sin()));
                }
                Poke::Cheer => {}
                Poke::Startle => {
                    p.dy -= arc(0.0, 0.28).sin() * 3.2;
                    p.dx += (u * 90.0).sin() * 0.5 * (1.0 - u / 0.6).max(0.0);
                    p.squash -= 0.5 * arc(0.0, 0.3).sin();
                    p.arm = p.arm.map(|a| lerp2(a, (0.9, -2.4), smooth(1.0 - u / 0.6)));
                }
            }
        }
        if self.dizzy > 0.0 {
            let k = (self.dizzy * 2.0).min(1.0);
            p.tilt += (t * 7.0).sin() * 12.0 * k;
            p.dx += (t * 3.5).cos() * 0.9 * k;
            p.arm = [0, 1].map(|i| lerp2(p.arm[i], (0.7, -0.8 + 0.8 * (t * 7.0 + i as f32 * PI).sin()), k));
        }
        p
    }

    fn idle_pose(&self) -> Pose {
        let (t, a) = (self.t as f32, self.at as f32);
        let mut p = STILL;
        p.dy = 0.22 + (t * 2.2).sin() * 0.2; // дышит: ступни стоят, тело поднимается
        // стоит на улице в мороз — поёживается
        let cold = matches!(self.inp.outfit, Outfit::Frost | Outfit::Winter) && self.act == Act::Stand;
        if cold && (t % 9.0) < 0.9 {
            p.dx = (t * 60.0).sin() * 0.14;
            p.both(-0.5, -0.3);
        }
        match self.act {
            Act::Stand if self.inp.clock.is_some() => {
                let left = self.inp.clock.unwrap_or(0.0);
                let tick = 1.0 - left.fract(); // от щелчка секунды до следующего
                if left > 10.0 {
                    // притопывает раз в секунду, под конец минуты ещё и покачивается
                    p.foot[3].1 = 0.8 * hop((tick / 0.4).min(1.0));
                    if left < 60.0 {
                        p.tilt = wave(left / 2.0) * 3.0;
                        p.both(0.0, -0.5);
                    }
                } else {
                    // последние секунды: подпрыгивает на каждую, ручки всё выше
                    let near = 1.0 - left / 10.0;
                    let h = hop((tick / 0.55).min(1.0));
                    p.dy = -h * (0.7 + 1.5 * near);
                    p.squash = land(h) * 0.7 - 0.15 * h;
                    p.dx = (t * 40.0).sin() * 0.18 * near;
                    p.both(0.4, -0.8 - 2.2 * near);
                    p.tuck(0.4 * h * near);
                }
            }
            Act::Stand | Act::Wink | Act::Plane => {
                if self.act == Act::Plane {
                    p.arm[0] = (0.4, -2.2 * smooth(((a * 0.75).sin() - 0.8) * 6.0)); // машет самолётику
                }
                if self.act == Act::Wink {
                    p.tilt = -5.0 * hop((a / 0.9).min(1.0));
                    p.arm[1] = (0.4, -1.6 * hop((a / 0.9).min(1.0)));
                }
            }
            Act::Sit => {
                p.dy += 0.95;
                p.apart(0.5);
                p.foot[3].1 = 0.35 * hop(t * 0.5); // болтает ножкой
                p.foot[0].1 = 0.35 * hop(t * 0.5 + 0.5);
            }
            Act::Look => {
                p.dx = self.look.0 * 0.6;
                p.tilt = self.look.0 * 3.5;
                p.yaw = self.look.0 * 16.0;
            }
            Act::Wave => {
                p.arm[1] = (0.7 + 0.8 * wave(a * 2.1), -3.0);
                p.tilt = -3.0 + wave(a * 1.05) * 2.0;
            }
            Act::Hop => {
                let h = hop(a * 1.75);
                p.dy = -h * 1.9;
                p.squash = land(h) - 0.2 * h;
                p.both(0.3, -1.4 * h);
                p.tuck(0.5 * h);
            }
            Act::Walk => {
                p.dx = (a * 0.9).sin() * 2.0;
                p.walk(a * 1.4, 1.0);
                p.yaw = smooth_sign((a * 0.9).cos()) * 24.0;
                p.tilt = wave(a * 1.4) * 2.5;
                p.dy = 0.15 - 0.3 * hop(a * 2.8);
                p.arm = [(0.1, 0.5 * wave(a * 1.4)), (0.1, -0.5 * wave(a * 1.4))];
            }
            Act::Stretch => {
                let k = hop((a / 2.4).min(1.0));
                p.dy -= 0.5 * k;
                p.squash = -0.45 * k;
                p.both(0.3 * k, -3.2 * smooth(k * 1.5));
                p.tilt = wave(a / 1.2) * 4.0 * k;
            }
            Act::Ball => {
                // правая ножка подбрасывает мяч, когда он у ноги
                let ph = wardrobe::ball_phase(a);
                let kick = hop(((ph + 0.12).fract() / 0.3).min(1.0));
                p.foot[3] = (1.0 * kick, 0.8 * kick);
                p.arm = [(0.4, -0.9 - 0.3 * kick), (0.3, -0.3 * kick)];
                p.tilt = -4.0 * kick;
            }
            Act::Book => {
                p.dy += 0.95;
                p.both(-1.1, 0.8);
            }
            Act::Coffee => {
                let sip = wardrobe::sip(a);
                p.arm[1] = lerp2((0.2, -0.3), (-1.2, -1.4), sip);
                p.tilt = -3.0 * sip;
            }
            Act::Phone => {
                p.arm[1] = (-0.6, -1.2);
                p.tilt = 2.0;
                let laugh = smooth((wave(a * 0.12) - 0.75) * 6.0); // хихикает
                p.dy -= 0.3 * laugh * hop(t * 5.0);
            }
            Act::Game => {
                let tap = |d: f32| (-1.6, 0.5 + 0.4 * on(t * 2.6 + d) * on(t * 0.4 + d));
                p.arm = [tap(0.0), tap(0.4)];
                p.tilt = (a * 1.1).sin() * 5.0; // «рулит» всем телом
                p.dx = (a * 1.1).sin() * 0.5;
            }
            Act::Snack => {
                let bite = wardrobe::bite(a, 1.3);
                p.arm[0] = lerp2((0.4, -0.8), (-2.6, -0.4), bite);
                p.dy += 0.14 * wave(t * 2.8).abs() * (1.0 - bite); // жуёт
            }
            Act::Guitar => {
                p.tilt = (a * 2.4).sin() * 3.5;
                p.dy += 0.2 * hop(a * 0.76);
                p.arm = [(-2.0, 0.6 + 0.6 * wave(a * 1.9)), (0.2, 0.0 - 0.25 * steps(a * 1.2, &[0.0, 1.0, 0.4, 1.6]))];
                p.foot[3].1 = 0.6 * hop(a * 1.52);
            }
            Act::Bubbles => {
                p.arm[0] = (0.6, -1.8);
                p.tilt = -2.0 - 2.0 * smooth(wave(a * 0.35) * 2.0);
            }
            Act::Skate => {
                let s = a * 0.8;
                p.dx = s.sin() * 2.2;
                p.tilt = s.cos() * 4.5;
                p.yaw = smooth_sign(s.cos()) * 20.0;
                p.dy = -1.55 + 0.35 * smooth(s.sin().abs() * 3.0 - 2.0);
                p.arm = [(0.9, -1.2 + 0.4 * s.cos()), (0.9, -1.2 - 0.4 * s.cos())];
            }
            Act::Paint => {
                p.arm[1] = (0.9 + 0.3 * wave(a * 0.8), -1.6 + 0.8 * wave(a * 0.55));
                p.tilt = 3.0;
                p.yaw = 26.0;
            }
            Act::Juggle => {
                let up = |d: f32| (0.2, -0.3 - 1.0 * smooth(wave(a * 1.15 + d)));
                p.arm = [up(0.5), up(0.0)];
                p.dy += 0.15 * hop(a * 2.3);
            }
            Act::YoYo => {
                p.arm[1] = (0.6, -0.8 + 1.1 * smooth(wardrobe::yoyo(a) / 2.5));
                p.yaw = 14.0;
            }
            Act::Kite => {
                p.dx = (a * 0.6).sin() * 0.7;
                p.tilt = -2.0 - (a * 0.9).sin() * 4.0;
                p.arm[1] = (0.5, -2.0 + 0.4 * wave(a * 0.27));
                p.arm[0] = (0.2, -0.4);
            }
            Act::Balloon => {
                p.arm[1] = (0.4, -1.6);
                p.dy -= 0.35 * smooth(wave(a * 0.2)); // привстаёт за шариком
            }
            Act::Camera => {
                p.both(-1.9, -2.0);
                p.tilt = 3.0 * steps(a / 2.2, &[-1.0, 1.0, 0.0]);
            }
            Act::Drum => {
                p.dy += 0.95;
                let hit = |d: f32| (-0.9, -0.9 + 1.7 * wave(a * 1.43 + d).max(-0.4));
                p.arm = [hit(0.0), hit(0.5)];
                p.tilt = wave(a * 0.715) * 2.5;
            }
            Act::Sweep => {
                let s = (a * 2.4).sin();
                p.dx = (a * 1.2).sin() * 0.9;
                p.tilt = s * 4.0;
                p.arm = [(-1.8, 0.4 + 0.3 * s), (0.4 + 0.5 * s, 0.2 + 0.3 * s)];
                p.walk(a * 0.4, 0.5);
            }
            Act::Water => {
                p.arm[1] = (0.7, -1.4);
                p.tilt = 3.0;
                p.yaw = 14.0;
            }
            Act::Binoculars => {
                p.both(-1.7, -2.2);
                p.yaw = (a * 0.5).sin() * 20.0;
                p.dx = (a * 0.5).sin() * 0.5;
            }
            Act::IceCream => {
                let lick = wardrobe::bite(a, 1.6);
                p.arm[0] = lerp2((0.7, -1.2), (-2.0, -0.8), lick);
                p.tilt = -3.0 * lick;
            }
            Act::Cube => {
                p.dy += 0.95;
                let t2 = |d: f32| (-2.0, 0.5 + 0.35 * snap(a * 1.6 + d));
                p.arm = if wardrobe::solved(a) { [(0.5, -2.6); 2] } else { [t2(0.0), t2(0.3)] };
            }
            Act::Dumbbell => {
                let l = wardrobe::lift(a);
                p.dy += 0.6 * (1.0 - l);
                p.squash = 0.12 * (1.0 - l);
                p.both(0.3, 0.7 - 4.0 * l);
                p.apart(0.5);
            }
        }
        p
    }

    /// Нарисовать Клоди в клетках; `ink` уже стоит так, что ноль — левый верх спрайта, а пол — на y = 9.
    pub fn draw(&self, ink: &mut Ink) {
        let (p, t) = (self.shown, self.t as f32);
        let mood = self.inp.mood;
        let nightcap = self.inp.night && matches!(mood, Mood::Sleep | Mood::Drowsy);
        let crouch = p.dy.clamp(0.0, 1.8);
        let sc = Scene {
            t,
            at: self.at as f32,
            crouch,
            outfit: self.inp.outfit,
            holiday: self.inp.holiday,
            nightcap,
        };
        // поза → матрица: сжатие к полу, кувырок вокруг середины, наклон от ступней, сдвиг
        let mut m = ink::shift(p.dx, p.dy.min(0.0));
        m = ink::mul(m, ink::turn(p.tilt, 6.5, 9.0));
        m = ink::mul(m, ink::turn(p.turn, 6.5, 4.5));
        m = ink::mul(m, ink::scale(1.0 + 0.22 * p.squash, 1.0 - 0.28 * p.squash, 6.5, 9.0));

        if self.shade > 0.0 {
            wardrobe::parasol(ink, self.shade, t);
        }
        if self.bed > 0.01 {
            wardrobe::bed_back(ink, self.bed);
        }
        ink.with(m, |ink| {
            // вбок тело чуть уже — видно, что поворачивается
            let yaw = p.yaw.to_radians();
            let side = 0.7 + 0.3 * yaw.cos().abs();
            for (i, x) in [2.0, 4.0, 8.0, 10.0].into_iter().enumerate() {
                let (fx, fy) = p.foot[i];
                let bottom = 9.0 - fy.clamp(0.0, 1.7);
                let top = 6.9 + crouch;
                let x = 6.5 + (x + 0.5 - 6.5) * side - 0.5;
                if bottom - top > 0.1 {
                    // нога отъезжает в сторону — ступня сдвинута, бедро на месте
                    ink.quad(BODY, [(x, top), (x + 1.0, top), (x + 1.0 + fx, bottom), (x + fx, bottom)]);
                }
            }
            ink.with(ink::shift(0.0, crouch), |ink| {
                let narrow = ink::scale(side, 1.0, 6.5, 0.0);
                ink.with(narrow, |ink| {
                    ink.rect(BODY, 2.0, 0.0, 9.0, 7.0);
                });
                let back = yaw.cos() < -0.05;
                if back {
                    self.arms(ink, &p);
                }
                ink.with(narrow, |ink| wardrobe::clothes(ink, &sc));
                self.face(ink, &sc, yaw);
                ink.with(narrow, |ink| {
                    ink.with(ink::shift(0.0, -self.hat), |ink| wardrobe::hats(ink, &sc));
                    if self.phones > 0.0 && !nightcap {
                        wardrobe::headphones(ink, self.phones, sc.outfit != Outfit::None || sc.holiday.is_some(), self.bob);
                    }
                });
                // вещи: новые выпрыгивают, старые тают; часть лежит за ручками
                let new = if mood == Mood::Idle { smooth(self.at as f32 / 0.3) } else { 0.0 } * (1.0 - smooth(self.cheer * 3.0));
                let old = (1.0 - self.old_at_fade()).clamp(0.0, 1.0);
                let props = |ink: &mut Ink, front: bool| {
                    if new > 0.0 {
                        let pop = 0.6 + 0.4 * out(new) + 0.12 * hop(new);
                        ink.dim(new, |ink| {
                            ink.with(ink::scale(pop, pop, 6.5, 6.0), |ink| wardrobe::props(ink, &sc, self.act, front, &p.arm))
                        });
                    }
                    if old > 0.0 && self.old_act != self.act {
                        let s2 = Scene { at: self.old_at as f32, ..sc };
                        ink.dim(old, |ink| wardrobe::props(ink, &s2, self.old_act, front, &p.arm));
                    }
                };
                props(ink, false);
                if self.lap > 0.0 {
                    let k = out(self.lap);
                    ink.dim(k, |ink| ink.with(ink::shift(0.0, (1.0 - k) * 3.0 - crouch), |ink| wardrobe::laptop(ink, t)));
                }
                if mood == Mood::Music {
                    wardrobe::dance_props(ink, self.dance, (self.beats - self.dance_from) as f32, self.mix, &p.arm);
                }
                if !back && self.bed < 0.5 {
                    self.arms(ink, &p);
                }
                props(ink, true);
            });
        });
        if self.bed > 0.01 {
            wardrobe::blanket(ink, self.bed, t);
            wardrobe::bed_front(ink, self.bed);
        }
        self.signs(ink, &p);
    }

    /// Насколько растаяли вещи прошлого занятия.
    fn old_at_fade(&self) -> f32 {
        self.at as f32 / 0.22
    }

    fn arms(&self, ink: &mut Ink, p: &Pose) {
        let side = 0.7 + 0.3 * p.yaw.to_radians().cos().abs();
        for (i, (ax, ay)) in p.arm.into_iter().enumerate() {
            let dir = if i == 0 { -1.0 } else { 1.0 };
            let shoulder = 6.5 + dir * 4.4 * side;
            let far = ax.hypot(ay);
            let hand = (shoulder + dir * (1.6 + ax), 5.0 + ay);
            if far < 0.05 {
                let x = if i == 0 { shoulder - 2.1 } else { shoulder };
                ink.rect(BODY, x, 4.0, 2.1, 2.0);
                continue;
            }
            // пиксельная ручка: блоки от плеча к ладошке
            let k2 = smooth(far / 1.6);
            let (hw, hh) = (lerp(0.55, 0.72, k2), lerp(1.0, 0.78, k2));
            let n = (far * 1.3).ceil().max(3.0) as i32;
            for j in 0..=n {
                let k = j as f32 / n as f32;
                let (x, y) = (lerp(shoulder + dir * 0.4, hand.0, k), lerp(5.0, hand.1, k));
                // над телом ладошка темнее, иначе её не видно
                let over = (6.5 - 4.5 * side + 0.4..6.5 + 4.5 * side - 0.4).contains(&x) && (-0.6..7.2).contains(&y);
                let hh = lerp(1.0, hh, k);
                ink.rect(if over { SHADE } else { BODY }, x - hw, y - hh, hw * 2.0, hh * 2.0);
            }
        }
    }

    fn face(&self, ink: &mut Ink, sc: &Scene, yaw: f32) {
        let t = self.t as f32;
        let mood = self.inp.mood;
        let happy = self.cheer > 0.15 || (self.poke > 0.1 && matches!(self.poke_kind, Poke::Heart | Poke::Cheer)) || mood == Mood::Done;
        let idle = mood == Mood::Idle && self.cheer <= 0.0;
        let a = self.at as f32;
        let sip = idle && self.act == Act::Coffee && wardrobe::sip(a) > 0.6;
        let treat = idle && self.act == Act::IceCream && wardrobe::bite(a, 1.6) > 0.6;
        let (eyes, open) = match self.feel {
            Some((f, a)) if self.poke <= 0.0 && self.cheer <= 0.0 => (f.eyes(a), f.mouth(a)),
            _ => (Eyes::Plain, (0.0, 0.0)),
        };
        let happy = happy || eyes == Eyes::Happy;
        let arcs = happy
            || sip
            || treat
            || (idle && self.act == Act::Cube && wardrobe::solved(a))
            || (mood == Mood::Music && matches!(self.dance, 10 | 15 | 32 | 41) && self.bob > 0.75);
        let wide = self.poke > 0.35 && self.poke_kind == Poke::Startle || mood == Mood::Attention || eyes == Eyes::Wide;
        let wink = idle && self.act == Act::Wink && a > 0.08;
        // место на «цилиндре» головы: при повороте глаза уезжают вбок и прячутся сзади
        let on_head = |x: f32| {
            let ang = ((x - 6.5) / 5.0).clamp(-1.0, 1.0).asin() + yaw;
            (6.5 + 5.0 * ang.sin(), ang.cos())
        };
        if happy || (idle && self.act == Act::Balloon) || matches!(sc.outfit, Outfit::Frost) {
            for x in [3.2, 9.8] {
                let (x, c) = on_head(x);
                if c > 0.25 {
                    ink.dim(0.75, |ink| ink.rect(BLUSH, x - 0.65 * c, 4.1, 1.3 * c, 0.7));
                }
            }
        }
        let hidden =
            |i: usize| (i == 0 && sc.outfit == Outfit::Pirate && !sc.nightcap) || (sc.outfit == Outfit::Tropic || sc.outfit == Outfit::Summer) && !sc.nightcap;
        let cover = idle && matches!(self.act, Act::Camera | Act::Binoculars) && a > 0.2;
        for (i, ex) in EYES.into_iter().enumerate() {
            if hidden(i) || cover {
                continue;
            }
            let (x, c) = on_head(ex);
            if c < 0.2 {
                continue;
            }
            let (x, y) = (x + self.look.0 * 0.85, 3.0 + self.look.1 * if self.look.1 > 0.0 { 0.4 } else { 0.55 });
            let w = c.sqrt().min(1.0);
            if self.dizzy > 0.08 {
                // крестики
                ink.with(ink::turn((t * 200.0) % 360.0, x, y), |ink| {
                    ink.line(EYE, (x - 0.8, y - 0.8), (x + 0.8, y + 0.8), 0.42);
                    ink.line(EYE, (x - 0.8, y + 0.8), (x + 0.8, y - 0.8), 0.42);
                });
            } else if arcs || (wink && i == 0) {
                // ^ — довольный
                ink.quad(EYE, [(x - 0.95 * w, y + 0.5), (x, y - 0.6), (x, y + 0.05), (x - 0.6 * w, y + 0.75)]);
                ink.quad(EYE, [(x + 0.95 * w, y + 0.5), (x, y - 0.6), (x, y + 0.05), (x + 0.6 * w, y + 0.75)]);
            } else {
                let (mut hw, mut h) = (0.5 * w, 2.0 * (1.0 - self.blink));
                if wide {
                    (hw, h) = (hw * 1.3, h * 1.2);
                }
                match eyes {
                    Eyes::Shut => h = 0.0,
                    Eyes::Low => h = h.min(1.0),
                    _ => {}
                }
                if h < 0.4 {
                    // закрыт: чёрточка у нижнего века
                    ink.rect(EYE, x - 0.65 * w, y + 0.3, 1.3 * w, 0.36);
                } else {
                    // дремлет — веко сверху, поэтому глаз закрывается вниз
                    let y1 = y + 1.0;
                    ink.rect(EYE, x - hw, y1 - h, hw * 2.0, h);
                }
            }
        }
        let (mx, mc) = on_head(6.5);
        let mx = mx + self.look.0 * 0.5;
        if self.yawn > 0.0 && mc > 0.3 {
            let k = (self.yawn * PI).sin();
            let (w, h) = (1.0 + 0.7 * k, 1.9 * k);
            if h > 0.2 {
                ink.round(EYE, mx - w / 2.0, 4.9 - h / 2.0, w, h, 0.4);
                ink.round(0xF2788C, mx - w * 0.3, 4.9 + h * 0.12, w * 0.6, h * 0.3, 0.2);
            }
        } else if open.1 > 0.15 && mc > 0.3 {
            ink.round(EYE, mx - open.0 / 2.0, 5.0 - open.1 / 2.0, open.0, open.1, 0.3);
        } else if wide && mc > 0.3 {
            ink.oval(EYE, mx, 5.0, 0.45, 0.55);
        } else if idle && self.act == Act::Snack && wardrobe::bite(a, 1.3) < 0.3 {
            ink.rect(EYE, mx - 0.5, 4.6 + 0.15 * wave(t * 2.8), 1.0, 0.3 + 0.25 * wave(t * 2.8).abs());
        }
        wardrobe::glasses(ink, sc, &on_head, self.lap);
    }

    /// Значки над головой и вокруг: не наклоняются вместе с телом.
    fn signs(&self, ink: &mut Ink, p: &Pose) {
        let t = self.t as f32;
        let mood = self.inp.mood;
        if let Some((f, a)) = self.feel {
            f.signs(ink, a, f.weight(a));
            // пока идёт сценка, остальные знаки не мешают
            if self.poke <= 0.0 && self.cheer <= 0.0 && self.dizzy <= 0.0 {
                return;
            }
        }
        ink.with(ink::shift(p.dx, p.dy.min(0.0)), |ink| {
            match mood {
                _ if self.feel.is_some() => {}
                Mood::Thinking => {
                    for i in 0..3 {
                        let k = (t * 5.0 - i as f32 * 0.9).sin().max(0.0);
                        ink.dim(0.35 + 0.65 * k, |ink| ink.rect(LIGHT, 4.4 + i as f32 * 1.7, -1.8 - 0.6 * k, 0.85, 0.85));
                    }
                }
                Mood::Attention => {
                    let y = -3.2 - 0.3 * hop(t * 2.0);
                    ink.rect(LIGHT, 6.0, y, 1.0, 1.7);
                    ink.rect(LIGHT, 6.0, y + 2.1, 1.0, 0.7);
                }
                Mood::Listening => {
                    // дуги звука у «уха» — ярче, когда голос громче
                    for i in 0..2 {
                        let k = i as f32;
                        let a = 0.25 + self.voice * 1.2 - k * 0.25 + 0.2 * (t * 6.0 - k).sin();
                        ink.dim(a, |ink| ink.rect(LIGHT, 14.4 + k * 1.3, 1.6 - k * 0.7, 0.6, 2.0 + k * 1.4));
                    }
                }
                Mood::Sleep if self.poke <= 0.0 => {
                    // «z» одна за другой всплывают и тают
                    for i in 0..3 {
                        let ph = (t * 0.28 + i as f32 / 3.0).fract();
                        let s = 0.28 + ph * 0.24;
                        ink.dim(smooth(ph * 5.0) * smooth((1.0 - ph) * 2.5) * smooth(self.bed * 2.0 - 0.6), |ink| {
                            ink.sprite(
                                LIGHT,
                                &["xxxx", "..x.", ".x..", "xxxx"],
                                11.4 + ph * 3.2 + 0.4 * wave(ph * 1.5),
                                0.6 - ph * 4.2,
                                s,
                            );
                        });
                    }
                }
                Mood::Working => {
                    let ph = (t / 4.3).fract() * 2.2;
                    if ph < 1.0 {
                        ink.dim(smooth(ph * 5.0) * smooth((1.0 - ph) * 2.5), |ink| {
                            ink.with(ink::shift(9.4, 0.2 - ph * 2.6), |ink| {
                                ink.line(LIGHT, (1.0, 0.0), (0.0, 0.8), 0.35);
                                ink.line(LIGHT, (0.0, 0.8), (1.0, 1.6), 0.35);
                                ink.line(LIGHT, (2.4, -0.1), (1.6, 1.7), 0.35);
                                ink.line(LIGHT, (3.0, 0.0), (4.0, 0.8), 0.35);
                                ink.line(LIGHT, (4.0, 0.8), (3.0, 1.6), 0.35);
                            })
                        });
                    }
                }
                Mood::Music if self.mix >= 1.0 => {
                    // нотки вылетают в бит
                    for i in 0..2 {
                        let b = self.beats as f32 / 4.0 + i as f32 * 0.5;
                        let (n, ph) = (b.floor(), b.fract());
                        let side = if (n as i32 + i) % 2 == 0 { 1.0 } else { -1.0 };
                        let x = 6.5 + side * (6.0 + ph * 1.2) + 0.3 * wave(ph * 2.0);
                        ink.dim(0.8 * smooth(ph * 8.0) * smooth((1.0 - ph) * 1.8), |ink| {
                            wardrobe::note(ink, x, 1.6 - ph * 4.0, 0.8, n as i32 % 2 == 0)
                        });
                    }
                }
                // занят вопросом: знаки по теме всплывают над головой
                Mood::Idle => {
                    for (i, c) in self.inp.signs.into_iter().flatten().enumerate() {
                        let ph = (t * 0.42 + i as f32 * 0.5).fract();
                        let x = if i == 0 { 3.2 - ph * 1.2 } else { 7.6 + ph * 1.2 };
                        let y = -3.4 - ph * 2.6;
                        ink.dim(smooth(ph * 5.0) * smooth((1.0 - ph) * 2.5), |ink| match c {
                            'n' => wardrobe::note(ink, x + 1.0, y + 2.4, 0.9, i == 1),
                            _ => ink.sprite(LIGHT, sign(c), x, y, 0.56),
                        });
                    }
                }
                _ => {}
            }
            let u = 1.0 - self.poke;
            if self.poke > 0.0 && matches!(self.poke_kind, Poke::Hop | Poke::Startle) && u < 0.75 {
                let a = smooth(u / 0.1) * smooth((0.75 - u) / 0.2);
                let y = -2.0 - out(u * 4.0) * 1.4;
                ink.dim(a, |ink| {
                    let startled = self.poke_kind == Poke::Startle;
                    let (x, y) = if startled { (15.6, y + 3.0) } else { (6.0, y) };
                    if startled {
                        ink.sprite(LIGHT, &["xxx.", "...x", ".xx.", "....", ".x.."], x - 3.4, y - 0.1, 0.62);
                    }
                    ink.rect(LIGHT, x, y, 1.0, 1.7);
                    ink.rect(LIGHT, x, y + 2.1, 1.0, 0.7);
                });
            }
            if self.poke > 0.0 && self.poke_kind == Poke::Heart {
                for (i, from) in [0.0, 0.18, 0.36].into_iter().enumerate() {
                    let v = ((u - from) / 0.62).clamp(0.0, 1.0);
                    let s = [0.72, 0.5, 0.42][i] * out(v * 5.0);
                    let x = 6.5 + [0.0, 3.6, -3.4][i] + 0.5 * wave(v * 1.3 + i as f32 * 0.3);
                    ink.dim(smooth((1.0 - v) * 2.2) * smooth(v * 8.0), |ink| {
                        ink.sprite(0xFF6B9A, &[".x.x.", "xxxxx", ".xxx.", "..x.."], x - 2.5 * s, -0.6 - v * 3.6, s);
                    });
                }
            }
            if self.dizzy > 0.05 {
                for i in 0..3 {
                    let a = t * 5.0 + i as f32 * TAU / 3.0;
                    let (x, y) = (6.5 + a.cos() * 5.5, -0.9 + a.sin() * 1.3);
                    // дальние звёздочки мельче и тусклее
                    let k = 0.75 + 0.25 * a.sin();
                    ink.dim((self.dizzy * 2.5).min(1.0) * k, |ink| wardrobe::star(ink, 0xFFD166, x, y, 1.0 * k));
                }
            }
            if self.cheer > 0.1 {
                for i in 0..6 {
                    let a = t * 1.6 + i as f32 * TAU / 6.0;
                    let r = 6.4 + out(1.0 - self.cheer) * 2.6;
                    let c = [LIGHT, 0xFFD166, 0xFF9EBB][i % 3];
                    ink.dim(smooth(self.cheer * 2.2), |ink| {
                        wardrobe::star(ink, c, 6.5 + a.cos() * r, 3.5 + a.sin() * r * 0.6, 0.55 + 0.25 * wave(t * 1.3 + i as f32 * 0.3))
                    });
                }
            }
        });
    }

    /// Дождь и снег вокруг. Координаты — в клетках от левого края рамки `w`×`h`.
    pub fn weather(&self, ink: &mut Ink, w: f32, h: f32) {
        let t = self.t as f32;
        if self.inp.snowing {
            for i in 0..6 {
                let ph = (t * (0.2 + 0.02 * i as f32) + i as f32 * 0.21).fract();
                let x = (i as f32 * 0.37 + 0.05).fract() * w + (t * 1.5 + i as f32).sin() * 0.9;
                let r = 0.24 + 0.05 * (i % 3) as f32;
                ink.dim(0.85 * (ph * PI).sin(), |ink| ink.dot(0xFFFFFF, x, ph * h, r));
            }
        } else if matches!(self.inp.outfit, Outfit::Rain | Outfit::Storm) {
            for i in 0..7 {
                let ph = (t * (1.0 + 0.08 * i as f32) + i as f32 * 0.37).fract();
                let x = (i as f32 * 0.29 + 0.07).fract() * w - ph * 0.8;
                ink.dim(0.7 * (ph * PI).sin(), |ink| ink.line(0x93C5FD, (x, ph * h), (x - 0.25, ph * h + 1.2), 0.24));
            }
        }
    }

    /// Чистая погода вокруг (снег, дождь) требует кадров, даже когда сам Клоди стоит.
    pub fn falling(&self) -> bool {
        self.inp.snowing || matches!(self.inp.outfit, Outfit::Rain | Outfit::Storm)
    }
}

/// Знак с мягким переходом через ноль.
fn smooth_sign(x: f32) -> f32 {
    let v = (x * 3.0).clamp(-1.0, 1.0);
    v * (1.5 - 0.5 * v * v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(c: &mut Character, secs: f64, inp: &Input) {
        for _ in 0..(secs * 60.0) as usize {
            c.step(1.0 / 60.0, inp);
        }
    }

    #[test]
    fn танец_по_темпу_и_без_повторов() {
        let mut r = Rng::new(7);
        let mut d = 0;
        for _ in 0..500 {
            let n = pick_dance(80.0, 0.3, d, &mut r);
            assert_ne!(n, d);
            assert!([1, 7, 5, 0, 6, 9, 14, 20, 25, 27, 23, 32, 33, 34, 35, 38].contains(&n));
            d = n;
        }
        let fast: Vec<u8> = (0..300).map(|_| pick_dance(170.0, 0.8, 0, &mut r)).collect();
        assert!(fast.contains(&8) && fast.contains(&19) && !fast.contains(&7));
        let any: std::collections::BTreeSet<u8> = (0..3000).map(|_| pick_dance(0.0, 0.0, 99, &mut r)).collect();
        assert_eq!(any.len(), DANCES as usize);
    }

    #[test]
    fn четыре_тычка_кружат_голову() {
        let mut c = Character::new(3);
        for _ in 0..3 {
            c.poke();
            run(&mut c, 0.3, &Input::default());
        }
        assert!(!c.is_dizzy());
        c.poke();
        assert!(c.is_dizzy());
        run(&mut c, 4.0, &Input::default());
        assert!(!c.is_dizzy());
        // редкие тычки не кружат
        for _ in 0..6 {
            c.poke();
            run(&mut c, 1.0, &Input::default());
        }
        assert!(!c.is_dizzy());
    }

    #[test]
    fn движения_без_скачков() {
        // ни в одном танце и занятии поза не прыгает между соседними кадрами
        let worst = |c: &mut Character, inp: &Input, secs: f64| {
            let mut max = 0.0f32;
            for _ in 0..(secs * 120.0) as usize {
                let a = c.shown;
                c.step(1.0 / 120.0, inp);
                let b = c.shown;
                max = max.max((b.dx - a.dx).abs()).max((b.dy - a.dy).abs()).max((b.tilt - a.tilt).abs() / 9.0);
                for i in 0..2 {
                    max = max.max((b.arm[i].0 - a.arm[i].0).abs() * 0.7).max((b.arm[i].1 - a.arm[i].1).abs() * 0.7);
                }
            }
            max
        };
        let mut bad = Vec::new();
        let mut c = Character::new(5);
        for (name, f) in Feel::ALL {
            c.feel(f);
            let w = worst(&mut c, &Input::default(), 6.0);
            if w > 0.5 {
                bad.push((name, w));
            }
            assert!(c.feel.is_none(), "{name} не кончилась");
        }
        for (name, a) in Act::ALL {
            c.force_act(a);
            let w = worst(&mut c, &Input::default(), 6.0);
            if w > 0.45 {
                bad.push((name, w));
            }
        }
        let music = Input {
            mood: Mood::Music,
            bpm: 125.0,
            ..Default::default()
        };
        c.step(0.01, &music);
        for n in 0..DANCES {
            c.force_dance(n);
            let w = worst(&mut c, &music, 9.0);
            if w > 0.5 {
                bad.push((DANCE_NAMES[n as usize], w));
            }
        }
        assert!(bad.is_empty(), "рывок: {bad:?}");
    }

    #[test]
    fn доли_подстраиваются_под_удары() {
        let mut c = Character::new(9);
        let (mut since, period) = (0.3, 60.0 / 120.0);
        let mut off = 1.0;
        for _ in 0..60 * 20 {
            since += 1.0 / 60.0;
            if since >= period {
                since -= period;
                let b = c.beats;
                off = (b - b.round()).abs();
            }
            let inp = Input {
                mood: Mood::Music,
                bpm: 121.0,
                since_beat: since,
                ..Default::default()
            };
            c.step(1.0 / 60.0, &inp);
        }
        assert!(off < 0.12, "мимо доли на {off}");
    }

    #[test]
    fn одежда_и_праздники() {
        assert_eq!(Outfit::for_weather(96, 20.0), Outfit::Storm);
        assert_eq!(Outfit::for_weather(61, -20.0), Outfit::Rain);
        assert_eq!(Outfit::for_weather(0, -12.0), Outfit::Frost);
        assert_eq!(Outfit::for_weather(73, 5.0), Outfit::Winter);
        assert_eq!(Outfit::for_weather(0, 31.0), Outfit::Heat);
        assert_eq!(Outfit::for_weather(1, 27.0), Outfit::Summer);
        assert_eq!(Outfit::for_weather(1, 18.0), Outfit::Sunny);
        assert_eq!(Outfit::for_weather(3, 18.0), Outfit::None);
        assert_eq!(Outfit::for_weather(3, 8.0), Outfit::Autumn);
        assert_eq!(Outfit::parse("Wizard"), Some(Outfit::Wizard));
        assert_eq!(Outfit::parse("auto"), None);
        assert_eq!(holiday(12, 31), Some(Holiday::NewYear));
        assert_eq!(holiday(1, 11), None);
        assert_eq!(holiday(11, 1), Some(Holiday::Halloween));
    }

    #[test]
    fn в_покое_кадров_мало() {
        let mut c = Character::new(1);
        let mut calm = 0;
        for _ in 0..600 {
            c.step(1.0 / 60.0, &Input::default());
            calm += (c.fps(60.0) <= 12.0) as i32;
        }
        assert!(calm > 350, "{calm}");
        c.poke();
        assert_eq!(c.fps(60.0), 60.0);
    }

    #[test]
    fn занятия_сменяются_сами() {
        let mut c = Character::new(11);
        let mut seen = Vec::new();
        for _ in 0..(60 * 20 * 60) {
            c.step(1.0 / 20.0, &Input::default());
            if !seen.contains(&c.act) {
                seen.push(c.act);
            }
        }
        assert!(seen.len() > 20, "{}", seen.len());
        let mut ink = Ink::new(ink::UNIT);
        c.draw(&mut ink);
        assert!(!ink.shapes.is_empty());
    }
}
