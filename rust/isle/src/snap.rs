//! Снимки вкладок без человека и без показа окна: остров рисуется во внеэкранный кадр и сохраняется в PNG.
//! Запуск: `ISLE_SNAPS=папка cargo test --release snapshots -- --ignored` (в CI — артефакт «Isle-snaps»).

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

const DPI: f32 = 120.0; // 125 %, как у пользователя

fn half(v: u16) -> f32 {
    let (s, e, m) = (v >> 15, (v >> 10 & 31) as i32, (v & 1023) as f32);
    let x = if e == 0 {
        m / 1024.0 * 2f32.powi(-14)
    } else {
        (1.0 + m / 1024.0) * 2f32.powi(e - 15)
    };
    if s == 1 { -x } else { x }
}

fn srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Нарисовать остров и сохранить кадр поверх серо-синего «рабочего стола».
fn save(g: &Gfx, isle: &mut Island, dir: &Path, name: &str) -> Result<()> {
    for _ in 0..240 {
        isle.step(1.0 / 60.0);
    }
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
        g.ctx.SetTarget(&frame);
        let drawn = isle.draw(g);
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
            for p in row.as_chunks::<4>().0 {
                let a = half(p[3]);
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

#[test]
#[ignore = "нужен рабочий стол Windows; запускается отдельно"]
fn snapshots() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("ISLE_SNAPS").unwrap_or("snaps".into()));
    std::fs::create_dir_all(&dir).expect("папка снимков");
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
        isle.clock = "12:34".into();

        isle.drop_hint = true;
        save(&g, &mut isle, &dir, "drop")?;
        isle.drop_hint = false;

        let status = crate::toast::Status {
            title: "Скопировано".into(),
            sub: String::new(),
            icon: textview::COPY,
            accent: theme::ACCENT,
            action: crate::toast::Action::None,
            ms: 1000,
            important: true,
        };
        isle.toasts.status(&g, status);
        if let Some((w, h)) = isle.toasts.next(&g) {
            isle.show_toast(w, h);
        }
        save(&g, &mut isle, &dir, "toast")?;

        isle.expand();
        isle.panel.select(panel::SHELF);
        save(&g, &mut isle, &dir, "shelf-empty")?;
        isle.panel.shelf.add(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect());
        std::thread::sleep(std::time::Duration::from_secs(3)); // системные значки грузятся в фоне
        isle.panel.shelf.tick();
        isle.panel.set_hover(Some(panel::Target::Shelf(crate::shelf::Hit::Tile(2))));
        save(&g, &mut isle, &dir, "shelf")?;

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

        // заметка: оформление, списки, галочки, поиск выключен; таймер идёт, напоминания есть
        isle.panel.select(panel::NOTES);
        isle.panel.set_hover(None);
        save(&g, &mut isle, &dir, "notes-empty")?;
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
        put(n, "Купить хлеб\r");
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

        // таймер в чёлке и звонок
        isle.collapse();
        isle.panel.notes.timer.start_new(std::time::Duration::from_secs(299));
        isle.timer_tick();
        save(&g, &mut isle, &dir, "timer")?;
        isle.panel.notes.timer.pause();
        isle.timer_tick();
        save(&g, &mut isle, &dir, "timer-paused")?;
        isle.panel.notes.timer.reset();
        for (name, sub, again) in [
            ("alarm-timer", "Таймер на 5:00", Some(std::time::Duration::from_secs(300))),
            ("alarm-reminder", "Выключить плиту", None),
        ] {
            isle.toasts.alarm(&g, if again.is_some() { "Время вышло" } else { "Напоминание" }, sub, again);
            if let Some((w, h)) = isle.toasts.next(&g) {
                isle.show_toast(w, h);
            }
            save(&g, &mut isle, &dir, name)?;
        }
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}
