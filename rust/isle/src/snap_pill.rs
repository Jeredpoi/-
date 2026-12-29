//! Снимки чёлки для CI: покой, сон, музыка во всех видах, таймер — и листы с занятиями, танцами и одеждой Клоди.

use crate::character::{Act, Character, DANCE_NAMES, DANCES, Holiday, Input, Mood, Outfit};
use crate::gfx::{self, Gfx};
use crate::ink::Ink;
use crate::island::{FULL_H, FULL_W, Island};
use crate::settings::Settings;
use crate::snap::{film, picture, sample, save};
use crate::spectrum::{BANDS, Heard};
use crate::ui::{self, Kit};
use crate::{lyrics, media, pill, theme, weather};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::Result;

fn run(c: &mut Character, secs: f64, i: &Input) {
    for _ in 0..(secs * 60.0) as usize {
        c.step(1.0 / 60.0, i);
    }
}

/// Лист: клетки `cols` в ряд, `rows` рядов, в каждой — Клоди и подпись.
pub fn sheet(g: &Gfx, dir: &Path, name: &str, cols: usize, rows: usize, all: &[(String, Character)]) -> Result<()> {
    let kit = Kit::new(g)?;
    let font = ui::one_line(g, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?;
    let (w, h) = (FULL_W as f32 / cols as f32, FULL_H as f32 / rows as f32);
    picture(g, dir, name, |g| unsafe {
        g.ctx.BeginDraw();
        g.ctx.Clear(Some(&g.srgb(0.0, 0.0, 0.0, 1.0)));
        for (n, (label, c)) in all.iter().enumerate() {
            let (x, y) = ((n % cols) as f32 * w, (n / cols) as f32 * h);
            let cell = (w / 25.0).min((h - 16.0) / 15.5);
            let mut ink = Ink::new([cell, 0.0, 0.0, cell, x + w / 2.0 - 7.5 * cell, y + h - 16.0 - 10.8 * cell]);
            c.draw(&mut ink);
            pill::paint(g, &kit, &ink.shapes, 1.0);
            kit.text(g, label, &font, gfx::rect(x, y + h - 16.0, x + w, y + h), theme::MUTED, 1.0);
        }
        g.ctx.EndDraw(None, None)
    })
}

pub fn sheets(g: &Gfx, dir: &Path) -> Result<()> {
    let calm = Input::default();
    let acts: Vec<_> = Act::ALL
        .iter()
        .map(|&(name, a)| {
            let mut c = Character::new(5);
            c.force_act(a);
            run(&mut c, 2.2, &calm);
            (name.to_string(), c)
        })
        .collect();
    sheet(g, dir, "clawd-acts", 7, 5, &acts)?;

    let mut feels = Vec::new();
    for (name, f) in crate::feel::Feel::ALL {
        for t in [0.35, 0.65, 1.2, 2.0] {
            let mut c = Character::new(5);
            run(&mut c, 1.0, &calm);
            c.feel(f);
            run(&mut c, t, &calm);
            feels.push((name.to_string(), c));
        }
    }
    sheet(g, dir, "clawd-feels", 8, 6, &feels)?;

    let music = Input {
        mood: Mood::Music,
        bpm: 120.0,
        beat: 0.25,
        energy: 0.5,
        ..calm
    };
    let mut dances = Vec::new();
    for n in 0..DANCES {
        for step in 0..3 {
            let mut c = Character::new(5);
            run(&mut c, 1.0, &music);
            c.force_dance(n);
            run(&mut c, 0.7 + step as f64 * 0.65, &music);
            dances.push((DANCE_NAMES[n as usize].to_string(), c));
        }
    }
    let new = dances.split_off(90);
    sheet(g, dir, "clawd-dances", 9, 10, &dances)?;
    sheet(g, dir, "clawd-dances-new", 9, 4, &new)?;

    let mut wear: Vec<(String, Input)> = Outfit::all().map(|(n, outfit)| (n.to_string(), Input { outfit, ..calm })).collect();
    for (n, h) in [("Новый год", Holiday::NewYear), ("Хэллоуин", Holiday::Halloween)] {
        wear.push((n.into(), Input { holiday: Some(h), ..calm }));
    }
    for (n, mood) in [
        ("думает", Mood::Thinking),
        ("работает", Mood::Working),
        ("спит", Mood::Sleep),
        ("внимание", Mood::Attention),
    ] {
        wear.push((
            n.into(),
            Input {
                mood,
                night: mood == Mood::Sleep,
                ..calm
            },
        ));
    }
    for (n, left) in [("таймер", 42.4), ("таймер: 3 с", 2.7)] {
        wear.push((n.into(), Input { clock: Some(left), ..calm }));
    }
    let wear: Vec<_> = wear
        .into_iter()
        .map(|(n, i)| {
            let mut c = Character::new(5);
            run(&mut c, 6.0, &i);
            (n, c)
        })
        .collect();
    sheet(g, dir, "clawd-outfits", 8, 6, &wear)
}

pub fn states(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    let mut s = Settings::default();
    isle.pill.apply(&s);
    let day = Arc::new(weather::Data {
        temp: 21.0,
        code: 1,
        is_day: true,
        ..Default::default()
    });
    isle.pill.pose("12:34", 14, 0.0, None);
    save(g, isle, dir, "pill-idle")?;
    isle.pill.pose("12:34", 14, 0.0, Some((85, true)));
    isle.pill.set_weather(Some(day));
    isle.pill_tick();
    film(g, isle, dir, "pill-idle", 6, 20)?;
    save(g, isle, dir, "pill-weather")?;
    isle.set_grown(true);
    save(g, isle, dir, "pill-hover")?;
    isle.set_grown(false);
    let mut load = crate::downloads::Down {
        name: "Очень длинное название архива с фотографиями.zip".into(),
        source: "Chrome",
        progress: Some(0.42),
        speed: "118,3 МБ/с".into(),
        eta: "1 ч 12 мин".into(),
        got: 5_476_083_302,
        total: 13_314_398_618,
        ..Default::default()
    };
    for name in ["file", "steam", "done"] {
        if name == "steam" {
            (load.source, load.name) = ("Steam", "Пример игры".into());
            load.art = Some(Arc::new(media::Cover {
                w: 96,
                h: 96,
                bgra: sample(96, 96),
            }));
        }
        if name == "done" {
            (load.done, load.folder) = (true, Some("C:\\".into()));
        }
        isle.pill.set_load(g, Some(load.clone()));
        isle.pill_tick();
        for _ in 0..120 {
            isle.live(1.0 / 60.0);
        }
        save(g, isle, dir, &format!("pill-load-{name}"))?;
    }
    isle.pill.set_load(g, None);
    isle.pill.set_game(Some(crate::sysctl::Load {
        seq: 1,
        cpu: 38,
        ram: 71,
        gpu: Some(97),
        down: 2_700_000.0,
        up: 0.0,
    }));
    isle.pill_tick();
    save(g, isle, dir, "pill-game")?;
    isle.pill.set_game(None);
    let own = pill::RecChip {
        own: true,
        text: "1:07".into(),
        sys: true,
        ..Default::default()
    };
    for (name, chip) in [
        ("on", own.clone()),
        ("paused", pill::RecChip { paused: true, ..own.clone() }),
        (
            "saving",
            pill::RecChip {
                saving: true,
                text: "Сохраняю".into(),
                ..own
            },
        ),
        (
            "obs",
            pill::RecChip {
                text: "LIVE · REC".into(),
                ..Default::default()
            },
        ),
    ] {
        isle.pill.rec = Some(chip);
        isle.pill_tick();
        save(g, isle, dir, &format!("pill-rec-{name}"))?;
    }
    isle.pill.rec = None;
    isle.pill_tick();
    isle.pill.clawd.poke();
    film(g, isle, dir, "pill-poke", 6, 8)?;
    s.rest.insert("Character".into(), "eyes".into());
    isle.pill.apply(&s);
    isle.pill.pose("12:34", 14, 0.0, None);
    isle.pill_tick();
    save(g, isle, dir, "pill-eyes")?;
    s.rest.insert("Character".into(), "pixel".into());
    isle.pill.apply(&s);
    isle.pill.pose("02:34", 2, 999.0, None);
    isle.pill_tick();
    save(g, isle, dir, "pill-sleep")?;

    isle.pill.pose("12:34", 14, 0.0, None);
    let info = media::Info {
        has_session: true,
        title: "Пример названия песни".into(),
        artist: "Исполнитель".into(),
        playing: true,
        pos: 61.0,
        dur: 180.0,
        cover: Some(Arc::new(media::Cover {
            w: 96,
            h: 96,
            bgra: sample(96, 96),
        })),
        ..Default::default()
    };
    isle.look.set_media(true, info.cover.as_ref());
    isle.pill.set_media(g, info);
    // в снимках звука нет: полосы и ритм — выдуманные
    isle.pill.pretend(Heard {
        bands: std::array::from_fn(|i| 0.35 + 0.6 * ((i as f32 * 0.9).sin().abs()) * (1.0 - i as f32 / BANDS as f32 * 0.5)),
        bpm: 120.0,
        energy: 0.5,
        beat_at: Some(Instant::now()),
    });
    isle.pill_tick();
    film(g, isle, dir, "pill-to-music", 10, 4)?;
    save(g, isle, dir, "pill-title")?;
    film(g, isle, dir, "pill-dance", 12, 7)?;
    let lines = Arc::new(vec![
        lyrics::Line {
            at: 60.0,
            text: "Первая строка выдуманной песни, довольно длинная для чёлки".into(),
            ..Default::default()
        },
        lyrics::Line {
            at: 66.0,
            text: "Вторая строка".into(),
            ..Default::default()
        },
    ]);
    for look in ["bars", "mini", "lyrics"] {
        s.rest.insert("MusicPill".into(), look.into());
        isle.pill.apply(&s);
        isle.pill.set_lines((look == "lyrics").then(|| lines.clone()));
        isle.pill_tick();
        save(g, isle, dir, &format!("pill-{look}"))?;
    }
    s.rest.insert("MusicPill".into(), "title".into());
    isle.pill.apply(&s);
    isle.panel.notes.timer.start_new(Duration::from_secs(299));
    isle.pill_tick();
    save(g, isle, dir, "pill-music-timer")?;

    // убрать за собой: дальше снимаются другие вкладки
    isle.panel.notes.timer.reset();
    isle.pill.set_media(g, media::Info::default());
    isle.look.set_media(false, None);
    isle.pill.set_weather(None);
    isle.pill_tick();
    save(g, isle, dir, "pill-back")?;

    // край пляшет под музыку, а после раскрытия панели — колышется
    let mut h = crate::spectrum::Heard::SILENCE;
    h.bpm = 120.0;
    for (i, b) in h.bands.iter_mut().enumerate() {
        *b = 0.25 + 0.6 * (i as f32 * 0.9).sin().abs() * (1.0 - i as f32 / 40.0);
    }
    isle.pill.pretend(h);
    save(g, isle, dir, "edge-music")?;
    let mut w = Settings::default();
    w.rest.insert("GarlandMode".into(), "music".into());
    isle.winter.apply(&w);
    isle.winter.check(12, 31, None, false);
    save(g, isle, dir, "edge-garland")?;
    // чёлка уезжает, снег остаётся
    isle.slide(true);
    film(g, isle, dir, "slide", 8, 3)?;
    isle.slide(false);
    isle.pill.pretend(crate::spectrum::Heard::SILENCE);
    save(g, isle, dir, "edge-calm")?;

    // Новый год: снег и гирлянда в каждом режиме, у чёлки и у панели
    let mut w = Settings::default();
    for look in ["blink", "wave"] {
        w.rest.insert("GarlandMode".into(), look.into());
        isle.winter.apply(&w);
        isle.winter.check(12, 31, None, false);
        save(g, isle, dir, &format!("winter-{look}"))?;
    }
    w.rest.insert("SnowAmount".into(), 300.into());
    isle.winter.apply(&w);
    isle.expand();
    save(g, isle, dir, "winter-panel")?;
    isle.collapse();
    film(g, isle, dir, "winter-shake", 6, 12)?;
    w.rest.insert("WinterSnow".into(), "off".into());
    isle.winter.apply(&w);
    isle.winter.check(12, 31, None, false);
    save(g, isle, dir, "winter-off")
}
