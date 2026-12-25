//! Кадры для анимаций README: тот же рендер, что у живого острова, по кадрам в PNG.
//! Запуск: `ISLE_REEL=папка cargo test --profile quick reel -- --ignored`; в CI — коммит со словом «ролик» в заголовке.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use crate::character::{Act, Character, Input};
use crate::gfx::Gfx;
use crate::island::{FULL_H, FULL_W, Island};
use crate::lyrics::{Credit, Line, Word};
use crate::media::{Cover, Info};
use crate::snap::{DPI, WALL, picture, sample};
use crate::spectrum::Heard;
use crate::weather::{City, Snap, sample as sky};
use crate::{caldata, calsync, clip, panel, snap_pill, weather};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// кадров в секунду и шагов движения на кадр
const FPS: usize = 60;
const STEPS: usize = 60 / FPS;

struct Reel<'a> {
    g: &'a Gfx,
    dir: &'a Path,
    n: usize,
    info: Info,
}

impl Reel<'_> {
    fn play(&mut self, isle: &mut Island, secs: f64) -> Result<()> {
        for _ in 0..(secs * FPS as f64) as usize {
            for _ in 0..STEPS {
                isle.step(1.0 / 60.0);
                isle.live(1.0 / 60.0);
            }
            // полосы скачут в такт выдуманной музыке
            let beat = (self.info.pos * 2.0).fract() as f32;
            isle.pill.pretend(Heard {
                bands: std::array::from_fn(|i| {
                    let wave = (self.info.pos as f32 * (3.1 + i as f32 * 0.7) + i as f32 * 1.9).sin().abs();
                    (0.25 + 0.45 * wave + 0.3 * (1.0 - beat)).min(1.0)
                }),
                bpm: 120.0,
                energy: 0.6,
                beat_at: Some(Instant::now()),
            });
            self.info.pos += 1.0 / FPS as f64;
            isle.panel.home.set(self.g, self.info.clone());
            isle.pill.set_media(self.g, self.info.clone());
            isle.panel.tick();
            isle.pill_tick();
            // звука на проверочной машине нет, а вкладка время от времени перечитывает устройство
            let a = &mut isle.panel.home.audio;
            (a.name, a.level, a.muted) = ("Наушники".into(), 0.45, false);
            picture(self.g, self.dir, &format!("hero-{:04}", self.n), |g| isle.draw(g))?;
            self.n += 1;
        }
        Ok(())
    }
}

pub fn song() -> Vec<Line> {
    let line = |at: f64, text: &str| {
        let n = text.split(' ').count() as f64;
        let word = |(i, t): (usize, &str)| Word {
            at: at + i as f64 * 2.2 / n,
            end: None,
            text: t.into(),
        };
        Line {
            at,
            text: text.into(),
            end: Some(at + 2.3),
            words: text.split(' ').enumerate().map(word).collect(),
        }
    };
    vec![
        line(58.0, "Остров плывёт по экрану"),
        line(60.6, "Буквы горят одна за другой"),
        line(63.2, "Клоди играет на гитаре"),
        line(65.8, "И танцует под дождём"),
        line(68.4, "Остров плывёт домой"),
    ]
}

/// Записи буфера и события на сегодня.
pub fn fill(isle: &mut Island) {
    let now = caldata::now();
    let (y, m, d) = now.date().ymd_parts();
    let h = &mut isle.panel.clip.history;
    for (text, source, kind) in [
        ("Встреча в четверг в 15:00, возьми ноутбук", "Telegram", "Text"),
        ("https://www.rust-lang.org/learn", "chrome", "Link"),
        ("#E07A5F", "Figma", "Color"),
        ("let mut map = HashMap::new();", "Code", "Code"),
        ("Молоко, хлеб, мандарины и гирлянда", "Telegram", "Text"),
    ] {
        let it = serde_json::json!({"Text": text, "Source": source, "Kind": kind, "Time": format!("{y:04}-{m:02}-{d:02}T12:30:00")});
        h.items.push(clip::Item(it.as_object().cloned().unwrap_or_default()));
    }
    h.add_folder("Работа");
    h.add_folder("Рецепты");
    let today = caldata::today();
    for (title, from, mins, i) in [
        ("Созвон с командой", 600, 45, 1),
        ("Обед", 13 * 60, 60, 2),
        ("Тренировка", 19 * 60, 90, 3),
        ("Каток", 43 * 60, 90, 4),
        ("День рождения", 90 * 60, 120, 5),
    ] {
        let e = caldata::Event {
            title: title.into(),
            start: today.add_secs(from * 60),
            end: today.add_secs((from + mins) * 60),
            source: "local".into(),
            color: Some(caldata::PALETTE[i].into()),
            ..Default::default()
        };
        calsync::save_event(e).expect("событие не записалось");
    }
    isle.panel.calendar.reload();
}

