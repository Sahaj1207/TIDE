//! Drawing tools the Dock, the menus and the Menu Bar share: one
//! compositor, one Direct2D device, surfaces, and soft shadows.

use windows::core::{ComInterface, Result, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Foundation::{Size, TimeSpan};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop};

#[derive(Clone)]
pub struct Kit {
    pub compositor: Compositor,
    pub graphics: CompositionGraphicsDevice,
    pub dwrite: IDWriteFactory,
    pub device: ID3D11Device,
}

impl Kit {
    pub fn new(device: &ID3D11Device) -> Result<Kit> {
        let compositor = Compositor::new()?;
        let d2d = unsafe {
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            factory.CreateDevice(&dxgi)?
        };
        let graphics = unsafe { compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&d2d)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        Ok(Kit { compositor, graphics, dwrite, device: device.clone() })
    }

    pub fn target(&self, hwnd: HWND) -> Result<DesktopWindowTarget> {
        unsafe { self.compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true) }
    }

    /// A transparent picture `w` x `h` px to draw on with `paint`.
    pub fn surface(&self, w: f32, h: f32) -> Result<CompositionDrawingSurface> {
        self.graphics.CreateDrawingSurface(Size { Width: w.ceil().max(1.0), Height: h.ceil().max(1.0) }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)
    }

    /// A brush that shows `s` at its own size from the top left.
    pub fn picture(&self, s: &CompositionDrawingSurface) -> Result<CompositionSurfaceBrush> {
        let b = self.compositor.CreateSurfaceBrushWithSurface(s)?;
        b.SetStretch(CompositionStretch::None)?;
        b.SetHorizontalAlignmentRatio(0.0)?;
        b.SetVerticalAlignmentRatio(0.0)?;
        Ok(b)
    }

    /// A rounded rect in black that stretches to any size, its corners
    /// (radius `r` px) kept: a shadow's shape.
    pub fn rounded_mask(&self, r: f32) -> Result<CompositionNineGridBrush> {
        let side = 2.0 * r.ceil() + 2.0;
        let mask = self.surface(side, side)?;
        paint(&mask, |dc| unsafe {
            let black = dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 1.0), None)?;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.0, top: 0.0, right: side, bottom: side }, radiusX: r, radiusY: r }, &black);
            Ok(())
        })?;
        let source = self.compositor.CreateSurfaceBrushWithSurface(&mask)?;
        let grid = self.compositor.CreateNineGridBrush()?;
        grid.SetSource(&source)?;
        grid.SetInsets(r.ceil() + 1.0)?;
        Ok(grid)
    }

    pub fn format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(windows::core::w!("Segoe UI Variable Text"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, PCWSTR(EMPTY.as_ptr()))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            // Too long: an ellipsis at the end.
            if let Ok(dots) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                let _ = f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots);
            }
            Ok(f)
        }
    }

    /// Text laid out in a box `w` x `h`, and its width.
    pub fn text(&self, s: &str, f: &IDWriteTextFormat, w: f32, h: f32) -> Result<(IDWriteTextLayout, f32)> {
        let units: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let l = self.dwrite.CreateTextLayout(&units, f, w, h)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            Ok((l, m.widthIncludingTrailingWhitespace))
        }
    }
}

const EMPTY: [u16; 1] = [0];

pub fn timespan(ms: f32) -> TimeSpan {
    TimeSpan { Duration: (ms * 10_000.0) as i64 }
}

pub fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Draw on a composition surface with Direct2D, in px from its top left.
pub fn paint(surface: &CompositionDrawingSurface, f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<()> {
    unsafe {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let r = f(&dc);
        let end = interop.EndDraw();
        r.and(end)
    }
}

/// Core Animation's ease-in-out, cubic-bezier(.42, 0, .58, 1): progress at
/// time `t` (both 0 to 1).
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let bez = |a: f32, b: f32, u: f32| 3.0 * (1.0 - u) * (1.0 - u) * u * a + 3.0 * (1.0 - u) * u * u * b + u * u * u;
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if bez(0.42, 0.58, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(0.0, 1.0, (lo + hi) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::ease_in_out;

    #[test]
    fn eases_in_and_out() {
        assert!(ease_in_out(0.0).abs() < 1e-3 && (ease_in_out(1.0) - 1.0).abs() < 1e-3);
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-3);
        assert!(ease_in_out(0.2) < 0.1 && ease_in_out(0.8) > 0.9);
        assert!((ease_in_out(0.3) + ease_in_out(0.7) - 1.0).abs() < 1e-3);
    }
}
