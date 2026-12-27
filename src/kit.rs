//! Drawing tools the Dock, the menus and the Menu Bar share: one
//! compositor, one Direct2D device, surfaces, and soft shadows.

use windows::core::{ComInterface, Result, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Foundation::{Size, TimeSpan};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop};

#[derive(Clone)]
pub struct Kit {
    pub compositor: Compositor,
    pub graphics: CompositionGraphicsDevice,
    pub dwrite: IDWriteFactory,
    pub device: ID3D11Device,
}

/// The shape of a soft shadow under a rounded rect.
///
/// The whole shape, drawn small: it's blurred anyway. (A stretched corner
/// piece is blurred before it's stretched, and the wider the blur, the
/// narrower the shadow came out: a smudge in the middle.)
pub struct ShadowShape {
    /// px it was drawn for: width, height, corner radius.
    drawn: (f32, f32, f32),
}

impl ShadowShape {
    pub fn new() -> ShadowShape {
        ShadowShape { drawn: (0.0, 0.0, 0.0) }
    }

    /// Drawn for `drawn`, does it still do for `now`? It stretches along,
    /// and under the blur a corner may be a little off its round.
    fn does(drawn: (f32, f32, f32), now: (f32, f32, f32)) -> bool {
        let near = |a: f32, b: f32| a > 0.0 && (b / a - 1.0).abs() < 0.12;
        near(drawn.0, now.0) && near(drawn.1, now.1) && (drawn.2 - now.2).abs() < 1.0
    }

    /// `shadow` falls from a rounded rect `w` x `h` px.
    pub fn fit(&mut self, c: &Compositor, g: &CompositionGraphicsDevice, shadow: &DropShadow, w: f32, h: f32, r: f32) -> Result<()> {
        if w < 1.0 || h < 1.0 || ShadowShape::does(self.drawn, (w, h, r)) {
            return Ok(());
        }
        const K: f32 = 0.25;
        let (sw, sh) = ((w * K).ceil(), (h * K).ceil());
        let shape = g.CreateDrawingSurface(Size { Width: sw, Height: sh }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        paint(&shape, |dc| unsafe {
            let black = dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 1.0), None)?;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.0, top: 0.0, right: sw, bottom: sh }, radiusX: r * sw / w, radiusY: r * sh / h }, &black);
            Ok(())
        })?;
        let mask = c.CreateSurfaceBrushWithSurface(&shape)?;
        mask.SetStretch(CompositionStretch::Fill)?;
        shadow.SetMask(&mask)?;
        self.drawn = (w, h, r);
        Ok(())
    }
}

thread_local! {
    static D2D: std::cell::RefCell<Option<(ID3D11Device, ID2D1Device)>> = const { std::cell::RefCell::new(None) };
}

/// The one Direct2D device everything TIDE draws with: each has caches of
/// its own, of letters, shapes and pictures.
pub fn d2d(device: &ID3D11Device) -> Result<ID2D1Device> {
    if let Some(d) = D2D.with(|d| d.borrow().as_ref().filter(|d| d.0 == *device).map(|d| d.1.clone())) {
        return Ok(d);
    }
    let made = unsafe {
        let dxgi: IDXGIDevice = device.cast()?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        factory.CreateDevice(&dxgi)?
    };
    D2D.with(|d| *d.borrow_mut() = Some((device.clone(), made.clone())));
    Ok(made)
}

/// Give back what's kept only to draw the next picture sooner.
pub fn tidy() {
    use windows::Win32::Graphics::Dxgi::IDXGIDevice3;
    use windows::Win32::System::Memory::{GetProcessHeap, HeapCompact, HEAP_FLAGS};
    D2D.with(|d| {
        if let Some((device, d2d)) = d.borrow().as_ref() {
            unsafe {
                d2d.ClearResources(0);
                if let Ok(x) = device.cast::<IDXGIDevice3>() {
                    x.Trim();
                }
                if let Ok(h) = GetProcessHeap() {
                    HeapCompact(h, HEAP_FLAGS(0));
                }
            }
        }
    });
}

impl Kit {
    pub fn new(device: &ID3D11Device) -> Result<Kit> {
        let compositor = Compositor::new()?;
        let d2d = d2d(device)?;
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

    pub fn format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        self.format_in(windows::core::w!("Segoe UI Variable Text"), size, weight)
    }

