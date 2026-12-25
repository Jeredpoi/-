//! Кадры для вертикального рекламного видео: 60 в секунду, крупно, с прозрачностью.
//! Запуск: `ISLE_PROMO=папка cargo test --profile quick promo -- --ignored`; в CI — коммит со словом «ролик» в заголовке.
//! В каждом PNG две картинки: сверху остров на чёрном, снизу его непрозрачность — фон подставляет сборка.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::character::{Act, Character, Input, Mood};
use crate::gfx::Gfx;
use crate::ink::Ink;
use crate::island::{FULL_W, Island};
use crate::lyrics::{Credit, Line, Word};
use crate::media::{Cover, Info};
use crate::notify::Note;
use crate::snap::sample;
use crate::snap_reel::{fill, song};
use crate::spectrum::Heard;
use crate::toast::{self, Status};
use crate::ui::Kit;
use crate::weather::{City, Snap, sample as sky};
use crate::{panel, pill, shots, theme, weather};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

const STEP: f64 = 1.0 / 60.0;

/// Съёмочная площадка: своё окно, масштаб и вырез по ширине посередине острова.
struct Set {
    g: Gfx,
    film: Film,
}

/// Плёнка: снимает кадр с любой поверхности и пишет на диск в фоне.
struct Film {
    dpi: f32,
    /// вырез, точек экрана: слева и ширина
    x: usize,
    w: usize,
    dir: PathBuf,
    /// половинная точность → байт sRGB
    lut: Arc<Vec<u8>>,
    /// кадры, которые ещё пишутся на диск
    jobs: Vec<JoinHandle<()>>,
}

impl Set {
    fn new(dir: &Path, dpi: f32, wide: f32, high: f32) -> Result<Self> {
        let s = dpi / 96.0;
        let full = (FULL_W as f32 * s) as u32;
        let hwnd = unsafe {
            let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW;
            CreateWindowExW(ex, w!("STATIC"), w!("isle-promo"), WS_POPUP, 0, 0, 100, 100, None, None, None, None)?
        };
        Ok(Self {
            g: Gfx::new(hwnd, full, (high * s) as u32, dpi)?,
            film: Film::new(dir, dpi, full as f32 / s, wide),
        })
    }

    fn shot(&mut self, name: &str, n: usize, draw: impl FnOnce(&Gfx) -> Result<()>) -> Result<()> {
        self.film.shot(&self.g, name, n, draw)
    }
}

impl Film {
    /// `full` — ширина поверхности, `wide` — ширина выреза посередине
    fn new(dir: &Path, dpi: f32, full: f32, wide: f32) -> Self {
        let s = dpi / 96.0;
        let w = (wide * s) as usize;
        Self {
            dpi,
            x: ((full * s) as usize).saturating_sub(w) / 2,
            w,
            dir: dir.into(),
            lut: Arc::new(
                (0..=u16::MAX)
                    .map(|v| (crate::snap::srgb(crate::snap::half(v)) * 255.0).round() as u8)
                    .collect(),
            ),
            jobs: Vec::new(),
        }
    }

    fn shot(&mut self, g: &Gfx, name: &str, n: usize, draw: impl FnOnce(&Gfx) -> Result<()>) -> Result<()> {
        let make = |options| D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: self.dpi,
            dpiY: self.dpi,
            bitmapOptions: options,
            ..Default::default()
        };
        let size = D2D_SIZE_U {
            width: g.width,
            height: g.height,
        };
        let h = g.height as usize;
        let mut px: Vec<[u16; 4]> = Vec::with_capacity(self.w * h);
        unsafe {
            let old = g.ctx.GetTarget()?;
            let frame = g.ctx.CreateBitmap(size, None, 0, &make(D2D1_BITMAP_OPTIONS_TARGET))?;
            g.ctx.SetTarget(&frame);
            let drawn = draw(g);
            g.ctx.SetTarget(&old);
            drawn?;
            let cpu = g
                .ctx
                .CreateBitmap(size, None, 0, &make(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW))?;
            cpu.CopyFromBitmap(None, &frame, None)?;
            let map = cpu.Map(D2D1_MAP_OPTIONS_READ)?;
            for y in 0..h {
                let row = map.bits.add(y * map.pitch as usize).cast::<[u16; 4]>().add(self.x);
                px.extend_from_slice(std::slice::from_raw_parts(row, self.w));
            }
            cpu.Unmap()?;
        }
        if self.jobs.len() >= 4 {
            self.jobs.remove(0).join().expect("кадр не записался");
        }
        let (w, lut) = (self.w, self.lut.clone());
        let path = self.dir.join(format!("{name}-{n:04}.png"));
        self.jobs.push(std::thread::spawn(move || {
            let mut bgra = Vec::with_capacity(px.len() * 8);
            bgra.extend(px.iter().flat_map(|p| [lut[p[2] as usize], lut[p[1] as usize], lut[p[0] as usize], 255]));
            // непрозрачность — тоже через sRGB: сборка разворачивает обе картинки одинаково
            bgra.extend(px.iter().flat_map(|p| [lut[p[3] as usize], lut[p[3] as usize], lut[p[3] as usize], 255]));
            let shot = shots::Shot {
                w: w as u32,
                h: 2 * h as u32,
                bgra,
            };
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            std::fs::write(path, shots::encode_png(&shot).expect("кадр не сжался")).expect("кадр не записался");
        }));
        Ok(())
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        for j in self.jobs.drain(..) {
            let _ = j.join();
        }
    }
}

