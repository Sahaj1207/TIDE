//! The Dock, drawn by Windows' compositor: a slab of glass along the bottom
//! of the screen with the apps' icons on it.
//!
//! As on a Mac: icons grow under the pointer, their neighbours less, and
//! the glass widens to make room (the icon under the pointer stays under
//! it); the app's name shows above the icon pointed at; a dot under an icon
//! means the app is open; an app's icon bounces while it starts, and when
//! it wants attention. Icons that come and go make and close their room
//! smoothly.
//!
//! Every icon is its own visual drawn once (at rest size and at full
//! magnification), so motion only moves and sizes visuals: nothing is
//! redrawn while the pointer moves.
//!
//! Sizes are logical px (Apple's points), times the display scale.

use crate::bar::Palette;
use crate::index::{Icon, Pixels};
use crate::spring::Spring;
use std::collections::HashMap;
use windows::core::{w, ComInterface, Result, HSTRING};
use windows::Foundation::Numerics::{Matrix3x2, Vector2, Vector3};
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop};

/// An icon's square at rest: a Mac's Dock at its default size (64 pt; a
/// 125% Windows screen is about as many points wide as a MacBook Air's).
/// As on Apple's icon grid (824 of 1024), the picture itself takes the
/// middle `BODY` of it, whatever margin Windows drew it with, so every
/// icon looks one size.
pub const ICON: f32 = 64.0;
const BODY: f32 = 0.82;
/// The room each icon takes along the Dock: as on a Mac, the squares sit
/// edge to edge, and the gaps are their margins (a fifth of an icon).
const TILE: f32 = 64.0;
/// From the glass's ends to the first and last tiles: with the icon's own
/// margin, the same space as above the icons.
const PAD_X: f32 = 4.0;
pub const DOCK_H: f32 = 76.0;
/// The icons' squares' top, down from the glass's top.
const ICON_TOP: f32 = 4.0;
/// macOS 26's Dock: a round slab, not a pill.
const RADIUS: f32 = 26.0;
/// The divider between the apps and the Recycle Bin.
const DIVIDER_W: f32 = 16.0;
/// The pointed-at icon's size, times its rest size.
pub const MAGNIFY: f32 = 1.5;
/// How many tiles to each side the growing reaches.
const REACH: f32 = 2.6;
/// The room above the glass: grown icons, bounces and the name.
pub const HEADROOM: f32 = 124.0;
/// Under the glass, to the bottom of the screen (it floats, as macOS 26's).
pub const BOTTOM_GAP: f32 = 4.0;
/// What a launch bounce rises (Apple's is about half an icon) and lasts.
const BOUNCE_H: f32 = 30.0;
const BOUNCE_S: f32 = 0.62;
/// An app asking for attention jumps higher, three times.
const ATTENTION_H: f32 = 44.0;
const ATTENTION_BOUNCES: u32 = 3;
/// Launch bounces stop after this long whatever happens.
const BOUNCE_LIMIT_S: f32 = 15.0;
/// The name above an icon.
const LABEL_H: f32 = 24.0;
const LABEL_PAD: f32 = 10.0;
const LABEL_GAP: f32 = 6.0;
const LABEL_SIZE: f32 = 13.0;
const LABEL_RADIUS: f32 = 7.0;
/// The dot under an open app, and its centre's height above the glass's
/// bottom: in the room under the icon, not on the edge.
const DOT: f32 = 4.0;
const DOT_Y: f32 = 6.0;

const AMOUNT: (f32, f32) = (0.2, 1.0);
const PRESENCE: (f32, f32) = (0.35, 1.0);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    App,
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
}

impl Bounce {
    fn height(&self) -> f32 {
        let u = (self.t / BOUNCE_S).fract();
        let h = if self.kind == BounceKind::Attention { ATTENTION_H } else { BOUNCE_H };
        // A ball's arc: up fast, slowing, then falling back.
        h * 4.0 * u * (1.0 - u)
    }

    fn jumps(&self) -> u32 {
        (self.t / BOUNCE_S) as u32
    }
}