    pub fn format_in(&self, family: PCWSTR, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, PCWSTR(EMPTY.as_ptr()))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            // Too long: an ellipsis at the end.
            if let Ok(dots) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                let _ = f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots);
            }
            Ok(f)
        }
    }

    /// What `f` draws on a transparent picture `w` x `h` px: premultiplied
    /// BGRA.
    pub fn pixels(&self, w: u32, h: u32, f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<Vec<u8>> {
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc = factory.CreateDevice(&self.device.cast::<IDXGIDevice>()?)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
            let bitmap = |options| dc.CreateBitmap2(D2D_SIZE_U { width: w, height: h }, None, 0, &D2D1_BITMAP_PROPERTIES1 { pixelFormat: format, dpiX: 96.0, dpiY: 96.0, bitmapOptions: options, ..Default::default() });
            let target = bitmap(D2D1_BITMAP_OPTIONS_TARGET)?;
            dc.SetTarget(&target);
            dc.BeginDraw();
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let drawn = f(&dc);
            dc.EndDraw(None, None)?;
            drawn?;
            let read = bitmap(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
            read.CopyFromBitmap(None, &target, None)?;
            let map = read.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                out.extend_from_slice(std::slice::from_raw_parts(map.bits.add((y * map.pitch) as usize), (w * 4) as usize));
            }
            let _ = read.Unmap();
            Ok(out)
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

/// Draw a background app's icon `side` px across with its middle at
/// (cx, cy), a one-coloured one in `ink`.
pub fn small_icon(dc: &ID2D1DeviceContext, p: &crate::extras::Picture, cx: f32, cy: f32, side: f32, ink: &D2D1_COLOR_F) -> Result<()> {
    let px = p.inked([ink.r, ink.g, ink.b, ink.a]);
    let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    // Its own size if that's it, and sharp; else made to fit.
    let own = (p.size as f32 - side).abs() < 1.0;
    let side = if own { p.size as f32 } else { side };
    let (l, t) = ((cx - side / 2.0).round(), (cy - side / 2.0).round());
    unsafe {
        let b = dc.CreateBitmap2(D2D_SIZE_U { width: p.size, height: p.size }, Some(px.as_ptr() as *const _), p.size * 4, &what)?;
        let how = if own { D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR } else { D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC };
        dc.DrawBitmap2(&b, Some(&D2D_RECT_F { left: l, top: t, right: l + side, bottom: t + side }), 1.0, how, None, None);
    }
    Ok(())
}

/// Draw only what's inside `part` (px) again; the rest stays. `f` draws as
/// if it drew everything.
pub fn paint_part(surface: &CompositionDrawingSurface, part: RECT, f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<()> {
    unsafe {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = interop.BeginDraw(Some(&part), &mut offset)?;
        dc.SetTransform(&Matrix3x2::translation((offset.x - part.left) as f32, (offset.y - part.top) as f32));
        dc.PushAxisAlignedClip(&D2D_RECT_F { left: part.left as f32, top: part.top as f32, right: part.right as f32, bottom: part.bottom as f32 }, D2D1_ANTIALIAS_MODE_ALIASED);
        dc.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let r = f(&dc);
        dc.PopAxisAlignedClip();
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

/// TIDE Settings' own icon, filling `size` px: a gear on a grey tile, as on
/// a Mac.
pub fn settings_icon(dc: &ID2D1DeviceContext, size: f32) -> Result<()> {
    tile(dc, 0.0, 0.0, size, rgba(0.64, 0.65, 0.68, 1.0), rgba(0.36, 0.37, 0.40, 1.0))?;
    unsafe {
        let ink = dc.CreateSolidColorBrush(&rgba(0.97, 0.97, 0.98, 1.0), None)?;
        gear(dc, &ink, size / 2.0, size / 2.0, size * 0.34);
    }
    Ok(())
}

/// TIDE's own icon: a full moon over a rising sea.
pub fn tide_icon(dc: &ID2D1DeviceContext, x: f32, y: f32, size: f32) -> Result<()> {
    unsafe {
        tile(dc, x, y, size, rgba(0.055, 0.110, 0.360, 1.0), rgba(0.170, 0.440, 0.930, 1.0))?;
        let at = |u: f32, v: f32| D2D_POINT_2F { x: x + u * size, y: y + v * size };
        let factory: ID2D1Factory = dc.GetFactory()?;
        let r = size * 0.225;
        let whole = factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size }, radiusX: r, radiusY: r })?;
        let inside = D2D1_LAYER_PARAMETERS1 {
            contentBounds: D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size },
            geometricMask: std::mem::ManuallyDrop::new(Some(whole.cast()?)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        dc.PushLayer2(&inside, None);
        let drawn = (|| -> Result<()> {
            // The moon, with its glow.
            let moon = at(0.5, 0.405);
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: rgba(0.80, 0.92, 1.0, 0.75) },
                D2D1_GRADIENT_STOP { position: 0.55, color: rgba(0.60, 0.82, 1.0, 0.22) },
                D2D1_GRADIENT_STOP { position: 1.0, color: rgba(0.60, 0.82, 1.0, 0.0) },
            ];
            let stops = dc.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let glow = dc.CreateRadialGradientBrush(&D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: moon, gradientOriginOffset: D2D_POINT_2F::default(), radiusX: size * 0.44, radiusY: size * 0.44 }, None, &stops)?;
            dc.FillEllipse(&D2D1_ELLIPSE { point: moon, radiusX: size * 0.44, radiusY: size * 0.44 }, &glow);
            let white = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;
            dc.FillEllipse(&D2D1_ELLIPSE { point: moon, radiusX: size * 0.215, radiusY: size * 0.215 }, &white);
            // Three waves, the nearest the brightest.
            for (level, high, from, colour) in [(0.520f32, 0.055f32, -0.10f32, rgba(0.33, 0.66, 1.0, 0.62)), (0.645, 0.060, -0.38, rgba(0.30, 0.74, 1.0, 0.85)), (0.780, 0.062, -0.02, rgba(0.62, 0.92, 1.0, 1.0))] {
                let path = factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(at(from, level), D2D1_FIGURE_BEGIN_FILLED);
                let mut u = from;
                let half = 0.31;
                let mut up = true;
                while u < 1.1 {
                    let d = if up { -high } else { high };
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: at(u + half * 0.36, level + d), point2: at(u + half * 0.64, level + d), point3: at(u + half, level) });
                    u += half;
                    up = !up;
                }
                sink.AddLine(at(u, 1.1));
                sink.AddLine(at(from, 1.1));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                dc.FillGeometry(&path, &dc.CreateSolidColorBrush(&colour, None)?, None);
            }
            Ok(())
        })();
        dc.PopLayer();
        drop(std::mem::ManuallyDrop::into_inner(inside.geometricMask));
        drawn
    }
}