/// Остров на площадке, песня под него и счётчик кадров.
struct Actor<'a> {
    set: &'a mut Set,
    name: &'static str,
    n: usize,
    info: Info,
}

impl Actor<'_> {
    fn play(&mut self, isle: &mut Island, secs: f64, mut each: impl FnMut(&mut Island, f64)) -> Result<()> {
        for i in 0..(secs * 60.0).round() as usize {
            each(isle, i as f64 * STEP);
            isle.step(STEP);
            isle.live(STEP);
            if self.info.playing {
                let phase = (self.info.pos * 2.0).fract();
                isle.pill.pretend(Heard {
                    bands: std::array::from_fn(|i| {
                        let wave = (self.info.pos as f32 * (3.1 + i as f32 * 0.7) + i as f32 * 1.9).sin().abs();
                        (0.25 + 0.45 * wave + 0.3 * (1.0 - phase as f32)).min(1.0)
                    }),
                    bpm: 120.0,
                    energy: 0.6,
                    beat_at: Instant::now().checked_sub(Duration::from_secs_f64(phase * 0.5)),
                });
                self.info.pos += STEP;
                isle.panel.home.set(&self.set.g, self.info.clone());
                isle.pill.set_media(&self.set.g, self.info.clone());
            }
            isle.panel.tick();
            isle.pill_tick();
            let a = &mut isle.panel.home.audio;
            (a.name, a.level, a.muted) = ("Наушники".into(), 0.45, false);
            self.set.shot(self.name, self.n, |g| isle.draw(g))?;
            self.n += 1;
        }
        Ok(())
    }
}

fn track() -> Info {
    Info {
        has_session: true,
        source: "Spotify".into(),
        sources: 1,
        seekable: true,
        title: "Остров".into(),
        artist: "Клоди".into(),
        playing: true,
        pos: 59.0,
        dur: 214.0,
        cover: Some(Arc::new(Cover {
            w: 300,
            h: 300,
            bgra: sample(300, 300),
        })),
        ..Default::default()
    }
}

fn ready(g: &Gfx) -> Result<Island> {
    let mut isle = Island::new(g)?;
    isle.pill.apply(&crate::settings::Settings::default());
    isle.pill.set_weather(Some(Arc::new(weather::Data {
        temp: 21.0,
        code: 2,
        is_day: true,
        ..Default::default()
    })));
    isle.pill.pose("21:05", 14, 0.0, None);
    (0..240).for_each(|_| {
        isle.step(STEP);
        isle.live(STEP);
    });
    Ok(isle)
}

/// Чёлка вблизи: спокойная, заиграла музыка — Клоди танцует.
fn close(dir: &Path) -> Result<()> {
    let mut set = Set::new(dir, 288.0, 560.0, 110.0)?;
    let mut isle = ready(&set.g)?;
    let mut a = Actor {
        set: &mut set,
        name: "pill",
        n: 0,
        info: Info::default(),
    };
    a.play(&mut isle, 1.5, |_, _| {})?;
    a.info = track();
    a.play(&mut isle, 4.0, |_, _| {})
}

