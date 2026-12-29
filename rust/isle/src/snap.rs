//! Снимки вкладок без человека и без показа окна: остров рисуется во внеэкранный кадр и сохраняется в PNG.
//! Запуск: `ISLE_SNAPS=папка cargo test --profile quick snapshots -- --ignored` (в CI — артефакт «Isle-snaps»).

use std::path::Path;

use crate::gfx::Gfx;
use crate::island::{FULL_H, FULL_W, Island};
use crate::notesview;
use crate::textview;
use crate::{hdr, panel, shots, theme};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

pub const DPI: f32 = 120.0; // 125 %, как у пользователя

thread_local! {
    /// вместо ровного фона — обои: для роликов
    pub static WALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// за этими границами (точки экрана) кадр обязан быть пустым
    static BARE: std::cell::Cell<Option<[f32; 4]>> = const { std::cell::Cell::new(None) };
}

/// Обои: тёмный переход из синего в фиолетовый со светлым пятном сверху. BGR, линейный свет.
fn wall(x: f32, y: f32) -> [f32; 3] {
    let glow = (1.0 - ((x - 0.5) * 1.5).hypot(y * 1.1)).max(0.0).powi(2);
    let mix = |a: f32, b: f32, c: f32| hdr::linear((a + (b - a) * (x * 0.6 + y * 0.4) + c * glow) / 255.0);
    [mix(74.0, 92.0, 90.0), mix(30.0, 22.0, 46.0), mix(22.0, 58.0, 70.0)]
}

pub fn half(v: u16) -> f32 {
    let (s, e, m) = (v >> 15, (v >> 10 & 31) as i32, (v & 1023) as f32);
    let x = if e == 0 {
        m / 1024.0 * 2f32.powi(-14)
    } else {
        (1.0 + m / 1024.0) * 2f32.powi(e - 15)
    };
    if s == 1 { -x } else { x }
}

pub fn srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Нарисовать остров и сохранить кадр поверх серо-синего «рабочего стола».
pub fn save(g: &Gfx, isle: &mut Island, dir: &Path, name: &str) -> Result<()> {
    for _ in 0..240 {
        isle.step(1.0 / 60.0);
        isle.live(1.0 / 60.0);
    }
    shoot(g, isle, dir, name)
}

/// Движение по кадрам: `n` снимков через `gap` кадров (60 в секунду).
pub fn film(g: &Gfx, isle: &mut Island, dir: &Path, name: &str, n: usize, gap: usize) -> Result<()> {
    for i in 0..n {
        crate::motion::LIVE.set(true);
        let done = shoot(g, isle, dir, &format!("film-{name}-{i:02}"));
        crate::motion::LIVE.set(false);
        done?;
        for _ in 0..gap {
            isle.step(1.0 / 60.0);
            isle.live(1.0 / 60.0);
        }
    }
    Ok(())
}

/// Кадр как есть.
fn shoot(g: &Gfx, isle: &mut Island, dir: &Path, name: &str) -> Result<()> {
    // за границами куска, который остров обещал перерисовать, должно быть пусто: иначе на экране остался бы мусор
    let r = isle.spot();
    BARE.set(Some([r.left, r.top, r.right, r.bottom].map(|v| v * DPI / 96.0)));
    let done = picture(g, dir, name, |g| isle.draw(g));
    BARE.set(None);
    done
}

/// Всё, что нарисует `draw`, — в PNG.
pub fn picture(g: &Gfx, dir: &Path, name: &str, draw: impl FnOnce(&Gfx) -> Result<()>) -> Result<()> {
    let (w, h) = (g.width, g.height);
    let make = |options| D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: DPI,
        dpiY: DPI,
        bitmapOptions: options,
        ..Default::default()
    };
    let size = D2D_SIZE_U { width: w, height: h };
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    unsafe {
        let old = g.ctx.GetTarget()?;
        let frame = g.ctx.CreateBitmap(size, None, 0, &make(D2D1_BITMAP_OPTIONS_TARGET))?;
        g.whole();
        g.ctx.SetTarget(&frame);
        let drawn = draw(g);
        g.ctx.SetTarget(&old);
        drawn?;
        let cpu = g
            .ctx
            .CreateBitmap(size, None, 0, &make(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW))?;
        cpu.CopyFromBitmap(None, &frame, None)?;
        let map = cpu.Map(D2D1_MAP_OPTIONS_READ)?;
        let desk = [0x80, 0x6B, 0x5A].map(|v| hdr::linear(v as f32 / 255.0));
        for y in 0..h as usize {
            let row = std::slice::from_raw_parts(map.bits.add(y * map.pitch as usize).cast::<u16>(), w as usize * 4);
            for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
                let a = half(p[3]);
                if let Some([l, t, r, b]) = BARE.get() {
                    let (x, y) = (x as f32, y as f32);
                    let inside = x >= l - 1.0 && x < r + 1.0 && y >= t - 1.0 && y < b + 1.0;
                    assert!(inside || a == 0.0, "{name}: рисунок за границами куска, точка {x}×{y}");
                }
                let desk = if WALL.get() { wall(x as f32 / w as f32, y as f32 / h as f32) } else { desk };
                for (i, d) in [p[2], p[1], p[0]].into_iter().zip(desk) {
                    bgra.push((srgb(half(i) + d * (1.0 - a)) * 255.0).round() as u8);
                }
                bgra.push(255);
            }
        }
        cpu.Unmap()?;
    }
    let png = shots::encode_png(&shots::Shot { w, h, bgra })?;
    std::fs::write(dir.join(format!("{name}.png")), png).expect("снимок не записался");
    Ok(())
}

/// Картинка-пример: плавный переход с кругом.
pub fn sample(w: u32, h: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let c = (((fx - 0.62) * w as f32 / h as f32).powi(2) + (fy - 0.4).powi(2)).sqrt() < 0.22;
            let v = if c {
                [120, 200, 255]
            } else {
                [150 - (fy * 90.0) as u8, 60 + (fx * 60.0) as u8, 90 + (fx * 130.0) as u8]
            };
            px.extend([v[0], v[1], v[2], 255]);
        }
    }
    px
}

/// Экран-пример для слоя снимка: цветной фон и «окно» со строками.
fn desk(w: u32, h: u32) -> shots::Shot {
    let mut bgra = sample(w, h);
    for y in 90..500u32.min(h) {
        for x in 60..700u32.min(w) {
            let line = y > 140 && (y - 140) % 34 < 12 && x > 90 && x < 640 - (y * 7) % 190 && (x / 5 + y / 34) % 6 != 0;
            let v = if y < 125 {
                0x2C
            } else if line {
                0x46
            } else {
                0xF4
            };
            let i = ((y * w + x) * 4) as usize;
            bgra[i..i + 3].fill(v);
        }
    }
    shots::Shot { w, h, bgra }
}

