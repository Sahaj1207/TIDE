//! The Dock, drawn by Windows' compositor: a slab of glass along the bottom
//! of the screen with the apps' icons on it.
//!
//! As on a Mac: icons grow under the pointer, their neighbours less, and
//! the glass widens to make room (the icon under the pointer stays under
//! it); the app's name shows above the icon pointed at; a dot under an icon
//! means the app is open; an app's icon bounces while it starts, and when
//! it wants attention. Icons that come, go or change places move smoothly.
//! The whole Dock can slide off the bottom of the screen and back.
//!
//! Every icon is its own visual drawn once (at rest size and at full
//! magnification), so motion only moves and sizes visuals: nothing is
//! redrawn while the pointer moves.
//!
//! The proportions, the magnification curve and the slide's timing were
//! measured from a recording of a MacBook (docs/mac-dock-research.md).
//! Sizes are Mac points, times the display scale.

use crate::bar::Palette;
use crate::index::{Icon, Pixels};
use crate::kit::{ease_in_out, paint, rgba, timespan, Kit, ShadowShape};
use crate::spring::Spring;
use std::collections::HashMap;
use windows::core::{w, ComInterface, Result, HSTRING};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Apple's icon grid: the rounded square is 824 of the picture's 1024.
/// Every icon's drawn part fills that, whatever margin Windows drew it
/// with, so all look one size.
const BODY: f32 = 824.0 / 1024.0;
/// A minimized window's app badge, of the icon's size.
const BADGE: f32 = 0.44;
/// How many icons to each side the growing reaches.
const REACH: f32 = 3.5;
/// Under the glass, to the bottom of the screen (it floats, as macOS 26's).
pub const BOTTOM_GAP: f32 = 4.0;
/// The window: tall enough for the biggest Dock with its icons fully grown
/// and a name above, so changing the size never resizes it.
pub const WINDOW_H: f32 = 320.0;
/// What a launch bounce rises, of an icon's size, and how long it lasts.
const BOUNCE_H: f32 = 0.47;
const BOUNCE_S: f32 = 0.62;
/// An app asking for attention jumps higher, three times.
const ATTENTION_H: f32 = 0.7;
/// Launch bounces stop after this long whatever happens.
pub const BOUNCE_LIMIT_S: f32 = 10.0;
/// The name above an icon: a capsule with a tail pointing at it.
const LABEL_H: f32 = 23.0;
const LABEL_PAD: f32 = 12.0;
const LABEL_SIZE: f32 = 13.0;
const TAIL_H: f32 = 7.0;
const TAIL_W: f32 = 9.0;
/// The tail's tip: above the grown icon, and above the glass at least.
const TIP_OVER_ICON: f32 = 17.0;
const TIP_OVER_GLASS: f32 = 13.0;
/// The name goes away over this long.
const LABEL_FADE_S: f32 = 0.12;
/// Sliding off the screen or back, start to end.
const SLIDE_S: f32 = 0.22;
/// The most of the screen's width the Dock takes; more apps shrink it.
const WIDEST: f32 = 0.97;

const AMOUNT: (f32, f32) = (0.2, 1.0);
const PRESENCE: (f32, f32) = (0.35, 1.0);
const SHIFT: (f32, f32) = (0.32, 1.0);

/// The Dock's measures for a chosen icon size. On the measured Mac: 68.5
/// from icon to icon, 83 tall, 15-16 around the icons on every side, and 30
/// more where a divider stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// An icon's square.
    pub icon: f32,
    /// From one icon's centre to the next.
    pub pitch: f32,
    /// From the glass's ends to the first and last icons' room.
    pub pad_x: f32,
    /// From the glass's top to the icons' squares.
    pub top: f32,
    pub height: f32,
    pub radius: f32,
    pub divider: f32,
    /// The pointed-at icon's size, times its rest size.
    pub peak: f32,
    /// The dot under an open app, and its centre above the glass's bottom.
    dot: f32,
    dot_y: f32,
}

