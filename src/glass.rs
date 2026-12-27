//! A sheet of glass: one window that holds any number of glass pieces, each
//! with its shadow, and one picture drawn over them all. Control Center,
//! the window overview's bar and the pop-ups are made of these.
//!
//! The owner has the window's messages: it hands on `WM_TIMER` (`timer`) and
//! the message it chose for "there's a new frame behind the glass" (`frame`).

use crate::bar::Palette;
use crate::dockwin::StageView;
use crate::info;
use crate::kit::{paint, timespan, Kit, ShadowShape};
use crate::lens;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{ComInterface, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{BOOL, HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, MonitorFromRect, SetWindowRgn, MONITOR_DEFAULTTONEAREST, RGN_OR};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Around the pieces, for their shadows, points.
pub const MARGIN: f32 = 36.0;
const SHOW_TIMER: usize = 9001;
const HIDE_TIMER: usize = 9002;
/// The longest to wait for Mac glass before showing with Windows' blur, ms.
const SHOW_MS: u32 = 120;
const FADE_MS: u32 = 160;
const GROW_MS: f32 = 260.0;

/// A piece of glass, px in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

struct Slab {
    root: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow: DropShadow,
    shadow_shape: ShadowShape,
    clip: CompositionRoundedRectangleGeometry,
    glass: SpriteVisual,
    tint: SpriteVisual,
    rim: CompositionRoundedRectangleGeometry,
    rim_visual: ShapeVisual,
}

pub struct Sheet {
    pub hwnd: HWND,
    pub kit: Kit,
    pub stage: Option<Rc<StageView>>,
    pub palette: Palette,
    pub window: RECT,
    pub scale: f32,
    pub open: bool,
    /// What's denser than the user's tint: words need calm glass.
    pub denser: f32,
    /// Where it grows from and shrinks to, px in the window. None: it's
    /// just there, and fades away.
    pub from: Option<(f32, f32)>,
    /// Takes the keyboard while it's open.
    pub focus: bool,
    name: &'static str,
    message: u32,
    _target: DesktopWindowTarget,
    whole: ContainerVisual,
    content: SpriteVisual,
    slabs: Vec<Slab>,
    pieces: Vec<Piece>,
    fallback: CompositionBrush,
    tint_brush: CompositionColorBrush,
    rim_brush: CompositionColorBrush,
    lens: Option<lens::Lens>,
    glass_ok: bool,
    shown: bool,
    asked: Instant,
    previous: HWND,
}

impl Sheet {
    pub fn new(kit: &Kit, class: PCWSTR, title: PCWSTR, proc: WNDPROC, name: &'static str, message: u32, palette: Palette, stage: Option<Rc<StageView>>) -> Result<Sheet> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            RegisterClassW(&WNDCLASSW { lpfnWndProc: proc, hInstance: instance.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, class, title, WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
            if hwnd.0 == 0 {
                return Err(windows::core::Error::from_win32());
            }
            let on = BOOL(1);
            for what in [DWMWA_USE_HOSTBACKDROPBRUSH, DWMWA_TRANSITIONS_FORCEDISABLED] {
                let _ = DwmSetWindowAttribute(hwnd, what, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
            }
            let c = &kit.compositor;
            let target = kit.target(hwnd)?;
            let all = Vector2 { X: 1.0, Y: 1.0 };
            let whole = c.CreateContainerVisual()?;
            whole.SetRelativeSizeAdjustment(all)?;
            target.SetRoot(&whole)?;
            let content = c.CreateSpriteVisual()?;
            content.SetRelativeSizeAdjustment(all)?;
            whole.Children()?.InsertAtTop(&content)?;
            Ok(Sheet {
                hwnd,
                kit: kit.clone(),
                stage,
                palette,
                window: RECT::default(),
                scale: 1.0,
                open: false,
                denser: 0.17,
                from: None,
                focus: true,
                name,
                message,
                _target: target,
                whole,
                content,
                slabs: Vec::new(),
                pieces: Vec::new(),
                fallback: c.CreateHostBackdropBrush()?.cast()?,
                tint_brush: c.CreateColorBrushWithColor(palette.tint)?,
                rim_brush: c.CreateColorBrushWithColor(palette.rim)?,
                lens: None,
                glass_ok: false,
                shown: false,
                asked: Instant::now(),
                previous: HWND(0),
            })
        }
    }

    /// Mac glass may be used (or no longer).
    pub fn set_liquid(&mut self, on: bool) {
        self.glass_ok = on && self.stage.is_none() && lens::exclude_from_capture(&[self.hwnd], true);
        if !on {
            self.lens = None;
            lens::exclude_from_capture(&[self.hwnd], false);
        }
    }

    /// A layer of the owner's own, over what `draw` drew.
    pub fn layer(&self) -> Result<ContainerVisual> {
        let v = self.kit.compositor.CreateContainerVisual()?;
        self.whole.Children()?.InsertAtTop(&v)?;
        Ok(v)
    }

    /// The owner draws its picture again after this.
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        let _ = self.tint_brush.SetColor(palette.tint);
        let _ = self.rim_brush.SetColor(palette.rim);
        self.render();
    }

    /// Lay the sheet out at `window` (desktop px), not shown yet. Draw on it
    /// with `draw`, then `show`.
    pub fn lay(&mut self, window: RECT, scale: f32, pieces: Vec<Piece>) -> Result<()> {
        unsafe {
            let _ = KillTimer(self.hwnd, HIDE_TIMER);
        }
        self.window = window;
        self.scale = scale;
        self.pieces = pieces;
        while self.slabs.len() < self.pieces.len() {
            let s = self.slab()?;
            self.slabs.push(s);
        }
        for i in 0..self.slabs.len() {
            self.fit(i)?;
        }
        self.region();
        Ok(())
    }

    /// Show it once the glass is in (within a moment either way).
    pub fn show(&mut self) {
        let front = unsafe { GetForegroundWindow() };
        if front != self.hwnd {
            self.previous = front;
        }
        self.open = true;
        self.shown = false;
        self.asked = Instant::now();
        let _ = self.whole.StopAnimation(&HSTRING::from("Opacity"));
        let _ = self.whole.SetOpacity(0.0);
        let w = self.window;
        let quiet = self.stage.is_some() || !self.focus;
        unsafe {
            let flags = if quiet { SWP_NOACTIVATE } else { SET_WINDOW_POS_FLAGS(0) };
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, w.left, w.top, w.right - w.left, w.bottom - w.top, SWP_SHOWWINDOW | flags);
        }
        self.start_glass();
    }

    /// It's open and was laid out anew: go there, as it is.
    pub fn moved(&mut self) {
        if !self.open {
            return;
        }
        let w = self.window;
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND(0), w.left, w.top, w.right - w.left, w.bottom - w.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS);
        }
        if self.lens.is_some() {
            self.render();
        }
    }

    /// The window was dragged there, by its own glass.
    pub fn dragged(&mut self, window: RECT) {
        self.window = window;
        if self.lens.is_some() && self.stage.is_none() {
            self.render();
        }
    }

    /// Outside any borrow of the owner's, as it sends messages.
    pub fn take_keyboard(hwnd: HWND) {
        unsafe {
            // Windows may refuse when no key or click of TIDE's led here.
            if !SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() != hwnd {
                SwitchToThisWindow(hwnd, true);
            }
            SetFocus(hwnd);
        }
    }

    /// Fade away. Returns the window to give the keyboard back to.
    pub fn hide(&mut self) -> Option<HWND> {
        if !self.open {
            return None;
        }
        self.open = false;
        unsafe {
            let _ = KillTimer(self.hwnd, SHOW_TIMER);
            // No more clicks here while it fades.
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as i32);
            SetTimer(self.hwnd, HIDE_TIMER, if self.shown { FADE_MS + 20 } else { 1 }, None);
        }
        let _ = self.animate("Opacity", 0.0, FADE_MS as f32);
        (self.previous.0 != 0).then_some(self.previous)
    }

    /// True if the timer was the sheet's own.
    pub fn timer(&mut self, id: usize) -> bool {
        unsafe {
            match id {
                SHOW_TIMER => {
                    let _ = KillTimer(self.hwnd, id);
                    let _ = self.brushes();
                    self.reveal();
                }
                HIDE_TIMER => {
                    let _ = KillTimer(self.hwnd, id);
                    if !self.open {
                        ShowWindow(self.hwnd, SW_HIDE);
                        let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                        SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex & !WS_EX_TRANSPARENT.0) as i32);
                        if let Some(l) = self.lens.as_mut().filter(|_| self.stage.is_none()) {
                            l.stop();
                        }
                    }
                }
                _ => return false,
            }
        }
        true
    }

    /// Something changed behind the glass.
    pub fn frame(&mut self) {
        if self.open && self.lens.as_mut().is_some_and(|l| l.take_frame()) {
            self.render();
            self.reveal();
        }
    }

    /// The picture over the glass, in px from the window's top left.
    pub fn draw(&self, f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<()> {
        let (w, h) = ((self.window.right - self.window.left) as f32, (self.window.bottom - self.window.top) as f32);
        let surface = self.kit.surface(w, h)?;
        paint(&surface, f)?;
        self.content.SetBrush(&self.kit.picture(&surface)?)
    }

    fn start_glass(&mut self) {
        if self.lens.is_none() && (self.glass_ok || self.stage.is_some()) {
            self.lens = lens::Lens::new(&self.kit.compositor, self.hwnd, self.message).ok();
        }
        if let Some(st) = self.stage.clone() {
            if let Some(l) = self.lens.as_mut() {
                let _ = l.show_still(&st.pixels, st.width, st.height, (st.area.left, st.area.top));
            }
            self.render();
            return self.reveal();
        }
        let window = self.window;
        let monitor = unsafe { MonitorFromRect(&window, MONITOR_DEFAULTTONEAREST) };
        if !(self.glass_ok && self.lens.as_mut().is_some_and(|l| l.start(monitor))) {
            let _ = self.brushes();
            return self.reveal();
        }
        if let Some(l) = self.lens.as_mut() {
            l.set_cover(window.right - window.left, window.bottom - window.top);
        }
        unsafe { SetTimer(self.hwnd, SHOW_TIMER, SHOW_MS, None) };
        // The screen's being captured already: glass at once.
        self.frame();
    }

    fn render(&mut self) {
        let shapes: Vec<lens::LensShape> = self
            .pieces
            .iter()
            .map(|p| lens::LensShape { cx: p.x + p.w / 2.0, cy: p.y + p.h / 2.0, half_width: p.w / 2.0, half_height: p.h / 2.0, top_radius: p.r, bottom_radius: p.r, power: 2.0 })
            .collect();
        let tone = lens::Tone { light: if self.palette.dark { 0.0 } else { 1.0 }, tint: (crate::prefs::get().tint + self.denser).min(0.9) };
        if let Some(l) = self.lens.as_mut() {
            // Only for changes behind it: drawing the sheet itself counts as
            // a change too, and it would be drawn over and over.
            let w = self.window;
            let around = |by: i32| RECT { left: w.left - by, top: w.top - by, right: w.right + by, bottom: w.bottom + by };
            l.watch(Some(around(24)));
            l.own(Some(around(2)));
            l.render(self.window, &shapes, 0.0, self.scale, tone);
        }
        let _ = self.brushes();
    }

    /// Mac glass on every piece once it's drawn, or Windows' blur.
    fn brushes(&self) -> Result<()> {
        let lens = self.lens.as_ref().filter(|l| l.ready());
        for (slab, p) in self.slabs.iter().zip(&self.pieces) {
            match lens {
                Some(l) => slab.glass.SetBrush(&l.brush_at(&self.kit.compositor, p.x, p.y)?)?,
                None => slab.glass.SetBrush(&self.fallback)?,
            }
            slab.tint.SetIsVisible(lens.is_none())?;
            slab.rim_visual.SetIsVisible(lens.is_none())?;
        }
        Ok(())
    }

    fn reveal(&mut self) {
        if !self.open || self.shown {
            return;
        }
        self.shown = true;
        unsafe {
            let _ = KillTimer(self.hwnd, SHOW_TIMER);
        }
        let prefs = crate::prefs::get();
        match self.from.filter(|_| prefs.motion != 2) {
            Some((x, y)) => {
                let _ = self.whole.SetCenterPoint(Vector3 { X: x, Y: y, Z: 0.0 });
                let _ = self.grow(GROW_MS / prefs.speed());
                let _ = self.animate("Opacity", 1.0, 0.5 * GROW_MS / prefs.speed());
            }
            None => {
                let _ = self.whole.SetOpacity(1.0);
            }
        }
        let glass = if self.lens.as_ref().is_some_and(|l| l.ready()) { "Mac glass" } else { "Windows' blur" };
        info!("{}: up in {:.1} ms, {glass}", self.name, self.asked.elapsed().as_secs_f32() * 1000.0);
    }

    fn grow(&self, ms: f32) -> Result<()> {
        let c = &self.kit.compositor;
        let a = c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrame(0.0, Vector3 { X: 0.92, Y: 0.92, Z: 1.0 })?;
        // Fast in, soft landing.
        let ease = c.CreateCubicBezierEasingFunction(Vector2 { X: 0.16, Y: 1.0 }, Vector2 { X: 0.3, Y: 1.0 })?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: 1.0, Y: 1.0, Z: 1.0 }, &ease)?;
        a.SetDuration(timespan(ms))?;
        self.whole.StartAnimation(&HSTRING::from("Scale"), &a)
    }

    fn animate(&self, what: &str, to: f32, ms: f32) -> Result<()> {
        let a = self.kit.compositor.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(1.0, to)?;
        a.SetDuration(timespan(if crate::prefs::get().motion == 2 { 1.0 } else { ms }))?;
        self.whole.StartAnimation(&HSTRING::from(what), &a)
    }

    /// Clicks go to the pieces only.
    fn region(&self) {
        unsafe {
            // Room for the shadows too: a region clips what's drawn.
            let m = (MARGIN * self.scale) as i32;
            let all = CreateRectRgn(0, 0, 0, 0);
            for p in &self.pieces {
                let one = CreateRectRgn(p.x as i32 - m, p.y as i32 - m, (p.x + p.w) as i32 + m, (p.y + p.h) as i32 + m);
                CombineRgn(all, all, one, RGN_OR);
                DeleteObject(one);
            }
            SetWindowRgn(self.hwnd, all, true);
        }
    }

    fn slab(&self) -> Result<Slab> {
        let c = &self.kit.compositor;
        let shadow_visual = c.CreateSpriteVisual()?;
        let shadow = c.CreateDropShadow()?;
        shadow.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        shadow_visual.SetShadow(&shadow)?;
        self.whole.Children()?.InsertAtBottom(&shadow_visual)?;
        let root = c.CreateContainerVisual()?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        root.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        let all = Vector2 { X: 1.0, Y: 1.0 };
        let glass = c.CreateSpriteVisual()?;
        glass.SetRelativeSizeAdjustment(all)?;
        root.Children()?.InsertAtTop(&glass)?;
        let tint = c.CreateSpriteVisual()?;
        tint.SetBrush(&self.tint_brush)?;
        tint.SetRelativeSizeAdjustment(all)?;
        root.Children()?.InsertAtTop(&tint)?;
        let rim_visual = c.CreateShapeVisual()?;
        let rim = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&rim)?;
        shape.SetStrokeBrush(&self.rim_brush)?;
        shape.SetStrokeThickness(self.scale.max(1.0))?;
        rim_visual.Shapes()?.Append(&shape)?;
        rim_visual.SetRelativeSizeAdjustment(all)?;
        root.Children()?.InsertAtTop(&rim_visual)?;
        self.whole.Children()?.InsertBelow(&root, &self.content)?;
        Ok(Slab { root, shadow_visual, shadow, shadow_shape: ShadowShape::new(), clip, glass, tint, rim, rim_visual })
    }

    fn fit(&mut self, i: usize) -> Result<()> {
        let s = self.scale;
        let slab = &mut self.slabs[i];
        let on = i < self.pieces.len();
        slab.root.SetIsVisible(on)?;
        slab.shadow_visual.SetIsVisible(on)?;
        let Some(p) = self.pieces.get(i) else { return Ok(()) };
        slab.shadow.SetBlurRadius(26.0 * s)?;
        slab.shadow.SetOffset(Vector3 { X: 0.0, Y: 8.0 * s, Z: 0.0 })?;
        slab.shadow.SetOpacity(self.palette.shadow * 0.8)?;
        slab.shadow_shape.fit(&self.kit.compositor, &self.kit.graphics, &slab.shadow, p.w, p.h, p.r)?;
        let size = Vector2 { X: p.w, Y: p.h };
        let at = Vector3 { X: p.x, Y: p.y, Z: 0.0 };
        slab.root.SetOffset(at)?;
        slab.root.SetSize(size)?;
        slab.clip.SetSize(size)?;
        slab.clip.SetCornerRadius(Vector2 { X: p.r, Y: p.r })?;
        slab.shadow_visual.SetOffset(at)?;
        slab.shadow_visual.SetSize(size)?;
        let hair = s.max(1.0);
        slab.rim.SetOffset(Vector2 { X: hair / 2.0, Y: hair / 2.0 })?;
        slab.rim.SetSize(Vector2 { X: p.w - hair, Y: p.h - hair })?;
        slab.rim.SetCornerRadius(Vector2 { X: p.r - hair / 2.0, Y: p.r - hair / 2.0 })
    }
}
