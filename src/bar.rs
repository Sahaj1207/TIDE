//! The search bar and its results, drawn by Windows' compositor.
//!
//! Three pieces of glass, built the same way (a `Slab`): the capsule with
//! the search field, under it the results panel, and beside that the
//! preview card (Quick Look). Each is, bottom to top:
//!   shadow  a soft drop shadow in the piece's shape
//!   glass   Mac glass (lens.rs) or, until it's ready, Windows' blur
//!   tint    only over Windows' blur, so text stays readable
//!   rim     a hairline edge, only over Windows' blur (Mac glass lights its own)
//!   content text and icons (Direct2D + DirectWrite)
//! The caret is its own visual, so it blinks without redrawing anything.
//! While nothing's typed the bar is shorter and four round buttons have
//! come off its end like drops, one for each view (apps, files, actions,
//! clipboard); typing takes them back in.
//! Both pieces sit in one container that the open and close animations
//! scale and fade.
//!
//! Sizes are logical px (Apple's points), multiplied by the display scale.

use crate::index::{Icon, Pixels};
use crate::kit::{paint_part, ShadowShape};
use crate::search::{Results, View, ACROSS};
use crate::signs::{self, Sign};
use crate::spring::Spring;
use crate::text::Field;
use std::collections::HashMap;
use windows::core::{w, ComInterface, Result, HSTRING};
use windows::Foundation::Numerics::{Matrix3x2, Vector2, Vector3};
use windows::Foundation::{Size, TimeSpan, TypedEventHandler};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// The bar: macOS 26's Spotlight field is a capsule about this size.
pub const BAR_W: f32 = 680.0;
pub const BAR_H: f32 = 56.0;
/// Room around the glass for its shadow and the open animation.
pub const MARGIN: f32 = 44.0;
const FONT: f32 = 22.0;
/// The magnifier sits on the capsule's end-circle centre (concentric).
const ICON_X: f32 = BAR_H / 2.0;
const TEXT_X: f32 = 52.0;
const TEXT_RIGHT: f32 = 24.0;
const CARET_W: f32 = 2.0;

/// The results panel, under the bar.
const GAP: f32 = 8.0;
const PANEL_RADIUS: f32 = 26.0;
const PANEL_PAD: f32 = 8.0;
const HEADER_H: f32 = 28.0;
const ROW_H: f32 = 40.0;
const ROW_INSET: f32 = 8.0;
const ROW_RADIUS: f32 = 11.0;
pub const ICON: f32 = 28.0;
const ROW_ICON_X: f32 = 20.0;
const ROW_TEXT_X: f32 = 58.0;
const ROW_RIGHT: f32 = 20.0;
const TITLE_SIZE: f32 = 15.0;
const DETAIL_SIZE: f32 = 13.0;
const HEADER_SIZE: f32 = 12.0;
/// The most of a view shown at once; the rest scrolls.
const VIEW_H: f32 = 452.0;
/// Apps side by side: a cell's height, its icon and its name's size.
const CELL_H: f32 = 98.0;
const CELL_ICON: f32 = 56.0;
const CELL_SIZE: f32 = 12.0;
const CELL_RADIUS: f32 = 16.0;
/// "No Results", in a panel this tall.
const NOTE_H: f32 = 76.0;
/// No picture is taller than this, px.
const TALLEST: f32 = 16000.0;

/// The view buttons: as round as the bar's ends.
pub const BUDS: usize = View::BUTTONS.len();
const BUD: f32 = BAR_H;
/// What the bar gives up for them.
const BUDS_W: f32 = BUDS as f32 * (BUD + GAP);
/// The bar draws back and comes out again.
const BUD_OUT: (f32, f32) = (0.46, 0.76);
const BUD_IN: (f32, f32) = (0.3, 1.0);

/// How far inside the piece it goes back under (logical px) before a
/// leaving piece is hidden: past the glass's merge width, so hiding it
/// changes nothing on screen.
const TUCKED: f32 = 16.0;
/// Leaving: quick and without a bounce, as things go away on a Mac.
const LEAVE: (f32, f32) = (0.3, 1.0);

/// The preview card, right of the results.
pub const PREVIEW_W: f32 = 300.0;
const CARD_MIN_H: f32 = 340.0;
const CARD_PAD: f32 = 20.0;
const FACT_H: f32 = 20.0;
const FACT_LABEL_W: f32 = 74.0;

/// Arriving springs (response s, damping): a little give, as a drop settling.
const PANEL_GROW: (f32, f32) = (0.42, 0.74);
const PANEL_DROP: (f32, f32) = (0.38, 0.7);
const CARD_GROW: (f32, f32) = (0.42, 0.78);
const CARD_SLIDE: (f32, f32) = (0.4, 0.72);

/// What moves, and where it's heading. Lengths in logical px, except the
/// highlight's (px in the panel).
struct Motion {
    panel_on: bool,
    panel_leaving: bool,
    /// The panel's height.
    panel_grow: Spring,
    /// How far above its place the panel is (negative: tucked under the bar).
    panel_drop: Spring,
    card_on: bool,
    card_leaving: bool,
    card_grow: Spring,
    /// How far left of its place the card is (negative: under the panel).
    card_slide: Spring,
    highlight_on: bool,
    highlight_x: Spring,
    highlight_y: Spring,
    /// Which results the highlight is moving over.
    signature: u64,
    /// How far the list is scrolled, px.
    scroll: Spring,
    /// How much of its width the bar has given to the buttons, 0 to 1.
    buds: Spring,
}

impl Motion {
    fn new() -> Motion {
        Motion {
            panel_on: false,
            panel_leaving: false,
            // A little give, as a drop settling.
            panel_grow: Spring::new(PANEL_GROW.0, PANEL_GROW.1),
            panel_drop: Spring::new(PANEL_DROP.0, PANEL_DROP.1),
            card_on: false,
            card_leaving: false,
            card_grow: Spring::new(CARD_GROW.0, CARD_GROW.1),
            card_slide: Spring::new(CARD_SLIDE.0, CARD_SLIDE.1),
            highlight_on: false,
            // Quick and calm, as the selection moves in macOS lists.
            highlight_x: Spring::new(0.24, 0.86),
            highlight_y: Spring::new(0.24, 0.86),
            signature: 0,
            scroll: Spring::new(0.22, 1.0),
            buds: Spring::new(BUD_OUT.0, BUD_OUT.1).fine(),
        }
    }

    fn springs(&mut self) -> [&mut Spring; 8] {
        [
            &mut self.panel_grow,
            &mut self.panel_drop,
            &mut self.card_grow,
            &mut self.card_slide,
            &mut self.highlight_x,
            &mut self.highlight_y,
            &mut self.scroll,
            &mut self.buds,
        ]
    }

    fn moving(&self) -> bool {
        let panel = self.panel_on && (self.panel_grow.moving() || self.panel_drop.moving());
        let card = self.card_on && (self.card_grow.moving() || self.card_slide.moving());
        let highlight = self.highlight_on && self.panel_on && (self.highlight_x.moving() || self.highlight_y.moving());
        panel || card || highlight || self.panel_on && self.scroll.moving() || self.buds.moving()
    }

    fn step(&mut self, dt: f32) {
        for s in self.springs() {
            s.step(dt);
        }
    }

    fn settle(&mut self) {
        for s in self.springs() {
            let t = s.target;
            s.snap(t);
        }
    }
}

/// The accent colour for the chosen row.
fn highlight_color(p: &Palette) -> Color {
    Color { A: (p.highlight.a * 255.0).round() as u8, ..p.accent }
}

/// The tallest a plain search gets, points.
fn usual_h() -> f32 {
    (2.0 * PANEL_PAD + 6.0 * HEADER_H + 10.0 * ROW_H).max(CARD_MIN_H)
}

/// Which results these are (titles in order), to tell a new list from a
/// new selection in the same list.
fn results_signature(results: &Results) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for i in 0..results.len() {
        if let Some(hit) = results.hit(i) {
            hit.title.hash(&mut h);
        }
    }
    h.finish()
}

/// All that's drawn of these results, to tell what must be drawn again.
fn whole_signature(results: &Results) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    results.note.hash(&mut h);
    for s in &results.sections {
        (&s.title, s.grid).hash(&mut h);
        for hit in &s.hits {
            (&hit.title, &hit.detail, &hit.keys, &hit.icon).hash(&mut h);
        }
    }
    h.finish()
}

/// Fade `v` from `from` to `to` over `ms`, after `delay` ms.
fn fade(c: &Compositor, v: &SpriteVisual, from: f32, to: f32, ms: f32, delay: f32) -> Result<()> {
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(0.0, from)?;
    a.InsertKeyFrame(1.0, to)?;
    a.SetDuration(timespan(ms))?;
    if delay > 0.0 {
        a.SetDelayTime(timespan(delay))?;
        a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
    }
    v.StartAnimation(&HSTRING::from("Opacity"), &a)
}