impl Metrics {
    pub fn new(size: f32, peak: f32) -> Metrics {
        let k = size / 64.0;
        Metrics {
            icon: size,
            pitch: 68.5 * k,
            pad_x: 7.25 * k,
            top: 9.5 * k,
            height: 83.0 * k,
            radius: 26.0 * k,
            divider: 30.0 * k,
            peak: peak.max(1.0),
            dot: (4.0 * k).max(3.0),
            dot_y: 5.6 * k,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    App,
    /// A minimized window, as a small picture of itself.
    Window,
    Divider,
}

/// What a tile shows; the Dock keeps the rest (its visuals and motion).
#[derive(Clone, Debug, PartialEq)]
pub struct TileInfo {
    pub key: String,
    pub kind: Kind,
    pub name: String,
    pub icon: Option<Icon>,
    pub running: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum BounceKind {
    Launch,
    Attention,
}

struct Bounce {
    kind: BounceKind,
    t: f32,
    /// Stop at the end of the current jump.
    stop: bool,
    /// Or after this many.
    most: u32,
}

impl Bounce {
    /// How high it is now, 0 to 1 of its jump: a ball's arc, up fast,
    /// slowing, then falling back.
    fn arc(&self) -> f32 {
        let u = (self.t / BOUNCE_S).fract();
        4.0 * u * (1.0 - u)
    }

    fn jumps(&self) -> u32 {
        (self.t / BOUNCE_S) as u32
    }
}

/// The slide off the bottom of the screen: 1 = in place, 0 = gone.
struct Slide {
    from: f32,
    to: f32,
    t: f32,
    len: f32,
}

impl Slide {
    fn at(&self) -> f32 {
        if self.len <= 0.0 || self.t >= self.len {
            self.to
        } else {
            self.from + (self.to - self.from) * ease_in_out(self.t / self.len)
        }
    }

    fn go(&mut self, to: f32, motion: bool) {
        if to != self.to {
            let now = self.at();
            *self = Slide { from: now, to, t: 0.0, len: if motion { SLIDE_S * (to - now).abs() } else { 0.0 } };
        }
    }

    fn moving(&self) -> bool {
        self.t < self.len
    }
}

struct Tile {
    info: TileInfo,
    presence: Spring,
    /// Still on its way from where it was (points): along and above.
    shift: Spring,
    rise: Spring,
    leaving: bool,
    icon: SpriteVisual,
    brush: CompositionSurfaceBrush,
    /// The darkening while pressed: the icon's own shape, in black.
    press: SpriteVisual,
    press_mask: CompositionSurfaceBrush,
    dot: SpriteVisual,
    /// The pictures drawn so far and their size in px: (rest, magnified).
    small: Option<(u32, CompositionDrawingSurface)>,
    big: Option<(u32, CompositionDrawingSurface)>,
    /// What the icon shows now.
    shown: Shown,
    bounce: Option<Bounce>,
    /// A minimized window's picture: its width over its height.
    aspect: Option<f32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Nothing,
    Small(u32),
    Big(u32),
    Placeholder,
}

/// A minimized window's picture: its place, px in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Mini {
    pub key: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub opacity: f32,
}

/// The largest box of `aspect` in the middle of a square: (left, top,
/// width, height).
fn inside_square(left: f32, top: f32, side: f32, aspect: f32) -> (f32, f32, f32, f32) {
    let (w, h) = if aspect >= 1.0 { (side, side / aspect) } else { (side * aspect, side) };
    (left + (side - w) / 2.0, top + (side - h) / 2.0, w, h)
}

/// Where a tile is now, px in the window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spot {
    pub left: f32,
    pub width: f32,
}

/// The magnification for a tile centred `d` points from the pointer: a
/// raised cosine, full under the pointer and nothing `REACH` icons away.
pub fn growth(d: f32, m: &Metrics, amount: f32) -> f32 {
    let x = d.abs() / (m.pitch * REACH);
    if x >= 1.0 {
        return 1.0;
    }
    let bell = 0.5 * (1.0 + (x * std::f32::consts::PI).cos());
    1.0 + (m.peak - 1.0) * amount * bell
}

/// Lay out tiles, each (its room at rest, how much of that is an icon that
/// grows), with the pointer at `pointer` (points from the glass's left end
/// at rest), grown by `amount`. The gaps between icons don't grow, only the
/// icons. Returns each tile's (left, width, scale) and the glass's left and
/// right ends, all in points from the rest left end. The extra room splits
/// so the point under the pointer stays put.
pub fn lay_out(tiles: &[(f32, f32)], m: &Metrics, pointer: f32, amount: f32) -> (Vec<(f32, f32, f32)>, f32, f32) {
    let rest_w: f32 = 2.0 * m.pad_x + tiles.iter().map(|t| t.0).sum::<f32>();
    let mut x = m.pad_x;
    let mut grown = Vec::with_capacity(tiles.len());
    let (mut left_extra, mut total_extra) = (0.0, 0.0);
    for &(w, icon) in tiles {
        let s = if icon > 0.0 && amount > 0.0 { growth(x + w / 2.0 - pointer, m, amount) } else { 1.0 };
        let extra = icon * (s - 1.0);
        if pointer >= x + w {
            left_extra += extra;
        } else if pointer > x {
            left_extra += extra * (pointer - x) / w;
        }
        total_extra += extra;
        grown.push((w + extra, s));
        x += w;
    }
    let left = -left_extra;
    let mut at = left + m.pad_x;
    let out = grown
        .into_iter()
        .map(|(w, s)| {
            let t = (at, w, s);
            at += w;
            t
        })
        .collect();
    (out, left, left + rest_w + total_extra)
}

/// Where an icon's picture goes on Apple's grid: the part of the bitmap
/// (`size` px square, premultiplied BGRA) that's drawn on, and the rect in
/// a `square` px square it's scaled into: its longer side `BODY` of the
/// square, centred.
pub fn on_grid(bgra: &[u8], size: u32, square: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let n = size as usize;
    let (mut l, mut t, mut r, mut b) = (n, n, 0usize, 0usize);
    for y in 0..n {
        for x in 0..n {
            if bgra.get((y * n + x) * 4 + 3).copied().unwrap_or(0) > 24 {
                l = l.min(x);
                r = r.max(x + 1);
                t = t.min(y);
                b = b.max(y + 1);
            }
        }
    }
    if r <= l || b <= t {
        let all = D2D_RECT_F { left: 0.0, top: 0.0, right: size as f32, bottom: size as f32 };
        return (all, D2D_RECT_F { left: 0.0, top: 0.0, right: square, bottom: square });
    }
    let (w, h) = ((r - l) as f32, (b - t) as f32);
    let k = BODY * square / w.max(h);
    let (dw, dh) = (w * k, h * k);
    let from = D2D_RECT_F { left: l as f32, top: t as f32, right: r as f32, bottom: b as f32 };
    let to = D2D_RECT_F { left: (square - dw) / 2.0, top: (square - dh) / 2.0, right: (square + dw) / 2.0, bottom: (square + dh) / 2.0 };
    (from, to)
}

/// An icon taken off the Dock with the pointer.
struct Lift {
    key: String,
    /// Dragged away from the Dock: its room is closed.
    away: bool,
}

pub struct Dock {
    kit: Kit,
    _target: DesktopWindowTarget,
    whole: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow: DropShadow,
    shadow_shape: ShadowShape,
    glass_root: ContainerVisual,
    glass_clip: CompositionRoundedRectangleGeometry,
    glass: SpriteVisual,
    lens_brush: Option<CompositionSurfaceBrush>,
    fallback: CompositionBrush,
    tint: SpriteVisual,
    tint_brush: CompositionColorBrush,
    rim: ShapeVisual,
    rim_geometry: CompositionRoundedRectangleGeometry,
    rim_shape: CompositionSpriteShape,
    rim_brush: CompositionColorBrush,
    icons: ContainerVisual,
    dividers: Vec<SpriteVisual>,
    divider_brush: CompositionColorBrush,
    dot_brush: CompositionColorBrush,
    press_brush: CompositionColorBrush,
    label: SpriteVisual,
    /// What the label shows: the name, and how far its tail is off centre.
    label_for: Option<(String, i32)>,
    label_alpha: f32,
    label_on: bool,
    tiles: Vec<Tile>,
    pub using_lens: bool,
    palette: Palette,
    scale: f32,
    /// The window's size, px.
    size: (f32, f32),
    /// The icon size chosen, the size now (it shrinks when there are too
    /// many apps to fit), and the size pictures are drawn for.
    chosen: f32,
    icon_size: Spring,
    art: f32,
    /// The size is being dragged: redraw the pictures when it's let go.
    sizing: bool,
    peak: f32,
    /// The pointer, points from the glass's left end at rest; kept after it
    /// leaves so the icons shrink back where they were.
    pointer: f32,
    inside: bool,
    amount: Spring,
    slide: Slide,
    lifted: Option<Lift>,
    minis: Vec<Mini>,
    /// Above the windows' pictures, for their badges.
    badges: Option<ContainerVisual>,
    /// No name shown (a menu is open).
    quiet: bool,
    pressed: Option<String>,
    /// Something changed that the next frame must show.
    dirty: bool,
    motion: bool,
    /// Times the Mac's speed.
    speed: f32,
    /// Open apps have a dot.
    dots: bool,
    /// Where things are now (px), from the last frame.
    spots: Vec<Spot>,
    glass_rect: (f32, f32, f32, f32),
    icon_pixels: HashMap<(Icon, u32), Pixels>,
    surfaces: HashMap<(Icon, u32), CompositionDrawingSurface>,
}

impl Dock {
    pub fn new(hwnd: HWND, palette: Palette, kit: &Kit) -> Result<Dock> {
        let compositor = kit.compositor.clone();
        let target = kit.target(hwnd)?;
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;

        let whole = compositor.CreateContainerVisual()?;
        whole.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        root.Children()?.InsertAtTop(&whole)?;

        let shadow_visual = compositor.CreateSpriteVisual()?;
        let shadow = compositor.CreateDropShadow()?;
        shadow.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        shadow_visual.SetShadow(&shadow)?;
        whole.Children()?.InsertAtTop(&shadow_visual)?;

        let glass_root = compositor.CreateContainerVisual()?;
        let glass_clip = compositor.CreateRoundedRectangleGeometry()?;
        glass_root.SetClip(&compositor.CreateGeometricClipWithGeometry(&glass_clip)?)?;
        whole.Children()?.InsertAtTop(&glass_root)?;
        let fallback: CompositionBrush = compositor.CreateHostBackdropBrush()?.cast()?;
        let glass = compositor.CreateSpriteVisual()?;
        glass.SetBrush(&fallback)?;
        glass.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        glass_root.Children()?.InsertAtTop(&glass)?;
        let tint_brush = compositor.CreateColorBrushWithColor(palette.tint)?;
        let tint = compositor.CreateSpriteVisual()?;
        tint.SetBrush(&tint_brush)?;
        tint.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        glass_root.Children()?.InsertAtTop(&tint)?;
        let rim = compositor.CreateShapeVisual()?;
        let rim_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let rim_shape = compositor.CreateSpriteShapeWithGeometry(&rim_geometry)?;
        let rim_brush = compositor.CreateColorBrushWithColor(palette.rim)?;
        rim_shape.SetStrokeBrush(&rim_brush)?;
        rim.Shapes()?.Append(&rim_shape)?;
        rim.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        glass_root.Children()?.InsertAtTop(&rim)?;

        let icons = compositor.CreateContainerVisual()?;
        icons.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        whole.Children()?.InsertAtTop(&icons)?;
        let label = compositor.CreateSpriteVisual()?;
        label.SetIsVisible(false)?;
        whole.Children()?.InsertAtTop(&label)?;

        let (divider_brush, dot_brush) = Self::marks(&compositor, &palette)?;
        let press_brush = compositor.CreateColorBrushWithColor(Color { A: 110, R: 0, G: 0, B: 0 })?;
        whole.SetOpacity(0.0)?;
        let mut icon_size = Spring::new(0.3, 1.0);
        icon_size.snap(64.0);
        Ok(Dock {
            kit: kit.clone(),
            _target: target,
            whole,
            shadow_visual,
            shadow,
            shadow_shape: ShadowShape::new(),
            glass_root,
            glass_clip,
            glass,
            lens_brush: None,
            fallback,
            tint,
            tint_brush,
            rim,
            rim_geometry,
            rim_shape,
            rim_brush,
            icons,
            dividers: Vec::new(),
            divider_brush,
            dot_brush,
            press_brush,
            label,
            label_for: None,
            label_alpha: 0.0,
            label_on: false,
            tiles: Vec::new(),
            using_lens: false,
            palette,
            scale: 0.0,
            size: (0.0, 0.0),
            chosen: 64.0,
            icon_size,
            art: 64.0,
            sizing: false,
            peak: 1.2,
            pointer: 0.0,
            inside: false,
            amount: Spring::new(AMOUNT.0, AMOUNT.1).fine(),
            slide: Slide { from: 1.0, to: 1.0, t: 0.0, len: 0.0 },
            lifted: None,
            minis: Vec::new(),
            badges: None,
            quiet: false,
            pressed: None,
            dirty: true,
            motion: true,
            speed: 1.0,
            dots: true,
            spots: Vec::new(),
            glass_rect: (0.0, 0.0, 0.0, 0.0),
            icon_pixels: HashMap::new(),
            surfaces: HashMap::new(),
        })
    }