/// Панель: караоке, погода, календарь, буфер.
fn open(dir: &Path) -> Result<()> {
    let mut set = Set::new(dir, 216.0, 960.0, 510.0)?;
    let mut isle = ready(&set.g)?;
    let info = track();
    isle.panel.home.set(&set.g, info.clone());
    isle.panel.home.pretend(
        Arc::new(song()),
        Credit {
            from: "Lastwave Lyrics",
            ..Default::default()
        },
    );
    isle.panel.home.set_player("glow");
    let city = City {
        name: "Москва".into(),
        lat: 55.75,
        lon: 37.6,
    };
    isle.panel.weather.set_cities(vec![city.clone()]);
    isle.panel
        .weather
        .set(Snap::fake(vec![(&city, sky(2, true, 21.0, 4.0, &[0.0, 0.1, 0.4, 0.2, 0.0]))]));
    fill(&mut isle);
    let mut a = Actor {
        set: &mut set,
        name: "panel",
        n: 0,
        info,
    };
    a.play(&mut isle, 0.6, |_, _| {})?;
    isle.expand();
    a.play(&mut isle, 5.0, |_, _| {})?;
    for tab in [panel::WEATHER, panel::CALENDAR, panel::CLIP] {
        isle.panel.select(tab);
        if tab == panel::WEATHER {
            isle.panel.weather.shown();
        }
        a.play(&mut isle, 2.4, |_, _| {})?;
    }
    isle.panel.select(0);
    a.play(&mut isle, 1.2, |_, _| {})?;
    isle.collapse();
    a.play(&mut isle, 1.4, |_, _| {})
}

/// Слова песни «Остров» по записи; у плеера время на четверть секунды больше — так удар приходится на начало доли.
fn tune() -> Vec<Line> {
    [
        ("1.12 Сверху 1.88 экрана 2.52 было 3.00 пусто", 4.4),
        ("4.64 Было 5.08 тихо, 6.66 было 7.02 грустно", 7.7),
        ("7.74 А 7.96 теперь 8.28 живёт 8.76 там 9.12 остров", 9.7),
        ("9.74 С 9.86 ним 10.00 на 10.18 компе 10.46 всё 10.76 так 11.10 просто", 11.9),
        ("12.74 Остров, 13.38 остров, 14.20 пой 14.45 со 14.60 мной", 15.0),
        ("15.86 Загорайся, 16.50 чёлка, 17.10 пой", 17.7),
    ]
    .iter()
    .filter_map(|(s, end)| {
        let mut it = s.split(' ');
        let mut words = Vec::new();
        while let (Some(at), Some(w)) = (it.next(), it.next()) {
            words.push(Word {
                at: at.parse::<f64>().ok()? + 0.25,
                end: None,
                text: format!("{w} "),
            });
        }
        Line::sung(f64::MAX, Some(end + 0.25), "", words)
    })
    .collect()
}

/// Новый год и караоке: чёлка раскрывается под песню, второй вид плеера, гирлянда у чёлки.
fn sing(dir: &Path) -> Result<()> {
    let credit = || Credit {
        from: "Lastwave Lyrics",
        ..Default::default()
    };
    let info = |at: f64| Info {
        pos: at + 0.25,
        dur: 21.0,
        ..track()
    };
    let festive = |isle: &mut Island| {
        let mut w = crate::settings::Settings::default();
        w.rest.insert("GarlandMode".into(), "music".into());
        isle.winter.apply(&w);
        isle.winter.check(12, 31, None, false);
    };
    for (name, look, from, to) in [("sing", "glow", 0.0, 9.0), ("sing2", "fill", 6.5, 13.0)] {
        let mut set = Set::new(dir, 216.0, 960.0, 510.0)?;
        let mut isle = ready(&set.g)?;
        festive(&mut isle);
        isle.panel.home.set(&set.g, info(from));
        isle.panel.home.pretend(Arc::new(tune()), credit());
        isle.panel.home.set_player(look);
        fill(&mut isle);
        if from > 0.0 {
            isle.expand();
        }
        (0..300).for_each(|_| {
            isle.step(STEP);
            isle.live(STEP);
        });
        let mut a = Actor {
            set: &mut set,
            name,
            n: 0,
            info: info(from),
        };
        if from == 0.0 {
            a.play(&mut isle, 0.7, |_, _| {})?;
            isle.expand();
            a.play(&mut isle, to - 0.7, |_, _| {})?;
        } else {
            a.play(&mut isle, to - from, |_, _| {})?;
        }
    }
    let mut set = Set::new(dir, 288.0, 560.0, 260.0)?;
    let mut isle = ready(&set.g)?;
    festive(&mut isle);
    (0..300).for_each(|_| isle.step(STEP));
    let mut a = Actor {
        set: &mut set,
        name: "xmas",
        n: 0,
        info: info(11.5),
    };
    a.play(&mut isle, 9.5, |_, _| {})
}