struct Tile {
    info: TileInfo,
    presence: Spring,
    leaving: bool,
    icon: SpriteVisual,
    brush: CompositionSurfaceBrush,
    /// The darkening while pressed: the icon's own shape, in black.
    press: SpriteVisual,
    press_mask: CompositionSurfaceBrush,
    dot: SpriteVisual,
    /// The surfaces drawn so far: (rest, magnified).
    small: Option<CompositionDrawingSurface>,
    big: Option<CompositionDrawingSurface>,
    /// What the icon shows now.
    shown: Shown,
    bounce: Option<Bounce>,
}

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Nothing,
    Small,
    Big,
    Placeholder,
}

/// Where a tile is now, px in the window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spot {
    pub left: f32,
    pub width: f32,
}

/// The magnification for a tile centred `d` logical px from the pointer:
/// a raised cosine, full under the pointer and nothing `REACH` tiles away.
pub fn growth(d: f32, amount: f32) -> f32 {
    let x = d.abs() / (TILE * REACH);
    if x >= 1.0 {
        return 1.0;
    }
    let bell = 0.5 * (1.0 + (x * std::f32::consts::PI).cos());
    1.0 + (MAGNIFY - 1.0) * amount * bell
}

/// Lay out tiles whose rest widths are `widths` (logical px) with the
/// pointer at `pointer` (logical px from the glass's left end at rest),
/// grown by `amount`. Returns each tile's (left, width, scale) and the
/// glass's left and right ends, all in logical px from the rest left end.
/// The extra room splits so the point under the pointer stays put.
pub fn lay_out(widths: &[f32], grows: &[bool], pointer: f32, amount: f32) -> (Vec<(f32, f32, f32)>, f32, f32) {
    let rest_w: f32 = 2.0 * PAD_X + widths.iter().sum::<f32>();
    let mut x = PAD_X;
    let mut scales = Vec::with_capacity(widths.len());
    let mut left_extra = 0.0;
    let mut total_extra = 0.0;
    for (i, &w) in widths.iter().enumerate() {
        let s = if grows[i] && amount > 0.0 { growth(x + w / 2.0 - pointer, amount) } else { 1.0 };
        let extra = w * (s - 1.0);
        if pointer >= x + w {
            left_extra += extra;
        } else if pointer > x {
            left_extra += extra * (pointer - x) / w;
        }
        total_extra += extra;
        scales.push(s);
        x += w;
    }
    let left = -left_extra;
    let mut at = left + PAD_X;
    let tiles = widths
        .iter()
        .zip(&scales)
        .map(|(&w, &s)| {
            let t = (at, w * s, s);
            at += w * s;
            t
        })
        .collect();
    (tiles, left, left + rest_w + total_extra)
}