/// How tall a card must be for all it shows (logical px).
fn card_height(c: &Card) -> f32 {
    let picture = if c.text.is_some() {
        196.0
    } else if c.big.is_some() {
        128.0
    } else {
        c.image.as_ref().map(|(_, size)| size + 16.0).unwrap_or(0.0)
    };
    let title = if c.title.chars().count() > 30 { 46.0 } else { 24.0 };
    CARD_PAD + picture + title + 2.0 + 20.0 + 12.0 + c.facts.len() as f32 * FACT_H + CARD_PAD
}

/// What the preview card shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub title: String,
    pub kind: String,
    pub facts: Vec<(String, String)>,
    /// A picture: its source and its size (logical px, square).
    pub image: Option<(Icon, f32)>,
    /// A text file's first lines, instead of a picture.
    pub text: Option<String>,
    /// `text` is to be read, not code: the usual letters.
    pub prose: bool,
    /// A big answer, instead of a picture (the calculator's).
    pub big: Option<String>,
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub label: D2D1_COLOR_F,
    pub secondary: D2D1_COLOR_F,
    placeholder: D2D1_COLOR_F,
    selection: D2D1_COLOR_F,
    highlight: D2D1_COLOR_F,
    accent: Color,
    pub tint: Color,
    pub rim: Color,
    pub shadow: f32,
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

impl Palette {
    /// The chosen row's colour: the accent.
    pub fn highlight(&self) -> D2D1_COLOR_F {
        self.highlight
    }

    /// Apple's label colours for dark and light appearance; the caret,
    /// text selection and the chosen result take the Windows accent colour,
    /// as macOS takes its own.
    pub fn new(dark: bool, accent: Color) -> Palette {
        let (ar, ag, ab) = (accent.R as f32 / 255.0, accent.G as f32 / 255.0, accent.B as f32 / 255.0);
        if dark {
            Palette {
                dark,
                label: rgba(1.0, 1.0, 1.0, 0.92),
                secondary: rgba(1.0, 1.0, 1.0, 0.55),
                placeholder: rgba(1.0, 1.0, 1.0, 0.34),
                selection: rgba(ar, ag, ab, 0.42),
                highlight: rgba(ar, ag, ab, 0.92),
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
                highlight: rgba(ar, ag, ab, 0.95),
                accent,
                tint: Color { A: 160, R: 246, G: 246, B: 248 },
                rim: Color { A: 26, R: 0, G: 0, B: 0 },
                shadow: 0.2,
            }
        }
    }
}

fn timespan(ms: f32) -> TimeSpan {
    TimeSpan { Duration: (ms * 10_000.0) as i64 }
}

fn surface(graphics: &CompositionGraphicsDevice, w: f32, h: f32) -> Result<CompositionDrawingSurface> {
    graphics.CreateDrawingSurface(Size { Width: w.ceil().max(1.0), Height: h.ceil().max(1.0) }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)
}

/// Draw on a composition surface with Direct2D, in px from its top-left.
fn paint(surface: &CompositionDrawingSurface, f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<()> {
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

/// One piece of glass: shadow, glass, tint, rim and content.
struct Slab {
    root: ContainerVisual,
    /// In the shadow layer under all the glass, following `root`.
    shadow_visual: SpriteVisual,
    shadow: DropShadow,
    shadow_shape: ShadowShape,
    glass: SpriteVisual,
    /// Mac glass's brush, kept so it can follow the slab as it moves.
    lens_brush: Option<CompositionSurfaceBrush>,
    clip: CompositionRoundedRectangleGeometry,
    tint: SpriteVisual,
    rim: ShapeVisual,
    rim_geometry: CompositionRoundedRectangleGeometry,
    rim_shape: CompositionSpriteShape,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    /// Shows `surface`, which can be larger than the piece.
    shown: Option<CompositionSurfaceBrush>,
    /// Its picture stays in the middle, not at the top left.
    centred: bool,
    /// The surface was made and nothing is drawn on it yet.
    blank: bool,
    /// px: width, height, corner radius.
    size: (f32, f32, f32),
}

impl Slab {
    fn new(c: &Compositor, g: &CompositionGraphicsDevice, parent: &ContainerVisual, shadows: &ContainerVisual, fallback: &CompositionBrush, tint: &CompositionColorBrush, rim: &CompositionColorBrush) -> Result<Slab> {
        let root = c.CreateContainerVisual()?;
        parent.Children()?.InsertAtTop(&root)?;

        let shadow_visual = c.CreateSpriteVisual()?;
        let shadow = c.CreateDropShadow()?;
        shadow.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        shadow_visual.SetShadow(&shadow)?;
        shadows.Children()?.InsertAtTop(&shadow_visual)?;

        let clip = c.CreateRoundedRectangleGeometry()?;
        // Nothing of a slab shows outside its shape (its shadow lives
        // elsewhere), the gliding highlight included.
        root.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        let glass = c.CreateSpriteVisual()?;
        glass.SetBrush(fallback)?;
        glass.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        root.Children()?.InsertAtTop(&glass)?;

        let tint_visual = c.CreateSpriteVisual()?;
        tint_visual.SetBrush(tint)?;
        tint_visual.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        root.Children()?.InsertAtTop(&tint_visual)?;

        let rim_visual = c.CreateShapeVisual()?;
        let rim_geometry = c.CreateRoundedRectangleGeometry()?;
        let rim_shape = c.CreateSpriteShapeWithGeometry(&rim_geometry)?;
        rim_shape.SetStrokeBrush(rim)?;
        rim_visual.Shapes()?.Append(&rim_shape)?;
        root.Children()?.InsertAtTop(&rim_visual)?;

        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;

        Ok(Slab {
            root,
            shadow_visual,
            shadow,
            shadow_shape: ShadowShape::new(),
            glass,
            lens_brush: None,
            clip,
            tint: tint_visual,
            rim: rim_visual,
            rim_geometry,
            rim_shape,
            content,
            surface: surface(g, 8.0, 8.0)?,
            shown: None,
            centred: false,
            blank: true,
            size: (0.0, 0.0, 0.0),
        })
    }

    /// Place at (x, y) px in the window, `w` x `h` with corner `radius`.
    /// The content surface is only made again when it must be larger:
    /// `content` is the size it needs.
    fn set_rect(&mut self, c: &Compositor, g: &CompositionGraphicsDevice, x: f32, y: f32, w: f32, h: f32, radius: f32, scale: f32, content: (f32, f32)) -> Result<()> {
        self.root.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.shadow_visual.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        if let Some(b) = &self.lens_brush {
            // Mac glass is drawn for the whole window: show this slab's part.
            b.SetOffset(Vector2 { X: -x, Y: -y })?;
        }
        if self.size == (w, h, radius) {
            return Ok(());
        }
        let size = Vector2 { X: w, Y: h };
        self.root.SetSize(size)?;
        self.clip.SetSize(size)?;
        self.clip.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
        for v in [&self.glass, &self.tint, &self.content, &self.shadow_visual] {
            v.SetSize(size)?;
        }
        let hair = scale.max(1.0);
        self.rim.SetSize(size)?;
        self.rim_geometry.SetOffset(Vector2 { X: hair / 2.0, Y: hair / 2.0 })?;
        self.rim_geometry.SetSize(Vector2 { X: w - hair, Y: h - hair })?;
        self.rim_geometry.SetCornerRadius(Vector2 { X: radius - hair / 2.0, Y: radius - hair / 2.0 })?;
        self.rim_shape.SetStrokeThickness(hair)?;
        // A soft, deep shadow, as under macOS panels.
        self.shadow.SetBlurRadius(42.0 * scale)?;
        self.shadow.SetOffset(Vector3 { X: 0.0, Y: 14.0 * scale, Z: 0.0 })?;
        self.shadow_shape.fit(c, g, &self.shadow, w, h, radius)?;
        self.size = (w, h, radius);
        self.hold(c, g, content)
    }

    /// Have a surface at least `need` px.
    fn hold(&mut self, c: &Compositor, g: &CompositionGraphicsDevice, need: (f32, f32)) -> Result<()> {
        let has = self.surface.Size().unwrap_or_default();
        if self.shown.is_some() && (has.Width - need.0.ceil()).abs() < 1.5 && has.Height >= need.1 - 0.5 {
            return Ok(());
        }
        self.surface = surface(g, need.0, need.1)?;
        let brush = c.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        let at = if self.centred { 0.5 } else { 0.0 };
        brush.SetHorizontalAlignmentRatio(at)?;
        brush.SetVerticalAlignmentRatio(at)?;
        self.content.SetBrush(&brush)?;
        self.shown = Some(brush);
        self.blank = true;
        Ok(())
    }

    /// Show the picture from `y` px down.
    fn scroll_to(&self, y: f32) -> Result<()> {
        match &self.shown {
            Some(b) => b.SetOffset(Vector2 { X: 0.0, Y: -y.round() }),
            None => Ok(()),
        }
    }

    fn set_glass(&mut self, brush: &CompositionBrush, lens: bool) -> Result<()> {
        self.glass.SetBrush(brush)?;
        self.lens_brush = if lens { brush.cast().ok() } else { None };
        if let Some(b) = &self.lens_brush {
            let o = self.root.Offset()?;
            b.SetOffset(Vector2 { X: -o.X, Y: -o.Y })?;
        }
        // Mac glass carries its own tone and lit edge.
        self.tint.SetIsVisible(!lens)?;
        self.rim.SetIsVisible(!lens)
    }

    fn show(&self, on: bool) -> Result<()> {
        self.root.SetIsVisible(on)?;
        self.shadow_visual.SetIsVisible(on)
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        let o = self.root.Offset().unwrap_or_default();
        self.root.IsVisible().unwrap_or(false) && x >= o.X && y >= o.Y && x <= o.X + self.size.0 && y <= o.Y + self.size.1
    }
}

/// Text formats at one display scale, in px.
struct Fonts {
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    header: IDWriteTextFormat,
    card_title: IDWriteTextFormat,
    card_kind: IDWriteTextFormat,
    fact_label: IDWriteTextFormat,
    fact_value: IDWriteTextFormat,
    mono: IDWriteTextFormat,
    prose: IDWriteTextFormat,
    big: IDWriteTextFormat,
    cell: IDWriteTextFormat,
    key: IDWriteTextFormat,
    note: IDWriteTextFormat,
}

fn text_format(dwrite: &IDWriteFactory, family: &HSTRING, weight: DWRITE_FONT_WEIGHT, size: f32, align: DWRITE_TEXT_ALIGNMENT) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetTextAlignment(align)?;
        // Long names end in an ellipsis rather than running out of the row.
        let sign = dwrite.CreateEllipsisTrimmingSign(&f)?;
        f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign)?;
        Ok(f)
    }
}