/// Уведомления и голосовая команда.
fn talk(dir: &Path) -> Result<()> {
    let mut set = Set::new(dir, 288.0, 560.0, 150.0)?;
    let mut isle = ready(&set.g)?;
    let note = |app: &str, title: &str, body: &str| Note {
        id: 1,
        app: app.into(),
        app_id: app.into(),
        title: title.into(),
        body: body.into(),
        updated: false,
        logo: None,
        launch: Default::default(),
        acts: Default::default(),
    };
    let next = |g: &Gfx, isle: &mut Island| {
        if let Some((w, h)) = isle.toasts.next(g) {
            isle.show_toast(w, h);
        }
    };
    let mut a = Actor {
        set: &mut set,
        name: "note",
        n: 0,
        info: Info::default(),
    };
    a.play(&mut isle, 0.4, |_, _| {})?;
    isle.toasts.push(&a.set.g, note("Telegram", "Аня", "Ты где? Мы уже начали 😀"));
    next(&a.set.g, &mut isle);
    a.play(&mut isle, 2.4, |_, _| {})?;
    let code = note("Банк", "Вход в приложение", "Ваш код подтверждения: 482913. Никому его не сообщайте");
    isle.toasts.push(&a.set.g, code);
    next(&a.set.g, &mut isle);
    a.play(&mut isle, 2.6, |_, _| {})?;
    isle.end_toast();
    a.play(&mut isle, 1.0, |_, _| {})?;

    (a.name, a.n) = ("voice", 0);
    a.play(&mut isle, 0.3, |_, _| {})?;
    let say = |title: &str, sub: &str, icon, accent, ms| Status {
        title: title.into(),
        sub: sub.into(),
        icon,
        accent,
        action: toast::Action::None,
        ms,
        important: true,
    };
    let wave = crate::voice::SharedWave::default();
    if let Ok(mut w) = wave.lock() {
        (0..60).for_each(|_| w.step(0.002, 0.016)); // тихая комната
    }
    isle.toasts.world = Some(isle.pill.world());
    let hint = "Говори команду и отпусти клавиши: «открой телеграм»";
    let s = say("Слушаю…", hint, crate::voiceacts::MIC, theme::status::ERROR, 330_000);
    isle.toasts.voice(&a.set.g, s, Some(wave.clone()));
    next(&a.set.g, &mut isle);
    // тишина, речь со слогами, под конец — громко
    a.play(&mut isle, 4.2, |_, t| {
        let part = (t * 9.0).sin().abs() as f32;
        let level = match t {
            ..0.7 => 0.002,
            ..2.7 => 0.03 + 0.16 * part,
            _ => 0.6 + 0.38 * part,
        };
        if let Ok(mut w) = wave.lock() {
            w.step(level, STEP as f32);
        }
    })?;
    let fit = |isle: &mut Island| {
        if let Some((w, h)) = isle.toasts.cur.as_ref().map(|c| (c.w, c.h)) {
            isle.show_toast(w, h);
        }
    };
    let s = say("«Открой телеграм»", "Думаю…", crate::voicecmd::TALK, theme::accent(), 125_000);
    isle.toasts.voice(&a.set.g, s, None);
    fit(&mut isle);
    a.play(&mut isle, 1.4, |_, _| {})?;
    let s = say("Готово", "Открываю Telegram", toast::DONE, theme::status::SUCCESS, 4000);
    isle.toasts.voice(&a.set.g, s, None);
    fit(&mut isle);
    a.play(&mut isle, 2.0, |_, _| {})
}