/// «Погода»: разное небо, график осадков, несколько городов, поиск, ошибка и появление по кадрам.
fn weather_tab(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    use crate::weather::{City, Snap, State, sample};
    use crate::weather_view::Hit;
    let city = |name: &str, n: f64| City {
        name: name.into(),
        lat: 50.0 + n,
        lon: 40.0,
    };
    let live = |isle: &mut Island, secs: f64| (0..(secs / 0.05) as usize).for_each(|_| isle.panel.weather.live(0.05));
    let list: Vec<City> = ["Москва", "Сочи", "Санкт-Петербург", "Петропавловск-Камчатский"]
        .iter()
        .enumerate()
        .map(|(i, n)| city(n, i as f64))
        .collect();
    let rain = [0.0, 0.0, 0.2, 0.9, 1.8, 3.4, 2.2, 0.8, 0.3, 0.0, 0.0, 0.0, 0.0, 0.4, 0.6, 0.1];
    isle.panel.weather.set_cities(list.clone());
    for (name, st) in [
        ("sun", sample(0, true, 23.0, 3.0, &[])),
        ("night", sample(1, false, 12.0, 2.0, &[])),
        ("cloud", sample(3, true, 6.0, 9.0, &rain)),
        ("rain", sample(61, true, 9.0, 4.0, &[1.2, 2.0, 0.6, 0.0, 0.0, 0.2])),
        ("snow", sample(73, true, -6.0, 4.0, &rain)),
        ("storm", sample(95, true, 18.0, 13.0, &rain)),
        ("fog", sample(45, true, 2.0, 1.0, &[])),
    ] {
        isle.panel.weather.set(Snap::fake(vec![(&list[0], st)]));
        live(isle, 3.0);
        save(g, isle, dir, &format!("weather-{name}"))?;
    }
    // появление вкладки
    isle.panel.weather.shown();
    film(g, isle, dir, "weather", 45, 2)?;
    // неделя вместо часов
    isle.panel.weather.press(Hit::Mode(true), 0.0, 0.0, false);
    film(g, isle, dir, "weather-mode", 24, 2)?;
    live(isle, 2.0);
    save(g, isle, dir, "weather-week")?;
    isle.panel.weather.press(Hit::Mode(false), 0.0, 0.0, false);
    // другой город: сначала грузится, потом пришёл; наведение на час графика
    let (home, sea) = (sample(73, true, -6.0, 4.0, &rain), sample(2, true, 11.0, 4.0, &rain));
    isle.panel.weather.set(Snap::fake(vec![(&list[0], home.clone())]));
    isle.panel.weather.press(Hit::City(1), 0.0, 0.0, false);
    live(isle, 1.0);
    save(g, isle, dir, "weather-loading")?;
    isle.panel.weather.set(Snap::fake(vec![(&list[0], home.clone()), (&list[1], sea)]));
    live(isle, 2.0);
    isle.panel.set_hover(Some(panel::Target::Weather(Hit::Rain(5))));
    save(g, isle, dir, "weather-city")?;
    isle.panel.set_hover(None);
    isle.panel.weather.press(Hit::Add, 0.0, 0.0, false);
    isle.panel.weather.edit.set_text("Урюпинскк");
    isle.panel.weather.found(Ok(None));
    save(g, isle, dir, "weather-add")?;
    isle.panel.weather.escape();
    let failed = State { data: None, error: true };
    isle.panel.weather.set(Snap::fake(vec![(&list[0], home), (&list[1], failed)]));
    save(g, isle, dir, "weather-error")
}

/// «Календарь»: события в трёх видах, форма, правка, подключённые календари с ошибкой.
fn calendar_tab(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    use crate::caldata::{self, Event, Freq, Rule};
    use crate::calendar::Hit;
    use crate::{calform::Hit as Side, calsync};
    let today = caldata::today();
    let ev = |title: &str, loc: Option<&str>, from: i64, mins: i64, i: usize| Event {
        title: title.into(),
        location: loc.map(Into::into),
        start: today.add_secs(from * 60),
        end: today.add_secs((from + mins) * 60),
        source: "local".into(),
        color: Some(caldata::PALETTE[i].into()),
        reminder: Some(10),
        ..Default::default()
    };
    let weekly = Rule {
        freq: Freq::Weekly,
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
        nth: Vec::new(),
    };
    for e in [
        ev("Созвон с командой", None, 600, 45, 1),
        ev("Обед с Мариной", Some("Кафе на углу"), 13 * 60, 60, 2),
        Event {
            rule: Some(weekly),
            ..ev("Тренировка", Some("Зал, второй этаж"), 19 * 60, 90, 3)
        },
        ev("Поезд в Казань", None, 26 * 60, 120, 4),
    ] {
        calsync::save_event(e).expect("событие не записалось");
    }
    // подключённые: один живой, другой не обновился
    let feeds = serde_json::json!([
        {"Id": "a", "Name": "Google", "Url": "https://x", "Color": "#60A5FA", "LastSync": caldata::to_json_dt(today.add_secs(500 * 60)), "Error": null, "Count": 42},
        {"Id": "b", "Name": "Outlook", "Url": "https://y", "Color": "#F472B6", "LastSync": null, "Error": "нет связи или ссылка закрыта", "Count": 0},
    ]);
    std::fs::write(caldata::dir().join("feeds.json"), feeds.to_string()).expect("feeds.json");
    let press = |isle: &mut Island, h: Hit| isle.panel.calendar.press(h, 0.0, 0.0, false);
    isle.panel.select(panel::CALENDAR);
    isle.panel.calendar.reload();
    for (i, n) in ["day", "week", "month"].into_iter().enumerate() {
        press(isle, Hit::Mode(i as u8));
        save(g, isle, dir, &format!("calendar-{n}"))?;
    }
    press(isle, Hit::Add);
    save(g, isle, dir, "calendar-new")?;
    press(isle, Hit::Side(Side::Save));
    press(isle, Hit::Item(1));
    press(isle, Hit::Side(Side::Repeat(2)));
    press(isle, Hit::Side(Side::Delete));
    save(g, isle, dir, "calendar-edit")?;
    press(isle, Hit::Side(Side::All));
    save(g, isle, dir, "calendar-allday")?;
    press(isle, Hit::Feeds);
    press(isle, Hit::Side(Side::Connect));
    save(g, isle, dir, "calendar-feeds")?;
    isle.panel.calendar.escape();
    isle.panel.calendar.take_acts();
    let _ = std::fs::remove_dir_all(caldata::dir());
    isle.panel.calendar.reload();
    save(g, isle, dir, "calendar-empty")
}