    fn marks(c: &Compositor, p: &Palette) -> Result<(CompositionColorBrush, CompositionColorBrush)> {
        let to = |d: D2D1_COLOR_F, a: f32| Color { A: (a * 255.0) as u8, R: (d.r * 255.0) as u8, G: (d.g * 255.0) as u8, B: (d.b * 255.0) as u8 };
        Ok((c.CreateColorBrushWithColor(to(p.label, if p.dark { 0.28 } else { 0.22 }))?, c.CreateColorBrushWithColor(to(p.label, if p.dark { 0.85 } else { 0.75 }))?))
    }

    pub fn compositor(&self) -> &Compositor {
        &self.kit.compositor
    }

    pub fn set_palette(&mut self, palette: Palette) -> Result<()> {
        self.palette = palette;
        self.tint_brush.SetColor(palette.tint)?;
        self.rim_brush.SetColor(palette.rim)?;
        let (d, t) = Self::marks(&self.kit.compositor, &palette)?;
        self.divider_brush.SetColor(d.Color()?)?;
        self.dot_brush.SetColor(t.Color()?)?;
        self.shadow_strength()?;
        self.label_for = None;
        self.dirty = true;
        Ok(())
    }

    /// A Mac's Dock barely casts a shadow: wide and faint.
    fn shadow_strength(&self) -> Result<()> {
        self.shadow.SetOpacity(self.palette.shadow * 0.35)
    }

    /// Show a dot under open apps, or don't.
    pub fn set_dots(&mut self, on: bool) {
        self.dots = on;
        for t in &self.tiles {
            let _ = t.dot.SetIsVisible(t.info.running && on);
        }
    }

    pub fn set_motion(&mut self, motion: bool, speed: f32) {
        self.motion = motion;
        self.speed = speed;
    }

    /// The icon size (points) and the magnification (1: none). `dragging`:
    /// more changes are coming, so keep the pictures and don't ease.
    pub fn set_look(&mut self, size: f32, peak: f32, dragging: bool) {
        self.chosen = size;
        self.peak = peak;
        self.sizing = dragging;
        self.fit(!dragging && self.motion);
        self.label_for = None;
        self.dirty = true;
    }

    /// The window is `w` x `h` px at display `scale`.
    pub fn layout(&mut self, w: f32, h: f32, scale: f32) -> Result<()> {
        let rescaled = (scale - self.scale).abs() > 1e-3;
        self.size = (w, h);
        self.scale = scale;
        if rescaled {
            self.shadow.SetBlurRadius(28.0 * scale)?;
            self.shadow.SetOffset(Vector3 { X: 0.0, Y: 6.0 * scale, Z: 0.0 })?;
            self.shadow_strength()?;
            self.label_for = None;
        }
        self.fit(false);
        self.dirty = true;
        self.apply()
    }

    /// The size icons get: as chosen, or less if they wouldn't all fit.
    fn fit(&mut self, ease: bool) {
        if self.scale <= 0.0 {
            return;
        }
        let m = Metrics::new(1.0, 1.0);
        let wide: f32 = 2.0 * m.pad_x + self.tiles.iter().filter(|t| !t.leaving).map(|t| if t.info.kind == Kind::Divider { m.divider } else { m.pitch }).sum::<f32>();
        let most = self.size.0 / self.scale * WIDEST / wide;
        let size = self.chosen.min(most).max(16.0);
        if ease {
            self.icon_size.target = size;
        } else {
            self.icon_size.snap(size);
        }
        if !self.sizing {
            self.art = size;
        }
    }

    pub fn metrics(&self) -> Metrics {
        Metrics::new(self.icon_size.value, self.peak)
    }

    /// The measures once any resizing has settled.
    pub fn settled_metrics(&self) -> Metrics {
        Metrics::new(self.icon_size.target, self.peak)
    }

    pub fn appear(&self) -> Result<()> {
        let fade = self.kit.compositor.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, 0.0)?;
        fade.InsertKeyFrame(1.0, 1.0)?;
        fade.SetDuration(timespan(if self.motion { 260.0 } else { 1.0 }))?;
        self.whole.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
        self.whole.SetOpacity(1.0)
    }

    /// Mac glass (`Some`, a brush on the lens's swap chain) or Windows' blur.
    pub fn set_glass(&mut self, lens: Option<CompositionBrush>) -> Result<()> {
        match lens {
            Some(b) => {
                self.glass.SetBrush(&b)?;
                self.lens_brush = b.cast().ok();
                self.tint.SetIsVisible(false)?;
                self.rim.SetIsVisible(false)?;
                self.using_lens = true;
            }
            None => {
                self.glass.SetBrush(&self.fallback)?;
                self.lens_brush = None;
                self.tint.SetIsVisible(true)?;
                self.rim.SetIsVisible(true)?;
                self.using_lens = false;
            }
        }
        self.dirty = true;
        self.apply()
    }

    /// The glass band the lens draws: full width, around the glass (px).
    pub fn lens_band(&self) -> (f32, f32) {
        let top = self.home_top(&self.metrics()) - 24.0 * self.scale;
        (top.max(0.0).floor(), self.size.1.ceil())
    }

    /// The glass's top while in place, px.
    fn home_top(&self, m: &Metrics) -> f32 {
        self.size.1 - (BOTTOM_GAP * self.scale).round() - (m.height * self.scale).round()
    }

    /// How far down the glass goes to be gone, px.
    fn hide_by(&self, m: &Metrics) -> f32 {
        (m.height + BOTTOM_GAP + 4.0) * self.scale
    }

    /// The glass now: (left, top, width, height) px in the window.
    pub fn glass_rect(&self) -> (f32, f32, f32, f32) {
        self.glass_rect
    }

    pub fn radius(&self) -> f32 {
        self.metrics().radius * self.scale
    }

    /// The glass's left end at rest, px.
    fn rest_left(&self) -> f32 {
        (self.size.0 - self.rest_width() * self.scale) / 2.0
    }

    /// The glass's width at rest, points.
    fn rest_width(&self) -> f32 {
        let m = self.metrics();
        2.0 * m.pad_x + self.tiles.iter().map(|t| room(t, &m).0).sum::<f32>()
    }

    /// The area that takes clicks while the pointer is away: the glass, a
    /// little around it (px: left, top, right, bottom).
    pub fn rest_area(&self) -> (i32, i32, i32, i32) {
        let s = self.scale;
        let l = self.rest_left();
        let r = l + self.rest_width() * s;
        let t = self.home_top(&self.metrics());
        ((l - 8.0 * s).floor() as i32, (t - 8.0 * s).floor() as i32, (r + 8.0 * s).ceil() as i32, self.size.1.ceil() as i32)
    }

    /// The area that takes clicks while the pointer is on the Dock: room for
    /// grown icons and the name too.
    pub fn reach_area(&self) -> (i32, i32, i32, i32) {
        let m = self.metrics();
        let extra = (m.peak - 1.0) * m.icon * REACH * 1.1 * self.scale + 60.0 * self.scale;
        let (l, _, r, b) = self.rest_area();
        ((l as f32 - extra).max(0.0) as i32, 0, (r as f32 + extra).min(self.size.0) as i32, b)
    }

    /// While the Dock is off the screen: the strip along the bottom edge,
    /// as wide as the Dock, that brings it back.
    pub fn edge_area(&self) -> (i32, i32, i32, i32) {
        let l = self.rest_left();
        let r = l + self.rest_width() * self.scale;
        let b = self.size.1.ceil() as i32;
        (l.floor() as i32, b - 2, r.ceil() as i32, b)
    }