impl Fonts {
    fn new(dwrite: &IDWriteFactory, scale: f32) -> Result<Fonts> {
        let text = HSTRING::from("Segoe UI Variable Text");
        let card_title = text_format(dwrite, &text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.0 * scale, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        unsafe {
            // A long name wraps onto a second line before it's cut.
            card_title.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            card_title.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        }
        let fact_value = text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, 12.0 * scale, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        unsafe {
            // Paths keep their end in view: "C:\Users\…\Projects\TIDE".
            let sign = dwrite.CreateEllipsisTrimmingSign(&fact_value)?;
            fact_value.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: '\\' as u32, delimiterCount: 2 }, &sign)?;
        }
        let mono = text_format(dwrite, &HSTRING::from("Cascadia Mono"), DWRITE_FONT_WEIGHT_REGULAR, 10.5 * scale, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        unsafe {
            mono.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        }
        let prose = text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, 12.5 * scale, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        unsafe {
            prose.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            prose.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        }
        Ok(Fonts {
            prose,
            cell: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, CELL_SIZE * scale, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            key: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_MEDIUM, 11.0 * scale, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            note: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, 14.0 * scale, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            title: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, TITLE_SIZE * scale, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            detail: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, DETAIL_SIZE * scale, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            header: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_SEMI_BOLD, HEADER_SIZE * scale, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            card_title,
            card_kind: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, 13.0 * scale, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            fact_label: text_format(dwrite, &text, DWRITE_FONT_WEIGHT_REGULAR, 12.0 * scale, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            fact_value,
            mono,
            big: text_format(dwrite, &HSTRING::from("Segoe UI Variable Display"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 34.0 * scale, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        })
    }
}

/// Where one result is in the list, points from its top left; its
/// highlight fills this.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// A list laid out: each result's place, each heading's, and how tall it is
/// in all, points.
#[derive(Clone, Debug, Default)]
struct Laid {
    spots: Vec<Spot>,
    headings: Vec<(String, f32)>,
    height: f32,
}

fn lay_out(results: &Results) -> Laid {
    let mut out = Laid::default();
    let mut y = PANEL_PAD;
    let inside = BAR_W - 2.0 * ROW_INSET;
    for section in results.sections.iter().filter(|s| !s.hits.is_empty()) {
        out.headings.push((section.title.clone(), y));
        y += HEADER_H;
        if section.grid {
            let w = inside / ACROSS as f32;
            for i in 0..section.hits.len() {
                let (row, col) = (i / ACROSS, i % ACROSS);
                out.spots.push(Spot { x: ROW_INSET + col as f32 * w, y: y + row as f32 * CELL_H, w, h: CELL_H });
            }
            y += section.hits.len().div_ceil(ACROSS) as f32 * CELL_H;
        } else {
            for _ in &section.hits {
                out.spots.push(Spot { x: ROW_INSET, y, w: inside, h: ROW_H });
                y += ROW_H;
            }
        }
    }
    if out.spots.is_empty() {
        out.height = if results.note.is_empty() { 0.0 } else { NOTE_H };
    } else {
        out.height = y + PANEL_PAD;
    }
    out
}

/// The result `down` (or up) a line from `from`, in the same column if
/// there is one there.
fn next_line(spots: &[Spot], from: usize, down: bool) -> usize {
    let Some(here) = spots.get(from) else { return 0 };
    let line = if down { spots[from..].iter().find(|s| s.y > here.y + 1.0) } else { spots[..from].iter().rev().find(|s| s.y < here.y - 1.0) };
    let Some(y) = line.map(|s| s.y) else { return from };
    let middle = here.x + here.w / 2.0;
    let far = |s: &Spot| (s.x + s.w / 2.0 - middle).abs();
    (0..spots.len()).filter(|&i| (spots[i].y - y).abs() < 1.0).min_by(|&a, &b| far(&spots[a]).total_cmp(&far(&spots[b]))).unwrap_or(from)
}

/// Where a view button is when the bar has given up `out` of the room (0 to
/// 1): how far off the bar it is, 0 (still inside) to 1. Points.
fn bud_free(i: usize, out: f32) -> f32 {
    let end = BAR_W - BUDS_W * out;
    let right = BAR_W - (BUDS - 1 - i) as f32 * (BUD + GAP);
    ((right - end) / (BUD + GAP)).clamp(0.0, 1.0)
}

/// What the field shows besides what's typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub sign: Sign,
    pub text: String,
    /// At its right end: the keys that lead there.
    pub keys: String,
}

pub struct Bar {
    compositor: Compositor,
    _target: DesktopWindowTarget,
    graphics: CompositionGraphicsDevice,
    /// Everything; the open and close animations play on it.
    whole: ContainerVisual,
    field: Slab,
    panel: Slab,
    card: Slab,
    fallback: CompositionBrush,
    pub using_lens: bool,
    tint_brush: CompositionColorBrush,
    rim_brush: CompositionColorBrush,
    caret: SpriteVisual,
    caret_brush: CompositionColorBrush,
    dwrite: IDWriteFactory,
    format: IDWriteTextFormat,
    fonts: Option<Fonts>,
    round: ID2D1StrokeStyle,
    scale: f32,
    palette: Palette,
    /// How far the text is scrolled left, px.
    scroll: f32,
    batch: Option<CompositionScopedBatch>,
    /// The panel's height (logical px) once settled, 0 when hidden.
    panel_h: f32,
    /// The motion: what's shown now, heading for the settled layout.
    m: Motion,
    /// Off with Reduce Motion: everything jumps into place.
    motion: bool,
    /// Under the glass: Mac glass for the whole window, clear except where
    /// pieces flow together between them.
    liquid: SpriteVisual,
    /// The chosen row's highlight, which glides from row to row.
    highlight: SpriteVisual,
    highlight_brush: CompositionColorBrush,
    highlight_clip: CompositionRoundedRectangleGeometry,
    /// Its width, height and corners, points.
    highlight_size: (f32, f32, f32),
    laid: Laid,
    prompt: Prompt,
    /// What the panel's picture shows: which results, and which is chosen.
    drawn: Option<(u64, usize)>,
    /// Icons that came since.
    fresh: std::collections::HashSet<Icon>,
    /// The view buttons, and which is pointed at.
    buds: Vec<Slab>,
    hot: Option<usize>,
    /// The preview card's height (logical px), 0 when hidden.
    card_h: f32,
    /// What the card shows now.
    shown_card: Option<Card>,
    /// Icons and pictures as they arrive, by source and size in px, until
    /// drawn once (then they live as bitmaps).
    icon_pixels: HashMap<(Icon, u32), Pixels>,
    bitmaps: HashMap<(Icon, u32), Option<ID2D1Bitmap1>>,
}

impl Bar {
    pub fn new(hwnd: HWND, palette: Palette, kit: &crate::kit::Kit) -> Result<Bar> {
        // The same compositor and store of pictures as everything else.
        let compositor = kit.compositor.clone();
        let target = unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;

        let graphics = kit.graphics.clone();
        let factory: ID2D1Factory = unsafe { crate::kit::d2d(&kit.device)?.GetFactory()? };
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

        let whole = compositor.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&whole)?;
        whole.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        let fallback: CompositionBrush = compositor.CreateHostBackdropBrush()?.cast()?;
        let tint_brush = compositor.CreateColorBrushWithColor(palette.tint)?;
        let rim_brush = compositor.CreateColorBrushWithColor(palette.rim)?;
        // Bottom to top: every shadow, the liquid glass between pieces, then
        // the card under the panel under the bar, so each pours out from
        // beneath the one before.
        let shadows = compositor.CreateContainerVisual()?;
        whole.Children()?.InsertAtTop(&shadows)?;
        let liquid = compositor.CreateSpriteVisual()?;
        liquid.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        liquid.SetIsVisible(false)?;
        whole.Children()?.InsertAtTop(&liquid)?;
        let card = Slab::new(&compositor, &graphics, &whole, &shadows, &fallback, &tint_brush, &rim_brush)?;
        card.show(false)?;
        let panel = Slab::new(&compositor, &graphics, &whole, &shadows, &fallback, &tint_brush, &rim_brush)?;
        panel.show(false)?;
        let mut buds = Vec::new();
        for _ in 0..BUDS {
            let mut b = Slab::new(&compositor, &graphics, &whole, &shadows, &fallback, &tint_brush, &rim_brush)?;
            b.centred = true;
            b.show(false)?;
            buds.push(b);
        }
        let field = Slab::new(&compositor, &graphics, &whole, &shadows, &fallback, &tint_brush, &rim_brush)?;

        let highlight = compositor.CreateSpriteVisual()?;
        let highlight_brush = compositor.CreateColorBrushWithColor(highlight_color(&palette))?;
        highlight.SetBrush(&highlight_brush)?;
        let highlight_clip = compositor.CreateRoundedRectangleGeometry()?;
        highlight.SetClip(&compositor.CreateGeometricClipWithGeometry(&highlight_clip)?)?;
        highlight.SetIsVisible(false)?;
        panel.root.Children()?.InsertBelow(&highlight, &panel.content)?;

        let caret = compositor.CreateSpriteVisual()?;
        let caret_brush = compositor.CreateColorBrushWithColor(palette.accent)?;
        caret.SetBrush(&caret_brush)?;
        field.root.Children()?.InsertAtTop(&caret)?;

        whole.SetOpacity(0.0)?;
        Ok(Bar {
            compositor,
            _target: target,
            graphics,
            whole,
            field,
            panel,
            card,
            fallback,
            using_lens: false,
            tint_brush,
            rim_brush,
            caret,
            caret_brush,
            dwrite,
            format,
            fonts: None,
            round,
            scale: 0.0,
            palette,
            scroll: 0.0,
            batch: None,
            panel_h: 0.0,
            m: Motion::new(),
            motion: true,
            liquid,
            highlight,
            highlight_brush,
            highlight_clip,
            highlight_size: (0.0, 0.0, 0.0),
            laid: Laid::default(),
            prompt: Prompt { sign: Sign::Search, text: View::All.name().into(), keys: String::new() },
            drawn: None,
            fresh: Default::default(),
            buds,
            hot: None,
            card_h: 0.0,
            shown_card: None,
            icon_pixels: HashMap::new(),
            bitmaps: HashMap::new(),
        })
    }

    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    pub fn palette(&self) -> Palette {
        self.palette
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The bar in window px: (left, top, width, height).
    pub fn rect(&self) -> (f32, f32, f32, f32) {
        let s = self.scale;
        (MARGIN * s, MARGIN * s, (BAR_W - BUDS_W * self.m.buds.value.max(0.0)) * s, BAR_H * s)
    }

    /// The view buttons showing, window px: (x, y, size). A drop still
    /// inside the bar isn't listed; one just coming off is smaller.
    pub fn bud_rects(&self) -> Vec<(usize, f32, f32, f32)> {
        let s = self.scale;
        (0..BUDS)
            .filter_map(|i| {
                let free = bud_free(i, self.m.buds.value);
                (free > 0.02).then(|| {
                    let k = 0.6 + 0.4 * (1.0 - (1.0 - free) * (1.0 - free));
                    let middle = MARGIN + BAR_W - (BUDS - 1 - i) as f32 * (BUD + GAP) - BUD / 2.0;
                    let size = BUD * k;
                    (i, (middle - size / 2.0) * s, (MARGIN + (BUD - size) / 2.0) * s, size * s)
                })
            })
            .collect()
    }

    /// The view button at (x, y) window px.
    pub fn bud_at(&self, x: f32, y: f32) -> Option<usize> {
        self.bud_rects().into_iter().find(|(i, bx, by, size)| {
            let r = size / 2.0;
            bud_free(*i, self.m.buds.value) > 0.7 && (x - bx - r).powi(2) + (y - by - r).powi(2) <= r * r
        })
        .map(|b| b.0)
    }

    /// Whether the view buttons are out.
    pub fn buds_out(&self) -> bool {
        self.m.buds.target > 0.5
    }

    /// Let the view buttons come off the bar, or take them back in.
    pub fn set_buds(&mut self, out: bool) -> Result<()> {
        if self.buds_out() == out {
            return Ok(());
        }
        let k = if out { BUD_OUT } else { BUD_IN };
        self.m.buds.tune(k.0, k.1);
        self.m.buds.target = if out { 1.0 } else { 0.0 };
        if !self.motion {
            self.m.settle();
        }
        self.apply()
    }

    /// Point at a view button.
    pub fn set_hot(&mut self, hot: Option<usize>) -> Result<bool> {
        if self.hot == hot {
            return Ok(false);
        }
        self.hot = hot;
        self.draw_buds()?;
        Ok(true)
    }

    fn draw_buds(&self) -> Result<()> {
        let (s, p) = (self.scale, self.palette);
        for (i, b) in self.buds.iter().enumerate() {
            let hot = self.hot == Some(i);
            paint(&b.surface, |dc| unsafe {
                let middle = BUD * s / 2.0;
                if hot {
                    let fill = dc.CreateSolidColorBrush(&p.highlight, None)?;
                    dc.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: middle, y: middle }, radiusX: middle, radiusY: middle }, &fill);
                }
                let ink = dc.CreateSolidColorBrush(&if hot { rgba(1.0, 1.0, 1.0, 1.0) } else { p.label }, None)?;
                signs::glyph(dc, View::BUTTONS[i].sign(), &ink, middle, middle, s)
            })?;
        }
        Ok(())
    }

    /// What the field says while it's empty.
    pub fn set_prompt(&mut self, prompt: Prompt) {
        self.prompt = prompt;
    }

    /// The result a line up or down from `from`.
    pub fn line(&self, from: usize, down: bool) -> usize {
        next_line(&self.laid.spots, from, down)
    }

    /// Whether the results stand side by side.
    pub fn is_grid(&self, at: usize) -> bool {
        self.laid.spots.get(at).is_some_and(|s| s.h == CELL_H)
    }

    /// The list moves by `by` points; whether there's more of it to see.
    pub fn scroll_by(&mut self, by: f32) -> bool {
        let most = self.most_scroll();
        if most <= 0.0 {
            return false;
        }
        self.m.scroll.target = (self.m.scroll.target + by * self.scale).clamp(0.0, most);
        if !self.motion {
            self.m.settle();
        }
        let _ = self.apply();
        true
    }

    fn most_scroll(&self) -> f32 {
        ((self.laid.height - self.panel_h) * self.scale).max(0.0)
    }

    /// The results panel in window px, if shown.
    pub fn panel_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let s = self.scale;
        self.m.panel_on.then(|| (MARGIN * s, (MARGIN + BAR_H + GAP + self.m.panel_drop.value) * s, BAR_W * s, self.m.panel_grow.value.max(1.0) * s))
    }

    /// The preview card in window px, if shown.
    pub fn card_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let s = self.scale;
        self.m.card_on.then(|| ((MARGIN + BAR_W + GAP + self.m.card_slide.value) * s, (MARGIN + BAR_H + GAP) * s, PREVIEW_W * s, self.m.card_grow.value.max(1.0) * s))
    }

    /// The window's size for a display `scale`, px: room for the bar, the
    /// panel and card where they're going and where they are now, and
    /// their shadows.
    pub fn window_size(&self, scale: f32) -> (i32, i32) {
        let panel = if self.m.panel_on { self.panel_h.max(self.m.panel_grow.value + self.m.panel_drop.value.max(0.0)) } else { 0.0 };
        let card = if self.m.card_on { self.card_h.max(self.m.card_grow.value) } else { 0.0 };
        let below = panel.max(card);
        let below = if below > 0.0 { GAP + below + 6.0 } else { 0.0 };
        let right = if self.m.card_on { GAP + PREVIEW_W } else { 0.0 };
        (((BAR_W + right + 2.0 * MARGIN) * scale).round() as i32, ((BAR_H + below + 2.0 * MARGIN) * scale).round() as i32)
    }

    pub fn set_palette(&mut self, palette: Palette) -> Result<()> {
        self.palette = palette;
        self.drawn = None;
        self.tint_brush.SetColor(palette.tint)?;
        self.rim_brush.SetColor(palette.rim)?;
        self.caret_brush.SetColor(palette.accent)?;
        self.highlight_brush.SetColor(highlight_color(&palette))?;
        for slab in [&self.field, &self.panel, &self.card].into_iter().chain(&self.buds) {
            slab.shadow.SetOpacity(palette.shadow)?;
        }
        self.draw_buds()
    }

    /// Lay everything out for a display `scale` (only does work when it changes).
    pub fn layout(&mut self, scale: f32) -> Result<()> {
        if (scale - self.scale).abs() < 1e-3 {
            return Ok(());
        }
        self.scale = scale;
        let (m, h) = (MARGIN * scale, BAR_H * scale);
        self.whole.SetCenterPoint(Vector3 { X: m + BAR_W * scale / 2.0, Y: m + h / 2.0, Z: 0.0 })?;
        for b in self.buds.iter_mut() {
            b.set_rect(&self.compositor, &self.graphics, m, m, BUD * scale, BUD * scale, BUD * scale / 2.0, scale, (BUD * scale, BUD * scale))?;
            b.shadow.SetOpacity(self.palette.shadow)?;
        }
        self.draw_buds()?;
        self.field.shadow.SetOpacity(self.palette.shadow)?;
        self.panel.shadow.SetOpacity(self.palette.shadow)?;
        self.card.shadow.SetOpacity(self.palette.shadow)?;
        self.caret.SetSize(Vector2 { X: (CARET_W * scale).round().max(1.0), Y: (FONT * 1.2 * scale).round() })?;
        self.fonts = Some(Fonts::new(&self.dwrite, scale)?);
        // Icons are drawn at their exact size: new scale, new icons.
        self.bitmaps.clear();
        self.icon_pixels.clear();
        self.shown_card = None;
        self.apply()
    }

    /// Paint the glass with Mac glass (`brush` makes one that shows the
    /// window's glass) or Windows' blur (`None`).
    pub fn set_glass(&mut self, brush: Option<&dyn Fn() -> Result<CompositionBrush>>) -> Result<()> {
        let fallback = self.fallback.clone();
        let mut slabs: Vec<&mut Slab> = vec![&mut self.field, &mut self.panel, &mut self.card];
        slabs.extend(self.buds.iter_mut());
        for slab in slabs {
            match brush {
                Some(make) => slab.set_glass(&make()?, true)?,
                None => slab.set_glass(&fallback, false)?,
            }
        }
        // The liquid between the pieces.
        if let Some(make) = brush {
            self.liquid.SetBrush(&make()?)?;
        }
        self.liquid.SetIsVisible(brush.is_some())?;
        self.using_lens = brush.is_some();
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
        self.field.contains(x, y)
    }

    /// Whether (x, y) window px is on the bar or its results.
    pub fn on_glass(&self, x: f32, y: f32) -> bool {
        self.bud_at(x, y).is_some() || self.field.contains(x, y) || self.panel.contains(x, y) || self.card.contains(x, y)
    }

    /// Whether (x, y) bar px is over the text (the I-beam cursor shows there).
    pub fn over_text(&self, x: f32) -> bool {
        x >= self.text_left() - 4.0 * self.scale
    }

    /// The result row under (x, y) window px.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let (px, py, pw, _) = self.panel_rect()?;
        if !self.panel.contains(x, y) || x < px || x > px + pw {
            return None;
        }
        let s = self.scale;
        let (x, y) = ((x - px) / s, (y - py + self.m.scroll.value) / s);
        self.laid.spots.iter().position(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
    }

    /// Draw the magnifier, the text and the selection, and place the caret.
    pub fn draw(&mut self, field: &Field) -> Result<()> {
        let s = self.scale;
        let (_, _, _, h) = self.rect();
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

        let p = self.palette;
        let scroll = self.scroll;
        let round = self.round.clone();
        let prompt = self.prompt.clone();
        let placeholder = if field.is_empty() { Some(self.layout_for(&prompt.text.encode_utf16().collect::<Vec<_>>())?) } else { None };
        // The keys that lead to a view, at the bar's own end.
        let keys = match self.fonts.as_ref() {
            Some(f) if field.is_empty() && !prompt.keys.is_empty() => Some((prompt.keys.encode_utf16().collect::<Vec<u16>>(), f.detail.clone())),
            _ => None,
        };
        let end = if self.buds_out() { BAR_W - BUDS_W } else { BAR_W } - TEXT_RIGHT;
        paint(&self.field.surface, |dc| unsafe {
            let secondary = dc.CreateSolidColorBrush(&p.secondary, None)?;
            if prompt.sign != Sign::Search {
                signs::glyph(dc, prompt.sign, &secondary, ICON_X * s, h / 2.0, 0.92 * s)?;
            } else {
                // The magnifier: a ring and a handle, SF Symbols' proportions.
                let r = 7.2 * s;
                let (mx, my) = (ICON_X * s - 1.6 * s, h / 2.0 - 1.6 * s);
                dc.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: mx, y: my }, radiusX: r, radiusY: r }, &secondary, 2.1 * s, &round);
                let d = std::f32::consts::FRAC_1_SQRT_2;
                dc.DrawLine(
                    D2D_POINT_2F { x: mx + r * d + 0.8 * s, y: my + r * d + 0.8 * s },
                    D2D_POINT_2F { x: mx + (r + 5.6 * s) * d + 0.8 * s, y: my + (r + 5.6 * s) * d + 0.8 * s },
                    &secondary,
                    2.4 * s,
                    &round,
                );
            }
            if let Some((t, f)) = &keys {
                let soft = dc.CreateSolidColorBrush(&p.placeholder, None)?;
                dc.DrawText(t, f, &D2D_RECT_F { left: (end - 120.0) * s, top: 0.0, right: end * s, bottom: h }, &soft, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            }

            dc.PushAxisAlignedClip(&D2D_RECT_F { left, top: 0.0, right: left + width, bottom: h }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let origin = D2D_POINT_2F { x: left - scroll, y: 0.0 };
            if let Some(ph) = &placeholder {
                let brush = dc.CreateSolidColorBrush(&p.placeholder, None)?;
                dc.DrawTextLayout(origin, ph, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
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
            Ok(())
        })?;

        // The caret: hidden while text is selected, as on a Mac.
        let caret_h = (FONT * 1.2 * s).round();
        let x = (left + cx - scroll - CARET_W * s / 2.0).round();
        let y = (cm.top + (cm.height - caret_h) / 2.0).round().max(0.0).min(h - caret_h);
        self.caret.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.caret.SetIsVisible(!field.has_selection())?;
        Ok(())
    }

    /// Show the panel `h` logical px tall (0 hides it). True if its size changed.
    fn place_panel(&mut self, h: f32) -> Result<bool> {
        if (h - self.panel_h).abs() < 0.01 {
            return Ok(false);
        }
        let was = self.panel_h;
        self.panel_h = h;
        let m = &mut self.m;
        if h > 0.0 {
            if !m.panel_on || m.panel_leaving {
                if !m.panel_on {
                    // Pour out of the bar: start tucked under it, as tall as
                    // the bar, and flow down to size.
                    m.panel_grow.launch(BAR_H, h);
                    m.panel_drop.launch(-(BAR_H + GAP) + 6.0, 0.0);
                    m.highlight_on = false;
                }
                m.panel_grow.tune(PANEL_GROW.0, PANEL_GROW.1);
                m.panel_drop.tune(PANEL_DROP.0, PANEL_DROP.1);
                m.panel_on = true;
                m.panel_leaving = false;
                self.panel.show(true)?;
                fade(&self.compositor, &self.panel.content, 0.0, 1.0, 170.0, 60.0)?;
            }
            m.panel_grow.target = h;
            m.panel_drop.target = 0.0;
        } else if m.panel_on && was > 0.0 {
            // Back into the bar it came from, all the way under it.
            m.panel_leaving = true;
            m.highlight_on = false;
            m.panel_grow.tune(LEAVE.0, LEAVE.1);
            m.panel_drop.tune(LEAVE.0, LEAVE.1);
            m.panel_grow.target = BAR_H - 2.0 * TUCKED - 4.0;
            m.panel_drop.target = -(BAR_H + GAP) + TUCKED + 2.0;
            fade(&self.compositor, &self.panel.content, 1.0, 0.0, 90.0, 0.0)?;
        }
        if !self.motion {
            self.m.settle();
        }
        self.apply()?;
        Ok(true)
    }

    /// Show the card `h` logical px tall (0 hides it). True if its size changed.
    fn place_card(&mut self, h: f32) -> Result<bool> {
        if (h - self.card_h).abs() < 0.01 {
            return Ok(false);
        }
        let was = self.card_h;
        self.card_h = h;
        let m = &mut self.m;
        if h > 0.0 {
            if !m.card_on || m.card_leaving {
                if !m.card_on {
                    // Flow out from under the panel's side.
                    m.card_slide.launch(-PREVIEW_W * 0.42, 0.0);
                    m.card_grow.launch((self.panel_h * 0.7).max(BAR_H), h);
                }
                m.card_grow.tune(CARD_GROW.0, CARD_GROW.1);
                m.card_slide.tune(CARD_SLIDE.0, CARD_SLIDE.1);
                m.card_on = true;
                m.card_leaving = false;
                self.card.show(true)?;
                fade(&self.compositor, &self.card.content, 0.0, 1.0, 160.0, 70.0)?;
            }
            m.card_grow.target = h;
            m.card_slide.target = 0.0;
        } else if m.card_on && was > 0.0 {
            // Back under the results, all the way.
            m.card_leaving = true;
            m.card_grow.tune(LEAVE.0, LEAVE.1);
            m.card_slide.tune(LEAVE.0, LEAVE.1);
            m.card_slide.target = -(PREVIEW_W + GAP + TUCKED + 4.0);
            m.card_grow.target = (self.panel_h - 2.0 * TUCKED).max(BAR_H);
            self.shown_card = None;
            fade(&self.compositor, &self.card.content, 1.0, 0.0, 80.0, 0.0)?;
        }
        if !self.motion {
            self.m.settle();
        }
        self.apply()?;
        Ok(true)
    }

    /// Whether anything shown is still on its way.
    pub fn moving(&self) -> bool {
        self.m.moving()
    }

    /// Move everything on by `dt` seconds. True while still moving.
    pub fn step(&mut self, dt: f32) -> Result<bool> {
        self.m.step(dt);
        // A leaving piece goes as soon as it's covered, not when its spring
        // has quite finished (that last stretch only shows as a hang).
        let m = &self.m;
        let panel_covered = GAP + m.panel_drop.value + m.panel_grow.value <= -TUCKED;
        let card_covered = GAP + m.card_slide.value + PREVIEW_W <= -TUCKED && m.card_grow.value <= self.panel_h.max(BAR_H) - TUCKED + 0.5;
        if self.m.panel_leaving && (panel_covered || !self.m.panel_grow.moving() && !self.m.panel_drop.moving()) {
            self.m.panel_on = false;
            self.m.panel_leaving = false;
            self.panel.show(false)?;
        }
        if self.m.card_leaving && (card_covered || !self.m.panel_on || !self.m.card_slide.moving() && !self.m.card_grow.moving()) {
            self.m.card_on = false;
            self.m.card_leaving = false;
            self.card.show(false)?;
        }
        self.apply()?;
        Ok(self.m.moving())
    }

    /// Everything where it's going, at once (Reduce Motion).
    pub fn set_motion(&mut self, motion: bool) {
        self.motion = motion;
    }

    /// Closed: next time, pieces pour out again.
    pub fn reset_motion(&mut self) -> Result<()> {
        self.panel_h = 0.0;
        self.card_h = 0.0;
        self.shown_card = None;
        self.m = Motion::new();
        self.laid = Laid::default();
        self.panel.show(false)?;
        self.card.show(false)?;
        for b in &self.buds {
            b.show(false)?;
        }
        self.hot = None;
        // A view's long picture isn't needed again until it is.
        let usual = usual_h() * self.scale;
        if self.panel.surface.Size().map(|s| s.Height > usual + 2.0).unwrap_or(false) {
            self.panel.shown = None;
            self.panel.hold(&self.compositor, &self.graphics, (BAR_W * self.scale, usual))?;
        }
        self.highlight.SetIsVisible(false)
    }

    /// Put the slabs and the highlight where the motion has them now.
    fn apply(&mut self) -> Result<()> {
        let s = self.scale;
        if s <= 0.0 {
            return Ok(());
        }
        let (x, y, w, h) = self.rect();
        self.field.set_rect(&self.compositor, &self.graphics, x, y, w, h, h / 2.0, s, (BAR_W * s, h))?;
        let out = self.bud_rects();
        for (i, b) in self.buds.iter_mut().enumerate() {
            match out.iter().find(|o| o.0 == i) {
                Some(&(_, x, y, size)) => {
                    b.set_rect(&self.compositor, &self.graphics, x, y, size, size, size / 2.0, s, (BUD * s, BUD * s))?;
                    // Its picture comes as it leaves the bar.
                    b.content.SetOpacity(((bud_free(i, self.m.buds.value) - 0.45) / 0.4).clamp(0.0, 1.0))?;
                    b.show(true)?;
                }
                None => b.show(false)?,
            }
        }
        let usual = usual_h() * s;
        if let Some((x, y, w, h)) = self.panel_rect() {
            let need = (self.laid.height * s).clamp(usual, TALLEST).max(h);
            self.panel.set_rect(&self.compositor, &self.graphics, x, y, w, h, PANEL_RADIUS * s, s, (w, need))?;
            self.panel.scroll_to(self.m.scroll.value)?;
        }
        if let Some((x, y, w, h)) = self.card_rect() {
            self.card.set_rect(&self.compositor, &self.graphics, x, y, w, h, PANEL_RADIUS * s, s, (w, usual.max(h)))?;
        }
        // The highlight stretches a little as it moves, like a drop.
        let m = &self.m;
        if m.highlight_on && m.panel_on {
            let (tall, wide) = ((m.highlight_y.velocity.abs() * 0.012).min(8.0 * s), (m.highlight_x.velocity.abs() * 0.012).min(8.0 * s));
            let (sw, sh, r) = self.highlight_size;
            let (w, h) = (sw * s + wide, sh * s + tall);
            self.highlight.SetOffset(Vector3 { X: m.highlight_x.value - wide / 2.0, Y: m.highlight_y.value - tall / 2.0 - m.scroll.value.round(), Z: 0.0 })?;
            self.highlight.SetSize(Vector2 { X: w, Y: h })?;
            self.highlight_clip.SetSize(Vector2 { X: w, Y: h })?;
            self.highlight_clip.SetCornerRadius(Vector2 { X: r * s, Y: r * s })?;
            self.highlight.SetIsVisible(true)?;
        } else {
            self.highlight.SetIsVisible(false)?;
        }
        Ok(())
    }

    /// Search has been closed a while: the big pictures of the views go.
    pub fn tidy(&mut self) {
        let row = (ICON * self.scale).round() as u32;
        self.bitmaps.retain(|(_, size), _| *size == row);
        self.icon_pixels.retain(|(_, size), _| *size == row);
    }

    /// Icons look another way now: ask for them again when they're shown.
    pub fn restyle(&mut self) {
        self.bitmaps.retain(|(icon, _), _| crate::style::app_key(icon).is_none());
        self.icon_pixels.clear();
        // The list as it is needs drawing again too.
        self.drawn = None;
    }

    /// An icon or picture arrived from the worker.
    pub fn add_icon(&mut self, pixels: Pixels) {
        self.fresh.insert(pixels.icon.clone());
        self.icon_pixels.insert((pixels.icon.clone(), pixels.size), pixels);
    }

    fn bitmap(&mut self, dc: &ID2D1DeviceContext, icon: &Icon, size: u32, missing: &mut Vec<(Icon, u32)>) -> Option<ID2D1Bitmap1> {
        let key = (icon.clone(), size);
        if let Some(b) = self.bitmaps.get(&key) {
            return b.clone();
        }
        // What was copied can go, and another take its number.
        if !matches!(icon, Icon::Clip(_)) && self.bitmaps.len() > 600 {
            self.bitmaps.clear();
        }
        let Some(px) = self.icon_pixels.remove(&key) else {
            missing.push(key);
            return None;
        };
        let made = (!px.bgra.is_empty())
            .then(|| unsafe {
                dc.CreateBitmap2(
                    D2D_SIZE_U { width: px.size, height: px.size },
                    Some(px.bgra.as_ptr() as *const _),
                    px.size * 4,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    },
                )
                .ok()
            })
            .flatten();
        self.bitmaps.insert(key, made.clone());
        made
    }

    /// Draw `results` in the panel with `selected` highlighted, showing or
    /// hiding the panel as needed; `follow`: scroll to the chosen one.
    /// Returns whether the panel changed size (the window must follow) and
    /// the icons still to load.
    pub fn draw_results(&mut self, results: &Results, selected: usize, follow: bool) -> Result<(bool, Vec<(Icon, u32)>)> {
        let laid = lay_out(results);
        let height = if results.len() > 0 && laid.height > usual_h() { VIEW_H } else { laid.height };
        let s = self.scale;
        // The highlight glides to the chosen one; with new results it's
        // simply there, and the list back at its top.
        let signature = results_signature(results);
        let new = self.m.signature != signature;
        self.m.signature = signature;
        self.laid = laid;
        let resized = self.place_panel(height)?;
        let mut missing = Vec::new();
        if self.panel_h <= 0.0 {
            return Ok((resized, missing));
        }
        let most = self.most_scroll();
        if new {
            self.m.scroll.snap(0.0);
        }
        if let Some(spot) = self.laid.spots.get(selected).copied() {
            if follow {
                // A little beyond it, and its heading if it's first.
                let first = self.laid.headings.iter().any(|h| (h.1 + HEADER_H - spot.y).abs() < 1.0);
                let top = (spot.y - PANEL_PAD - if first { HEADER_H } else { 0.0 }) * s;
                let bottom = (spot.y + spot.h + PANEL_PAD - self.panel_h) * s;
                let at = self.m.scroll.target;
                self.m.scroll.target = if at > top { top } else { at.max(bottom) };
            }
            let m = &mut self.m;
            let size = (spot.w, spot.h, if spot.h == CELL_H { CELL_RADIUS } else { ROW_RADIUS });
            if !m.highlight_on || new || !self.motion || size != self.highlight_size {
                m.highlight_x.snap(spot.x * s);
                m.highlight_y.snap(spot.y * s);
            } else {
                m.highlight_x.target = spot.x * s;
                m.highlight_y.target = spot.y * s;
            }
            self.highlight_size = size;
            m.highlight_on = true;
        } else {
            self.m.highlight_on = false;
        }
        self.m.scroll.target = self.m.scroll.target.clamp(0.0, most);
        if !self.motion {
            self.m.settle();
        }
        self.apply()?;

        // Of the same list, only the results that changed are drawn again:
        // there can be hundreds.
        let whole = whole_signature(results);
        let part: Option<Vec<usize>> = match self.drawn {
            Some((w, was)) if w == whole && !self.panel.blank => {
                let icon_came = |i: usize| results.hit(i).and_then(|h| h.icon.as_ref()).is_some_and(|ic| self.fresh.contains(ic));
                let changed = |i: usize| (was != selected && (i == was || i == selected)) || (!self.fresh.is_empty() && icon_came(i));
                Some((0..self.laid.spots.len()).filter(|&i| changed(i)).collect())
            }
            _ => None,
        };
        self.drawn = Some((whole, selected));
        self.panel.blank = false;
        self.fresh.clear();
        let parts: Vec<Option<usize>> = match part {
            Some(list) if list.len() <= 24 => list.into_iter().map(Some).collect(),
            _ => vec![None],
        };
        for only in parts {
            self.draw_list(results, selected, only, &mut missing)?;
        }
        Ok((resized, missing))
    }

    /// The panel's picture, or just one result of it.
    fn draw_list(&mut self, results: &Results, selected: usize, only: Option<usize>, missing: &mut Vec<(Icon, u32)>) -> Result<()> {
        let p = self.palette;
        let s = self.scale;
        let w = BAR_W * s;
        let Some(fonts) = self.fonts.as_ref() else { return Ok(()) };
        let (title_f, detail_f, header_f, cell_f, key_f, note_f) = (fonts.title.clone(), fonts.detail.clone(), fonts.header.clone(), fonts.cell.clone(), fonts.key.clone(), fonts.note.clone());
        let surface = self.panel.surface.clone();
        let laid = self.laid.clone();
        let row_px = (ICON * s).round();
        let cell_px = (CELL_ICON * s).round();
        let spot = only.and_then(|i| laid.spots.get(i).copied());
        let draw = |dc: &ID2D1DeviceContext| {
            let which: Vec<(usize, Spot)> = laid.spots.iter().copied().enumerate().filter(|(i, _)| only.map_or(true, |o| o == *i)).collect();
            // Icons first, made into bitmaps (they belong to the device, so
            // any drawing context can make them).
            let mut icons: Vec<Option<ID2D1Bitmap1>> = Vec::new();
            for (i, spot) in &which {
                let icon = results.hit(*i).and_then(|h| h.icon.clone()).filter(|ic| !matches!(ic, Icon::Sign(_) | Icon::Own));
                let size = if spot.h == CELL_H { cell_px } else { row_px } as u32;
                icons.push(icon.and_then(|ic| self.bitmap(dc, &ic, size, missing)));
            }
            unsafe {
                let label = dc.CreateSolidColorBrush(&p.label, None)?;
                let secondary = dc.CreateSolidColorBrush(&p.secondary, None)?;
                let white = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;
                let white_soft = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.78), None)?;
                let placeholder = dc.CreateSolidColorBrush(&p.placeholder, None)?;
                let text = |t: &str, f: &IDWriteTextFormat, l: f32, t0: f32, r: f32, b: f32, ink: &ID2D1SolidColorBrush| {
                    let t: Vec<u16> = t.encode_utf16().collect();
                    dc.DrawText(&t, f, &D2D_RECT_F { left: l * s, top: t0 * s, right: r * s, bottom: b * s }, ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
                };
                if laid.spots.is_empty() {
                    text(&results.note, &note_f, ROW_ICON_X, 0.0, BAR_W - ROW_ICON_X, NOTE_H, &secondary);
                    return Ok(());
                }
                for (title, top) in laid.headings.iter().filter(|_| only.is_none()) {
                    text(title, &header_f, ROW_ICON_X, top + 4.0, BAR_W - ROW_RIGHT, top + HEADER_H, &secondary);
                }
                for ((i, spot), icon) in which.into_iter().zip(&icons) {
                    let Some(hit) = results.hit(i) else { continue };
                    let chosen = i == selected;
                    let cell = spot.h == CELL_H;
                    let px = if cell { cell_px } else { row_px };
                    let (ix, iy) = if cell { (((spot.x + spot.w / 2.0) * s - px / 2.0).round(), ((spot.y + 9.0) * s).round()) } else { ((ROW_ICON_X * s).round(), ((spot.y + ROW_H / 2.0) * s - px / 2.0).round()) };
                    let dest = D2D_RECT_F { left: ix, top: iy, right: ix + px, bottom: iy + px };
                    // Rows without a picture (menus) start their text at the edge.
                    match (icon, &hit.icon) {
                        (_, Some(Icon::Sign(sign))) => signs::icon(dc, *sign, ix, iy, px)?,
                        (Some(bmp), _) => dc.DrawBitmap(bmp, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                        (None, Some(_)) => dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: dest, radiusX: px * 0.225, radiusY: px * 0.225 }, &placeholder),
                        (None, None) => {}
                    }
                    let (ink, soft) = if chosen { (&white, &white_soft) } else { (&label, &secondary) };
                    if cell {
                        text(&hit.title, &cell_f, spot.x + 5.0, spot.y + 9.0 + CELL_ICON + 4.0, spot.x + spot.w - 5.0, spot.y + 9.0 + CELL_ICON + 24.0, ink);
                        continue;
                    }
                    let mut right = w / s - ROW_RIGHT;
                    if !hit.keys.is_empty() {
                        // A key cap: its letters in a faint box.
                        let kw = 15.0 + 7.6 * hit.keys.chars().count() as f32;
                        let (t, b) = (spot.y + ROW_H / 2.0 - 10.5, spot.y + ROW_H / 2.0 + 10.5);
                        let cap = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: (right - kw) * s, top: t * s, right: right * s, bottom: b * s }, radiusX: 6.0 * s, radiusY: 6.0 * s };
                        dc.DrawRoundedRectangle(&cap, if chosen { &white_soft } else { &placeholder }, 1.0 * s, None);
                        text(&hit.keys, &key_f, right - kw, t, right, b, soft);
                        right -= kw + 8.0;
                    }
                    let detail_w = if hit.detail.is_empty() { 0.0 } else { 130.0 };
                    let from = if hit.icon.is_some() { ROW_TEXT_X } else { ROW_ICON_X };
                    text(&hit.title, &title_f, from, spot.y, right - detail_w - 8.0, spot.y + ROW_H, ink);
                    if detail_w > 0.0 {
                        text(&hit.detail, &detail_f, right - detail_w, spot.y, right, spot.y + ROW_H, soft);
                    }
                }
            }
            Ok(())
        };
        match spot {
            Some(r) => {
                let part = RECT { left: (r.x * s).floor() as i32, top: (r.y * s).floor() as i32, right: ((r.x + r.w) * s).ceil() as i32, bottom: ((r.y + r.h) * s).ceil() as i32 };
                paint_part(&surface, part, draw)
            }
            None => paint(&surface, draw),
        }
    }

    /// Show `card` beside the results (None hides it), at least as tall as
    /// the results. Returns whether the window must change size and the
    /// pictures still to load.
    pub fn draw_card(&mut self, card: Option<&Card>) -> Result<(bool, Vec<(Icon, u32)>)> {
        let mut missing = Vec::new();
        let want = match card {
            Some(c) if self.panel_h > 0.0 => self.panel_h.max(CARD_MIN_H).max(card_height(c)),
            _ => 0.0,
        };
        let resized = self.place_card(want)?;
        let Some(card) = card.filter(|_| want > 0.0) else { return Ok((resized, missing)) };
        let s = self.scale;
        let p = self.palette;
        let Some(fonts) = self.fonts.as_ref() else { return Ok((resized, missing)) };
        let f = (fonts.card_title.clone(), fonts.card_kind.clone(), fonts.fact_label.clone(), fonts.fact_value.clone(), if card.prose { fonts.prose.clone() } else { fonts.mono.clone() }, fonts.big.clone());
        let surface = self.card.surface.clone();
        let (w, h) = (PREVIEW_W * s, self.card_h * s);
        let pad = CARD_PAD * s;
        let dwrite = self.dwrite.clone();
        paint(&surface, |dc| unsafe {
            let label = dc.CreateSolidColorBrush(&p.label, None)?;
            let secondary = dc.CreateSolidColorBrush(&p.secondary, None)?;
            let well = dc.CreateSolidColorBrush(&if p.dark { rgba(0.0, 0.0, 0.0, 0.22) } else { rgba(1.0, 1.0, 1.0, 0.5) }, None)?;
            let mut y = pad;
            // The picture: a thumbnail, a big icon, a text file's first
            // lines or the calculator's answer.
            if let Some(text) = &card.text {
                let area = D2D_RECT_F { left: pad, top: y, right: w - pad, bottom: y + 180.0 * s };
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: area, radiusX: 12.0 * s, radiusY: 12.0 * s }, &well);
                dc.PushAxisAlignedClip(&D2D_RECT_F { left: area.left + 10.0 * s, top: area.top + 8.0 * s, right: area.right - 8.0 * s, bottom: area.bottom - 8.0 * s }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                let t: Vec<u16> = text.encode_utf16().collect();
                let layout = dwrite.CreateTextLayout(&t, &f.4, area.right - area.left - 18.0 * s, area.bottom - area.top - 16.0 * s)?;
                dc.DrawTextLayout(D2D_POINT_2F { x: area.left + 10.0 * s, y: area.top + 8.0 * s }, &layout, &label, D2D1_DRAW_TEXT_OPTIONS_NONE);
                dc.PopAxisAlignedClip();
                y = area.bottom + 16.0 * s;
            } else if let Some(big) = &card.big {
                let t: Vec<u16> = big.encode_utf16().collect();
                let rect = D2D_RECT_F { left: pad, top: y, right: w - pad, bottom: y + 120.0 * s };
                dc.DrawText(&t, &f.5, &rect, &label, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                y = rect.bottom + 8.0 * s;
            } else if let Some((icon, size)) = &card.image {
                let px = (size * s).round();
                let x = ((w - px) / 2.0).round();
                let dest = D2D_RECT_F { left: x, top: y.round(), right: x + px, bottom: y.round() + px };
                if let Icon::Sign(sign) = icon {
                    signs::icon(dc, *sign, dest.left, dest.top, px)?;
                } else if let Some(bmp) = self.bitmap(dc, icon, px as u32, &mut missing) {
                    dc.DrawBitmap(&bmp, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
                y = dest.bottom + 16.0 * s;
            }
            // The name, up to two lines, and its kind.
            if !card.title.is_empty() {
                let t: Vec<u16> = card.title.encode_utf16().collect();
                let layout = dwrite.CreateTextLayout(&t, &f.0, w - 2.0 * pad, 46.0 * s)?;
                layout.SetMaxHeight(46.0 * s)?;
                let mut m = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut m)?;
                dc.PushAxisAlignedClip(&D2D_RECT_F { left: pad, top: y, right: w - pad, bottom: y + 46.0 * s }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                dc.DrawTextLayout(D2D_POINT_2F { x: pad, y }, &layout, &label, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                dc.PopAxisAlignedClip();
                y += m.height.min(46.0 * s) + 2.0 * s;
            }
            if !card.kind.is_empty() {
                let t: Vec<u16> = card.kind.encode_utf16().collect();
                dc.DrawText(&t, &f.1, &D2D_RECT_F { left: pad, top: y, right: w - pad, bottom: y + 20.0 * s }, &secondary, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                y += 20.0 * s;
            }
            // The facts, as in Get Info: labels right-aligned, values after.
            y += 12.0 * s;
            let split = pad + FACT_LABEL_W * s;
            for (k, v) in &card.facts {
                if y + FACT_H * s > h - pad / 2.0 {
                    break;
                }
                let kt: Vec<u16> = k.encode_utf16().collect();
                let vt: Vec<u16> = v.encode_utf16().collect();
                dc.DrawText(&kt, &f.2, &D2D_RECT_F { left: pad, top: y, right: split, bottom: y + FACT_H * s }, &secondary, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                dc.DrawText(&vt, &f.3, &D2D_RECT_F { left: split + 8.0 * s, top: y, right: w - pad, bottom: y + FACT_H * s }, &label, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                y += FACT_H * s;
            }
            Ok(())
        })?;
        self.shown_card = Some(card.clone());
        Ok((resized, missing))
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
        self.whole.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
        match scale {
            Some((from, to, ms)) => {
                let grow = self.compositor.CreateVector3KeyFrameAnimation()?;
                grow.InsertKeyFrame(0.0, Vector3 { X: from, Y: from, Z: 1.0 })?;
                grow.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: to, Y: to, Z: 1.0 }, ease)?;
                grow.SetDuration(timespan(ms))?;
                self.whole.StartAnimation(&HSTRING::from("Scale"), &grow)?;
            }
            None => {
                self.whole.StopAnimation(&HSTRING::from("Scale"))?;
                self.whole.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
            }
        }
        Ok(())
    }

    /// Shown but invisible, until `appear`.
    pub fn hold_hidden(&self) -> Result<()> {
        self.whole.StopAnimation(&HSTRING::from("Opacity"))?;
        self.whole.SetOpacity(0.0)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{Action, Hit, Section};

    fn hits(n: usize) -> Vec<Hit> {
        (0..n).map(|i| Hit { title: format!("{i}"), detail: String::new(), icon: None, action: Action::Menu(i), keys: String::new() }).collect()
    }

    fn results(parts: &[(usize, bool)]) -> Results {
        Results { sections: parts.iter().map(|p| Section { title: "x".into(), hits: hits(p.0), grid: p.1 }).collect(), note: String::new() }
    }

    #[test]
    fn rows_stay_as_tall_as_they_were() {
        let l = lay_out(&results(&[(1, false), (3, false)]));
        assert_eq!(l.height, 2.0 * PANEL_PAD + 2.0 * HEADER_H + 4.0 * ROW_H);
        assert_eq!(l.spots.len(), 4);
        assert_eq!(l.spots[1].y, PANEL_PAD + 2.0 * HEADER_H + ROW_H);
        assert!(l.height <= usual_h());
        assert_eq!(lay_out(&Results::default()).height, 0.0);
        assert_eq!(lay_out(&Results { note: "No Results".into(), ..Default::default() }).height, NOTE_H);
    }

    #[test]
    fn icons_stand_side_by_side() {
        let l = lay_out(&results(&[(3, true), (ACROSS + 2, true)]));
        assert_eq!(l.spots.len(), ACROSS + 5);
        assert!((l.spots[ACROSS - 1 + 3].x + l.spots[0].w - (BAR_W - ROW_INSET)).abs() < 0.01, "a full row fills the panel");
        // Down from the third of three to the third of the next group, then
        // to the last of a short row, and up again.
        assert_eq!(next_line(&l.spots, 2, true), 3 + 2);
        assert_eq!(next_line(&l.spots, 3 + 5, true), 3 + ACROSS + 1);
        assert_eq!(next_line(&l.spots, 3 + ACROSS, false), 3);
        assert_eq!(next_line(&l.spots, 3 + ACROSS, true), 3 + ACROSS, "nothing below");
        assert_eq!(next_line(&l.spots, 0, false), 0);
    }

    #[test]
    fn buttons_come_off_one_after_another() {
        assert!((0..BUDS).all(|i| bud_free(i, 0.0) == 0.0));
        assert!((0..BUDS).all(|i| bud_free(i, 1.0) == 1.0));
        let half: Vec<f32> = (0..BUDS).map(|i| bud_free(i, 0.5)).collect();
        assert_eq!((half[0], half[3]), (0.0, 1.0), "the last one first");
    }
}