/// Уведомления: обычное, длинное, со счётчиком, с кодом, «стопка» и движение между ними.
fn notes(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    use crate::{media, notify::Note};
    let logo = std::sync::Arc::new(media::Cover {
        w: 96,
        h: 96,
        bgra: sample(96, 96),
    });
    let note = |app: &str, title: &str, body: &str, with_logo: bool| Note {
        id: 1,
        app: app.into(),
        app_id: app.into(),
        title: title.into(),
        body: body.into(),
        updated: false,
        logo: with_logo.then(|| logo.clone()),
        launch: Default::default(),
        acts: Default::default(),
    };
    let long = "Привет! Я посмотрел макет: в целом всё хорошо, но отступы сверху надо чуть увеличить, а кнопку справа сделать \
                поменьше. И ещё проверь, пожалуйста, как это выглядит на маленьком экране — там подписи налезают друг на друга.";
    let next = |g: &Gfx, isle: &mut Island| {
        if let Some((w, h)) = isle.toasts.next(g) {
            isle.show_toast(w, h);
        }
    };
    isle.toasts.push(g, note("Telegram", "Анна", "Привет, ты где?", true));
    next(g, isle);
    film(g, isle, dir, "note-in", 12, 3)?;
    save(g, isle, dir, "note")?;
    isle.toasts.push(g, note("Telegram", "Анна", "Я уже на месте", true));
    let (w, h) = isle.toasts.cur.as_ref().map(|c| (c.w, c.h)).expect("плашка");
    isle.show_toast(w, h);
    save(g, isle, dir, "note-count")?;
    isle.toasts.hold(g, true);
    film(g, isle, dir, "note-hover", 5, 3)?;
    isle.toasts.hold(g, false);
    isle.toasts.push(g, note("Почта", "Команда проекта", long, true));
    isle.toasts.push(
        g,
        note("Банк", "Вход в приложение", "Ваш код подтверждения: 482913. Никому его не сообщайте", false),
    );
    save(g, isle, dir, "note-stack")?;
    next(g, isle);
    film(g, isle, dir, "note-next", 12, 3)?;
    save(g, isle, dir, "note-long")?;
    if let Some((w, h)) = isle.toasts.hold(g, true) {
        isle.show_toast(w, h);
    }
    isle.toasts.hover = Some(crate::toast::Btn::Close);
    save(g, isle, dir, "note-open")?;
    isle.toasts.hold(g, false);
    next(g, isle);
    save(g, isle, dir, "note-code")?;
    // цветные эмодзи, кнопка ссылки и буква вместо значка
    isle.toasts
        .push(g, note("Почта", "Команда 🎉", "Смотри, что вышло 😀 https://example.com/new", false));
    next(g, isle);
    save(g, isle, dir, "note-link")?;
    // кнопки программы: Telegram со своим полем ответа, вопрос — ещё и «Да» с «Нет»
    let chat = r#"<toast><actions><input id="r" type="text"/><action content="Send" arguments="a" hint-inputId="r"/>
        <action content="Прочитано" arguments="b"/></actions></toast>"#;
    let with = |mut n: Note, acts| {
        let _ = n.acts.set(acts);
        n.id = 0;
        n
    };
    let text = "Мы сегодня в кино, начало в восемь. Пойдёшь с нами?";
    isle.toasts
        .push(g, with(note("Telegram", "Аня", text, true), crate::noteacts::parse(chat, text)));
    next(g, isle);
    film(g, isle, dir, "note-acts-in", 12, 3)?;
    isle.toasts.hover = Some(crate::toast::Btn::Act(0));
    save(g, isle, dir, "note-acts")?;
    let fit = |isle: &mut Island, s: Option<(f64, f64)>| {
        let (w, h) = s.expect("размер плашки");
        isle.show_toast(w, h);
    };
    let s = isle.toasts.write(g);
    fit(isle, s);
    film(g, isle, dir, "note-reply-open", 12, 2)?;
    save(g, isle, dir, "note-reply-empty")?;
    for c in "Да, буду! Возьми мне билет рядом с собой, а я куплю попкорн и воду. Встретимся у входа без десяти восемь".chars()
    {
        isle.toasts.char(g, c);
    }
    let s = isle.toasts.char(g, '.');
    fit(isle, s);
    save(g, isle, dir, "note-reply")?;
    // ответ уходит: плашка на месте, потом — галочка
    use crate::toast::Sending;
    let s = isle.toasts.answer(g, 1, Sending::Going, "Отправляю…", Some("Да, буду! Возьми мне билет"));
    fit(isle, s);
    film(g, isle, dir, "note-sending", 10, 3)?;
    let s = isle.toasts.answer(g, 1, Sending::Done, "Дошло в чат", None);
    fit(isle, s);
    film(g, isle, dir, "note-sent", 12, 3)?;
    save(g, isle, dir, "note-sent")?;
    // обычное сообщение: кнопки нашлись, когда плашка уже на экране
    let late = note("Telegram", "Дима", "Скинул тебе файлы", true);
    let slot = late.acts.clone();
    isle.toasts.push(g, late);
    next(g, isle);
    save(g, isle, dir, "note-acts-before")?;
    let _ = slot.set(crate::noteacts::parse(chat, "Скинул тебе файлы"));
    let s = isle.toasts.arrived(g);
    fit(isle, s);
    film(g, isle, dir, "note-acts-late", 10, 2)?;
    save(g, isle, dir, "note-acts-after")?;
    // вопросы Claude Code
    isle.toasts.world = Some(isle.pill.world());
    for (name, v) in crate::claude::samples() {
        let (tx, _rx) = std::sync::mpsc::channel();
        isle.toasts.push_ask(g, crate::claude::question(&v, tx, 0).expect("вопрос"));
        next(g, isle);
        save(g, isle, dir, name)?;
    }
    // кто слушает микрофон: включён, выключен с плашки
    isle.toasts.mic(g, "Claude, Discord, Obs64", false);
    next(g, isle);
    isle.toasts.hover = Some(crate::toast::Btn::Mic);
    save(g, isle, dir, "mic-on")?;
    isle.toasts.mic(g, "Claude, Discord, Obs64", true);
    let s = isle.toasts.cur.as_ref().map(|c| (c.w, c.h));
    fit(isle, s);
    save(g, isle, dir, "mic-off")?;
    isle.toasts.hover = None;
    isle.toasts.status(
        g,
        crate::toast::Status {
            title: "VPN подключён".into(),
            sub: "Нидерланды · 203.0.113.7 · WireGuard".into(),
            icon: crate::vpn::SHIELD,
            accent: crate::theme::status::SUCCESS,
            action: crate::toast::Action::None,
            ms: 5000,
            important: false,
        },
    );
    next(g, isle);
    save(g, isle, dir, "vpn-toast")?;
    isle.end_toast();
    film(g, isle, dir, "note-out", 10, 3)?;
    save(g, isle, dir, "pill")
}