    /// Slide in under the pointer at `x` px: the icons come up already
    /// grown, as on a Mac.
    pub fn show(&mut self, x: Option<f32>) {
        let gone = self.gone();
        self.slide.go(1.0, self.motion);
        self.pointer(x);
        if gone && x.is_some() {
            self.amount.snap(1.0);
        }
        self.dirty = true;
    }

    /// Slide off the screen; the icons stay grown on the way.
    pub fn hide(&mut self) {
        self.slide.go(0.0, self.motion);
        self.inside = false;
        self.pressed = None;
        if !self.slide.moving() {
            self.amount.snap(0.0);
        }
        self.dirty = true;
    }

    /// In place, or on its way there.
    pub fn is_out(&self) -> bool {
        self.slide.to > 0.5
    }

    /// Off the screen entirely.
    pub fn gone(&self) -> bool {
        self.slide.to < 0.5 && !self.slide.moving()
    }

    /// Each tile's centre at rest, points from the Dock's middle.
    fn centres(&self) -> Vec<(String, f32)> {
        let m = self.metrics();
        let mut x = m.pad_x - self.rest_width() / 2.0;
        self.tiles
            .iter()
            .map(|t| {
                let w = room(t, &m).0;
                x += w;
                (t.info.key.clone(), x - w / 2.0)
            })
            .collect()
    }

    /// Tiles changed places: each moves there from where it was.
    fn glide_from(&mut self, before: &[(String, f32)]) {
        if !self.motion {
            return;
        }
        let now = self.centres();
        for (t, (key, x)) in self.tiles.iter_mut().zip(&now) {
            if let Some((_, was)) = before.iter().find(|(k, _)| k == key) {
                if (was - x).abs() > 0.5 {
                    t.shift.value += was - x;
                    t.shift.target = 0.0;
                }
            }
        }
    }

    /// Show these tiles. Tiles new since the last call open room for
    /// themselves; tiles gone close theirs.
    pub fn set_tiles(&mut self, infos: Vec<TileInfo>) -> Result<()> {
        let first = self.tiles.is_empty();
        let before = self.centres();
        let mut next: Vec<Tile> = Vec::with_capacity(infos.len());
        let order: Vec<String> = self.tiles.iter().map(|t| t.info.key.clone()).collect();
        let mut old: Vec<Tile> = std::mem::take(&mut self.tiles);
        for info in infos {
            if let Some(i) = old.iter().position(|t| t.info.key == info.key) {
                let mut t = old.remove(i);
                if t.info.icon != info.icon {
                    t.small = None;
                    t.big = None;
                    t.shown = Shown::Nothing;
                }
                t.leaving = false;
                t.presence.target = 1.0;
                t.dot.SetIsVisible(info.running && self.dots)?;
                t.info = info;
                next.push(t);
            } else {
                let mut t = self.new_tile(info)?;
                if first || !self.motion {
                    t.presence.snap(1.0);
                } else {
                    t.presence.launch(0.0, 1.0);
                }
                next.push(t);
            }
        }
        // Gone: keep their place while their room closes, where they were.
        for mut t in old {
            if !self.motion || t.presence.value < 0.01 {
                self.drop_tile(&t)?;
                continue;
            }
            t.leaving = true;
            t.presence.target = 0.0;
            t.bounce = None;
            t.dot.SetIsVisible(false)?;
            // After the tile that was before it, if that one's still here.
            let was = order.iter().position(|k| *k == t.info.key).unwrap_or(0);
            let at = order[..was].iter().rev().find_map(|k| next.iter().position(|n| n.info.key == *k)).map(|p| p + 1).unwrap_or(0);
            next.insert(at, t);
        }
        self.tiles = next;
        self.glide_from(&before);
        self.fit(self.motion && !first);
        self.dirty = true;
        self.apply()
    }