fn timespan(ms: f32) -> windows::Foundation::TimeSpan {
    windows::Foundation::TimeSpan { Duration: (ms * 10_000.0) as i64 }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn surface(graphics: &CompositionGraphicsDevice, w: f32, h: f32) -> Result<CompositionDrawingSurface> {
    graphics.CreateDrawingSurface(Size { Width: w.ceil().max(1.0), Height: h.ceil().max(1.0) }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)
}

/// Where an icon's picture goes on Apple's grid: the part of the bitmap
/// (`size` px square, premultiplied BGRA) that's drawn on, and the rect in
/// a `square` px square it's scaled into: its longer side `BODY` of the
/// square, centred.
fn on_grid(bgra: &[u8], size: u32, square: f32) -> (D2D_RECT_F, D2D_RECT_F) {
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

pub struct Dock {
    compositor: Compositor,
    _target: DesktopWindowTarget,
    graphics: CompositionGraphicsDevice,
    dwrite: IDWriteFactory,
    whole: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow: DropShadow,
    mask_radius: f32,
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
    label_for: Option<String>,
    tiles: Vec<Tile>,
    pub using_lens: bool,
    palette: Palette,
    scale: f32,
    /// The window's size, px.
    size: (f32, f32),
    /// The pointer, logical px from the glass's left end at rest; kept
    /// after it leaves so the icons shrink back where they were.
    pointer: f32,
    inside: bool,
    amount: Spring,
    pressed: Option<String>,
    /// Something changed that the next frame must show.
    dirty: bool,
    motion: bool,
    /// Where things are now (px), from the last frame.
    spots: Vec<Spot>,
    glass_rect: (f32, f32, f32, f32),
    icon_pixels: HashMap<(Icon, u32), Pixels>,
    surfaces: HashMap<(Icon, u32), CompositionDrawingSurface>,
}

impl Dock {
    pub fn new(hwnd: HWND, palette: Palette, device: &ID3D11Device) -> Result<Dock> {
        let compositor = Compositor::new()?;
        let target = unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;
        let d2d_device = unsafe {
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            factory.CreateDevice(&dxgi)?
        };
        let graphics = unsafe { compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&d2d_device)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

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
        Ok(Dock {
            compositor,
            _target: target,
            graphics,
            dwrite,
            whole,
            shadow_visual,
            shadow,
            mask_radius: -1.0,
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
            tiles: Vec::new(),
            using_lens: false,
            palette,
            scale: 0.0,
            size: (0.0, 0.0),
            pointer: 0.0,
            inside: false,
            amount: Spring::new(AMOUNT.0, AMOUNT.1),
            pressed: None,
            dirty: true,
            motion: true,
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
        &self.compositor
    }

    pub fn set_palette(&mut self, palette: Palette) -> Result<()> {
        self.palette = palette;
        self.tint_brush.SetColor(palette.tint)?;
        self.rim_brush.SetColor(palette.rim)?;
        let (d, t) = Self::marks(&self.compositor, &palette)?;
        self.divider_brush.SetColor(d.Color()?)?;
        self.dot_brush.SetColor(t.Color()?)?;
        self.shadow.SetOpacity(palette.shadow * 0.8)?;
        self.label_for = None;
        self.dirty = true;
        Ok(())
    }

    pub fn set_motion(&mut self, motion: bool) {
        self.motion = motion;
    }

    /// The window is `w` x `h` px at display `scale`.
    pub fn layout(&mut self, w: f32, h: f32, scale: f32) -> Result<()> {
        let rescaled = (scale - self.scale).abs() > 1e-3;
        self.size = (w, h);
        self.scale = scale;
        if rescaled {
            // Icons are drawn at their exact size: new scale, new icons.
            self.surfaces.clear();
            self.icon_pixels.clear();
            for t in &mut self.tiles {
                t.small = None;
                t.big = None;
                t.shown = Shown::Nothing;
            }
            // A Mac's Dock barely casts a shadow: wide and faint.
            self.shadow.SetBlurRadius(28.0 * scale)?;
            self.shadow.SetOffset(Vector3 { X: 0.0, Y: 6.0 * scale, Z: 0.0 })?;
            self.shadow.SetOpacity(self.palette.shadow * 0.35)?;
            self.label_for = None;
        }
        self.dirty = true;
        self.apply()
    }

    pub fn appear(&self) -> Result<()> {
        let fade = self.compositor.CreateScalarKeyFrameAnimation()?;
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
        let top = self.glass_top() - 24.0 * self.scale;
        (top.max(0.0).floor(), self.size.1.ceil())
    }

    fn glass_top(&self) -> f32 {
        self.size.1 - (BOTTOM_GAP + DOCK_H) * self.scale
    }

    /// The glass now: (left, top, width, height) px in the window.
    pub fn glass_rect(&self) -> (f32, f32, f32, f32) {
        self.glass_rect
    }

    pub fn radius(&self) -> f32 {
        RADIUS * self.scale
    }

    /// The glass's left end at rest, px.
    fn rest_left(&self) -> f32 {
        (self.size.0 - self.rest_width() * self.scale) / 2.0
    }

    /// The glass's width at rest, logical px.
    fn rest_width(&self) -> f32 {
        2.0 * PAD_X + self.tiles.iter().map(|t| self.tile_w(t)).sum::<f32>()
    }

    fn tile_w(&self, t: &Tile) -> f32 {
        let w = if t.info.kind == Kind::Divider { DIVIDER_W } else { TILE };
        w * t.presence.value.clamp(0.0, 1.2)
    }

    /// The area that takes clicks while the pointer is away: the glass, a
    /// little around it (px: left, top, right, bottom).
    pub fn rest_area(&self) -> (i32, i32, i32, i32) {
        let s = self.scale;
        let l = self.rest_left();
        let r = l + self.rest_width() * s;
        let t = self.glass_top();
        ((l - 8.0 * s).floor() as i32, (t - 8.0 * s).floor() as i32, (r + 8.0 * s).ceil() as i32, self.size.1.ceil() as i32)
    }

    /// The area that takes clicks while the pointer is on the Dock: room for
    /// grown icons and the name too.
    pub fn reach_area(&self) -> (i32, i32, i32, i32) {
        let s = self.scale;
        let extra = (MAGNIFY - 1.0) * TILE * REACH * 1.1 * s;
        let (l, _, r, b) = self.rest_area();
        ((l as f32 - extra).max(0.0) as i32, 0, (r as f32 + extra).min(self.size.0) as i32, b)
    }

    /// Show these tiles. Tiles new since the last call open room for
    /// themselves; tiles gone close theirs.
    pub fn set_tiles(&mut self, infos: Vec<TileInfo>) -> Result<()> {
        let first = self.tiles.is_empty();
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
                if t.leaving {
                    t.leaving = false;
                    t.presence.target = 1.0;
                    t.presence.tune(PRESENCE.0, PRESENCE.1);
                }
                t.dot.SetIsVisible(info.running)?;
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
            if !self.motion {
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
        self.dirty = true;
        self.apply()
    }

    fn new_tile(&self, info: TileInfo) -> Result<Tile> {
        let c = &self.compositor;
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
        self.icons.Children()?.InsertAtTop(&icon)?;
        let dot = c.CreateSpriteVisual()?;
        dot.SetBrush(&self.dot_brush)?;
        let circle = c.CreateEllipseGeometry()?;
        let r = DOT * self.scale.max(1.0) / 2.0;
        circle.SetRadius(Vector2 { X: r, Y: r })?;
        circle.SetCenter(Vector2 { X: r, Y: r })?;
        dot.SetClip(&c.CreateGeometricClipWithGeometry(&circle)?)?;
        dot.SetSize(Vector2 { X: 2.0 * r, Y: 2.0 * r })?;
        dot.SetIsVisible(info.running)?;
        self.icons.Children()?.InsertAtTop(&dot)?;
        if info.kind == Kind::Divider {
            icon.SetIsVisible(false)?;
        }
        Ok(Tile {
            info,
            presence: Spring::new(PRESENCE.0, PRESENCE.1),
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
        })
    }

    fn drop_tile(&self, t: &Tile) -> Result<()> {
        self.icons.Children()?.Remove(&t.icon)?;
        self.icons.Children()?.Remove(&t.dot)
    }

    /// Icon sizes in px: at rest and fully grown.
    pub fn icon_sizes(&self) -> (u32, u32) {
        ((ICON * self.scale).round() as u32, (ICON * MAGNIFY * self.scale).round() as u32)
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
            let s = surface(&self.graphics, size as f32, size as f32)?;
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
        let size = (ICON * MAGNIFY * self.scale).round();
        let s = surface(&self.graphics, size, size)?;
        let letter: Vec<u16> = name.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default().encode_utf16().collect();
        let format = unsafe { self.dwrite.CreateTextFormat(w!("Segoe UI Variable Display"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * 0.45, w!(""))? };
        unsafe {
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        paint(&s, |dc| unsafe {
            let inset = size * (1.0 - BODY) / 2.0;
            let r = D2D_RECT_F { left: inset, top: inset, right: size - inset, bottom: size - inset };
            let fill = dc.CreateSolidColorBrush(&rgba(0.55, 0.57, 0.62, 1.0), None)?;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: size * 0.22, radiusY: size * 0.22 }, &fill);
            let ink = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.95), None)?;
            dc.DrawText(&letter, &format, &r, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            Ok(())
        })?;
        Ok(s)
    }

    /// Icons still to load: (source, px).
    pub fn icons_needed(&self) -> Vec<(Icon, u32)> {
        let (small, big) = self.icon_sizes();
        let mut out = Vec::new();
        for t in &self.tiles {
            let Some(icon) = &t.info.icon else { continue };
            for size in [small, big] {
                let key = (icon.clone(), size);
                if !self.surfaces.contains_key(&key) && !self.icon_pixels.contains_key(&key) {
                    out.push(key);
                }
            }
        }
        out.sort_by_key(|(_, s)| *s);
        out.dedup();
        out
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

    /// Put the pointer over tile `at` (fractions between tiles), for tests.
    pub fn pointer_at_tile(&mut self, at: f32) {
        let mut x = PAD_X;
        let i = at.floor().max(0.0) as usize;
        for (n, t) in self.tiles.iter().enumerate() {
            let w = self.tile_w(t);
            if n == i {
                x += w * (0.5 + at.fract());
                break;
            }
            x += w;
        }
        self.pointer(Some(self.rest_left() + x * self.scale));
    }

    pub fn inside(&self) -> bool {
        self.inside
    }

    /// The tile under `x`, `y` px in the window, if an app's.
    pub fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        if y < self.glass_top() - (MAGNIFY - 1.0) * ICON * self.scale - 4.0 * self.scale {
            return None;
        }
        self.spots.iter().zip(&self.tiles).position(|(s, t)| t.info.kind == Kind::App && !t.leaving && x >= s.left && x < s.left + s.width)
    }

    /// Is `y` px (and `x`) on the Dock, grown icons included?
    pub fn over(&self, x: f32, y: f32) -> bool {
        let (gl, gt, gw, _) = self.glass_rect;
        let top = gt - (MAGNIFY - 1.0) * ICON * self.scale * self.amount.value.max(0.0) - 6.0 * self.scale;
        x >= gl && x <= gl + gw && y >= top
    }

    pub fn key(&self, i: usize) -> Option<&str> {
        self.tiles.get(i).map(|t| t.info.key.as_str())
    }

    pub fn press(&mut self, key: Option<String>) {
        self.pressed = key;
        self.dirty = true;
    }

    /// Bounce `key`'s icon while its app starts (until `landed`).
    pub fn bounce(&mut self, key: &str, attention: bool) {
        let kind = if attention { BounceKind::Attention } else { BounceKind::Launch };
        if let Some(t) = self.tiles.iter_mut().find(|t| t.info.key == key) {
            match &mut t.bounce {
                Some(b) if b.kind == kind => b.stop = false,
                _ => t.bounce = Some(Bounce { kind, t: 0.0, stop: false }),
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

    pub fn moving(&self) -> bool {
        self.dirty || self.amount.moving() || self.tiles.iter().any(|t| t.presence.moving() || t.bounce.is_some())
    }

    /// Move everything on by `dt` seconds. True while still moving.
    pub fn step(&mut self, dt: f32) -> Result<bool> {
        self.amount.step(dt);
        let mut gone = Vec::new();
        for (i, t) in self.tiles.iter_mut().enumerate() {
            t.presence.step(dt);
            if t.leaving && (!t.presence.moving() || t.presence.value < 0.01) {
                gone.push(i);
            }
            if let Some(b) = &mut t.bounce {
                let before = b.jumps();
                b.t += dt;
                let ended = b.jumps() > before;
                let done = match b.kind {
                    BounceKind::Launch => (b.stop && ended) || b.t > BOUNCE_LIMIT_S,
                    BounceKind::Attention => b.jumps() >= ATTENTION_BOUNCES || (b.stop && ended),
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
        Ok(self.moving())
    }

    /// Place everything where the motion has it now.
    fn apply(&mut self) -> Result<()> {
        self.dirty = false;
        if self.scale <= 0.0 {
            return Ok(());
        }
        let s = self.scale;
        let widths: Vec<f32> = self.tiles.iter().map(|t| self.tile_w(t)).collect();
        let grows: Vec<bool> = self.tiles.iter().map(|t| t.info.kind == Kind::App).collect();
        let amount = self.amount.value.clamp(0.0, 1.0);
        let (lay, left, right) = lay_out(&widths, &grows, self.pointer, amount);
        let x0 = self.rest_left();
        let top = self.glass_top();
        let (gl, gw, gh) = (x0 + left * s, (right - left) * s, DOCK_H * s);
        self.glass_rect = (gl, top, gw, gh);
        self.place_glass(gl, top, gw, gh)?;

        let (small, big) = self.icon_sizes();
        let base_bottom = top + (ICON_TOP + ICON) * s;
        let mut spots = Vec::with_capacity(lay.len());
        let mut divider = 0;
        let mut hovered = None;
        for i in 0..self.tiles.len() {
            let (tl, tw, scale) = lay[i];
            let spot = Spot { left: x0 + tl * s, width: tw * s };
            spots.push(spot);
            let presence = self.tiles[i].presence.value.clamp(0.0, 1.0);
            if self.tiles[i].info.kind == Kind::Divider {
                let line = self.divider(divider)?;
                divider += 1;
                let hair = s.max(1.0).round();
                let h = DOCK_H * 0.56 * s;
                line.SetSize(Vector2 { X: hair, Y: h })?;
                line.SetOffset(Vector3 { X: (spot.left + spot.width / 2.0 - hair / 2.0).round(), Y: top + (DOCK_H * s - h) / 2.0, Z: 0.0 })?;
                line.SetOpacity(presence)?;
                continue;
            }
            // The icon's picture: crisp at rest, the big one when grown.
            let display = ICON * scale * s;
            let want_big = display > small as f32 * 1.06;
            let needs = self.tiles[i].small.is_none() || (want_big && self.tiles[i].big.is_none());
            if needs {
                if let Some(icon) = self.tiles[i].info.icon.clone() {
                    if self.tiles[i].small.is_none() {
                        self.tiles[i].small = self.icon_surface(&icon, small);
                    }
                    if self.tiles[i].big.is_none() {
                        self.tiles[i].big = self.icon_surface(&icon, big);
                    }
                }
            }
            let t = &self.tiles[i];
            let (want, surf) = match (want_big, &t.small, &t.big) {
                (true, _, Some(b)) => (Shown::Big, Some(b.clone())),
                (_, Some(sm), _) => (Shown::Small, Some(sm.clone())),
                (false, None, Some(b)) => (Shown::Big, Some(b.clone())),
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
            let t = &mut self.tiles[i];
            t.shown = want;
            let has_picture = want != Shown::Nothing;
            let size = ICON * scale * s * presence;
            let lift = t.bounce.as_ref().map(|b| b.height()).unwrap_or(0.0) * s;
            let cx = spot.left + spot.width / 2.0;
            t.icon.SetSize(Vector2 { X: size, Y: size })?;
            t.icon.SetOffset(Vector3 { X: cx - size / 2.0, Y: base_bottom - size - lift, Z: 0.0 })?;
            t.icon.SetOpacity(if t.leaving { presence } else { presence.max(0.0).powf(0.5) })?;
            t.icon.SetIsVisible(has_picture)?;
            t.press.SetIsVisible(self.pressed.as_deref() == Some(t.info.key.as_str()))?;
            let r = DOT * s.max(1.0) / 2.0;
            t.dot.SetOffset(Vector3 { X: (cx - r).round(), Y: (top + (DOCK_H - DOT_Y) * s - r).round(), Z: 0.0 })?;
            if self.inside && !t.leaving && self.pointer_px() >= spot.left && self.pointer_px() < spot.left + spot.width {
                hovered = Some(i);
            }
        }
        for extra in self.dividers.iter().skip(divider) {
            extra.SetIsVisible(false)?;
        }
        self.spots = spots;
        self.place_label(hovered)
    }

    fn pointer_px(&self) -> f32 {
        self.rest_left() + self.pointer * self.scale
    }

    fn divider(&mut self, i: usize) -> Result<SpriteVisual> {
        while self.dividers.len() <= i {
            let v = self.compositor.CreateSpriteVisual()?;
            v.SetBrush(&self.divider_brush)?;
            self.icons.Children()?.InsertAtBottom(&v)?;
            self.dividers.push(v);
        }
        let v = self.dividers[i].clone();
        v.SetIsVisible(true)?;
        Ok(v)
    }

    fn place_glass(&mut self, x: f32, y: f32, w: f32, h: f32) -> Result<()> {
        let s = self.scale;
        let r = RADIUS * s;
        let size = Vector2 { X: w, Y: h };
        self.glass_root.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.glass_root.SetSize(size)?;
        self.glass_clip.SetSize(size)?;
        self.glass_clip.SetCornerRadius(Vector2 { X: r, Y: r })?;
        let hair = s.max(1.0);
        self.rim_geometry.SetOffset(Vector2 { X: hair / 2.0, Y: hair / 2.0 })?;
        self.rim_geometry.SetSize(Vector2 { X: w - hair, Y: h - hair })?;
        self.rim_geometry.SetCornerRadius(Vector2 { X: r - hair / 2.0, Y: r - hair / 2.0 })?;
        self.rim_shape.SetStrokeThickness(hair)?;
        self.shadow_visual.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.shadow_visual.SetSize(size)?;
        if (self.mask_radius - r).abs() > 0.01 {
            self.mask_radius = r;
            let side = 2.0 * r.ceil() + 2.0;
            let mask = surface(&self.graphics, side, side)?;
            paint(&mask, |dc| unsafe {
                let black = dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 1.0), None)?;
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.0, top: 0.0, right: side, bottom: side }, radiusX: r, radiusY: r }, &black);
                Ok(())
            })?;
            let source = self.compositor.CreateSurfaceBrushWithSurface(&mask)?;
            let grid = self.compositor.CreateNineGridBrush()?;
            grid.SetSource(&source)?;
            grid.SetInsets(r.ceil() + 1.0)?;
            self.shadow.SetMask(&grid)?;
        }
        if let Some(b) = &self.lens_brush {
            // Mac glass is drawn for the band around the glass.
            let (band_top, _) = self.lens_band();
            b.SetOffset(Vector2 { X: -x, Y: -(y - band_top) })?;
        }
        Ok(())
    }

    /// The name above the pointed-at icon.
    fn place_label(&mut self, hovered: Option<usize>) -> Result<()> {
        let Some(i) = hovered else {
            self.label.SetIsVisible(false)?;
            return Ok(());
        };
        let s = self.scale;
        let name = self.tiles[i].info.name.clone();
        if self.label_for.as_deref() != Some(name.as_str()) {
            self.draw_label(&name)?;
            self.label_for = Some(name);
        }
        let spot = self.spots[i];
        let t = &self.tiles[i];
        let margin = (1.0 - BODY) / 2.0 * t.icon.Size()?.Y;
        let icon_top = t.icon.Offset()?.Y + margin + t.bounce.as_ref().map(|b| b.height()).unwrap_or(0.0) * s;
        let size = self.label.Size()?;
        let x = (spot.left + spot.width / 2.0 - size.X / 2.0).clamp(0.0, (self.size.0 - size.X).max(0.0));
        let grown = ICON * (1.0 + (MAGNIFY - 1.0) * self.amount.value.clamp(0.0, 1.0));
        let resting_top = self.glass_top() + (ICON_TOP + ICON) * s - grown * (1.0 + BODY) / 2.0 * s;
        let y = icon_top.min(resting_top) - LABEL_GAP * s - size.Y;
        self.label.SetOffset(Vector3 { X: x.round(), Y: y.round(), Z: 0.0 })?;
        self.label.SetIsVisible(true)
    }

    fn draw_label(&mut self, name: &str) -> Result<()> {
        let s = self.scale;
        let text: Vec<u16> = name.encode_utf16().collect();
        let format = unsafe {
            let f = self.dwrite.CreateTextFormat(w!("Segoe UI Variable Text"), None, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, LABEL_SIZE * s, w!(""))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f
        };
        let layout = unsafe { self.dwrite.CreateTextLayout(&text, &format, 2000.0 * s, LABEL_H * s)? };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m)? };
        let (w, h) = ((m.widthIncludingTrailingWhitespace + 2.0 * LABEL_PAD * s).ceil(), (LABEL_H * s).ceil());
        let surf = surface(&self.graphics, w, h)?;
        let p = self.palette;
        paint(&surf, |dc| unsafe {
            let r = LABEL_RADIUS * s;
            let shape = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.5, top: 0.5, right: w - 0.5, bottom: h - 0.5 }, radiusX: r, radiusY: r };
            let fill = if p.dark { rgba(0.13, 0.13, 0.14, 0.86) } else { rgba(0.97, 0.97, 0.98, 0.92) };
            dc.FillRoundedRectangle(&shape, &dc.CreateSolidColorBrush(&fill, None)?);
            let edge = if p.dark { rgba(1.0, 1.0, 1.0, 0.16) } else { rgba(0.0, 0.0, 0.0, 0.12) };
            dc.DrawRoundedRectangle(&shape, &dc.CreateSolidColorBrush(&edge, None)?, 1.0, None);
            let ink = dc.CreateSolidColorBrush(&p.label, None)?;
            dc.DrawTextLayout(D2D_POINT_2F { x: LABEL_PAD * s, y: 0.0 }, &layout, &ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            Ok(())
        })?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&surf)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.label.SetBrush(&brush)?;
        self.label.SetSize(Vector2 { X: w, Y: h })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!((to.bottom - to.top - 82.0).abs() < 1e-3);
        assert!(((to.left + to.right) / 2.0 - 50.0).abs() < 1e-3);
        assert!(((to.top + to.bottom) / 2.0 - 50.0).abs() < 1e-3);
    }

    #[test]
    fn growth_is_a_bell() {
        assert!((growth(0.0, 1.0) - MAGNIFY).abs() < 1e-5);
        assert!((growth(TILE * REACH, 1.0) - 1.0).abs() < 1e-5);
        assert!(growth(TILE, 1.0) < growth(TILE * 0.5, 1.0));
        assert_eq!(growth(0.0, 0.0), 1.0);
    }

    #[test]
    fn the_pointed_at_spot_stays_under_the_pointer() {
        let widths = vec![TILE; 9];
        let grows = vec![true; 9];
        for pointer in [PAD_X + 10.0, PAD_X + 4.5 * TILE, PAD_X + 7.2 * TILE] {
            let (tiles, _, _) = lay_out(&widths, &grows, pointer, 1.0);
            // The tile under the pointer, at rest and grown.
            let i = ((pointer - PAD_X) / TILE) as usize;
            let frac = (pointer - PAD_X - i as f32 * TILE) / TILE;
            let (l, w, _) = tiles[i];
            assert!((l + w * frac - pointer).abs() < 0.01, "pointer {pointer}: {} vs {pointer}", l + w * frac);
        }
    }

    #[test]
    fn at_rest_nothing_moves() {
        let widths = vec![TILE, TILE, DIVIDER_W, TILE];
        let grows = vec![true, true, false, true];
        let (tiles, left, right) = lay_out(&widths, &grows, 30.0, 0.0);
        assert_eq!(left, 0.0);
        assert!((right - (2.0 * PAD_X + 3.0 * TILE + DIVIDER_W)).abs() < 1e-4);
        assert!((tiles[3].0 - (PAD_X + 2.0 * TILE + DIVIDER_W)).abs() < 1e-4);
    }

    #[test]
    fn the_glass_widens_on_both_sides() {
        let widths = vec![TILE; 9];
        let grows = vec![true; 9];
        let (_, left, right) = lay_out(&widths, &grows, PAD_X + 4.5 * TILE, 1.0);
        let rest = 2.0 * PAD_X + 9.0 * TILE;
        assert!(left < -10.0 && right > rest + 10.0);
        assert!(((-left) - (right - rest)).abs() < 1.0, "centred pointer grows evenly");
    }
}