fn hero(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    let info = Info {
        has_session: true,
        source: "Spotify".into(),
        sources: 1,
        seekable: true,
        title: "Остров".into(),
        artist: "Клоди".into(),
        playing: true,
        pos: 59.2,
        dur: 214.0,
        cover: Some(Arc::new(Cover {
            w: 300,
            h: 300,
            bgra: sample(300, 300),
        })),
        ..isle.panel.home.info.clone()
    };
    isle.pill.pose("21:05", 14, 0.0, None);
    isle.panel.home.set(g, info.clone());
    isle.panel.home.pretend(
        Arc::new(song()),
        Credit {
            from: "Lastwave Lyrics",
            ..Default::default()
        },
    );
    isle.panel.home.set_player("glow");
    let city = City {
        name: "Алматы".into(),
        lat: 43.2,
        lon: 76.9,
    };
    isle.panel.weather.set_cities(vec![city.clone()]);
    isle.panel
        .weather
        .set(Snap::fake(vec![(&city, sky(73, true, -6.0, 4.0, &[0.4, 1.2, 2.0, 1.1, 0.3]))]));
    fill(isle);
    isle.winter.check(12, 22, None, false);
    (0..240).for_each(|_| isle.live(1.0 / 60.0)); // снег уже идёт
    let mut r = Reel { g, dir, n: 0, info };
    r.play(isle, 1.2)?;
    isle.set_grown(true);
    r.play(isle, 0.4)?;
    isle.set_grown(false);
    isle.expand();
    r.play(isle, 4.4)?;
    for tab in [panel::WEATHER, panel::CALENDAR, panel::CLIP] {
        isle.panel.select(tab);
        if tab == panel::WEATHER {
            isle.panel.weather.shown();
        }
        r.play(isle, 1.9)?;
    }
    isle.panel.select(0);
    r.play(isle, 1.0)?;
    isle.collapse();
    r.play(isle, 1.4)
}

/// Двенадцать занятий Клоди на одном листе.
fn clawd(g: &Gfx, dir: &Path) -> Result<()> {
    let acts = [
        ("гитара", Act::Guitar),
        ("скейт", Act::Skate),
        ("книга", Act::Book),
        ("кофе", Act::Coffee),
        ("змей", Act::Kite),
        ("йо-йо", Act::YoYo),
        ("камера", Act::Camera),
        ("пузыри", Act::Bubbles),
        ("жонглёр", Act::Juggle),
        ("художник", Act::Paint),
        ("барабан", Act::Drum),
        ("игра", Act::Game),
    ];
    let mut all: Vec<_> = acts
        .into_iter()
        .map(|(name, a)| {
            let mut c = Character::new(5);
            c.force_act(a);
            (name.to_string(), c)
        })
        .collect();
    for n in 0..5 * FPS {
        for (_, c) in &mut all {
            (0..STEPS).for_each(|_| c.step(1.0 / 60.0, &Input::default()));
        }
        snap_pill::sheet(g, dir, &format!("clawd-{n:04}"), 6, 2, &all)?;
    }
    Ok(())
}

#[test]
#[ignore = "нужен рабочий стол Windows; запускается отдельно"]
fn reel() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("ISLE_REEL").unwrap_or("reel".into()));
    std::fs::create_dir_all(&dir).expect("папка кадров");
    WALL.set(true);
    let (w, h) = ((FULL_W * 1.25) as u32, (FULL_H * 1.25) as u32);
    unsafe {
        let _ = windows::Win32::System::Ole::OleInitialize(None);
        let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW;
        let hwnd = CreateWindowExW(ex, w!("STATIC"), w!("isle-reel"), WS_POPUP, 0, 0, w as i32, h as i32, None, None, None, None)?;
        let g = Gfx::new(hwnd, w, h, DPI)?;
        let mut isle = Island::new(&g)?;
        isle.pill.apply(&crate::settings::Settings::default());
        isle.pill.set_weather(Some(Arc::new(weather::Data {
            temp: -6.0,
            code: 73,
            is_day: true,
            ..Default::default()
        })));
        hero(&g, &mut isle, &dir)?;
        clawd(&g, &dir)?;
        crate::welcome::reel(&dir)
    }
}