    fn new_tile(&self, info: TileInfo) -> Result<Tile> {
        let c = &self.kit.compositor;
        let icon = c.CreateSpriteVisual()?;
        let brush = c.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::Fill)?;
        brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::Linear)?;
        icon.SetBrush(&brush)?;
        let press = c.CreateSpriteVisual()?;
        let press_mask = c.CreateSurfaceBrush()?;
        press_mask.SetStretch(CompositionStretch::Fill)?;
        let mask = c.CreateMaskBrush()?;
        mask.SetSource(&self.press_brush)?;
        mask.SetMask(&press_mask)?;
        press.SetBrush(&mask)?;
        press.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        press.SetIsVisible(false)?;
        icon.Children()?.InsertAtTop(&press)?;
        self.holder(info.kind).Children()?.InsertAtTop(&icon)?;
        let dot = c.CreateSpriteVisual()?;
        dot.SetBrush(&self.dot_brush)?;
        dot.SetIsVisible(info.running && self.dots)?;
        self.icons.Children()?.InsertAtTop(&dot)?;
        if info.kind == Kind::Divider {
            icon.SetIsVisible(false)?;
        }
        Ok(Tile {
            info,
            presence: Spring::new(PRESENCE.0, PRESENCE.1).fine(),
            shift: Spring::new(SHIFT.0, SHIFT.1),
            rise: Spring::new(SHIFT.0, SHIFT.1),
            leaving: false,
            icon,
            brush,
            press,
            press_mask,
            dot,
            small: None,
            big: None,
            shown: Shown::Nothing,
            bounce: None,
            aspect: None,
        })
    }

    fn drop_tile(&self, t: &Tile) -> Result<()> {
        self.holder(t.info.kind).Children()?.Remove(&t.icon)?;
        self.icons.Children()?.Remove(&t.dot)
    }

    /// A minimized window has a picture of this shape (width over height),
    /// drawn by Windows where `minis` says; its app's icon becomes a badge.
    pub fn set_aspect(&mut self, key: &str, aspect: Option<f32>) {
        if let Some(t) = self.tiles.iter_mut().find(|t| t.info.key == key && t.aspect != aspect) {
            t.aspect = aspect;
            self.dirty = true;
        }
    }

    /// Where minimized windows' badges go from now on: a window of the same
    /// size above the Dock's, as Windows draws the pictures over all of it.
    pub fn set_badges(&mut self, badges: ContainerVisual) {
        self.badges = Some(badges);
    }

    /// What holds a tile's icon.
    fn holder(&self, kind: Kind) -> &ContainerVisual {
        self.badges.as_ref().filter(|_| kind == Kind::Window).unwrap_or(&self.icons)
    }

    /// Where the minimized windows' pictures are now.
    pub fn minis(&self) -> &[Mini] {
        &self.minis
    }

    /// Icon sizes in px: at rest and fully grown.
    pub fn icon_sizes(&self) -> (u32, u32) {
        ((self.art * self.scale).round() as u32, (self.art * self.peak.max(1.0) * self.scale).round() as u32)
    }

    pub fn add_icon(&mut self, pixels: Pixels) {
        self.icon_pixels.insert((pixels.icon.clone(), pixels.size), pixels);
        self.dirty = true;
    }

    /// A surface with this icon drawn at `size` px, if its pixels are in.
    fn icon_surface(&mut self, icon: &Icon, size: u32) -> Option<CompositionDrawingSurface> {
        let key = (icon.clone(), size);
        if let Some(s) = self.surfaces.get(&key) {
            return Some(s.clone());
        }
        let px = self.icon_pixels.remove(&key)?;
        if px.bgra.is_empty() {
            return None;
        }
        let made = (|| -> Result<CompositionDrawingSurface> {
            let s = self.kit.surface(size as f32, size as f32)?;
            paint(&s, |dc| unsafe {
                let bmp = dc.CreateBitmap2(
                    D2D_SIZE_U { width: px.size, height: px.size },
                    Some(px.bgra.as_ptr() as *const _),
                    px.size * 4,
                    &D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() },
                )?;
                // Onto Apple's grid: the drawn part, whatever its margin,
                // fills the middle of the square, centred.
                let (from, to) = on_grid(&px.bgra, px.size, size as f32);
                dc.DrawBitmap2(&bmp, Some(&to), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, Some(&from), None);
                Ok(())
            })?;
            Ok(s)
        })()
        .ok()?;
        self.surfaces.insert(key, made.clone());
        Some(made)
    }

    /// A stand-in until (or if never) an icon arrives: a soft rounded square
    /// with the name's first letter.
    fn placeholder(&self, name: &str) -> Result<CompositionDrawingSurface> {
        let size = self.icon_sizes().1 as f32;
        let s = self.kit.surface(size, size)?;
        let letter: Vec<u16> = name.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default().encode_utf16().collect();
        let format = unsafe { self.kit.dwrite.CreateTextFormat(w!("Segoe UI Variable Display"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * 0.45, w!(""))? };
        unsafe {
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        paint(&s, |dc| unsafe {
            let inset = size * (1.0 - BODY) / 2.0;
            let r = D2D_RECT_F { left: inset, top: inset, right: size - inset, bottom: size - inset };
            let fill = dc.CreateSolidColorBrush(&rgba(0.55, 0.57, 0.62, 1.0), None)?;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: size * 0.18, radiusY: size * 0.18 }, &fill);
            let ink = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.95), None)?;
            dc.DrawText(&letter, &format, &r, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            Ok(())
        })?;
        Ok(s)
    }

    /// Icons still to load: (source, px).
    pub fn icons_needed(&self) -> Vec<(Icon, u32)> {
        if self.sizing || self.scale <= 0.0 {
            return Vec::new();
        }
        let (small, big) = self.icon_sizes();
        let mut out = Vec::new();
        for t in &self.tiles {
            let Some(icon) = &t.info.icon else { continue };
            for size in [small, big] {
                let key = (icon.clone(), size);
                if !self.surfaces.contains_key(&key) && !self.icon_pixels.contains_key(&key) && !out.contains(&key) {
                    out.push(key);
                }
            }
        }
        out.sort_by_key(|(_, s)| *s);
        out
    }

    /// Icons look another way now: ask for them all again. What's there stays
    /// until the new one comes.
    pub fn restyle(&mut self) {
        self.surfaces.clear();
        self.icon_pixels.clear();
        for t in &mut self.tiles {
            for p in [&mut t.small, &mut t.big].into_iter().flatten() {
                p.0 = 0;
            }
            t.shown = Shown::Nothing;
        }
        self.dirty = true;
    }

    /// Drop pictures drawn for sizes no longer used.
    fn forget_old_art(&mut self) {
        let (small, big) = self.icon_sizes();
        self.surfaces.retain(|(_, s), _| *s == small || *s == big);
        self.icon_pixels.retain(|(_, s), _| *s == small || *s == big);
    }

    /// Mark an icon as never coming (the loader found nothing).
    pub fn icon_missing(&mut self, icon: &Icon) {
        for t in &mut self.tiles {
            if t.info.icon.as_ref() == Some(icon) {
                t.info.icon = None;
            }
        }
        self.dirty = true;
    }

    /// The pointer moved to `x` px in the window, inside the Dock's reach
    /// (`None`: it left).
    pub fn pointer(&mut self, x: Option<f32>) {
        match x {
            Some(x) => {
                self.pointer = (x - self.rest_left()) / self.scale;
                if !self.inside {
                    self.inside = true;
                    self.amount.target = 1.0;
                    if !self.motion {
                        self.amount.snap(1.0);
                    }
                }
            }
            None => {
                self.inside = false;
                self.amount.target = 0.0;
                if !self.motion {
                    self.amount.snap(0.0);
                }
                self.pressed = None;
            }
        }
        self.dirty = true;
    }

    /// Where tile `at` is (fractions between tiles) in window px, for tests.
    pub fn tile_px(&self, at: f32) -> f32 {
        let m = self.metrics();
        let mut x = m.pad_x;
        let i = at.floor().max(0.0) as usize;
        for (n, t) in self.tiles.iter().enumerate() {
            let w = room(t, &m).0;
            if n == i {
                x += w * (0.5 + at.fract());
                break;
            }
            x += w;
        }
        self.rest_left() + x * self.scale
    }

    pub fn inside(&self) -> bool {
        self.inside
    }

    /// The tile under `x`, `y` px in the window, if one that can be clicked.
    pub fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        let m = self.metrics();
        if y < self.home_top(&m) - (m.peak - 1.0) * m.icon * self.scale - 4.0 * self.scale {
            return None;
        }
        self.spots.iter().zip(&self.tiles).position(|(s, t)| t.info.kind != Kind::Divider && !t.leaving && x >= s.left && x < s.left + s.width)
    }

    /// The divider under `x`, `y` px, if on one.
    pub fn divider_at(&self, x: f32, y: f32) -> bool {
        y >= self.home_top(&self.metrics()) && self.spots.iter().zip(&self.tiles).any(|(s, t)| t.info.kind == Kind::Divider && x >= s.left && x < s.left + s.width)
    }

    /// Is `y` px (and `x`) on the Dock, grown icons included?
    pub fn over(&self, x: f32, y: f32) -> bool {
        let (gl, _, gw, _) = self.glass_rect;
        let m = self.metrics();
        // Grown icons stand above the glass by what they outgrow its top room.
        let above = ((m.peak - 1.0) * m.icon * self.amount.value.clamp(0.0, 1.0) - m.top).max(0.0);
        x >= gl && x <= gl + gw && y >= self.home_top(&m) - above * self.scale
    }

    pub fn key(&self, i: usize) -> Option<&str> {
        self.tiles.get(i).map(|t| t.info.key.as_str())
    }

    /// A tile's middle, and its picture's top, px in the window: where its
    /// menu points.
    pub fn anchor(&self, i: usize) -> Option<(f32, f32)> {
        let spot = self.spots.get(i)?;
        let m = self.metrics();
        Some((spot.left + spot.width / 2.0, self.home_top(&m)))
    }

    pub fn press(&mut self, key: Option<String>) {
        self.pressed = key;
        self.dirty = true;
    }

    /// While a menu is open: no names, but the icons stay as they are.
    pub fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
        self.pressed = None;
        self.dirty = true;
    }

    /// The same tile under a new name (an app was kept or let go).
    pub fn rename(&mut self, key: &str, new: &str) {
        if let Some(t) = self.tiles.iter_mut().find(|t| t.info.key == key) {
            t.info.key = new.to_string();
        }
    }

    /// Where `key`'s icon is drawn now: its middle and size, px.
    pub fn drawn_at(&self, key: &str) -> Option<(f32, f32, f32)> {
        let t = self.tiles.iter().find(|t| t.info.key == key)?;
        let (at, size) = (t.icon.Offset().ok()?, t.icon.Size().ok()?.X);
        Some((at.X + size / 2.0, at.Y + size / 2.0, size))
    }

    /// Take `key`'s icon off the Dock, leaving its room.
    pub fn lift(&mut self, key: &str) {
        self.lifted = Some(Lift { key: key.to_string(), away: false });
        self.pressed = None;
        self.amount.target = 0.0;
        self.dirty = true;
    }

    /// The lifted icon is over the Dock at `x` px (its room opens there), or
    /// away from it (`None`: its room closes).
    pub fn lift_over(&mut self, x: Option<f32>) {
        let Some(l) = &mut self.lifted else { return };
        l.away = x.is_none();
        let key = l.key.clone();
        let Some(from) = self.tiles.iter().position(|t| t.info.key == key) else { return };
        self.tiles[from].presence.target = if x.is_some() { 1.0 } else { 0.0 };
        self.dirty = true;
        let Some(x) = x else { return };
        let at = (x - self.size.0 / 2.0) / self.scale;
        let before = self.centres();
        // Among the apps: everything before the first divider.
        let end = self.tiles.iter().position(|t| t.info.kind == Kind::Divider).unwrap_or(self.tiles.len());
        let to = (0..end).filter(|&i| i != from && before[i].1 < at).count();
        if to != from && from < end {
            let t = self.tiles.remove(from);
            self.tiles.insert(to, t);
            self.glide_from(&before);
        }
    }

    /// Whether the lifted icon is away from the Dock.
    pub fn lift_away(&self) -> bool {
        self.lifted.as_ref().is_some_and(|l| l.away)
    }

    /// Let go of the lifted icon at `x`, `y` px (its middle): it settles
    /// into its room from there. Returns the tiles' order.
    pub fn put_down(&mut self, x: f32, y: f32) -> Vec<String> {
        if let Some(l) = self.lifted.take() {
            let m = self.metrics();
            let home = self.home_top(&m) + (m.top + m.icon / 2.0) * self.scale;
            let centre = self.centres().iter().find(|(k, _)| *k == l.key).map(|(_, c)| self.size.0 / 2.0 + c * self.scale);
            if let (Some(t), Some(c)) = (self.tiles.iter_mut().find(|t| t.info.key == l.key), centre) {
                if !l.away && self.motion {
                    t.shift.launch((x - c) / self.scale, 0.0);
                    t.rise.launch((home - y) / self.scale, 0.0);
                }
            }
        }
        self.dirty = true;
        self.tiles.iter().filter(|t| !t.leaving).map(|t| t.info.key.clone()).collect()
    }

    /// `key`'s biggest picture, for the icon being dragged.
    pub fn picture(&self, key: &str) -> Option<CompositionDrawingSurface> {
        let t = self.tiles.iter().find(|t| t.info.key == key)?;
        t.big.as_ref().or(t.small.as_ref()).map(|(_, s)| s.clone())
    }

    /// Bounce `key`'s icon while its app starts (until `landed`).
    pub fn bounce(&mut self, key: &str) {
        self.jump(key, BounceKind::Launch, u32::MAX);
    }

    /// `key`'s app wants attention: jump, `most` times unless it's looked
    /// at before.
    pub fn call(&mut self, key: &str, most: u32) {
        self.jump(key, BounceKind::Attention, most);
    }

    fn jump(&mut self, key: &str, kind: BounceKind, most: u32) {
        if let Some(t) = self.tiles.iter_mut().find(|t| t.info.key == key) {
            match &mut t.bounce {
                Some(b) if b.kind == kind => b.stop = false,
                _ => t.bounce = Some(Bounce { kind, t: 0.0, stop: false, most }),
            }
        }
        self.dirty = true;
    }

    /// `key`'s app has started (or been looked at): stop after this jump.
    pub fn landed(&mut self, key: &str) {
        if let Some(b) = self.tiles.iter_mut().find(|t| t.info.key == key).and_then(|t| t.bounce.as_mut()) {
            b.stop = true;
        }
    }

    /// An icon is asking for attention: it shows even while the Dock's away.
    pub fn calling(&self) -> bool {
        self.tiles.iter().any(|t| t.bounce.as_ref().is_some_and(|b| b.kind == BounceKind::Attention))
    }

    pub fn moving(&self) -> bool {
        self.dirty
            || self.amount.moving()
            || self.slide.moving()
            || self.icon_size.moving()
            || (self.label_alpha > 0.0 && !self.label_on)
            || self.tiles.iter().any(|t| t.presence.moving() || t.shift.moving() || t.rise.moving() || t.bounce.is_some())
    }

    /// Move everything on by `dt` seconds. True while still moving.
    pub fn step(&mut self, dt: f32) -> Result<bool> {
        // Icons jump at the same pace whatever the speed: gravity's.
        let fall = dt;
        let dt = dt * self.speed;
        self.amount.step(dt);
        self.icon_size.step(dt);
        self.slide.t = (self.slide.t + dt).min(self.slide.len);
        if self.gone() {
            self.amount.snap(0.0);
        }
        self.label_alpha = if self.label_on { 1.0 } else { (self.label_alpha - dt / LABEL_FADE_S).max(0.0) };
        let mut gone = Vec::new();
        for (i, t) in self.tiles.iter_mut().enumerate() {
            t.presence.step(dt);
            t.shift.step(dt);
            t.rise.step(dt);
            if t.leaving && (!t.presence.moving() || t.presence.value < 0.01) {
                gone.push(i);
            }
            if let Some(b) = &mut t.bounce {
                let before = b.jumps();
                b.t += fall;
                let ended = b.jumps() > before;
                let done = match b.kind {
                    BounceKind::Launch => (b.stop && ended) || b.t > BOUNCE_LIMIT_S,
                    BounceKind::Attention => b.jumps() >= b.most || (b.stop && ended),
                };
                if done {
                    t.bounce = None;
                }
            }
        }
        for &i in gone.iter().rev() {
            let t = self.tiles.remove(i);
            self.drop_tile(&t)?;
        }
        self.apply()?;
        let moving = self.moving();
        if !moving {
            self.forget_old_art();
        }
        Ok(moving)
    }

    /// Place everything where the motion has it now.
    fn apply(&mut self) -> Result<()> {
        self.dirty = false;
        if self.scale <= 0.0 {
            return Ok(());
        }
        let s = self.scale;
        let m = self.metrics();
        let here = self.slide.at();
        let rooms: Vec<(f32, f32)> = self.tiles.iter().map(|t| room(t, &m)).collect();
        let amount = self.amount.value.clamp(0.0, 1.0);
        let (lay, left, right) = lay_out(&rooms, &m, self.pointer, amount);
        let x0 = self.rest_left();
        let down = (1.0 - here) * self.hide_by(&m);
        let home = self.home_top(&m);
        let top = home + down;
        let (gl, gw, gh) = (x0 + left * s, (right - left) * s, (m.height * s).round());
        self.glass_rect = (gl, top, gw, gh);
        self.place_glass(gl, top, gw, gh, m.radius * s)?;
        self.whole.SetIsVisible(!self.gone() || self.calling())?;
        if let Some(b) = &self.badges {
            b.SetIsVisible(!self.gone())?;
        }

        let (small, big) = self.icon_sizes();
        let base_bottom = top + (m.top + m.icon) * s;
        let mut spots = Vec::with_capacity(lay.len());
        let mut minis = Vec::new();
        let away = self.gone();
        let mut divider = 0;
        let mut hovered = None;
        let pointer_px = x0 + self.pointer * s;
        for i in 0..self.tiles.len() {
            let (tl, tw, scale) = lay[i];
            let spot = Spot { left: x0 + tl * s, width: tw * s };
            spots.push(spot);
            let presence = self.tiles[i].presence.value.clamp(0.0, 1.0);
            let shift = self.tiles[i].shift.value * s;
            if self.tiles[i].info.kind == Kind::Divider {
                let line = self.divider(divider)?;
                divider += 1;
                let hair = s.max(1.0).round();
                let h = (gh * 0.72).round();
                line.SetSize(Vector2 { X: hair, Y: h })?;
                line.SetOffset(Vector3 { X: (spot.left + shift + spot.width / 2.0 - hair / 2.0).round(), Y: top + ((gh - h) / 2.0).round(), Z: 0.0 })?;
                line.SetOpacity(presence)?;
                continue;
            }
            // The icon's picture: crisp at rest, the big one when grown.
            // Pictures for an earlier size serve until the new ones come.
            let want_big = scale > 1.03;
            if let Some(icon) = self.tiles[i].info.icon.clone() {
                if self.tiles[i].small.as_ref().map(|p| p.0) != Some(small) {
                    if let Some(p) = self.icon_surface(&icon, small) {
                        self.tiles[i].small = Some((small, p));
                    }
                }
                if self.tiles[i].big.as_ref().map(|p| p.0) != Some(big) {
                    if let Some(p) = self.icon_surface(&icon, big) {
                        self.tiles[i].big = Some((big, p));
                    }
                }
            }
            let t = &self.tiles[i];
            let (want, surf) = match (want_big, &t.small, &t.big) {
                (true, _, Some((n, b))) => (Shown::Big(*n), Some(b.clone())),
                (_, Some((n, sm)), _) => (Shown::Small(*n), Some(sm.clone())),
                (false, None, Some((n, b))) => (Shown::Big(*n), Some(b.clone())),
                _ if t.info.icon.is_none() => (Shown::Placeholder, None),
                _ => (Shown::Nothing, None),
            };
            if want != t.shown {
                let surf = match (want, surf) {
                    (Shown::Placeholder, _) => Some(self.placeholder(&t.info.name)?),
                    (_, s) => s,
                };
                if let Some(surf) = surf {
                    t.brush.SetSurface(&surf)?;
                    t.press_mask.SetSurface(&surf)?;
                }
            }
            let lifted = self.lifted.as_ref().is_some_and(|l| l.key == t.info.key);
            let t = &mut self.tiles[i];
            t.shown = want;
            let has_picture = want != Shown::Nothing && !lifted;
            let size = m.icon * scale * s * presence;
            // Away from the screen, an app asking for attention jumps up
            // over the edge as high as it would from the Dock.
            let lift = match &t.bounce {
                Some(b) if b.kind == BounceKind::Attention => b.arc() * (ATTENTION_H * m.icon * s + down),
                Some(b) => b.arc() * BOUNCE_H * m.icon * s,
                None => 0.0,
            };
            let cx = spot.left + shift + spot.width / 2.0;
            let (ix, iy) = (cx - size / 2.0, base_bottom - size - lift - t.rise.value * s);
            // Whole px at rest, so the picture stays sharp; gliding from
            // there as it grows.
            let k = ((scale - 1.0) * 25.0 + (1.0 - presence) * 25.0).clamp(0.0, 1.0);
            let still = if t.shift.moving() || t.rise.moving() || self.slide.t < self.slide.len || t.bounce.is_some() { 1.0 } else { k };
            let snap = |v: f32| v.round() + (v - v.round()) * still;
            let (mut px, mut at) = (size, (snap(ix), snap(iy)));
            if let Some(aspect) = t.aspect {
                // A window's picture on the icons' grid, its app's badge
                // over the bottom right corner.
                let body = size * BODY;
                let edge = (size - body) / 2.0;
                let (l, tp, w, h) = inside_square(at.0 + edge, at.1 + edge, body, aspect);
                let shown = if away { 0.0 } else { presence.powf(0.5) * if self.pressed.as_deref() == Some(t.info.key.as_str()) { 0.6 } else { 1.0 } };
                let (left, top) = (l.round() as i32, tp.round() as i32);
                minis.push(Mini { key: t.info.key.clone(), left, top, right: left + w.round().max(1.0) as i32, bottom: top + h.round().max(1.0) as i32, opacity: shown });
                px = (size * BADGE).round();
                at = ((l + w - px * 0.72).round(), (tp + h - px * 0.72).round());
            }
            t.icon.SetSize(Vector2 { X: px, Y: px })?;
            t.icon.SetOffset(Vector3 { X: at.0, Y: at.1, Z: 0.0 })?;
            t.icon.SetOpacity(if t.leaving { presence } else { presence.powf(0.5) })?;
            t.icon.SetIsVisible(has_picture)?;
            t.press.SetIsVisible(self.pressed.as_deref() == Some(t.info.key.as_str()))?;
            let d = (m.dot * s).round().max(3.0);
            if (t.dot.Size()?.X - d).abs() > 0.1 {
                let circle = self.kit.compositor.CreateEllipseGeometry()?;
                circle.SetRadius(Vector2 { X: d / 2.0, Y: d / 2.0 })?;
                circle.SetCenter(Vector2 { X: d / 2.0, Y: d / 2.0 })?;
                t.dot.SetClip(&self.kit.compositor.CreateGeometricClipWithGeometry(&circle)?)?;
                t.dot.SetSize(Vector2 { X: d, Y: d })?;
            }
            t.dot.SetOffset(Vector3 { X: (cx - d / 2.0).round(), Y: (top + gh - m.dot_y * s - d / 2.0).round(), Z: 0.0 })?;
            t.dot.SetOpacity(presence)?;
            if self.inside && self.lifted.is_none() && !t.leaving && pointer_px >= spot.left && pointer_px < spot.left + spot.width {
                hovered = Some(i);
            }
        }
        for extra in self.dividers.iter().skip(divider) {
            extra.SetIsVisible(false)?;
        }
        self.spots = spots;
        self.minis = minis;
        self.place_label(hovered, &m, top, here)
    }

    fn divider(&mut self, i: usize) -> Result<SpriteVisual> {
        while self.dividers.len() <= i {
            let v = self.kit.compositor.CreateSpriteVisual()?;
            v.SetBrush(&self.divider_brush)?;
            self.icons.Children()?.InsertAtBottom(&v)?;
            self.dividers.push(v);
        }
        let v = self.dividers[i].clone();
        v.SetIsVisible(true)?;
        Ok(v)
    }

    fn place_glass(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) -> Result<()> {
        let size = Vector2 { X: w, Y: h };
        self.glass_root.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.glass_root.SetSize(size)?;
        self.glass_clip.SetSize(size)?;
        self.glass_clip.SetCornerRadius(Vector2 { X: r, Y: r })?;
        let hair = self.scale.max(1.0);
        self.rim_geometry.SetOffset(Vector2 { X: hair / 2.0, Y: hair / 2.0 })?;
        self.rim_geometry.SetSize(Vector2 { X: w - hair, Y: h - hair })?;
        self.rim_geometry.SetCornerRadius(Vector2 { X: r - hair / 2.0, Y: r - hair / 2.0 })?;
        self.rim_shape.SetStrokeThickness(hair)?;
        self.shadow_visual.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.shadow_visual.SetSize(size)?;
        self.shadow_shape.fit(&self.kit.compositor, &self.kit.graphics, &self.shadow, w, h, r)?;
        if let Some(b) = &self.lens_brush {
            // Mac glass is drawn for the band around the glass.
            let (band_top, _) = self.lens_band();
            b.SetOffset(Vector2 { X: -x, Y: -(y - band_top) })?;
        }
        Ok(())
    }

    /// The name above the pointed-at icon.
    fn place_label(&mut self, hovered: Option<usize>, m: &Metrics, glass_top: f32, here: f32) -> Result<()> {
        let s = self.scale;
        self.label_on = hovered.is_some() && self.pressed.is_none() && !self.quiet;
        if let (Some(i), true) = (hovered, self.label_on) {
            let name = self.tiles[i].info.name.clone();
            let spot = self.spots[i];
            let centre = spot.left + spot.width / 2.0;
            let (_, tw) = self.label_text(&name)?;
            let w = (tw + 2.0 * LABEL_PAD * s).ceil();
            let left = (centre - w / 2.0).clamp(0.0, (self.size.0 - w).max(0.0)).round();
            // Pushed in from the screen's edge, the tail still points at the
            // icon.
            let room = w / 2.0 - LABEL_H * s / 2.0 - TAIL_W * s;
            let tail = (centre - (left + w / 2.0)).clamp(-room.max(0.0), room.max(0.0)).round();
            let tail = if tail.abs() < 2.0 { 0 } else { tail as i32 };
            if self.label_for.as_ref() != Some(&(name.clone(), tail)) {
                self.draw_label(&name, tail as f32)?;
                self.label_for = Some((name, tail));
            }
            let grown = m.icon * (1.0 + (m.peak - 1.0) * self.amount.value.clamp(0.0, 1.0));
            let body_top = glass_top + (m.top + m.icon - grown * (1.0 + BODY) / 2.0) * s;
            let tip = (body_top - TIP_OVER_ICON * s).min(glass_top - TIP_OVER_GLASS * s);
            self.label.SetOffset(Vector3 { X: left, Y: (tip - (LABEL_H + TAIL_H) * s).round(), Z: 0.0 })?;
            self.label_alpha = 1.0;
        }
        let alpha = self.label_alpha * here;
        self.label.SetOpacity(alpha)?;
        self.label.SetIsVisible(alpha > 0.0)
    }

    fn label_text(&self, name: &str) -> Result<(IDWriteTextLayout, f32)> {
        let f = self.kit.format(LABEL_SIZE * self.scale, DWRITE_FONT_WEIGHT_REGULAR)?;
        let (l, w) = self.kit.text(name, &f, 420.0 * self.scale, LABEL_H * self.scale)?;
        Ok((l, w.min(420.0 * self.scale)))
    }

    fn draw_label(&mut self, name: &str, tail: f32) -> Result<()> {
        let s = self.scale;
        let (layout, tw) = self.label_text(name)?;
        let w = (tw + 2.0 * LABEL_PAD * s).ceil();
        let surf = label(&self.kit, &self.palette, &layout, w, tail, s)?;
        self.label.SetBrush(&self.kit.picture(&surf)?)?;
        self.label.SetSize(Vector2 { X: w, Y: ((LABEL_H + TAIL_H) * s).ceil() })
    }
}