/// «Главная» и «Буфер» с выдуманными данными.
fn home_and_clip(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    use crate::{caldata, clip, cliptab, home, media};
    let shot = shots::Shot {
        w: 640,
        h: 400,
        bgra: sample(640, 400),
    };
    std::fs::create_dir_all(clip::images_dir()).expect("папка картинок");
    std::fs::write(clip::images_dir().join("пример.png"), shots::encode_png(&shot)?).expect("картинка");
    isle.panel.clip.attach(HWND::default(), windows::Win32::UI::WindowsAndMessaging::WM_USER);
    let (now, h) = (caldata::now(), &mut isle.panel.clip.history);
    for (text, source, days, more) in [
        ("Встреча в четверг в 15:00, возьми ноутбук и зарядку", "Telegram", 0, ""),
        ("https://www.rust-lang.org/learn", "chrome", 0, r#""Kind":"Link""#),
        ("Картинка", "Telegram", 0, r#""ImageFile":"пример.png""#),
        ("#E07A5F", "Figma", 0, r#""Pinned":true,"Kind":"Color""#),
        (
            "let mut map = HashMap::new();\nmap.insert(1, 2);",
            "Code",
            -1,
            r#""Folder":"Работа","Kind":"Code""#,
        ),
        ("+7 900 000-00-00", "chrome", -1, r#""Kind":"Phone""#),
        (
            "Длинный текст, который не помещается в одну строку списка и поэтому заканчивается многоточием справа",
            "Word",
            -3,
            "",
        ),
    ] {
        let (y, m, d) = now.date().add_days(days).ymd_parts();
        let mut it: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&format!("{{{more}}}")).expect("json");
        it.insert("Text".into(), text.into());
        it.insert("Source".into(), source.into());
        it.insert("Time".into(), format!("{y:04}-{m:02}-{d:02}T12:30:00").into());
        h.items.push(clip::Item(it));
    }
    h.add_folder("Работа");
    h.add_folder("Рецепты");
    h.set_folder_app("Работа", "Code", true);

    isle.panel.select(0);
    isle.panel.set_hover(None);
    save(g, isle, dir, "home-recent")?;
    isle.panel.home.set_shortcuts(vec![
        r"C:\Windows\notepad.exe".into(),
        r"C:\Windows\explorer.exe".into(),
        r"C:\Windows\regedit.exe".into(),
    ]);
    let info = media::Info {
        has_session: true,
        title: "Название песни".into(),
        artist: "Исполнитель".into(),
        source: "Spotify".into(),
        playing: false,
        sources: 2,
        cover: Some(std::sync::Arc::new(media::Cover {
            w: 300,
            h: 300,
            bgra: sample(300, 300),
        })),
        ..Default::default()
    };
    isle.panel.home.set(g, info.clone());
    std::thread::sleep(std::time::Duration::from_secs(1));
    isle.panel.tick();
    save(g, isle, dir, "home-player")?;
    // другой трек: обложка и подписи сменяются, «играть» перетекает в паузу; потом — обратно
    let (mut next, first) = (info.clone(), info);
    (next.title, next.artist, next.playing) = ("Другая песня подлиннее".into(), "Кто-то ещё".into(), true);
    next.cover = Some(std::sync::Arc::new(media::Cover {
        w: 300,
        h: 300,
        bgra: sample(300, 300).chunks(4).flat_map(|p| [p[2], p[0], p[1], 255]).collect(),
    }));
    isle.panel.home.set(g, next);
    film(g, isle, dir, "track", 10, 3)?;
    // белая обложка: подписи и кнопки должны читаться
    let mut white = first.clone();
    (white.title, white.playing) = ("Белая обложка".into(), true);
    white.cover = Some(std::sync::Arc::new(media::Cover {
        w: 300,
        h: 300,
        bgra: vec![255; 300 * 300 * 4],
    }));
    isle.panel.home.set(g, white);
    save(g, isle, dir, "home-white")?;
    isle.panel.home.set(g, first);
    karaoke(g, isle, dir)?;
    isle.panel.home.press(home::Hit::Mixer);
    save(g, isle, dir, "home-mixer")?;
    isle.panel.home.fake_mix();
    crate::update::pretend(true);
    save(g, isle, dir, "home-mixer-live")?;
    crate::update::pretend(false);
    isle.panel.home.close_mixer();
    isle.panel.home.set(g, Default::default());

    isle.panel.select(panel::CLIP);
    save(g, isle, dir, "clip-load")?; // первый кадр просит миниатюры
    std::thread::sleep(std::time::Duration::from_secs(1));
    let _ = isle.panel.clip.on_worker(g, &Default::default());
    isle.panel.set_hover(Some(panel::Target::Clip(cliptab::Hit::Row(1))));
    save(g, isle, dir, "clip")?;
    // запись удалили — нижние подъезжают; скопировали снова — проявляется, остальные раздвигаются
    let one = isle.panel.clip.history.items.remove(1);
    film(g, isle, dir, "clip-del", 6, 2)?;
    save(g, isle, dir, "clip-less")?;
    isle.panel.clip.history.items.insert(1, one);
    film(g, isle, dir, "clip-add", 6, 2)?;
    // фото вырастает из миниатюры; те же картинки — в «Недавно скопировано»
    isle.panel.set_hover(None);
    isle.panel.clip.open_viewer(2);
    std::thread::sleep(std::time::Duration::from_millis(700));
    let _ = isle.panel.clip.on_worker(g, &Default::default());
    film(g, isle, dir, "photo", 4, 3)?;
    save(g, isle, dir, "photo")?;
    isle.panel.clip.escape();
    isle.panel.select(0);
    save(g, isle, dir, "home-recent-pic")?;
    isle.panel.select(panel::CLIP);
    // тащим запись на папку
    let (clip, mut s) = (&mut isle.panel.clip, crate::settings::Settings::default());
    clip.press(cliptab::Hit::Row(0), (400.0, 150.0), HWND::default(), false, &mut s);
    clip.drag(90.0, 125.0);
    save(g, isle, dir, "clip-drag")?;
    isle.panel.clip.up();
    let clip = &mut isle.panel.clip;
    clip.press(cliptab::Hit::Folder(2), (0.0, 0.0), HWND::default(), false, &mut s);
    isle.panel.set_hover(None);
    save(g, isle, dir, "clip-folder")
}

#[test]
#[ignore = "нужен рабочий стол Windows; запускается отдельно"]
fn snapshots() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("ISLE_SNAPS").unwrap_or("snaps".into()));
    std::fs::create_dir_all(&dir).expect("папка снимков");
    WALL.set(true);
    // файлы для полки
    let data = crate::storage::dir();
    let files = data.join("файлы");
    std::fs::create_dir_all(files.join("Папка с проектом")).expect("папка");
    let mut paths = vec![files.join("Папка с проектом"), r"C:\Windows\notepad.exe".into()];
    for n in [
        "Отчёт за год.pdf",
        "архив.zip",
        "песня.mp3",
        "видео.mp4",
        "main.rs",
        "без расширения",
        "очень длинное имя файла.torrent",
    ] {
        std::fs::write(files.join(n), "x").expect("файл");
        paths.push(files.join(n));
    }

    let (w, h) = ((FULL_W * 1.25) as u32, (FULL_H * 1.25) as u32);
    unsafe {
        let _ = OleInitialize(None);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("isle-snap"),
            WS_POPUP,
            0,
            0,
            w as i32,
            h as i32,
            None,
            None,
            None,
            None,
        )?;
        let g = Gfx::new(hwnd, w, h, DPI)?;
        let mut isle = Island::new(&g)?;
        crate::menu::shoot(&dir)?;
        crate::recpick::shoot(&dir)?;
        crate::translate::shoot(&dir)?;
        crate::launcher::shoot(&dir)?;
        crate::snap_pill::sheets(&g, &dir)?;
        crate::snap_pill::states(&g, &mut isle, &dir)?;
        isle.pill.pose("12:34", 14, 0.0, None);

        isle.drop_hint = true;
        isle.pill_tick();
        save(&g, &mut isle, &dir, "drop")?;
        isle.drop_hint = false;
        isle.pill_tick();

        // плашка снимка с кнопкой «Пометки»
        let shot = std::sync::Arc::new(desk(640, 400));
        let done = shots::Outcome {
            w: 640,
            h: 400,
            copied: true,
            saved: Some("Снимок.png".into()),
            save_failed: false,
            thumb: None,
            edited: false,
            shot,
        };
        isle.toasts.push_shot(&g, done);
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "toast-shot")?;
        assert!(isle.toasts.cur.as_ref().is_some_and(|c| c.edit.is_some()));

        // громкость, севшая мышь, подсказка у кнопки в чёлке
        isle.toasts.volume(&g, 0.45, false);
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "toast-volume")?;
        assert!(isle.toasts.volume(&g, 0.0, true), "та же плашка, а не вторая");
        save(&g, &mut isle, &dir, "toast-mute")?;
        isle.toasts.status(&g, crate::devbat::sample());
        // первой возвращается плашка снимка, которую перебила громкость
        for _ in 0..2 {
            if let Some((w, h)) = isle.toasts.next(&g) {
                isle.show_toast(w, h);
            }
        }
        save(&g, &mut isle, &dir, "toast-mouse")?;

        // три сообщения от одного отправителя: клик раскрывает список
        isle.end_toast();
        for body in ["Привет! Ты дома?", "Скинь, пожалуйста, фото с дачи, а то мама спрашивает", "И позвони вечером"]
        {
            isle.toasts.push(
                &g,
                crate::notify::Note {
                    id: 5,
                    app: "Telegram".into(),
                    app_id: "test".into(),
                    title: "Анна".into(),
                    body: body.into(),
                    updated: false,
                    logo: None,
                    launch: Default::default(),
                    acts: Default::default(),
                },
            );
        }
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "toast-count")?;
        let (w, h) = isle.toasts.unfold(&g).expect("список не раскрылся");
        assert!(isle.toasts.unfold(&g).is_none(), "второй клик открывает приложение");
        isle.show_toast(w, h);
        save(&g, &mut isle, &dir, "toast-list")?;

        let status = crate::toast::Status {
            title: "Скопировано".into(),
            sub: String::new(),
            icon: textview::COPY,
            accent: theme::accent(),
            action: crate::toast::Action::None,
            ms: 1000,
            important: true,
        };
        isle.toasts.status(&g, status);
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "toast")?;

        // обновление скачивается: кольцо, потом установка
        isle.toasts.load_start(&g, "Обновление до 0.4.9999".into(), crate::DOWNLOAD);
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "toast-load-0")?;
        assert!(isle.toasts.cur.as_ref().is_some_and(|c| c.h < 70.0), "подпись в одну строку");
        let half = "Скачиваю… 64\u{a0}% · 5,8\u{a0}МБ из 9,1\u{a0}МБ";
        assert!(isle.toasts.load_step(0.64, half.into()));
        (0..120).for_each(|_| isle.toasts.step(1.0 / 60.0));
        save(&g, &mut isle, &dir, "toast-load-1")?;
        isle.toasts.load_step(1.0, crate::update::INSTALLING.into());
        (0..120).for_each(|_| isle.toasts.step(1.0 / 60.0));
        save(&g, &mut isle, &dir, "toast-load-2")?;
        assert!(isle.toasts.load_end());

        // диктовка: волна голоса и готовый текст на той же плашке
        let wave = crate::voice::SharedWave::default();
        if let Ok(mut w) = wave.lock() {
            (0..400).for_each(|i| w.step(0.02 + 0.4 * ((i as f32 * 0.13).sin() * (i as f32 * 0.031).cos()).abs().powi(2), 0.016));
        }
        let say = |title: &str, sub: &str, icon| crate::toast::Status {
            title: title.into(),
            sub: sub.into(),
            icon,
            accent: theme::status::SUCCESS,
            action: crate::toast::Action::None,
            ms: 4000,
            important: true,
        };
        let mic = "M12 3.5a3 3 0 0 0-3 3V12a3 3 0 0 0 6 0V6.5a3 3 0 0 0-3-3M18 11.5a6 6 0 0 1-12 0M12 17.5v3";
        isle.toasts.world = Some(isle.pill.world());
        let loud = wave.clone();
        isle.toasts
            .voice(&g, say("Слушаю…", "Говори. Ctrl+Alt+D ещё раз — вставить текст", mic), Some(wave));
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "voice")?;
        // Клоди слушает: шёпот, обычный голос, крик
        if let Ok(mut w) = loud.lock() {
            *w = Default::default();
            (0..60).for_each(|_| w.step(0.002, 0.016)); // тихая комната
        }
        for (name, level) in [("quiet", 0.002), ("talk", 0.15), ("loud", 0.95)] {
            for _ in 0..80 {
                if let Ok(mut w) = loud.lock() {
                    w.step(level, 0.016);
                }
                isle.toasts.step(0.016);
            }
            save(&g, &mut isle, &dir, &format!("voice-{name}"))?;
        }
        isle.toasts.voice(
            &g,
            crate::toast::Status {
                ms: 90_000,
                ..say("«Открой телеграм»", "Думаю…", crate::voicecmd::TALK)
            },
            None,
        );
        (0..80).for_each(|_| isle.toasts.step(0.016));
        save(&g, &mut isle, &dir, "voice-think")?;
        isle.toasts
            .voice(&g, say("Текст в буфере · 21 симв.", "Купи хлеб и позвони.", crate::toast::DONE), None);
        if let Some((w, h)) = isle.toasts.cur.as_ref().map(|c| (c.w, c.h)) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "voice-done")?;

        isle.end_toast();
        save(&g, &mut isle, &dir, "pill")?;
        notes(&g, &mut isle, &dir)?;

        isle.expand();
        film(&g, &mut isle, &dir, "open", 14, 3)?;
        home_and_clip(&g, &mut isle, &dir)?;
        isle.panel.select(panel::NOTES);
        film(&g, &mut isle, &dir, "tab", 10, 3)?;
        isle.panel.select(panel::SHELF);
        save(&g, &mut isle, &dir, "shelf-empty")?;
        isle.panel.shelf.add(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect());
        std::thread::sleep(std::time::Duration::from_secs(3)); // системные значки грузятся в фоне
        isle.panel.shelf.tick();
        isle.panel.set_hover(Some(panel::Target::Shelf(crate::shelf::Hit::Tile(2))));
        save(&g, &mut isle, &dir, "shelf")?;
        isle.panel.set_hover(None);
        let one = isle.panel.shelf.items.remove(1);
        film(&g, &mut isle, &dir, "shelf-del", 6, 2)?;
        isle.panel.shelf.items.insert(1, one);

        // карточка VPN и тема «Закат» с градиентным акцентом
        isle.panel.select(0);
        isle.panel.vpn.set(
            &g,
            crate::vpn::Info {
                active: true,
                name: "Amnezia".into(),
                kind: "WireGuard",
                country: "NL".into(),
                country_name: "Нидерланды".into(),
                ip: "203.0.113.7".into(),
            },
        );
        isle.panel.set_hover(Some(panel::Target::Vpn));
        film(&g, &mut isle, &dir, "vpn", 4, 3)?;
        save(&g, &mut isle, &dir, "vpn-card")?;
        isle.panel.set_hover(None);
        theme::apply("", true);
        for (tab, name) in [
            (0, "home"),
            (panel::CLIP, "clip"),
            (panel::CALENDAR, "calendar"),
            (panel::NOTES, "notes"),
            (panel::CONTROLS, "controls"),
            (panel::SHELF, "shelf"),
        ] {
            isle.panel.select(tab);
            save(&g, &mut isle, &dir, &format!("sunset-{name}"))?;
        }
        theme::apply("#22D3EE>#A855F7", false);
        isle.panel.select(0);
        save(&g, &mut isle, &dir, "accent-aurora")?;
        theme::apply("", false);
        isle.panel.vpn.set(&g, Default::default());

        // телефон: ждёт, подключился, списки, подсказка, фото
        isle.panel.select(panel::PHONE);
        isle.panel.set_hover(None);
        let photo = dir.join("shelf.png");
        isle.panel.phone.attach(HWND::default(), 0);
        for what in ["wait", "snake", "done", "list", "help", "notes-empty", "notes", "photo"] {
            use crate::phoneview::Hit as Ph;
            isle.panel.phone.fake(what, &photo);
            isle.panel.set_hover((what == "list").then_some(panel::Target::Phone(Ph::Row(1))));
            if matches!(what, "list" | "photo") {
                // картинки читаются в фоне: первый кадр их заказывает
                shoot(&g, &mut isle, &dir, &format!("phone-{what}"))?;
                std::thread::sleep(std::time::Duration::from_millis(1500));
                isle.panel.phone.on_worker(&g);
            }
            let name = format!("phone-{what}");
            if matches!(what, "snake" | "done") {
                shoot(&g, &mut isle, &dir, &name)?; // время змейки стоит
            } else {
                save(&g, &mut isle, &dir, &name)?;
            }
        }
        isle.panel.phone.hidden();

        isle.panel.select(panel::TEXT);
        isle.panel.set_hover(Some(panel::Target::Text(textview::Hit::Copy)));
        save(&g, &mut isle, &dir, "text-empty")?;
        let t = &mut isle.panel.text;
        t.edit
            .set_text(&"Съешь ещё этих мягких французских булок, да выпей чаю. 👍🏽\r\n\r\nВторая строка.\r\n".repeat(9));
        // протянуть мышью выделение и открыть подсказку
        t.press(textview::Hit::Edit, 60.0, 20.0, false, HWND::default());
        t.edit.drag(200.0, 80.0);
        isle.panel.cursor = (500.0, 440.0);
        std::thread::sleep(std::time::Duration::from_millis(600));
        isle.panel.tick();
        save(&g, &mut isle, &dir, "text")?;

        isle.panel.select(panel::CHAT);
        isle.panel.set_hover(None);
        save(&g, &mut isle, &dir, "chat-empty")?;
        use crate::chatview::Hit as Ch;
        for (what, hover) in [
            ("recent", Some(Ch::Idea(1))),
            ("talk", Some(Ch::Chat(2))),
            ("code", Some(Ch::Copy(1))),
            ("retry", Some(Ch::Retry)),
            ("ask", Some(Ch::File(0))),
            ("rec", None),
            ("find", Some(Ch::ChatX(4))),
            ("rename", Some(Ch::Name)),
            ("folded", Some(Ch::Fold)),
            ("folded-new", None),
            ("final", None),
        ] {
            isle.panel.chat.fake(what);
            isle.panel.set_hover(hover.map(panel::Target::Chat));
            save(&g, &mut isle, &dir, &format!("chat-{what}"))?;
        }
        for (n, q) in [
            "Напиши письмо о переносе встречи",
            "Сколько будет 2+2?",
            "Почему мы видим сны?",
            "Напиши код на Python",
        ]
        .iter()
        .enumerate()
        {
            isle.panel.chat.fake(&format!("think:{q}"));
            save(&g, &mut isle, &dir, &format!("chat-think{n}"))?;
        }

        // движение: рамка ввода растёт под файл и вторую строку, строки списка расходятся
        isle.panel.chat.fake("recent");
        isle.panel.chat.fake("talk");
        isle.panel.chat.toggle_list();
        save(&g, &mut isle, &dir, "chat-moves")?;
        isle.panel.chat.fake("ask");
        film(&g, &mut isle, &dir, "chat-grow", 8, 2)?;
        isle.panel.chat.fake("rename");
        film(&g, &mut isle, &dir, "chat-pin", 8, 2)?;

        crate::settings_window::open(HWND::default());
        crate::settings_window::shoot(&dir)?;
        crate::welcome::shoot(&dir)?;

        isle.panel.select(panel::CONTROLS);
        for (list, name) in [("", "controls"), ("wifi", "controls-wifi"), ("bt", "controls-bt")] {
            isle.panel.controls.fake(list);
            if list == "wifi" {
                isle.panel.controls.fake_password();
            }
            isle.panel
                .set_hover((list.is_empty()).then_some(panel::Target::Controls(crate::controls::Hit::Nets)));
            save(&g, &mut isle, &dir, name)?;
            if list.is_empty() {
                isle.panel.controls.dark = false;
                film(&g, &mut isle, &dir, "tile", 5, 2)?;
            }
        }

        // заметка: оформление, списки, галочки, поиск выключен; таймер идёт, напоминания есть
        isle.panel.select(panel::NOTES);
        isle.panel.set_hover(None);
        save(&g, &mut isle, &dir, "notes-empty")?;
        isle.offer_undo(
            &g,
            crate::toast::Status {
                title: "Напоминание удалено".into(),
                sub: String::new(),
                icon: textview::COPY,
                accent: theme::accent(),
                action: crate::toast::Action::Reminders(vec![]),
                ms: 6000,
                important: true,
            },
        );
        save(&g, &mut isle, &dir, "undo")?;
        assert!(isle.undo_hit((505.0, 495.0)).is_some() && isle.undo_hit((505.0, 495.0)).is_none());
        let n = &mut isle.panel.notes;
        n.focus(Some(notesview::Hit::Editor));
        let hwnd0 = HWND::default();
        let fmt = |n: &mut notesview::NotesView, f| {
            n.press(notesview::Hit::Fmt(f), 0.0, 0.0, false, hwnd0);
        };
        let put = |n: &mut notesview::NotesView, s: &str| {
            for c in s.chars() {
                n.char(c);
            }
        };
        use notesview::Fmt;
        fmt(n, Fmt::Bold);
        put(n, "План на выходные");
        fmt(n, Fmt::Bold);
        put(n, "\rОбычный текст, ");
        fmt(n, Fmt::Italic);
        put(n, "курсив");
        fmt(n, Fmt::Italic);
        put(n, " и ");
        fmt(n, Fmt::Strike);
        put(n, "зачёркнутое");
        fmt(n, Fmt::Strike);
        put(
            n,
            ". Длинная строка переносится на следующую, как и положено полю с заметкой, без прокрутки вбок.\r",
        );
        fmt(n, Fmt::Numbers);
        put(n, "Первый пункт\rВторой пункт\r\tвложенный\r\r\r");
        fmt(n, Fmt::Bullets);
        put(n, "Точка\rЕщё точка\r\r");
        fmt(n, Fmt::Check);
        put(n, "Купить хлеб");
        // отметить: у остальных абзацев кружка нет — щелчок их не трогает
        for i in 0..20 {
            n.press(notesview::Hit::Check(i), 0.0, 0.0, false, hwnd0);
        }
        put(n, "\rМолоко\r");
        fmt(n, Fmt::Check);
        put(n, "Позвонить маме");
        n.flush();
        for t in [
            "позвонить маме завтра в 9",
            "таблетки каждый день в 23:00",
            "через 20 минут выключить плиту, пока не сгорело",
        ] {
            assert!(n.reminders.add(t));
        }
        n.press(notesview::Hit::Preset(3), 0.0, 0.0, false, hwnd0);
        save(&g, &mut isle, &dir, "notes")?;
        let one = isle.panel.notes.reminders.items.remove(0);
        film(&g, &mut isle, &dir, "rem-del", 6, 2)?;
        isle.panel.notes.reminders.items.insert(0, one);
        // вторая заметка и ошибки ввода
        let n = &mut isle.panel.notes;
        n.press(notesview::Hit::Add, 0.0, 0.0, false, hwnd0);
        n.press(notesview::Hit::Remind, 0.0, 0.0, false, hwnd0);
        n.own.set_text("абв");
        n.timer.reset();
        n.press(notesview::Hit::Start, 0.0, 0.0, false, hwnd0);
        save(&g, &mut isle, &dir, "notes-errors")?;

        isle.panel.select(panel::WEATHER);
        save(&g, &mut isle, &dir, "weather-empty")?;
        weather_tab(&g, &mut isle, &dir)?;
        calendar_tab(&g, &mut isle, &dir)?;

        // таймер в чёлке и звонок
        isle.collapse();
        isle.panel.notes.timer.start_new(std::time::Duration::from_secs(299));
        isle.pill_tick();
        save(&g, &mut isle, &dir, "timer")?;
        isle.panel.notes.timer.pause();
        isle.pill_tick();
        save(&g, &mut isle, &dir, "timer-paused")?;
        isle.panel.notes.timer.reset();
        for (name, sub, again) in [
            ("alarm-timer", "Таймер на 5:00", Some(std::time::Duration::from_secs(300))),
            ("alarm-reminder", "Выключить плиту", None),
        ] {
            isle.toasts
                .alarm(&g, if again.is_some() { "Время вышло" } else { "Напоминание" }, sub, again, "14:05");
            if let Some((w, h)) = isle.toasts.next(&g) {
                isle.show_toast(w, h);
            }
            save(&g, &mut isle, &dir, name)?;
        }
        for (i, at) in [0.06, 0.14, 0.5, 1.3].into_iter().enumerate() {
            isle.toasts.rewind(at);
            save(&g, &mut isle, &dir, &format!("bell-{i}"))?;
        }
        // никто не подошёл: осталось тихой плашкой, уступило уведомлению и вернулось
        if let Some((w, h)) = isle.toasts.miss(&g) {
            isle.show_toast(w, h);
        }
        assert!(isle.toasts.missed() && !isle.toasts.ringing() && !isle.toasts.expired());
        save(&g, &mut isle, &dir, "alarm-missed")?;
        isle.toasts.alarm(&g, "Напоминание", "Позвонить маме и спросить про выходные", None, "14:20");
        isle.toasts.next(&g);
        assert!(isle.toasts.ringing() && isle.toasts.waiting() == 1, "новый звонок не стёр прежнее");
        isle.toasts.drop_alarms();
        isle.toasts.next(&g);
        assert!(isle.toasts.missed(), "после звонка пропущенное вернулось");
        isle.toasts.quiet = true;
        assert!(isle.toasts.next(&g).is_none(), "поверх игры не висит");
        assert!(!isle.toasts.owes());
        isle.toasts.quiet = false;
        assert!(isle.toasts.owes());
        isle.toasts.next(&g);
        isle.toasts.seen();
        assert!(isle.toasts.next(&g).is_none(), "закрыли — не возвращается");
        let _ = DestroyWindow(hwnd);
    }
    // снимок экрана: выделение, лупа, пометки, готовая картинка
    crate::capture::film(desk(1280, 800), |name, s| {
        std::fs::write(dir.join(format!("{name}.png")), shots::encode_png(&s).expect("png")).expect("снимок не записался");
    })
}

