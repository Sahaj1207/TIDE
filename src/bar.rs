//! The search bar, drawn by Windows' compositor.
//!
//! The visual tree, bottom to top, inside one container that the open and
//! close animations scale and fade:
//!   shadow  a soft drop shadow shaped like the capsule
//!   glass   Mac glass (lens.rs) or, until it's ready, Windows' blur
//!   tint    only over Windows' blur, so text stays readable
//!   rim     a hairline edge, only over Windows' blur (Mac glass lights its own)
//!   content the magnifier, the text, the selection (Direct2D + DirectWrite)
//!   caret   its own visual, so it blinks without redrawing anything
//!
//! Sizes are logical px (Apple's points), multiplied by the display scale.

use crate::text::Field;
use windows::core::{w, ComInterface, Result, HSTRING};
use windows::Foundation::Numerics::{Matrix3x2, Vector2, Vector3};
use windows::Foundation::{Size, TimeSpan, TypedEventHandler};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// The bar: macOS 26's Spotlight field is a capsule about this size.
pub const BAR_W: f32 = 680.0;
pub const BAR_H: f32 = 56.0;
/// Room around the bar for its shadow and the open animation.
pub const MARGIN: f32 = 44.0;
const FONT: f32 = 22.0;
/// The magnifier sits on the capsule's end-circle centre (concentric).
const ICON_X: f32 = BAR_H / 2.0;
const TEXT_X: f32 = 52.0;
const TEXT_RIGHT: f32 = 24.0;
const CARET_W: f32 = 2.0;
const PLACEHOLDER: &str = "Search";

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    label: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    placeholder: D2D1_COLOR_F,
    selection: D2D1_COLOR_F,
    accent: Color,
    tint: Color,
    rim: Color,
    shadow: f32,
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

impl Palette {
    /// Apple's label colours for dark and light appearance; the caret and
    /// selection take the Windows accent colour, as macOS takes its own.
    pub fn new(dark: bool, accent: Color) -> Palette {
        let (ar, ag, ab) = (accent.R as f32 / 255.0, accent.G as f32 / 255.0, accent.B as f32 / 255.0);
        if dark {
            Palette {
                dark,
                label: rgba(1.0, 1.0, 1.0, 0.92),
                secondary: rgba(1.0, 1.0, 1.0, 0.55),
                placeholder: rgba(1.0, 1.0, 1.0, 0.34),
                selection: rgba(ar, ag, ab, 0.42),
                accent,
                tint: Color { A: 150, R: 30, G: 30, B: 32 },
                rim: Color { A: 46, R: 255, G: 255, B: 255 },
                shadow: 0.34,
            }
        } else {
            Palette {
                dark,
                label: rgba(0.0, 0.0, 0.0, 0.86),
                secondary: rgba(0.0, 0.0, 0.0, 0.5),
                placeholder: rgba(0.0, 0.0, 0.0, 0.3),
                selection: rgba(ar, ag, ab, 0.3),
                accent,
                tint: Color { A: 160, R: 246, G: 246, B: 248 },
                rim: Color { A: 26, R: 0, G: 0, B: 0 },
                shadow: 0.2,
            }
        }
    }
}

pub struct Bar {
    compositor: Compositor,
    _target: DesktopWindowTarget,
    bar: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow: DropShadow,
    shadow_surface: CompositionDrawingSurface,
    glass: SpriteVisual,
    clip: CompositionRoundedRectangleGeometry,
    fallback: CompositionBrush,
    pub using_lens: bool,
    tint: SpriteVisual,
    tint_brush: CompositionColorBrush,
    rim: ShapeVisual,
    rim_geometry: CompositionRoundedRectangleGeometry,
    rim_shape: CompositionSpriteShape,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    graphics: CompositionGraphicsDevice,
    caret: SpriteVisual,
    caret_brush: CompositionColorBrush,
    dwrite: IDWriteFactory,
    format: IDWriteTextFormat,
    round: ID2D1StrokeStyle,
    scale: f32,
    palette: Palette,
    /// How far the text is scrolled left, px.
    scroll: f32,
    batch: Option<CompositionScopedBatch>,
}

fn timespan(ms: f32) -> TimeSpan {
    TimeSpan { Duration: (ms * 10_000.0) as i64 }
}

