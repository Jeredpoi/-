//! Графика: Direct3D 11 → цепочка кадров для композиции → DirectComposition на окне,
//! рисование через Direct2D, текст через DirectWrite. Окно без собственного битмапа
//! (WS_EX_NOREDIRECTIONBITMAP): прозрачность и плавность даёт сама композиция Windows.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result, w};
use windows_numerics::Vector2;

pub struct Gfx {
    pub factory: ID2D1Factory1,
    pub ctx: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
    swap: IDXGISwapChain1,
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    pub width: u32,
    pub height: u32,
    /// множитель белого SDR (см. hdr.rs): цвета задаём в sRGB, в кадр пишем линейный scRGB
    pub white: f32,
    /// яркость того, на чём рисуем (sRGB, 0…1): под неё пересчитывается прозрачность, см. `alpha_on`
    pub ground: std::cell::Cell<f32>,
    /// где что-то нарисовано в последних кадрах (точки экрана): за этими границами кадр прозрачный
    spots: std::cell::Cell<[Spot; 3]>,
    /// рисовали не весь кадр — столько и показать
    part: std::cell::Cell<Option<Spot>>,
}

/// Кусок кадра в точках экрана: слева, сверху, справа, снизу.
type Spot = [i32; 4];

thread_local! {
    /// видеоустройство одно на все окна потока: у каждого своего уходили бы лишние десятки мегабайт
    static CARD: std::cell::RefCell<Option<ID3D11Device>> = const { std::cell::RefCell::new(None) };
}

fn card() -> Result<ID3D11Device> {
    CARD.with(|c| {
        let mut c = c.borrow_mut();
        // устройство могло пропасть (обновили драйвер) — тогда нужно новое
        if let Some(d) = c.as_ref().filter(|d| unsafe { d.GetDeviceRemovedReason() }.is_ok()) {
            return Ok(d.clone());
        }
        let d = new_card()?;
        *c = Some(d.clone());
        Ok(d)
    })
}

/// Отдать память, которая сейчас не нужна: закрыли окно, сделали снимок.
pub fn trim() {
    CARD.with(|c| {
        if let Some(d) = c.borrow().as_ref().and_then(|d| d.cast::<IDXGIDevice3>().ok()) {
            unsafe { d.Trim() };
        }
    });
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn new_card() -> Result<ID3D11Device> {
    unsafe {
        let mut d3d: Option<ID3D11Device> = None;
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        // видеокарта; если её нет (удалённый стол, сбой драйвера) — программный WARP
        if D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )
        .is_err()
        {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                Default::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
        }
        d3d.ok_or_else(windows::core::Error::from_thread)
    }
}

impl Gfx {
    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        unsafe {
            let d3d = card()?;
            let dxgi: IDXGIDevice1 = d3d.cast()?;
            dxgi.SetMaximumFrameLatency(1)?; // кадр не копится в очереди — отклик на клик без задержки

            let adapter = dxgi.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: FORMAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = at(dxgi_factory.CreateSwapChainForComposition(&dxgi, &desc, None), "цепочка кадров")?;
            // линейный scRGB: композиция Windows не пересчитывает кадр, и чёрный остаётся настоящим чёрным даже в HDR
            // (8-битный кадр с прозрачностью в HDR Windows показывает с приподнятым чёрным — серым на OLED)
            let swap3: IDXGISwapChain3 = swap.cast()?;
            at(swap3.SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709), "цветовое пространство")?;