/// Плеер под музыку: живой фон, строка по слогам и остальные виды.
fn karaoke(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    use crate::lyrics::{Credit, Line, Word};
    let line = |at: f64, text: &str| {
        let n = text.split(' ').count() as f64;
        let word = |(i, t): (usize, &str)| Word {
            at: at + i as f64 * 3.0 / n,
            end: None,
            text: t.into(),
        };
        Line {
            at,
            text: text.into(),
            end: Some(at + 3.0),
            words: text.split(' ').enumerate().map(word).collect(),
        }
    };
    let mut info = isle.panel.home.info.clone();
    (info.playing, info.pos, info.dur) = (true, 65.8, 214.0);
    isle.panel.home.set(g, info.clone());
    let lines = vec![
        line(60.0, "Первая строка выдуманной песни"),
        line(64.0, "Вторая строка подлиннее и загорается по словам"),
        line(68.0, "Третья ждёт своей очереди"),
        line(72.0, "Припев поют все вместе"),
        line(76.0, "Последняя строка"),
    ];
    let credit = Credit {
        from: "Lastwave Lyrics",
        site: crate::lastwave::SITE,
        writers: "Автор Песни".into(),
        maker: "участник".into(),
        ..Default::default()
    };
    isle.panel.home.pretend(std::sync::Arc::new(lines), credit);
    for i in 0..4 {
        info.pos = 64.6 + i as f64 * 0.7;
        isle.panel.home.set(g, info.clone());
        for _ in 0..90 {
            isle.panel.home.live(1.0 / 30.0, &crate::spectrum::Heard::SILENCE);
        }
        isle.panel.tick();
        save(g, isle, dir, &format!("home-karaoke-{i}"))?;
    }
    // вступление: точки загораются по очереди и вспыхивают перед словами; потом переход между строками
    for (i, pos) in [8.0, 32.0, 55.0, 59.55, 67.1].into_iter().enumerate() {
        info.pos = pos;
        isle.panel.home.set(g, info.clone());
        for _ in 0..90 {
            isle.panel.home.step(1.0 / 30.0);
            isle.panel.home.live(1.0 / 30.0, &crate::spectrum::Heard::SILENCE);
        }
        isle.panel.tick();
        (0..90).for_each(|_| isle.panel.home.step(1.0 / 30.0));
        save(g, isle, dir, &format!("home-dots-{i}"))?;
    }
    for mode in ["mirror", "fill", "compact"] {
        isle.panel.home.set_player(mode);
        save(g, isle, dir, &format!("home-{mode}"))?;
    }
    isle.panel.home.set_player("glow");
    speed(g, isle, dir)
}