impl Bar {
    pub fn new(hwnd: HWND, palette: Palette, device: &ID3D11Device) -> Result<Bar> {
        let compositor = Compositor::new()?;
        let target = unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;

        // Direct2D on the app's one Direct3D device, for the text and the masks.
        let d2d_device = unsafe {
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            factory.CreateDevice(&dxgi)?
        };
        let graphics = unsafe { compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&d2d_device)? };
        let factory: ID2D1Factory = unsafe { d2d_device.GetFactory()? };
        let round = unsafe {
            factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() },
                None,
            )?
        };

        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let format = unsafe {
            let f = dwrite.CreateTextFormat(w!("Segoe UI Variable Display"), None, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, FONT, w!(""))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f
        };

        let bar = compositor.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&bar)?;

        let shadow_visual = compositor.CreateSpriteVisual()?;
        let shadow = compositor.CreateDropShadow()?;
        let shadow_surface = graphics.CreateDrawingSurface(Size { Width: 8.0, Height: 8.0 }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        let mask = compositor.CreateSurfaceBrushWithSurface(&shadow_surface)?;
        mask.SetStretch(CompositionStretch::Fill)?;
        shadow.SetMask(&mask)?;
        shadow.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        shadow_visual.SetShadow(&shadow)?;
        bar.Children()?.InsertAtTop(&shadow_visual)?;

        let clip = compositor.CreateRoundedRectangleGeometry()?;
        let glass = compositor.CreateSpriteVisual()?;
        let fallback: CompositionBrush = compositor.CreateHostBackdropBrush()?.cast()?;
        glass.SetBrush(&fallback)?;
        glass.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
        bar.Children()?.InsertAtTop(&glass)?;

        let tint = compositor.CreateSpriteVisual()?;
        let tint_brush = compositor.CreateColorBrushWithColor(palette.tint)?;
        tint.SetBrush(&tint_brush)?;
        tint.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
        bar.Children()?.InsertAtTop(&tint)?;

        let rim = compositor.CreateShapeVisual()?;
        let rim_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let rim_shape = compositor.CreateSpriteShapeWithGeometry(&rim_geometry)?;
        rim_shape.SetStrokeBrush(&compositor.CreateColorBrushWithColor(palette.rim)?)?;
        rim.Shapes()?.Append(&rim_shape)?;
        bar.Children()?.InsertAtTop(&rim)?;

        let content = compositor.CreateSpriteVisual()?;
        let surface = graphics.CreateDrawingSurface(Size { Width: 8.0, Height: 8.0 }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        let content_brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
        content_brush.SetStretch(CompositionStretch::None)?;
        content_brush.SetHorizontalAlignmentRatio(0.0)?;
        content_brush.SetVerticalAlignmentRatio(0.0)?;
        content.SetBrush(&content_brush)?;
        bar.Children()?.InsertAtTop(&content)?;

        let caret = compositor.CreateSpriteVisual()?;
        let caret_brush = compositor.CreateColorBrushWithColor(palette.accent)?;
        caret.SetBrush(&caret_brush)?;
        bar.Children()?.InsertAtTop(&caret)?;

        bar.SetOpacity(0.0)?;
        Ok(Bar {
            compositor,
            _target: target,
            bar,
            shadow_visual,
            shadow,
            shadow_surface,
            glass,
            clip,
            fallback,
            using_lens: false,
            tint,
            tint_brush,
            rim,
            rim_geometry,
            rim_shape,
            content,
            surface,
            graphics,
            caret,
            caret_brush,
            dwrite,
            format,
            round,
            scale: 0.0,
            palette,
            scroll: 0.0,
            batch: None,
        })
    }

    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    pub fn palette(&self) -> Palette {
        self.palette
    }

    /// The bar in window px: (left, top, width, height).
    pub fn rect(&self) -> (f32, f32, f32, f32) {
        let s = self.scale;
        (MARGIN * s, MARGIN * s, BAR_W * s, BAR_H * s)
    }

    /// The window's size for a display `scale`, px.
    pub fn window_size(scale: f32) -> (i32, i32) {
        (((BAR_W + 2.0 * MARGIN) * scale).round() as i32, ((BAR_H + 2.0 * MARGIN) * scale).round() as i32)
    }

    pub fn set_palette(&mut self, palette: Palette) -> Result<()> {
        self.palette = palette;
        self.tint_brush.SetColor(palette.tint)?;
        self.rim_shape.SetStrokeBrush(&self.compositor.CreateColorBrushWithColor(palette.rim)?)?;
        self.caret_brush.SetColor(palette.accent)?;
        self.shadow.SetOpacity(palette.shadow)?;
        Ok(())
    }

    /// Lay everything out for a display `scale` (only does work when it changes).
    pub fn layout(&mut self, scale: f32) -> Result<()> {
        if (scale - self.scale).abs() < 1e-3 {
            return Ok(());
        }
        self.scale = scale;
        let (x, y, w, h) = self.rect();
        let size = Vector2 { X: w, Y: h };
        self.bar.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.bar.SetSize(size)?;
        self.bar.SetCenterPoint(Vector3 { X: w / 2.0, Y: h / 2.0, Z: 0.0 })?;
        let radius = Vector2 { X: h / 2.0, Y: h / 2.0 };
        self.clip.SetSize(size)?;
        self.clip.SetCornerRadius(radius)?;
        for v in [&self.glass, &self.tint, &self.content, &self.shadow_visual] {
            v.SetSize(size)?;
        }
        // The rim: a hairline just inside the edge.
        let hair = (1.0 * scale).max(1.0);
        self.rim.SetSize(size)?;
        self.rim_geometry.SetOffset(Vector2 { X: hair / 2.0, Y: hair / 2.0 })?;
        self.rim_geometry.SetSize(Vector2 { X: w - hair, Y: h - hair })?;
        self.rim_geometry.SetCornerRadius(Vector2 { X: (h - hair) / 2.0, Y: (h - hair) / 2.0 })?;
        self.rim_shape.SetStrokeThickness(hair)?;
        // A soft, deep shadow, as under macOS panels.
        self.shadow.SetBlurRadius(42.0 * scale)?;
        self.shadow.SetOffset(Vector3 { X: 0.0, Y: 14.0 * scale, Z: 0.0 })?;
        self.shadow.SetOpacity(self.palette.shadow)?;
        let (pw, ph) = (w.ceil(), h.ceil());
        self.shadow_surface = self.graphics.CreateDrawingSurface(Size { Width: pw, Height: ph }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        let mask = self.compositor.CreateSurfaceBrushWithSurface(&self.shadow_surface)?;
        mask.SetStretch(CompositionStretch::Fill)?;
        self.shadow.SetMask(&mask)?;
        self.paint_mask(w, h)?;
        self.surface = self.graphics.CreateDrawingSurface(Size { Width: pw, Height: ph }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.caret.SetSize(Vector2 { X: (CARET_W * scale).round().max(1.0), Y: (FONT * 1.2 * scale).round() })?;
        Ok(())
    }

    /// The shadow's shape: a filled capsule.
    fn paint_mask(&self, w: f32, h: f32) -> Result<()> {
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = self.shadow_surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            let black = dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 1.0), None)?;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h }, radiusX: h / 2.0, radiusY: h / 2.0 }, &black);
            interop.EndDraw()
        }
    }

    /// Paint the glass with Mac glass (`Some`) or Windows' blur (`None`).
    pub fn set_glass(&mut self, lens: Option<&CompositionBrush>) -> Result<()> {
        match lens {
            Some(brush) => self.glass.SetBrush(brush)?,
            None => self.glass.SetBrush(&self.fallback)?,
        }
        self.using_lens = lens.is_some();
        // Mac glass carries its own tone and lit edge.
        self.tint.SetIsVisible(!self.using_lens)?;
        self.rim.SetIsVisible(!self.using_lens)?;
        Ok(())
    }

    fn layout_for(&self, text: &[u16]) -> Result<IDWriteTextLayout> {
        let h = BAR_H * self.scale;
        unsafe {
            let layout = self.dwrite.CreateTextLayout(text, &self.format, 100_000.0, h)?;
            // The format is in logical px: scale the font for this display.
            layout.SetFontSize(FONT * self.scale, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX })?;
            Ok(layout)
        }
    }

    fn text_left(&self) -> f32 {
        TEXT_X * self.scale
    }

    fn text_width(&self) -> f32 {
        (BAR_W - TEXT_X - TEXT_RIGHT) * self.scale
    }

    /// The text position under (x, y) bar px, for clicks and drags.
    pub fn hit(&self, field: &Field, x: f32, y: f32) -> usize {
        let Ok(layout) = self.layout_for(field.text()) else { return 0 };
        let mut trailing = Default::default();
        let mut inside = Default::default();
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            if layout.HitTestPoint(x - self.text_left() + self.scroll, y, &mut trailing, &mut inside, &mut m).is_err() {
                return 0;
            }
        }
        (m.textPosition + if trailing.as_bool() { m.length } else { 0 }) as usize
    }

    /// Whether (x, y) window px is on the bar.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let (bx, by, w, h) = self.rect();
        x >= bx && x <= bx + w && y >= by && y <= by + h
    }

    /// Whether (x, y) bar px is over the text (the I-beam cursor shows there).
    pub fn over_text(&self, x: f32) -> bool {
        x >= self.text_left() - 4.0 * self.scale
    }

    /// Draw the magnifier, the text and the selection, and place the caret.
    pub fn draw(&mut self, field: &Field) -> Result<()> {
        let s = self.scale;
        let (_, _, w, h) = self.rect();
        let left = self.text_left();
        let width = self.text_width();
        let layout = self.layout_for(if field.is_empty() { &[] } else { field.text() })?;

        // Where the caret is, and scroll to keep it in view.
        let (mut cx, mut cy) = (0.0f32, 0.0f32);
        let mut cm = DWRITE_HIT_TEST_METRICS::default();
        unsafe { layout.HitTestTextPosition(field.caret() as u32, false, &mut cx, &mut cy, &mut cm)? };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        let full = metrics.widthIncludingTrailingWhitespace;
        if full <= width {
            self.scroll = 0.0;
        } else {
            let pad = 2.0 * s;
            if cx - self.scroll > width - pad {
                self.scroll = cx - width + pad;
            }
            if cx - self.scroll < 0.0 {
                self.scroll = cx;
            }
            self.scroll = self.scroll.clamp(0.0, (full - width + pad).max(0.0));
        }

        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let p = self.palette;

            // The magnifier: a ring and a handle, SF Symbols' proportions.
            let secondary = dc.CreateSolidColorBrush(&p.secondary, None)?;
            let r = 7.2 * s;
            let (mx, my) = (ICON_X * s - 1.6 * s, h / 2.0 - 1.6 * s);
            dc.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: mx, y: my }, radiusX: r, radiusY: r }, &secondary, 2.1 * s, &self.round);
            let d = std::f32::consts::FRAC_1_SQRT_2;
            dc.DrawLine(
                D2D_POINT_2F { x: mx + r * d + 0.8 * s, y: my + r * d + 0.8 * s },
                D2D_POINT_2F { x: mx + (r + 5.6 * s) * d + 0.8 * s, y: my + (r + 5.6 * s) * d + 0.8 * s },
                &secondary,
                2.4 * s,
                &self.round,
            );

            dc.PushAxisAlignedClip(&D2D_RECT_F { left, top: 0.0, right: left + width, bottom: h }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let origin = D2D_POINT_2F { x: left - self.scroll, y: 0.0 };
            if field.is_empty() {
                let placeholder: Vec<u16> = PLACEHOLDER.encode_utf16().collect();
                let ph = self.layout_for(&placeholder)?;
                let brush = dc.CreateSolidColorBrush(&p.placeholder, None)?;
                dc.DrawTextLayout(origin, &ph, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            } else {
                if field.has_selection() {
                    let (a, b) = field.selection();
                    let mut count = 0u32;
                    let mut runs = [DWRITE_HIT_TEST_METRICS::default(); 8];
                    if layout.HitTestTextRange(a as u32, (b - a) as u32, origin.x, origin.y, Some(&mut runs), &mut count).is_ok() {
                        let fill = dc.CreateSolidColorBrush(&p.selection, None)?;
                        for m in &runs[..(count as usize).min(runs.len())] {
                            let rect = D2D_RECT_F { left: m.left, top: m.top, right: m.left + m.width, bottom: m.top + m.height };
                            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 3.0 * s, radiusY: 3.0 * s }, &fill);
                        }
                    }
                }
                let ink = dc.CreateSolidColorBrush(&p.label, None)?;
                dc.DrawTextLayout(origin, &layout, &ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            dc.PopAxisAlignedClip();
            interop.EndDraw()?;
        }

        // The caret: hidden while text is selected, as on a Mac.
        let caret_h = (FONT * 1.2 * s).round();
        let x = (left + cx - self.scroll - CARET_W * s / 2.0).round();
        let y = (cm.top + (cm.height - caret_h) / 2.0).round().max(0.0).min(h - caret_h);
        self.caret.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.caret.SetIsVisible(!field.has_selection())?;
        let _ = w;
        Ok(())
    }

    /// The caret's position in bar px, for the input method's window.
    pub fn caret_point(&self) -> (f32, f32, f32) {
        let o = self.caret.Offset().unwrap_or_default();
        let size = self.caret.Size().unwrap_or_default();
        (o.X, o.Y, size.Y)
    }

    /// Restart the caret's blink: solid while typing, then on and off.
    pub fn blink(&self) -> Result<()> {
        let a = self.compositor.CreateScalarKeyFrameAnimation()?;
        let step = self.compositor.CreateStepEasingFunction()?;
        a.InsertKeyFrame(0.0, 1.0)?;
        a.InsertKeyFrameWithEasingFunction(0.5, 0.0, &step)?;
        a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &step)?;
        a.SetDuration(timespan(1060.0))?;
        a.SetDelayTime(timespan(530.0))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        // Solid through the delay, whatever the last blink was showing.
        a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
        self.caret.StopAnimation(&HSTRING::from("Opacity"))?;
        self.caret.SetOpacity(1.0)?;
        self.caret.StartAnimation(&HSTRING::from("Opacity"), &a)
    }

    fn ease(&self, x1: f32, y1: f32, x2: f32, y2: f32) -> Result<CubicBezierEasingFunction> {
        self.compositor.CreateCubicBezierEasingFunction(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 })
    }

    fn animate(&self, opacity: (f32, f32, f32), scale: Option<(f32, f32, f32)>, ease: &CompositionEasingFunction) -> Result<()> {
        let fade = self.compositor.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, opacity.0)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, opacity.1, ease)?;
        fade.SetDuration(timespan(opacity.2))?;
        self.bar.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
        match scale {
            Some((from, to, ms)) => {
                let grow = self.compositor.CreateVector3KeyFrameAnimation()?;
                grow.InsertKeyFrame(0.0, Vector3 { X: from, Y: from, Z: 1.0 })?;
                grow.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: to, Y: to, Z: 1.0 }, ease)?;
                grow.SetDuration(timespan(ms))?;
                self.bar.StartAnimation(&HSTRING::from("Scale"), &grow)?;
            }
            None => {
                self.bar.StopAnimation(&HSTRING::from("Scale"))?;
                self.bar.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
            }
        }
        Ok(())
    }

    /// Shown but invisible, until `appear`.
    pub fn hold_hidden(&self) -> Result<()> {
        self.bar.StopAnimation(&HSTRING::from("Opacity"))?;
        self.bar.SetOpacity(0.0)
    }

    /// Open: a quick fade while the bar settles from slightly smaller, the
    /// way macOS brings up Spotlight. With Reduce Motion, only the fade.
    pub fn appear(&self, motion: bool) -> Result<()> {
        let ease: CompositionEasingFunction = self.ease(0.16, 1.0, 0.3, 1.0)?.cast()?;
        self.animate((0.0, 1.0, 140.0), motion.then_some((0.955, 1.0, 260.0)), &ease)?;
        self.blink()
    }

    /// Close: fade out, shrinking a touch; then `done` is posted to `hwnd`
    /// with `generation`, so a reopen in the meantime can ignore it.
    pub fn disappear(&mut self, motion: bool, hwnd: HWND, done: u32, generation: usize) -> Result<()> {
        let batch = self.compositor.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        let ease: CompositionEasingFunction = self.ease(0.4, 0.0, 1.0, 1.0)?.cast()?;
        self.animate((1.0, 0.0, 110.0), motion.then_some((1.0, 0.975, 110.0)), &ease)?;
        batch.End()?;
        let h = hwnd.0;
        batch.Completed(&TypedEventHandler::new(move |_, _| {
            unsafe { PostMessageW(HWND(h), done, WPARAM(generation), LPARAM(0)) };
            Ok(())
        }))?;
        self.batch = Some(batch);
        Ok(())
    }
}