/// An icon's tile, `size` px at (x, y), from `top` to `bottom` colour.
pub fn tile(dc: &ID2D1DeviceContext, x: f32, y: f32, size: f32, top: D2D1_COLOR_F, bottom: D2D1_COLOR_F) -> Result<()> {
    unsafe {
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: top }, D2D1_GRADIENT_STOP { position: 1.0, color: bottom }];
        let stops = dc.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x, y }, endPoint: D2D_POINT_2F { x, y: y + size } };
        let fill = dc.CreateLinearGradientBrush(&line, None, &stops)?;
        let r = size * 0.225;
        dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size }, radiusX: r, radiusY: r }, &fill);
        Ok(())
    }
}

/// A gear of radius `r` around (x, y): teeth, a ring and three spokes.
pub fn gear(dc: &ID2D1DeviceContext, ink: &ID2D1SolidColorBrush, x: f32, y: f32, r: f32) {
    unsafe {
        let mut was = Matrix3x2::default();
        dc.GetTransform(&mut was);
        const TEETH: usize = 10;
        for i in 0..TEETH {
            dc.SetTransform(&(turned(i as f32 / TEETH as f32, x, y) * was));
            let tooth = D2D_RECT_F { left: x - r * 0.135, top: y - r, right: x + r * 0.135, bottom: y - r * 0.66 };
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: tooth, radiusX: r * 0.06, radiusY: r * 0.06 }, ink);
        }
        for i in 0..3 {
            dc.SetTransform(&(turned(i as f32 / 3.0, x, y) * was));
            dc.FillRectangle(&D2D_RECT_F { left: x - r * 0.085, top: y - r * 0.66, right: x + r * 0.085, bottom: y }, ink);
        }
        dc.SetTransform(&was);
        dc.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r * 0.69, radiusY: r * 0.69 }, ink, r * 0.2, None);
        dc.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r * 0.17, radiusY: r * 0.17 }, ink);
    }
}

