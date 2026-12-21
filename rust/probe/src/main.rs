//! Отладочная утилита для проверки Isle без участия человека.
//! Снимок экрана — через DXGI Desktop Duplication: видит всё, что показывает монитор, включая окна DirectComposition
//! (их не видит GDI). Действия мышью — через SendInput. Координаты — физические пиксели основного монитора.
//!
//! probe move X Y | click X Y | rclick X Y | key esc|ctrl+alt+space | wait MS | shot X Y W H файл.png | px X Y
//! Команды выполняются по очереди: `probe move 1920 20 wait 400 shot 1500 0 840 120 a.png`

use std::time::Duration;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result};

struct Frame {
    w: usize,
    h: usize,
    hdr: bool,
    data: Vec<u8>, // строки подряд, без выравнивания
}

impl Frame {
    /// Цвет пикселя: 8-битный sRGB и (для HDR) исходные линейные значения scRGB.
    fn rgb(&self, x: usize, y: usize) -> ([u8; 3], Option<[f32; 3]>) {
        if self.hdr {
            let o = (y * self.w + x) * 8;
            let f = |i: usize| half(u16::from_le_bytes([self.data[o + i], self.data[o + i + 1]]));
            let lin = [f(0), f(2), f(4)];
            (lin.map(to_srgb8), Some(lin))
        } else {
            let o = (y * self.w + x) * 4;
            ([self.data[o + 2], self.data[o + 1], self.data[o]], None)
        }
    }
}

fn half(h: u16) -> f32 {
    let s = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as f32;
    s * match e {
        0 => m / 1024.0 * 2f32.powi(-14),
        31 => f32::INFINITY,
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

fn to_srgb8(v: f32) -> u8 {
    // в HDR-режиме белый SDR обычно ≈ 2,5 (200 нит); для снимка этого достаточно
    let v = (v / 2.5).clamp(0.0, 1.0);
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

fn grab() -> Result<Frame> {
    unsafe {
        let mut dev: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
        let dxgi: IDXGIDevice = dev.cast()?;
        let output: IDXGIOutput5 = dxgi.GetAdapter()?.EnumOutputs(0)?.cast()?;
        let dup = output.DuplicateOutput1(&dev, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM])?;
        let desc = dup.GetDesc();
        let hdr = desc.ModeDesc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        // первый кадр бывает пустым — ждём кадр с содержимым
        let mut res: Option<IDXGIResource> = None;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        for _ in 0..20 {
            dup.AcquireNextFrame(500, &mut info, &mut res)?;
            if info.LastPresentTime != 0 {
                break;
            }
            res = None;
            dup.ReleaseFrame()?;
        }
        let tex: ID3D11Texture2D = res.unwrap().cast()?;
        let mut td = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut td);
        td.Usage = D3D11_USAGE_STAGING;
        td.BindFlags = 0;
        td.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        td.MiscFlags = 0;
        let mut staging: Option<ID3D11Texture2D> = None;
        dev.CreateTexture2D(&td, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        ctx.CopyResource(&staging, &tex);
        dup.ReleaseFrame()?;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let bpp = if hdr { 8 } else { 4 };
        let (w, h) = (td.Width as usize, td.Height as usize);
        let mut data = vec![0u8; w * h * bpp];
        for y in 0..h {
            let src = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), w * bpp);
            data[y * w * bpp..(y + 1) * w * bpp].copy_from_slice(src);
        }
        ctx.Unmap(&staging, 0);
        Ok(Frame { w, h, hdr, data })
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

/// Нажать сочетание: все клавиши вниз по порядку, потом вверх в обратном порядке.
fn keys(vks: &[VIRTUAL_KEY]) {
    let mk = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    };
    let mut seq: Vec<INPUT> = vks.iter().map(|&k| mk(k, false)).collect();
    seq.extend(vks.iter().rev().map(|&k| mk(k, true)));
    unsafe {
        SendInput(&seq, size_of::<INPUT>() as i32);
    }
}

fn vk(name: &str) -> VIRTUAL_KEY {
    match name {
        "esc" => VK_ESCAPE,
        "ctrl" => VK_CONTROL,
        "alt" => VK_MENU,
        "shift" => VK_SHIFT,
        "space" => VK_SPACE,
        "enter" => VK_RETURN,
        k if k.len() == 1 => VIRTUAL_KEY(k.to_ascii_uppercase().as_bytes()[0] as u16),
        k => panic!("неизвестная клавиша {k}"),
    }
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize| -> i32 { args[i].parse().expect("ожидалось число") };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "move" => {
                unsafe { SetCursorPos(num(i + 1), num(i + 2))? };
                i += 3;
            }
            "click" | "rclick" => {
                unsafe { SetCursorPos(num(i + 1), num(i + 2))? };
                std::thread::sleep(Duration::from_millis(60));
                if args[i] == "click" {
                    mouse(MOUSEEVENTF_LEFTDOWN);
                    mouse(MOUSEEVENTF_LEFTUP);
                } else {
                    mouse(MOUSEEVENTF_RIGHTDOWN);
                    mouse(MOUSEEVENTF_RIGHTUP);
                }
                i += 3;
            }
            "key" => {
                let vks: Vec<VIRTUAL_KEY> = args[i + 1].split('+').map(vk).collect();
                keys(&vks);
                i += 2;
            }
            "wait" => {
                std::thread::sleep(Duration::from_millis(num(i + 1) as u64));
                i += 2;
            }
            "px" => {
                let f = grab()?;
                let (c, lin) = f.rgb(num(i + 1) as usize, num(i + 2) as usize);
                println!(
                    "px {} {}: rgb {:?} {}",
                    args[i + 1],
                    args[i + 2],
                    c,
                    lin.map(|l| format!("scRGB {l:?}")).unwrap_or_default()
                );
                i += 3;
            }
            "shot" => {
                let f = grab()?;
                let (x0, y0, w, h) = (num(i + 1) as usize, num(i + 2) as usize, num(i + 3) as usize, num(i + 4) as usize);
                let (w, h) = (w.min(f.w - x0), h.min(f.h - y0));
                let mut out = Vec::with_capacity(w * h * 3);
                for y in y0..y0 + h {
                    for x in x0..x0 + w {
                        out.extend_from_slice(&f.rgb(x, y).0);
                    }
                }
                let file = std::fs::File::create(&args[i + 5]).expect("не создать файл");
                let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
                enc.set_color(png::ColorType::Rgb);
                enc.write_header().unwrap().write_image_data(&out).unwrap();
                println!("снимок {} ({}×{}, {})", args[i + 5], w, h, if f.hdr { "HDR" } else { "SDR" });
                i += 6;
            }
            c => panic!("неизвестная команда {c}"),
        }
    }
    Ok(())
}