/// A name in its capsule, tail in the middle: (picture, width, height) px.
pub fn name_tag(kit: &Kit, p: &Palette, name: &str, s: f32) -> Result<(CompositionDrawingSurface, f32, f32)> {
    let f = kit.format(LABEL_SIZE * s, DWRITE_FONT_WEIGHT_REGULAR)?;
    let (layout, tw) = kit.text(name, &f, 420.0 * s, LABEL_H * s)?;
    let w = (tw + 2.0 * LABEL_PAD * s).ceil();
    Ok((label(kit, p, &layout, w, 0.0, s)?, w, ((LABEL_H + TAIL_H) * s).ceil()))
}

/// A name in a capsule `w` px wide, its tail `tail` px off the middle.
fn label(kit: &Kit, p: &Palette, layout: &IDWriteTextLayout, w: f32, tail: f32, s: f32) -> Result<CompositionDrawingSurface> {
    let surf = kit.surface(w, ((LABEL_H + TAIL_H) * s).ceil())?;
    paint(&surf, |dc| unsafe {
        // Half a px in, for the hairline around it.
        let e = 0.5;
        let (l, t, r, b) = (e, e, w - e, LABEL_H * s - e);
        let radius = (b - t) / 2.0;
        let cx = w / 2.0 + tail;
        let (tw, tip) = (TAIL_W * s, (LABEL_H + TAIL_H) * s - 1.0);
        let factory = dc.GetFactory()?;
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let p2 = |x: f32, y: f32| D2D_POINT_2F { x, y };
        let arc = |x: f32, y: f32| D2D1_ARC_SEGMENT { point: D2D_POINT_2F { x, y }, size: D2D_SIZE_F { width: radius, height: radius }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL };
        sink.BeginFigure(p2(l + radius, t), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(p2(r - radius, t));
        sink.AddArc(&arc(r - radius, b));
        sink.AddLine(p2(cx + tw, b));
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p2(cx + tw * 0.45, b), point2: p2(cx + tw * 0.3, tip), point3: p2(cx, tip) });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p2(cx - tw * 0.3, tip), point2: p2(cx - tw * 0.45, b), point3: p2(cx - tw, b) });
        sink.AddLine(p2(l + radius, b));
        sink.AddArc(&arc(l + radius, t));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        let fill = if p.dark { rgba(0.13, 0.13, 0.14, 0.86) } else { rgba(0.97, 0.97, 0.98, 0.92) };
        dc.FillGeometry(&path, &dc.CreateSolidColorBrush(&fill, None)?, None);
        let edge = if p.dark { rgba(1.0, 1.0, 1.0, 0.16) } else { rgba(0.0, 0.0, 0.0, 0.12) };
        dc.DrawGeometry(&path, &dc.CreateSolidColorBrush(&edge, None)?, 1.0, None);
        let ink = dc.CreateSolidColorBrush(&p.label, None)?;
        dc.DrawTextLayout(D2D_POINT_2F { x: LABEL_PAD * s, y: 0.0 }, layout, &ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        Ok(())
    })?;
    Ok(surf)
}