/// A shape with straight sides, px.
pub fn polygon(dc: &ID2D1DeviceContext, points: &[D2D_POINT_2F], ink: &ID2D1SolidColorBrush) -> Result<()> {
    let Some((first, rest)) = points.split_first() else { return Ok(()) };
    unsafe {
        let shape = dc.GetFactory()?.CreatePathGeometry()?;
        let pen = shape.Open()?;
        pen.BeginFigure(*first, D2D1_FIGURE_BEGIN_FILLED);
        pen.AddLines(rest);
        pen.EndFigure(D2D1_FIGURE_END_CLOSED);
        pen.Close()?;
        dc.FillGeometry(&shape, ink, None);
    }
    Ok(())
}

/// Turned by part `t` of a whole turn around (x, y).
fn turned(t: f32, x: f32, y: f32) -> Matrix3x2 {
    let (sin, cos) = (t * std::f32::consts::TAU).sin_cos();
    Matrix3x2 { M11: cos, M12: sin, M21: -sin, M22: cos, M31: x - x * cos + y * sin, M32: y - x * sin - y * cos }
}

/// Draw to target/pictures/`name`.bmp: for looking at what `paint` would
/// put on the screen without a screen.
#[cfg(test)]
pub fn save_picture(kit: &Kit, w: u32, h: u32, name: &str, f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<()> {
    let pixels = kit.pixels(w, h, f)?;
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    for v in [54 + pixels.len() as u32, 0, 54, 40, w, (-(h as i32)) as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[1, 0, 32, 0]);
    for v in [0, pixels.len() as u32, 3780, 3780, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&pixels);
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/pictures");
    let _ = std::fs::create_dir_all(&folder);
    std::fs::write(folder.join(format!("{name}.bmp")), out).map_err(|_| windows::core::Error::from_win32())
}

#[cfg(test)]
mod tests {
    use super::{ease_in_out, save_picture, tide_icon, Kit, ShadowShape};

    #[test]
    fn a_shadow_is_drawn_again_only_when_its_shape_changed() {
        let does = ShadowShape::does;
        assert!(!does((0.0, 0.0, 0.0), (700.0, 60.0, 30.0)), "nothing drawn yet");
        assert!(does((700.0, 60.0, 30.0), (720.0, 60.0, 30.0)), "a little wider");
        assert!(!does((700.0, 60.0, 14.0), (700.0, 400.0, 14.0)), "much taller");
        assert!(!does((700.0, 60.0, 30.0), (700.0, 60.0, 14.0)), "other corners");
    }

    #[test]
    fn eases_in_and_out() {
        assert!(ease_in_out(0.0).abs() < 1e-3 && (ease_in_out(1.0) - 1.0).abs() < 1e-3);
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-3);
        assert!(ease_in_out(0.2) < 0.1 && ease_in_out(0.8) > 0.9);
        assert!((ease_in_out(0.3) + ease_in_out(0.7) - 1.0).abs() < 1e-3);
    }

    /// `cargo test pictures_of_the_icon -- --ignored`: TIDE's icon at every
    /// size, for assets/tide.ico (setup/icon.py).
    #[test]
    #[ignore]
    fn pictures_of_the_icon() {
        use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT};
        let _queue = unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA }).unwrap() };
        let kit = Kit::new(&crate::lens::create_device().unwrap()).unwrap();
        for n in [16u32, 20, 24, 32, 40, 48, 64, 128, 256, 512, 1024] {
            // A little room around it, as Windows' own icons have.
            let edge = if n < 32 { 0.0 } else { (n as f32 / 32.0).round() };
            save_picture(&kit, n, n, &format!("icon-{n}"), |dc| tide_icon(dc, edge, edge, n as f32 - 2.0 * edge)).unwrap();
        }
        std::process::exit(0);
    }
}