/// Клоди крупно: занятия одно за другим.
fn clawd(dir: &Path) -> Result<()> {
    let mut set = Set::new(dir, 288.0, 260.0, 220.0)?;
    let kit = Kit::new(&set.g)?;
    let mut n = 0;
    let idle = Input::default();
    let done = Input { mood: Mood::Done, ..idle };
    for (act, secs) in [
        (Some(Act::Guitar), 1.2),
        (Some(Act::Skate), 1.2),
        (Some(Act::Juggle), 1.2),
        (Some(Act::Coffee), 1.2),
        (None, 4.0),
    ] {
        let mut c = Character::new(5);
        if let Some(a) = act {
            c.force_act(a);
        }
        let input = if act.is_some() { &idle } else { &done };
        (0..50).for_each(|_| c.step(STEP, input));
        for _ in 0..(secs * 60.0) as usize {
            c.step(STEP, input);
            set.shot("clawd", n, |g| unsafe {
                g.ctx.BeginDraw();
                g.ctx.Clear(None);
                let cell = 11.0;
                let mut ink = Ink::new([cell, 0.0, 0.0, cell, FULL_W as f32 / 2.0 - 6.5 * cell, 205.0 - 9.0 * cell]);
                c.draw(&mut ink);
                pill::paint(g, &kit, &ink.shapes, 1.0);
                g.ctx.EndDraw(None, None)
            })?;
            n += 1;
        }
    }
    Ok(())
}

/// Телефон по QR-коду и разговор с ИИ.
fn more(dir: &Path) -> Result<()> {
    let mut set = Set::new(dir, 216.0, 960.0, 510.0)?;
    let mut isle = ready(&set.g)?;
    let photo = dir.join("photo.png");
    let shot = shots::Shot {
        w: 640,
        h: 400,
        bgra: sample(640, 400),
    };
    std::fs::write(&photo, shots::encode_png(&shot)?).expect("фото не записалось");
    isle.expand();
    isle.panel.select(panel::PHONE);
    isle.panel.phone.attach(HWND::default(), 0);
    isle.panel.phone.fake("wait", &photo);
    (0..90).for_each(|_| isle.step(STEP));
    let mut a = Actor {
        set: &mut set,
        name: "phone",
        n: 0,
        info: Info::default(),
    };
    a.play(&mut isle, 1.3, |_, _| {})?;
    isle.panel.phone.fake("snake", &photo);
    a.play(&mut isle, 1.6, |_, _| {})?;
    isle.panel.phone.fake("list", &photo);
    a.play(&mut isle, 0.05, |_, _| {})?;
    std::thread::sleep(Duration::from_millis(1500)); // миниатюра читается в фоне
    isle.panel.phone.on_worker(&a.set.g);
    a.play(&mut isle, 2.5, |_, _| {})?;
    isle.panel.phone.hidden();

    (a.name, a.n) = ("chat", 0);
    isle.panel.select(panel::CHAT);
    isle.panel.chat.fake("recent");
    (0..90).for_each(|_| isle.step(STEP));
    a.play(&mut isle, 0.3, |_, _| {})?;
    for c in "Напомни завтра в 9 позвонить маме".chars() {
        isle.panel.chat.edit.insert(&c.to_string(), false);
        a.play(&mut isle, 0.034, |_, _| {})?;
    }
    a.play(&mut isle, 0.15, |_, _| {})?;
    isle.panel.chat.fake("asked");
    a.play(&mut isle, 1.0, |_, _| {})?;
    let answer = "Готово! Завтра в девять напомню — плашка появится прямо в чёлке.\n\n✓ Напомню завтра в 09:00";
    isle.panel.chat.answered(answer.into(), vec![]);
    a.play(&mut isle, 3.0, |_, _| {})
}

/// Строка поиска по Alt+Пробел.
fn bar(dir: &Path) -> Result<()> {
    let mut film = Film::new(dir, 288.0, 596.0, 596.0);
    let mut n = 0;
    crate::launcher::promo(288.0, |g, draw| {
        n += 1;
        film.shot(g, "bar", n - 1, |_| draw())
    })
}

#[test]
#[ignore = "нужен рабочий стол Windows; запускается отдельно"]
fn promo() -> Result<()> {
    let dir = PathBuf::from(std::env::var("ISLE_PROMO").unwrap_or("promo".into()));
    std::fs::create_dir_all(&dir).expect("папка кадров");
    unsafe {
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }
    sing(&dir)?;
    bar(&dir)?;
    more(&dir)?;
    close(&dir)?;
    open(&dir)?;
    talk(&dir)?;
    clawd(&dir)
}