            let opts = D2D1_FACTORY_OPTIONS::default();
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))?;
            let device = at(factory.CreateDevice(&dxgi), "устройство Direct2D")?;
            let ctx = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); // на прозрачном фоне ClearType даёт цветную кайму

            let dcomp: IDCompositionDevice = at(DCompositionCreateDevice(&dxgi), "DirectComposition")?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            at(visual.SetContent(&swap), "содержимое визуала")?;
            target.SetRoot(&visual)?;
            dcomp.Commit()?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let g = Self {
                factory,
                ctx,
                dwrite,
                swap,
                _dcomp: dcomp,
                _target: target,
                _visual: visual,
                width,
                height,
                white: 1.0,
                ground: std::cell::Cell::new(DARK),
                spots: Default::default(),
                part: Default::default(),
            };
            g.whole();
            g.bind(dpi)?;
            Ok(g)
        }
    }

    fn bind(&self, dpi: f32) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = at(self.swap.GetBuffer(0), "буфер кадра")?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: FORMAT,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = at(self.ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props)), "цель рисования")?;
            self.ctx.SetTarget(&bmp);
            self.ctx.SetDpi(dpi, dpi); // рисуем в DIP, как в WPF: 125 % масштаба учитывает Direct2D
            Ok(())
        }
    }

    /// Новый размер или DPI (окно переехало на другой монитор).
    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> Result<()> {
        unsafe {
            self.ctx.SetTarget(None);
            self.swap.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.width = width;
        self.height = height;
        self.whole();
        self.bind(dpi)
    }

    /// В буферах неизвестно что — следующие кадры рисуются целиком.
    pub fn whole(&self) {
        self.spots.set([[0, 0, self.width as i32, self.height as i32]; 3]);
        self.part.set(None);
    }

    /// Весь рисунок этого кадра помещается в `r` (DIP). Возвращает, какой кусок перерисовать: он же и то, что осталось
    /// от прошлых кадров. Остальное окно прозрачное и не трогается — чёлка обходится в разы дешевле, чем весь кадр.
    pub fn only(&self, r: D2D_RECT_F) -> D2D_RECT_F {
        let (mut dpi, mut dpi_y) = (96.0, 96.0);
        unsafe { self.ctx.GetDpi(&mut dpi, &mut dpi_y) };
        let k = dpi / 96.0;
        let (w, h) = (self.width as i32, self.height as i32);
        let l = ((r.left * k).floor() as i32).clamp(0, w - 1);
        let t = ((r.top * k).floor() as i32).clamp(0, h - 1);
        let now = [
            l,
            t,
            ((r.right * k).ceil() as i32).clamp(l + 1, w),
            ((r.bottom * k).ceil() as i32).clamp(t + 1, h),
        ];
        let old = self.spots.get();
        // кадр ложится в буфер позапрошлого; третий — про запас
        let all = old.iter().fold(now, |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
        self.spots.set([now, old[0], old[1]]);
        self.part.set(Some(all));
        rect(all[0] as f32 / k, all[1] as f32 / k, all[2] as f32 / k, all[3] as f32 / k)
    }

    /// Показать кадр. Ждёт следующего обновления экрана — так кадры идут ровно в такт монитору.
    pub fn present(&self) -> Result<()> {
        let mut part = self.part.take().map(|[left, top, right, bottom]| RECT { left, top, right, bottom });
        let r = match &mut part {
            Some(r) => {
                let p = DXGI_PRESENT_PARAMETERS {
                    DirtyRectsCount: 1,
                    pDirtyRects: r,
                    ..Default::default()
                };
                unsafe { self.swap.Present1(1, DXGI_PRESENT(0), &p) }
            }
            None => unsafe { self.swap.Present(1, DXGI_PRESENT(0)) },
        };
        // экран погашен или закрыт — кадр мог не сменить буфер
        if r.0 != 0 {
            self.whole();
        }
        r.ok()
    }

    pub fn text_format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        unsafe {
            self.dwrite.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("ru-ru"),
            )
        }
    }
}

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

impl Gfx {
    /// Цвет в привычном sRGB (как в дизайне) → линейный scRGB с учётом яркости SDR.
    pub fn srgb(&self, r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
        let k = self.white;
        D2D1_COLOR_F {
            r: crate::hdr::linear(r) * k,
            g: crate::hdr::linear(g) * k,
            b: crate::hdr::linear(b) * k,
            a: alpha_on(self.ground.get(), 0.2126 * r + 0.7152 * g + 0.0722 * b, a),
        }
    }
}

/// Обычный фон острова и карточек.
pub const DARK: f32 = 0.06;

/// Кадр смешивается в линейном свете, а цвета задуманы для обычного смешивания в sRGB (как в WPF): белый с прозрачностью 7 %
/// на чёрном выходил заметно ярче задуманного. Подбираем прозрачность, при которой на фоне яркости `bg` получится то же самое.
fn alpha_on(bg: f32, c: f32, a: f32) -> f32 {
    if a <= 0.0 || a >= 1.0 || (c - bg).abs() < 0.01 {
        return a;
    }
    let lin = crate::hdr::linear;
    ((lin(bg + (c - bg) * a) - lin(bg)) / (lin(c) - lin(bg))).clamp(0.0, 1.0)
}

pub fn clear() -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    }
}

pub fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

/// Ошибка с пояснением, на каком шаге она случилась.
fn at<T>(r: Result<T>, what: &str) -> Result<T> {
    r.map_err(|e| windows::core::Error::new(e.code(), format!("{what}: {}", e.message())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn прозрачность_как_в_srgb() {
        assert_eq!((alpha_on(DARK, 1.0, 0.0), alpha_on(DARK, 1.0, 1.0)), (0.0, 1.0));
        // тонкая белая обводка на тёмной карточке почти не видна
        assert!(alpha_on(DARK, 1.0, 0.07) < 0.02);
        // на светлом фоне поправка слабее, у цвета вровень с фоном её нет
        assert!(alpha_on(0.5, 1.0, 0.5) > alpha_on(DARK, 1.0, 0.5));
        assert_eq!(alpha_on(0.5, 0.5, 0.3), 0.3);
        let steps: Vec<f32> = (0..=50).map(|i| alpha_on(DARK, 0.9, i as f32 / 50.0)).collect();
        assert!(steps.windows(2).all(|w| w[1] > w[0]));
    }
}