/// A tile's room at rest, and how much of it is an icon that grows.
fn room(t: &Tile, m: &Metrics) -> (f32, f32) {
    let p = t.presence.value.clamp(0.0, 1.2);
    match t.info.kind {
        Kind::Divider => (m.divider * p, 0.0),
        _ => (m.pitch * p, m.icon * p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac() -> Metrics {
        Metrics::new(64.0, 1.2)
    }

    fn apps(n: usize) -> Vec<(f32, f32)> {
        vec![(mac().pitch, mac().icon); n]
    }

    #[test]
    fn measures_match_the_recorded_mac() {
        let m = mac();
        let body = m.icon * BODY;
        assert!((body - 50.5).abs() < 2.0, "icon {body}");
        assert!((m.pitch - body - 18.0).abs() < 2.0, "space between icons");
        // The same room around the icons on every side.
        let above = m.top + (m.icon - body) / 2.0;
        let below = m.height - m.top - m.icon + (m.icon - body) / 2.0;
        let end = m.pad_x + (m.pitch - body) / 2.0;
        for v in [above, below, end] {
            assert!((15.0..=16.5).contains(&v), "{above} {below} {end}");
        }
        // Between neighbours' centres when both are fully grown: 60.7 x 1.2 + 8.7.
        assert!((m.icon * 1.2 + (m.pitch - m.icon) - 81.5).abs() < 1.0);
    }

    #[test]
    fn windows_pictures_keep_their_shape() {
        assert_eq!(inside_square(10.0, 20.0, 60.0, 2.0), (10.0, 35.0, 60.0, 30.0));
        assert_eq!(inside_square(0.0, 0.0, 60.0, 0.5), (15.0, 0.0, 30.0, 60.0));
    }

    #[test]
    fn icons_land_on_the_grid() {
        // A 10 px picture with a 3 px margin on the left and top.
        let mut px = vec![0u8; 16 * 16 * 4];
        for y in 3..13 {
            for x in 3..9 {
                px[(y * 16 + x) * 4 + 3] = 255;
            }
        }
        let (from, to) = on_grid(&px, 16, 100.0);
        assert_eq!((from.left, from.top, from.right, from.bottom), (3.0, 3.0, 9.0, 13.0));
        assert!((to.bottom - to.top - 100.0 * BODY).abs() < 1e-3);
        assert!(((to.left + to.right) / 2.0 - 50.0).abs() < 1e-3);
        assert!(((to.top + to.bottom) / 2.0 - 50.0).abs() < 1e-3);
    }

    #[test]
    fn growth_is_a_bell() {
        let m = mac();
        assert!((growth(0.0, &m, 1.0) - m.peak).abs() < 1e-5);
        assert!((growth(m.pitch * REACH, &m, 1.0) - 1.0).abs() < 1e-5);
        assert!(growth(m.pitch, &m, 1.0) < growth(m.pitch * 0.5, &m, 1.0));
        assert_eq!(growth(0.0, &m, 0.0), 1.0);
    }

    #[test]
    fn the_pointed_at_spot_stays_under_the_pointer() {
        let m = mac();
        for pointer in [m.pad_x + 10.0, m.pad_x + 4.5 * m.pitch, m.pad_x + 7.2 * m.pitch] {
            let (tiles, _, _) = lay_out(&apps(9), &m, pointer, 1.0);
            // The tile under the pointer, at rest and grown.
            let i = ((pointer - m.pad_x) / m.pitch) as usize;
            let frac = (pointer - m.pad_x - i as f32 * m.pitch) / m.pitch;
            let (l, w, _) = tiles[i];
            assert!((l + w * frac - pointer).abs() < 0.01, "pointer {pointer}: {} vs {pointer}", l + w * frac);
        }
    }

    #[test]
    fn only_the_icons_grow_not_the_gaps() {
        let m = mac();
        let (tiles, _, _) = lay_out(&apps(9), &m, m.pad_x + 4.5 * m.pitch, 1.0);
        for (_, w, s) in tiles {
            assert!((w - m.icon * s - (m.pitch - m.icon)).abs() < 1e-3);
        }
    }

    #[test]
    fn at_rest_nothing_moves() {
        let m = mac();
        let row = [apps(2), vec![(m.divider, 0.0)], apps(1)].concat();
        let (tiles, left, right) = lay_out(&row, &m, 30.0, 0.0);
        assert_eq!(left, 0.0);
        assert!((right - (2.0 * m.pad_x + 3.0 * m.pitch + m.divider)).abs() < 1e-3);
        assert!((tiles[3].0 - (m.pad_x + 2.0 * m.pitch + m.divider)).abs() < 1e-3);
    }

    #[test]
    fn the_glass_widens_on_both_sides() {
        let m = mac();
        let (_, left, right) = lay_out(&apps(9), &m, m.pad_x + 4.5 * m.pitch, 1.0);
        let rest = 2.0 * m.pad_x + 9.0 * m.pitch;
        assert!(left < -5.0 && right > rest + 5.0);
        assert!(((-left) - (right - rest)).abs() < 1.0, "centred pointer grows evenly");
    }

    #[test]
    fn the_slide_takes_the_macs_time_and_turns_back() {
        let mut s = Slide { from: 0.0, to: 0.0, t: 0.0, len: 0.0 };
        s.go(1.0, true);
        assert!((s.len - SLIDE_S).abs() < 1e-6);
        s.t = SLIDE_S / 2.0;
        assert!((s.at() - 0.5).abs() < 0.01);
        // Turned back halfway: from where it is, in half the time.
        s.go(0.0, true);
        assert!((s.at() - 0.5).abs() < 0.01 && (s.len - SLIDE_S / 2.0).abs() < 0.005);
        s.t = s.len;
        assert_eq!(s.at(), 0.0);
    }
}
