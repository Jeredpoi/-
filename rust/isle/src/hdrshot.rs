//! Снимок монитора в режиме HDR. Обычное копирование экрана (GDI) отдаёт там картинку светлее, чем видит глаз, поэтому кадр
//! берём у Windows в scRGB и сами переводим в обычные цвета по яркости белого этого монитора.

use crate::capture::R;
use crate::shots::Shot;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

/// Половинная точность → f32.
fn wide(h: u16) -> f32 {
    let (e, m) = ((h >> 10 & 0x1f) as i32, (h & 0x3ff) as f32);
    let v = match e {
        0 => m / 1024.0 * 2f32.powi(-14),
        31 => 65504.0,
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    };
    if h & 0x8000 != 0 { -v } else { v }
}

/// Таблица: компонента кадра → байт sRGB при яркости белого `white`.
fn table(white: f32) -> Vec<u8> {
    (0..=u16::MAX)
        .map(|h| {
            let c = (wide(h) / white).clamp(0.0, 1.0);
            let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            (s * 255.0).round() as u8
        })
        .collect()
}

/// Перерисовать в снимке части, которые пришлись на мониторы с HDR. (x, y) — угол снимка на экране.
pub fn repaint(shot: &mut Shot, x: i32, y: i32) {
    let run = || -> Result<Vec<(IDXGIAdapter1, IDXGIOutput6)>> {
        unsafe {
            let f: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut out = Vec::new();
            let mut a = 0;
            while let Ok(ad) = f.EnumAdapters1(a) {
                a += 1;
                let mut o = 0;
                while let Ok(m) = ad.EnumOutputs(o) {
                    o += 1;
                    if let Ok(m) = m.cast::<IDXGIOutput6>()
                        && m.GetDesc1()?.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                    {
                        out.push((ad.clone(), m));
                    }
                }
            }
            Ok(out)
        }
    };
    for (ad, m) in run().unwrap_or_default() {
        match monitor(shot, (x, y), &ad, &m) {
            Ok(true) => crate::journal::debug("capture", "монитор HDR снят в scRGB"),
            Ok(false) => {}
            Err(e) => crate::journal::warn("capture", &format!("монитор HDR снят обычным способом ({})", e.code())),
        }
    }
}

fn monitor(shot: &mut Shot, (x, y): (i32, i32), ad: &IDXGIAdapter1, m: &IDXGIOutput6) -> Result<bool> {
    unsafe {
        let d = m.GetDesc1()?;
        let c = d.DesktopCoordinates;
        let at = R {
            l: c.left - x,
            t: c.top - y,
            r: c.right - x,
            b: c.bottom - y,
        };
        let full = R {
            l: 0,
            t: 0,
            r: shot.w as i32,
            b: shot.h as i32,
        };
        // повёрнутый монитор приходит лежащим на боку — его оставляем как есть
        let Some(part) = at.clip(&full).filter(|_| d.Rotation == DXGI_MODE_ROTATION_IDENTITY) else {
            return Ok(false);
        };
        let (mut dev, mut ctx) = (None, None);
        D3D11CreateDevice(
            ad,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (Some(dev), Some(ctx)): (Option<ID3D11Device>, Option<ID3D11DeviceContext>) = (dev, ctx) else {
            return Ok(false);
        };
        let dup = m.DuplicateOutput1(&dev, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])?;
        let lut = table(crate::hdr::sdr_white(d.Monitor));
        // первый кадр бывает пустым: Windows ещё не собрала экран
        for _ in 0..4 {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match dup.AcquireNextFrame(120, &mut info, &mut res) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                r => r?,
            }
            let done = match res {
                Some(r) => copy(shot, &part, (at.l, at.t), &dev, &ctx, &r.cast()?, &lut),
                None => Ok(false),
            };
            let _ = dup.ReleaseFrame();
            if done? {
                return Ok(true);
            }
        }
        Err(DXGI_ERROR_WAIT_TIMEOUT.into())
    }
}

/// `false` — кадр пустой или не того вида, снимок не тронут.
fn copy(shot: &mut Shot, part: &R, (l, t): (i32, i32), dev: &ID3D11Device, ctx: &ID3D11DeviceContext, tex: &ID3D11Texture2D, lut: &[u8]) -> Result<bool> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT || (desc.Width as i32) < part.r - l || (desc.Height as i32) < part.b - t {
            return Ok(false);
        }
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut own = None;
        dev.CreateTexture2D(&desc, None, Some(&mut own))?;
        let Some(own) = own else { return Ok(false) };
        ctx.CopyResource(&own, tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&own, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let row = |y: i32| {
            let p = (map.pData as *const u8).add((y - t) as usize * map.RowPitch as usize) as *const [u16; 4];
            std::slice::from_raw_parts(p.add((part.l - l) as usize), part.w() as usize)
        };
        let any = (part.t..part.b)
            .step_by(16)
            .any(|y| row(y).iter().any(|p| p[..3].iter().any(|c| lut[*c as usize] > 0)));
        if any {
            for y in part.t..part.b {
                let from = (y as usize * shot.w as usize + part.l as usize) * 4;
                let to = &mut shot.bgra[from..from + part.w() as usize * 4];
                for (q, p) in to.as_chunks_mut::<4>().0.iter_mut().zip(row(y)) {
                    *q = [lut[p[2] as usize], lut[p[1] as usize], lut[p[0] as usize], 255];
                }
            }
        }
        ctx.Unmap(&own, 0);
        Ok(any)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn цвет_туда_и_обратно() {
        for white in [1.0, 2.5, 4.0] {
            let t = table(white);
            for v in [0u8, 1, 20, 128, 200, 255] {
                let h = crate::home::half(crate::hdr::linear(v as f32 / 255.0) * white);
                assert!(t[h as usize].abs_diff(v) <= 1, "{v} при белом {white}: {}", t[h as usize]);
            }
            // ярче белого и отрицательное — к краям
            assert_eq!((t[crate::home::half(white * 3.0) as usize], t[0xBC00]), (255, 0));
        }
    }
}