/// Сколько миллисекунд уходит на кадр раскрытия панели: целиком и без отдельных частей (`speed.txt`).
fn speed(g: &Gfx, isle: &mut Island, dir: &Path) -> Result<()> {
    use crate::island::SKIP;
    use std::sync::atomic::Ordering::Relaxed;
    let mut out = String::new();
    let old = unsafe { g.ctx.GetTarget()? };
    let make = |w, h, options| {
        let p = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: DPI,
            dpiY: DPI,
            bitmapOptions: options,
            ..Default::default()
        };
        unsafe { g.ctx.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &p) }
    };
    let frame = make(g.width, g.height, D2D1_BITMAP_OPTIONS_TARGET)?;
    let dot = make(1, 1, D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
    let one = D2D_RECT_U {
        left: 0,
        top: 0,
        right: 1,
        bottom: 1,
    };
    unsafe { g.ctx.SetTarget(&frame) };
    g.whole();
    for mode in ["glow", "fill"] {
        isle.panel.home.set_player(mode);
        for (what, bits) in [
            ("разогрев", 0),
            ("как есть", 0),
            ("без тени", 2),
            ("без зимы", 4),
            ("без панели", 8),
            ("без масштаба", 1),
            ("кадр целиком", 16),
            ("без текста песни", 32),
            ("без плеера", 64),
            ("без фона плеера", 128),
        ] {
            SKIP.store(bits, Relaxed);
            isle.collapse();
            for _ in 0..240 {
                isle.step(1.0 / 60.0);
            }
            isle.expand();
            let (mut ms, mut cpu) = (Vec::new(), 0.0);
            while isle.animating() && ms.len() < 400 {
                isle.step(1.0 / 120.0);
                isle.live(1.0 / 120.0);
                let t = std::time::Instant::now();
                isle.draw(g)?;
                cpu += t.elapsed().as_secs_f64() * 1000.0;
                // чтение точки дожидается, пока кадр и правда дорисован
                unsafe {
                    dot.CopyFromBitmap(None, &frame, Some(&one))?;
                    dot.Map(D2D1_MAP_OPTIONS_READ)?;
                    dot.Unmap()?;
                }
                ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            ms.sort_by(f64::total_cmp);
            let mean = ms.iter().sum::<f64>() / ms.len().max(1) as f64;
            let cpu = cpu / ms.len().max(1) as f64;
            let top = ms.last().copied().unwrap_or(0.0);
            out += &format!(
                "{mode:5} {what:16} кадров {:3}, подготовка {cpu:6.2} мс, в среднем {mean:6.2} мс, худший {top:6.2} мс\n",
                ms.len()
            );
        }
    }
    // покой: чёлка с Клоди и часами, перерисовывается только её кусок или всё окно, как раньше
    isle.collapse();
    for _ in 0..240 {
        isle.step(1.0 / 60.0);
    }
    for (what, bits) in [("разогрев", 0), ("чёлка", 0), ("чёлка, всё окно", 16)] {
        SKIP.store(bits, Relaxed);
        g.whole();
        let (mut all, mut cpu) = (0.0, 0.0);
        for _ in 0..120 {
            isle.live(1.0 / 60.0);
            let t = std::time::Instant::now();
            isle.draw(g)?;
            cpu += t.elapsed().as_secs_f64() * 1000.0;
            unsafe {
                dot.CopyFromBitmap(None, &frame, Some(&one))?;
                dot.Map(D2D1_MAP_OPTIONS_READ)?;
                dot.Unmap()?;
            }
            all += t.elapsed().as_secs_f64() * 1000.0;
        }
        out += &format!("покой {what:16} подготовка {:6.2} мс, в среднем {:6.2} мс\n", cpu / 120.0, all / 120.0);
    }
    // размер в настройках сменили только что: чёлка ещё крупнее нового
    isle.zoom = 1.3;
    g.whole();
    shoot(g, isle, dir, "zoom")?;
    isle.zoom = 1.0;
    // следующие снимки — снова с раскрытой панелью
    isle.expand();
    for _ in 0..240 {
        isle.step(1.0 / 60.0);
    }
    SKIP.store(0, Relaxed);
    isle.panel.home.set_player("glow");
    unsafe { g.ctx.SetTarget(&old) };
    std::fs::write(dir.join("speed.txt"), out).expect("замер не записался");
    Ok(())
}
