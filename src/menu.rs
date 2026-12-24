//! Mac-style menus on glass: the Dock's right-click menus, the Menu Bar's
//! menus and the Dock's settings (rows can be switches and sliders too).
//!
//! One window holds the menu and its open submenu; it's made once and
//! reused. It takes the keyboard while open (arrows, Enter, Esc) and gives
//! it back when it closes; clicking anywhere else closes it. What's chosen
//! goes to the function given to `open`, after the menu is out of the way.
//!
//! Measures follow macOS's menus: 24 pt rows of 13 pt text, 5 pt in from
//! the edge, the chosen row in the accent colour; the choice blinks once.

use crate::bar::Palette;
use crate::dockwin::StageView;
use crate::kit::{paint, rgba, timespan, Kit};
use crate::{elog, info, lens};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, ComInterface, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, RGN_OR};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.Menu");
const WM_MENU_LENS: u32 = WM_APP + 40;
/// Shows anyway if Mac glass is slow to arrive.
const SHOW_TIMER: usize = 1;
const SHOW_MS: u32 = 70;
/// Moving across other rows toward an open submenu doesn't close it at once.
const HOVER_TIMER: usize = 2;
const HOVER_MS: u32 = 160;
const BLINK_TIMER: usize = 3;
const BLINK_MS: u32 = 45;
const HIDE_TIMER: usize = 4;
const FADE_MS: u32 = 140;

const PAD: f32 = 5.0;
const ROW_H: f32 = 24.0;
const LINE_H: f32 = 11.0;
const TITLE_H: f32 = 34.0;
const SWITCH_H: f32 = 34.0;
const SLIDER_H: f32 = 56.0;
const RADIUS: f32 = 13.0;
const HOT_RADIUS: f32 = 8.0;
const TEXT: f32 = 13.0;
/// Where text starts, with and without room for check marks.
const INDENT: f32 = 12.0;
const CHECKED_INDENT: f32 = 24.0;
const MIN_W: f32 = 150.0;
const MAX_TEXT: f32 = 300.0;
const PANEL_W: f32 = 340.0;
/// Between a menu and its submenu.
const SUB_GAP: f32 = 8.0;
/// Around the panes, for their shadows.
const MARGIN: f32 = 36.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Item { title: String, id: u32, checked: bool, enabled: bool, keys: String, sub: Vec<Row> },
    Line,
    Title(String),
    Switch { title: String, id: u32, on: bool },
    /// `value` runs from 0 to 1.
    Slider { title: String, id: u32, value: f32, low: String, high: String },
}

impl Row {
    pub fn item(title: impl Into<String>, id: u32) -> Row {
        Row::Item { title: title.into(), id, checked: false, enabled: true, keys: String::new(), sub: Vec::new() }
    }

    pub fn check(title: impl Into<String>, id: u32, on: bool) -> Row {
        Row::Item { title: title.into(), id, checked: on, enabled: true, keys: String::new(), sub: Vec::new() }
    }

    pub fn off(title: impl Into<String>) -> Row {
        Row::Item { title: title.into(), id: 0, checked: false, enabled: false, keys: String::new(), sub: Vec::new() }
    }

    pub fn keyed(title: impl Into<String>, id: u32, keys: &str) -> Row {
        Row::Item { title: title.into(), id, checked: false, enabled: true, keys: keys.into(), sub: Vec::new() }
    }

    pub fn sub(title: impl Into<String>, rows: Vec<Row>) -> Row {
        Row::Item { title: title.into(), id: 0, checked: false, enabled: true, keys: String::new(), sub: rows }
    }

    fn height(&self) -> f32 {
        match self {
            Row::Item { .. } => ROW_H,
            Row::Line => LINE_H,
            Row::Title(_) => TITLE_H,
            Row::Switch { .. } => SWITCH_H,
            Row::Slider { .. } => SLIDER_H,
        }
    }

    /// Can be pointed at and chosen.
    fn live(&self) -> bool {
        matches!(self, Row::Item { enabled: true, .. })
    }
}

/// What the user did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Item(u32),
    Switch(u32, bool),
    /// A slider's new value; the last flag: let go.
    Slide(u32, f32, bool),
    /// The menu went away (after any `Item`).
    Closed,
}

/// Where the menu goes, desktop px: centred above a point, or down and
/// right from one.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    Above(i32, i32),
    Below(i32, i32),
}

struct Slab {
    root: ContainerVisual,
    shadow: SpriteVisual,
    clip: CompositionRoundedRectangleGeometry,
    glass: SpriteVisual,
    tint: SpriteVisual,
    rim: CompositionRoundedRectangleGeometry,
    rim_visual: ShapeVisual,
    content: SpriteVisual,
}

struct Pane {
    rows: Vec<Row>,
    /// px in the window.
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    hot: Option<usize>,
}

struct Menu {
    hwnd: HWND,
    kit: Kit,
    _target: DesktopWindowTarget,
    whole: ContainerVisual,
    slabs: Vec<Slab>,
    fallback: CompositionBrush,
    tint_brush: CompositionColorBrush,
    rim_brush: CompositionColorBrush,
    shadow: DropShadow,
    lens: Option<lens::Lens>,
    glass_ok: bool,
    stage: Option<Rc<StageView>>,
    palette: Palette,
    panes: Vec<Pane>,
    /// Each submenu's place, worked out at opening: (row, x, y, w, h).
    subs: Vec<(usize, f32, f32, f32, f32)>,
    who: fn(Pick),
    open: bool,
    shown: bool,
    asked: std::time::Instant,
    scale: f32,
    window: RECT,
    previous: HWND,
    /// The row the pointer has moved on to while a submenu is open.
    pending: Option<usize>,
    dragging: Option<usize>,
    picked: Option<(u32, u32)>,
    tracking: bool,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        slot.as_mut().map(f)
    })
}

/// Rows' tops and heights, points from the pane's top.
fn places(rows: &[Row]) -> Vec<(f32, f32)> {
    let mut y = PAD;
    rows.iter()
        .map(|r| {
            let p = (y, r.height());
            y += r.height();
            p
        })
        .collect()
}

fn pane_height(rows: &[Row]) -> f32 {
    2.0 * PAD + rows.iter().map(|r| r.height()).sum::<f32>()
}

/// Where a pane of `w` x `h` goes, kept inside `area` (px).
fn place(anchor: Anchor, w: i32, h: i32, area: RECT, gap: i32) -> (i32, i32) {
    let (x, y) = match anchor {
        Anchor::Above(x, y) => (x - w / 2, y - h),
        Anchor::Below(x, y) => (x, y),
    };
    (x.clamp(area.left + gap, (area.right - gap - w).max(area.left + gap)), y.clamp(area.top + gap, (area.bottom - gap - h).max(area.top + gap)))
}

/// The next row that can be chosen from `at`, going `step`.
fn next_live(rows: &[Row], at: Option<usize>, step: i32) -> Option<usize> {
    let n = rows.len() as i32;
    let mut i = match at {
        Some(i) => i as i32 + step,
        None if step > 0 => 0,
        None => n - 1,
    };
    for _ in 0..n {
        i = i.rem_euclid(n.max(1));
        if rows.get(i as usize).is_some_and(|r| r.live()) {
            return Some(i as usize);
        }
        i += step;
    }
    None
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(menu_proc), hInstance: instance.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("TIDE Menu"), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
        if hwnd.0 == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
        let c = &kit.compositor;
        let target = kit.target(hwnd)?;
        let whole = c.CreateContainerVisual()?;
        whole.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&whole)?;
        let shadow = c.CreateDropShadow()?;
        shadow.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        let menu = Menu {
            hwnd,
            _target: target,
            whole,
            slabs: Vec::new(),
            fallback: c.CreateHostBackdropBrush()?.cast()?,
            tint_brush: c.CreateColorBrushWithColor(palette.tint)?,
            rim_brush: c.CreateColorBrushWithColor(palette.rim)?,
            shadow,
            lens: None,
            glass_ok: false,
            stage,
            palette,
            panes: Vec::new(),
            subs: Vec::new(),
            who: |_| {},
            open: false,
            shown: false,
            asked: std::time::Instant::now(),
            scale: 1.0,
            window: RECT::default(),
            previous: HWND(0),
            pending: None,
            dragging: None,
            picked: None,
            tracking: false,
            kit: kit.clone(),
        };
        MENU.with(|cell| *cell.borrow_mut() = Some(menu));
        Ok(())
    }
}

/// Mac glass may be used.
pub fn glass_allowed() {
    with(|m| {
        m.glass_ok = m.stage.is_none() && lens::exclude_from_capture(&[m.hwnd], true);
        if m.glass_ok && m.lens.is_none() {
            // Ahead of the first menu, so that one's as quick as the rest.
            m.lens = lens::Lens::new(&m.kit.compositor, m.hwnd, WM_MENU_LENS, Some(m.kit.device.clone())).ok();
            if let Some(l) = &m.lens {
                l.prepare(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) });
            }
        }
    });
}

pub fn set_palette(palette: Palette) {
    with(|m| {
        m.palette = palette;
        let _ = m.tint_brush.SetColor(palette.tint);
        let _ = m.rim_brush.SetColor(palette.rim);
        if m.open {
            let _ = m.draw_all();
        }
    });
}

pub fn is_open() -> bool {
    with(|m| m.open).unwrap_or(false)
}

/// Show `rows` at `anchor`, `scale` px per point. Closes any other first.
pub fn open(rows: Vec<Row>, anchor: Anchor, scale: f32, who: fn(Pick)) {
    if is_open() {
        close(false);
    }
    if rows.is_empty() {
        return;
    }
    let ready = with(|m| m.prepare(rows, anchor, scale, who));
    match ready {
        Some(Ok((hwnd, rect, stage))) => unsafe {
            let flags = if stage { SWP_NOACTIVATE } else { SET_WINDOW_POS_FLAGS(0) };
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_SHOWWINDOW | flags);
            if !stage {
                SetForegroundWindow(hwnd);
                SetFocus(hwnd);
            }
            with(|m| m.start_glass());
        },
        Some(Err(e)) => elog!("menu failed to open: {}", e.message()),
        None => {}
    }
}

/// Close it. `restore`: give the keyboard back to where it was.
pub fn close(restore: bool) {
    let Some((who, previous)) = with(|m| {
        if !m.open {
            return None;
        }
        m.open = false;
        m.picked = None;
        m.dragging = None;
        let _ = m.fade_out();
        Some((m.who, m.previous))
    })
    .flatten() else {
        return;
    };
    if restore && previous.0 != 0 {
        unsafe { SetForegroundWindow(previous) };
    }
    who(Pick::Closed);
}

impl Menu {
    fn prepare(&mut self, rows: Vec<Row>, anchor: Anchor, scale: f32, who: fn(Pick)) -> Result<(HWND, RECT, bool)> {
        unsafe {
            let _ = KillTimer(self.hwnd, HIDE_TIMER);
        }
        self.scale = scale;
        self.who = who;
        self.pending = None;
        self.dragging = None;
        self.picked = None;
        // From one menu to the next: still where it was before the first.
        let front = unsafe { GetForegroundWindow() };
        if front != self.hwnd {
            self.previous = front;
        }
        let s = scale;
        let (ax, ay) = match anchor {
            Anchor::Above(x, y) | Anchor::Below(x, y) => (x, y),
        };
        let area = match &self.stage {
            Some(st) => st.area,
            None => unsafe {
                let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                GetMonitorInfoW(MonitorFromPoint(POINT { x: ax, y: ay }, MONITOR_DEFAULTTONEAREST), &mut info);
                info.rcMonitor
            },
        };
        let gap = (4.0 * s) as i32;
        let (w, h) = ((self.pane_width(&rows)? * s).ceil() as i32, (pane_height(&rows) * s).ceil() as i32);
        let (x, y) = place(anchor, w, h, area, gap);
        // Submenus' places, so the window can hold any of them.
        let mut bounds = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let mut subs = Vec::new();
        for (i, (row, (ry, _))) in rows.iter().zip(places(&rows)).enumerate() {
            let Row::Item { sub, .. } = row else { continue };
            if sub.is_empty() {
                continue;
            }
            let (sw, sh) = ((self.pane_width(sub)? * s).ceil() as i32, (pane_height(sub) * s).ceil() as i32);
            let apart = (SUB_GAP * s) as i32;
            let sx = if x + w + apart + sw + gap <= area.right { x + w + apart } else { x - apart - sw };
            let sy = (y + ((ry - PAD) * s) as i32).clamp(area.top + gap, (area.bottom - gap - sh).max(area.top + gap));
            subs.push((i, sx, sy, sw, sh));
            bounds = RECT { left: bounds.left.min(sx), top: bounds.top.min(sy), right: bounds.right.max(sx + sw), bottom: bounds.bottom.max(sy + sh) };
        }
        let margin = (MARGIN * s) as i32;
        self.window = RECT { left: bounds.left - margin, top: bounds.top - margin, right: bounds.right + margin, bottom: bounds.bottom + margin };
        let (ox, oy) = (self.window.left, self.window.top);
        self.subs = subs.into_iter().map(|(i, x, y, w, h)| (i, (x - ox) as f32, (y - oy) as f32, w as f32, h as f32)).collect();
        self.panes = vec![Pane { rows, x: (x - ox) as f32, y: (y - oy) as f32, w: w as f32, h: h as f32, hot: None }];
        self.shadow.SetBlurRadius(26.0 * s)?;
        self.shadow.SetOffset(Vector3 { X: 0.0, Y: 8.0 * s, Z: 0.0 })?;
        self.shadow.SetOpacity(self.palette.shadow * 0.9)?;
        self.shadow.SetMask(&self.kit.rounded_mask(RADIUS * s)?)?;
        self.open = true;
        self.shown = false;
        self.asked = std::time::Instant::now();
        self.whole.StopAnimation(&HSTRING::from("Opacity"))?;
        self.whole.SetOpacity(0.0)?;
        self.draw_all()?;
        self.region();
        Ok((self.hwnd, self.window, self.stage.is_some()))
    }

    /// Mac glass from the screen as it is now; the menu shows once it's in.
    fn start_glass(&mut self) {
        if let Some(st) = self.stage.clone() {
            if self.lens.is_none() {
                self.lens = lens::Lens::new(&self.kit.compositor, self.hwnd, WM_MENU_LENS, Some(self.kit.device.clone())).ok();
            }
            if let Some(l) = self.lens.as_mut() {
                let _ = l.show_still(&st.pixels, st.width, st.height, (st.area.left, st.area.top));
            }
            self.render();
            return self.reveal();
        }
        if self.glass_ok && self.lens.is_none() {
            self.lens = lens::Lens::new(&self.kit.compositor, self.hwnd, WM_MENU_LENS, Some(self.kit.device.clone())).ok();
        }
        let window = self.window;
        let (p, middle) = (POINT { x: window.left + (window.right - window.left) / 2, y: window.top + (window.bottom - window.top) / 2 }, MONITOR_DEFAULTTONEAREST);
        let monitor = unsafe { MonitorFromPoint(p, middle) };
        // A new capture always starts with the screen as it is; one that
        // was running would say nothing until something changed.
        let started = self.glass_ok
            && self.lens.as_mut().is_some_and(|l| {
                l.stop();
                l.start(monitor)
            });
        if !started {
            let _ = self.glass_brushes();
            return self.reveal();
        }
        if let Some(l) = self.lens.as_mut() {
            l.set_cover(window.right - window.left, window.bottom - window.top);
        }
        unsafe { SetTimer(self.hwnd, SHOW_TIMER, SHOW_MS, None) };
    }

    fn frame(&mut self) {
        if self.open && self.lens.as_mut().is_some_and(|l| l.take_frame()) {
            self.render();
            self.reveal();
        }
    }

    fn render(&mut self) {
        let shapes: Vec<lens::LensShape> = self
            .panes
            .iter()
            .map(|p| {
                let r = RADIUS * self.scale;
                lens::LensShape { cx: p.x + p.w / 2.0, cy: p.y + p.h / 2.0, half_width: p.w / 2.0, half_height: p.h / 2.0, top_radius: r, bottom_radius: r, power: 2.0 }
            })
            .collect();
        let tone = lens::Tone { light: if self.palette.dark { 0.0 } else { 1.0 }, tint: 0.62 };
        if let Some(l) = self.lens.as_mut() {
            // Only for changes behind the menus: without this, drawing them
            // counts as a change and they'd be drawn over and over.
            let w = self.window;
            let around = |by: i32| RECT { left: w.left - by, top: w.top - by, right: w.right + by, bottom: w.bottom + by };
            l.watch(Some(around(24)));
            l.own(Some(around(2)));
            l.render(self.window, &shapes, 0.0, self.scale, tone);
        }
        let _ = self.glass_brushes();
    }

    /// Mac glass on every pane once it's drawn, or Windows' blur.
    fn glass_brushes(&self) -> Result<()> {
        let lens = self.lens.as_ref().filter(|l| l.ready());
        for (slab, p) in self.slabs.iter().zip(&self.panes) {
            match lens {
                Some(l) => slab.glass.SetBrush(&l.brush_at(&self.kit.compositor, p.x, p.y)?)?,
                None => slab.glass.SetBrush(&self.fallback)?,
            }
            slab.tint.SetIsVisible(lens.is_none())?;
            slab.rim_visual.SetIsVisible(lens.is_none())?;
        }
        Ok(())
    }

    /// Appears at once, as a Mac's menus do.
    fn reveal(&mut self) {
        if self.open && !self.shown {
            self.shown = true;
            unsafe {
                let _ = KillTimer(self.hwnd, SHOW_TIMER);
            }
            let _ = self.whole.SetOpacity(1.0);
            let glass = if self.lens.as_ref().is_some_and(|l| l.ready()) { "Mac glass" } else { "Windows' blur" };
            info!("menu: up in {:.1} ms, {glass}", self.asked.elapsed().as_secs_f32() * 1000.0);
        }
    }

    fn fade_out(&mut self) -> Result<()> {
        unsafe {
            for t in [SHOW_TIMER, HOVER_TIMER, BLINK_TIMER] {
                let _ = KillTimer(self.hwnd, t);
            }
            // No more clicks here while it fades.
            SetWindowRgn(self.hwnd, CreateRectRgn(0, 0, 0, 0), false);
            SetTimer(self.hwnd, HIDE_TIMER, if self.shown { FADE_MS + 20 } else { 1 }, None);
        }
        // The empty region hides it at once; put the panes' back for the
        // fade, but let clicks through.
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as i32);
        }
        self.region();
        let fade = self.kit.compositor.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(1.0, 0.0)?;
        fade.SetDuration(timespan(FADE_MS as f32))?;
        self.whole.StartAnimation(&HSTRING::from("Opacity"), &fade)
    }

    /// Gone from the screen.
    fn hidden(&mut self) {
        if self.open {
            return;
        }
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex & !WS_EX_TRANSPARENT.0) as i32);
        }
        self.panes.clear();
        if let Some(l) = self.lens.as_mut().filter(|_| self.stage.is_none()) {
            l.stop();
        }
    }

    /// Clicks go to the panes only.
    fn region(&self) {
        unsafe {
            // Room for the shadow too: a region clips what's drawn.
            let m = (MARGIN * self.scale) as i32;
            let all = CreateRectRgn(0, 0, 0, 0);
            for p in &self.panes {
                let one = CreateRectRgn(p.x as i32 - m, p.y as i32 - m, (p.x + p.w) as i32 + m, (p.y + p.h) as i32 + m);
                CombineRgn(all, all, one, RGN_OR);
                windows::Win32::Graphics::Gdi::DeleteObject(one);
            }
            SetWindowRgn(self.hwnd, all, true);
        }
    }

    fn format(&self, bold: bool) -> Result<IDWriteTextFormat> {
        self.kit.format(TEXT * self.scale, if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_REGULAR })
    }

    fn pane_width(&self, rows: &[Row]) -> Result<f32> {
        if rows.iter().any(|r| matches!(r, Row::Slider { .. } | Row::Switch { .. })) {
            return Ok(PANEL_W);
        }
        let f = self.format(false)?;
        let mut widest = 0.0f32;
        for r in rows {
            if let Row::Title(t) = r {
                widest = widest.max(self.kit.text(t, &self.format(true)?, 2000.0, 50.0)?.1 + 10.0 * self.scale);
            }
            if let Row::Item { title, keys, sub, .. } = r {
                let mut w = self.kit.text(title, &f, 2000.0, 50.0)?.1.min(MAX_TEXT * self.scale);
                if !keys.is_empty() {
                    w += self.kit.text(keys, &f, 2000.0, 50.0)?.1 + 28.0 * self.scale;
                }
                if !sub.is_empty() {
                    w += 26.0 * self.scale;
                }
                widest = widest.max(w);
            }
        }
        Ok((widest / self.scale + 2.0 * PAD + indent(rows) + 14.0).max(MIN_W))
    }

    fn slab(&self) -> Result<Slab> {
        let c = &self.kit.compositor;
        let shadow = c.CreateSpriteVisual()?;
        shadow.SetShadow(&self.shadow)?;
        self.whole.Children()?.InsertAtBottom(&shadow)?;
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
        let content = c.CreateSpriteVisual()?;
        content.SetRelativeSizeAdjustment(all)?;
        root.Children()?.InsertAtTop(&content)?;
        let rim_visual = c.CreateShapeVisual()?;
        let rim = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&rim)?;
        shape.SetStrokeBrush(&self.rim_brush)?;
        shape.SetStrokeThickness(self.scale.max(1.0))?;
        rim_visual.Shapes()?.Append(&shape)?;
        rim_visual.SetRelativeSizeAdjustment(all)?;
        root.Children()?.InsertAtTop(&rim_visual)?;
        self.whole.Children()?.InsertAtTop(&root)?;
        Ok(Slab { root, shadow, clip, glass, tint, rim, rim_visual, content })
    }

    fn draw_all(&mut self) -> Result<()> {
        while self.slabs.len() < self.panes.len() {
            let s = self.slab()?;
            self.slabs.push(s);
        }
        for (i, slab) in self.slabs.iter().enumerate() {
            let on = i < self.panes.len();
            slab.root.SetIsVisible(on)?;
            slab.shadow.SetIsVisible(on)?;
        }
        for i in 0..self.panes.len() {
            self.draw(i)?;
        }
        self.glass_brushes()
    }

    fn draw(&self, i: usize) -> Result<()> {
        let (slab, p) = (&self.slabs[i], &self.panes[i]);
        let s = self.scale;
        let size = Vector2 { X: p.w, Y: p.h };
        let at = Vector3 { X: p.x, Y: p.y, Z: 0.0 };
        let r = Vector2 { X: RADIUS * s, Y: RADIUS * s };
        slab.root.SetOffset(at)?;
        slab.root.SetSize(size)?;
        slab.clip.SetSize(size)?;
        slab.clip.SetCornerRadius(r)?;
        slab.shadow.SetOffset(at)?;
        slab.shadow.SetSize(size)?;
        let hair = s.max(1.0);
        slab.rim.SetOffset(Vector2 { X: hair / 2.0, Y: hair / 2.0 })?;
        slab.rim.SetSize(Vector2 { X: p.w - hair, Y: p.h - hair })?;
        slab.rim.SetCornerRadius(Vector2 { X: r.X - hair / 2.0, Y: r.Y - hair / 2.0 })?;
        let surface = self.kit.surface(p.w, p.h)?;
        let (plain, bold) = (self.format(false)?, self.format(true)?);
        let left = indent(&p.rows) * s + PAD * s;
        paint(&surface, |dc| unsafe {
            let pal = &self.palette;
            let ink = dc.CreateSolidColorBrush(&pal.label, None)?;
            let faint = dc.CreateSolidColorBrush(&pal.secondary, None)?;
            let hair_ink = dc.CreateSolidColorBrush(&if pal.dark { rgba(1.0, 1.0, 1.0, 0.16) } else { rgba(0.0, 0.0, 0.0, 0.12) }, None)?;
            let hot = dc.CreateSolidColorBrush(&pal.highlight(), None)?;
            let white = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;
            let at = |x: f32, y: f32| D2D_POINT_2F { x, y };
            for (n, (row, (y, h))) in p.rows.iter().zip(places(&p.rows)).enumerate() {
                let (y, h) = ((y * s).round(), h * s);
                match row {
                    Row::Item { title, checked, enabled, keys, sub, .. } => {
                        let chosen = p.hot == Some(n);
                        if chosen {
                            let rect = D2D_RECT_F { left: PAD * s, top: y, right: p.w - PAD * s, bottom: y + h };
                            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: HOT_RADIUS * s, radiusY: HOT_RADIUS * s }, &hot);
                        }
                        let brush = match (chosen, enabled) {
                            (true, _) => &white,
                            (_, false) => &faint,
                            _ => &ink,
                        };
                        let right = p.w - (PAD + 12.0) * s;
                        let room = (right - left).min(MAX_TEXT * s + 1.0);
                        dc.DrawTextLayout(at(left, y), &self.kit.text(title, &plain, room, h)?.0, brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                        let pen = 1.6 * s;
                        if *checked {
                            let (cx, cy) = ((PAD + 12.5) * s, y + h / 2.0);
                            dc.DrawLine(at(cx - 4.0 * s, cy + 0.2 * s), at(cx - 1.2 * s, cy + 3.4 * s), brush, pen, None);
                            dc.DrawLine(at(cx - 1.2 * s, cy + 3.4 * s), at(cx + 4.0 * s, cy - 3.8 * s), brush, pen, None);
                        }
                        if !sub.is_empty() {
                            let (cx, cy) = (right - 1.0 * s, y + h / 2.0);
                            dc.DrawLine(at(cx - 3.0 * s, cy - 4.0 * s), at(cx + 1.0 * s, cy), brush, pen, None);
                            dc.DrawLine(at(cx + 1.0 * s, cy), at(cx - 3.0 * s, cy + 4.0 * s), brush, pen, None);
                        }
                        if !keys.is_empty() {
                            let (l, w) = self.kit.text(keys, &plain, 400.0 * s, h)?;
                            dc.DrawTextLayout(at(right - w, y), &l, if chosen { &white } else { &faint }, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        }
                    }
                    Row::Line => {
                        let ly = (y + h / 2.0).round();
                        dc.FillRectangle(&D2D_RECT_F { left: (PAD + 10.0) * s, top: ly, right: p.w - (PAD + 10.0) * s, bottom: ly + s.max(1.0).round() }, &hair_ink);
                    }
                    Row::Title(t) => {
                        dc.DrawTextLayout(at((PAD + 12.0) * s, y), &self.kit.text(t, &bold, p.w - 40.0 * s, h)?.0, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                    Row::Switch { title, on, .. } => {
                        dc.DrawTextLayout(at((PAD + 12.0) * s, y), &self.kit.text(title, &plain, p.w - 90.0 * s, h)?.0, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        // macOS's small switch: 32 x 18, its knob 14.
                        let (sw, sh) = (32.0 * s, 18.0 * s);
                        let (sx, sy) = (p.w - (PAD + 12.0) * s - sw, y + (h - sh) / 2.0);
                        let track = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: sx, top: sy, right: sx + sw, bottom: sy + sh }, radiusX: sh / 2.0, radiusY: sh / 2.0 };
                        dc.FillRoundedRectangle(&track, if *on { &hot } else { &hair_ink });
                        let knob = 7.0 * s;
                        let kx = if *on { sx + sw - sh / 2.0 } else { sx + sh / 2.0 };
                        dc.FillEllipse(&D2D1_ELLIPSE { point: at(kx, sy + sh / 2.0), radiusX: knob, radiusY: knob }, &white);
                    }
                    Row::Slider { title, value, low, high, .. } => {
                        dc.DrawTextLayout(at((PAD + 12.0) * s, y), &self.kit.text(title, &plain, p.w - 40.0 * s, 24.0 * s)?.0, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        let (x0, x1) = track(p.w, s);
                        let cy = y + 34.0 * s;
                        let pill = |l: f32, r: f32| D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l, top: cy - 2.0 * s, right: r, bottom: cy + 2.0 * s }, radiusX: 2.0 * s, radiusY: 2.0 * s };
                        dc.FillRoundedRectangle(&pill(x0, x1), &hair_ink);
                        let kx = x0 + (x1 - x0) * value.clamp(0.0, 1.0);
                        dc.FillRoundedRectangle(&pill(x0, kx), &hot);
                        // Tahoe's knob: a small white capsule.
                        let (kw, kh) = (11.0 * s, 7.5 * s);
                        let knob = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: kx - kw, top: cy - kh, right: kx + kw, bottom: cy + kh }, radiusX: kh, radiusY: kh };
                        dc.FillRoundedRectangle(&knob, &white);
                        dc.DrawRoundedRectangle(&knob, &hair_ink, 1.0, None);
                        let small = self.kit.format(10.0 * s, DWRITE_FONT_WEIGHT_REGULAR)?;
                        dc.DrawTextLayout(at(x0, y + 41.0 * s), &self.kit.text(low, &small, 100.0 * s, 14.0 * s)?.0, &faint, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        let (l, w) = self.kit.text(high, &small, 100.0 * s, 14.0 * s)?;
                        dc.DrawTextLayout(at(x1 - w, y + 41.0 * s), &l, &faint, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                }
            }
            Ok(())
        })?;
        slab.content.SetBrush(&self.kit.picture(&surface)?)
    }

    /// The pane and row at `x`, `y` px in the window.
    fn hit(&self, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
        let i = self.panes.iter().rposition(|p| x >= p.x && x < p.x + p.w && y >= p.y && y < p.y + p.h)?;
        let p = &self.panes[i];
        let ry = (y - p.y) / self.scale;
        Some((i, places(&p.rows).iter().position(|(t, h)| ry >= *t && ry < t + h)))
    }

    /// Point at a row of a pane; its submenu, if any, opens.
    fn choose(&mut self, pane: usize, row: Option<usize>) {
        let row = row.filter(|&r| self.panes.get(pane).is_some_and(|p| p.rows[r].live()));
        if self.panes.get(pane).map(|p| p.hot) == Some(row) {
            return;
        }
        self.panes[pane].hot = row;
        if pane == 0 {
            self.panes.truncate(1);
            if let Some(&(i, x, y, w, h)) = row.and_then(|r| self.subs.iter().find(|s| s.0 == r)) {
                if let Row::Item { sub, .. } = &self.panes[0].rows[i] {
                    let rows = sub.clone();
                    self.panes.push(Pane { rows, x, y, w, h, hot: None });
                }
            }
            self.region();
        }
        let _ = self.draw_all();
        self.render();
    }

    fn moved(&mut self, x: f32, y: f32) {
        if self.picked.is_some() {
            return;
        }
        let at = self.hit(x, y);
        match at {
            // Over another row while a submenu's open: maybe on the way to it.
            Some((0, row)) if self.panes.len() > 1 && row != self.panes[0].hot => {
                self.pending = row;
                unsafe { SetTimer(self.hwnd, HOVER_TIMER, HOVER_MS, None) };
            }
            Some((pane, row)) => {
                unsafe {
                    let _ = KillTimer(self.hwnd, HOVER_TIMER);
                }
                self.choose(pane, row);
            }
            None => {
                let last = self.panes.len().saturating_sub(1);
                // A submenu's own row stays lit while it's open.
                if last > 0 || self.panes.len() == 1 {
                    self.choose_nothing(last);
                }
            }
        }
    }

    fn choose_nothing(&mut self, pane: usize) {
        if self.panes.get(pane).is_some_and(|p| p.hot.is_some()) {
            self.choose(pane, None);
        }
    }

    /// Act on the row at a click: true if a plain item was chosen (it blinks
    /// first), else what to report now.
    fn click(&mut self, x: f32, y: f32, down: bool) -> Option<Pick> {
        let (pane, row) = self.hit(x, y)?;
        let row = row?;
        if !matches!(self.panes[pane].rows[row], Row::Item { .. }) {
            if !down {
                return None;
            }
            if let Row::Switch { id, on, .. } = &mut self.panes[pane].rows[row] {
                *on = !*on;
                let p = Pick::Switch(*id, *on);
                let _ = self.draw(pane);
                return Some(p);
            }
            if matches!(self.panes[pane].rows[row], Row::Slider { .. }) {
                self.dragging = Some(row);
                unsafe { SetCapture(self.hwnd) };
                return self.slide(x, false);
            }
            return None;
        }
        if !down {
            self.pick(pane, row);
        }
        None
    }

    fn pick(&mut self, pane: usize, row: usize) {
        if self.picked.is_some() {
            return;
        }
        if let Row::Item { id, enabled: true, sub, .. } = &self.panes[pane].rows[row] {
            if sub.is_empty() {
                self.picked = Some((*id, 0));
                // The choice blinks once, as on a Mac.
                self.panes[pane].hot = None;
                let _ = self.draw(pane);
                self.pending = Some(pane << 16 | row);
                unsafe { SetTimer(self.hwnd, BLINK_TIMER, BLINK_MS, None) };
            }
        }
    }

    fn slide(&mut self, x: f32, done: bool) -> Option<Pick> {
        let row = self.dragging?;
        let s = self.scale;
        let p = &mut self.panes[0];
        let (x0, x1) = track(p.w, s);
        let at = ((x - p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let Row::Slider { id, value, .. } = &mut p.rows[row] else { return None };
        *value = at;
        let out = Pick::Slide(*id, at, done);
        if done {
            self.dragging = None;
        }
        let _ = self.draw(0);
        Some(out)
    }

    /// A key; Some(true) to close.
    fn key(&mut self, vk: VIRTUAL_KEY) -> bool {
        let top = self.panes.len() - 1;
        match vk {
            VK_ESCAPE => return true,
            VK_DOWN | VK_UP => {
                let step = if vk == VK_DOWN { 1 } else { -1 };
                let next = next_live(&self.panes[top].rows, self.panes[top].hot, step);
                self.choose_key(top, next);
            }
            VK_RIGHT if top == 0 => {
                let sub = self.panes[0].hot.filter(|r| self.subs.iter().any(|s| s.0 == *r));
                if let Some(r) = sub {
                    self.panes[0].hot = None;
                    self.choose(0, Some(r));
                    let first = next_live(&self.panes[1].rows, None, 1);
                    self.choose(1, first);
                }
            }
            VK_LEFT if top == 1 => {
                let r = self.panes[0].hot.take();
                self.panes.truncate(1);
                self.panes[0].hot = r;
                self.region();
                let _ = self.draw_all();
                self.render();
            }
            VK_RETURN | VK_SPACE => {
                if let Some(r) = self.panes[top].hot {
                    self.pick(top, r);
                }
            }
            _ => {}
        }
        false
    }

    fn choose_key(&mut self, pane: usize, row: Option<usize>) {
        self.choose(pane, row);
    }
}

fn indent(rows: &[Row]) -> f32 {
    if rows.iter().any(|r| matches!(r, Row::Item { checked: true, .. })) {
        CHECKED_INDENT
    } else {
        INDENT
    }
}

/// A slider's track, px from its pane's left.
fn track(w: f32, s: f32) -> (f32, f32) {
    ((PAD + 14.0) * s, w - (PAD + 14.0) * s)
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let tell = |p: Option<Pick>| {
        if let (Some(p), Some(who)) = (p, with(|m| m.who)) {
            who(p);
        }
    };
    match msg {
        WM_MENU_LENS => {
            with(|m| m.frame());
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE && with(|m| m.stage.is_none()).unwrap_or(false) {
                close(false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            let p = with(|m| {
                if !m.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    m.tracking = TrackMouseEvent(&mut t).as_bool();
                }
                if m.dragging.is_some() {
                    return m.slide(x, false);
                }
                m.moved(x, y);
                None
            })
            .flatten();
            tell(p);
            LRESULT(0)
        }
        crate::dockwin::WM_MOUSELEAVE => {
            with(|m| {
                m.tracking = false;
                if m.open && m.picked.is_none() && m.panes.len() == 1 {
                    m.choose_nothing(0);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = crate::mouse(lparam);
            let (p, outside) = with(|m| (m.click(x, y, true), m.hit(x, y).is_none())).unwrap_or((None, false));
            tell(p);
            if outside {
                close(true);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let dragging = with(|m| m.dragging.is_some()).unwrap_or(false);
            if dragging {
                let _ = ReleaseCapture();
                let p = with(|m| m.slide(x, true)).flatten();
                tell(p);
            } else {
                with(|m| m.click(x, y, false));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let shut = with(|m| m.open && m.picked.is_none() && !m.panes.is_empty() && m.key(VIRTUAL_KEY(wparam.0 as u16))).unwrap_or(false);
            if shut {
                close(true);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = KillTimer(hwnd, wparam.0);
            match wparam.0 {
                SHOW_TIMER => {
                    with(|m| {
                        let _ = m.glass_brushes();
                        m.reveal();
                    });
                }
                HOVER_TIMER => {
                    with(|m| {
                        if m.open && m.picked.is_none() {
                            let row = m.pending.take();
                            m.choose(0, row);
                        }
                    });
                }
                BLINK_TIMER => {
                    // Off, then on again, then done.
                    let act = with(|m| {
                        let (id, n) = m.picked?;
                        if n == 0 {
                            let at = m.pending.take().unwrap_or(0);
                            let (pane, row) = (at >> 16, at & 0xFFFF);
                            if let Some(p) = m.panes.get_mut(pane) {
                                p.hot = Some(row);
                                let _ = m.draw(pane);
                            }
                            m.picked = Some((id, 1));
                            SetTimer(hwnd, BLINK_TIMER, BLINK_MS, None);
                            return None;
                        }
                        Some((id, m.who))
                    })
                    .flatten();
                    if let Some((id, who)) = act {
                        close(true);
                        who(Pick::Item(id));
                    }
                }
                HIDE_TIMER => {
                    with(|m| m.hidden());
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        vec![Row::off("Grey"), Row::item("One", 1), Row::Line, Row::item("Two", 2)]
    }

    #[test]
    fn arrows_skip_lines_and_greyed_rows() {
        let r = rows();
        assert_eq!(next_live(&r, None, 1), Some(1));
        assert_eq!(next_live(&r, Some(1), 1), Some(3));
        assert_eq!(next_live(&r, Some(3), 1), Some(1));
        assert_eq!(next_live(&r, Some(1), -1), Some(3));
        assert_eq!(next_live(&[Row::Line], None, 1), None);
    }

    #[test]
    fn rows_stack_without_gaps() {
        let r = rows();
        let p = places(&r);
        assert_eq!(p[0].0, PAD);
        for i in 1..p.len() {
            assert_eq!(p[i].0, p[i - 1].0 + p[i - 1].1);
        }
        assert_eq!(pane_height(&r), p[3].0 + p[3].1 + PAD);
    }

    #[test]
    fn menus_stay_on_the_screen() {
        let area = RECT { left: 0, top: 0, right: 1000, bottom: 800 };
        assert_eq!(place(Anchor::Above(500, 700), 200, 100, area, 4), (400, 600));
        assert_eq!(place(Anchor::Above(20, 700), 200, 100, area, 4), (4, 600));
        assert_eq!(place(Anchor::Below(950, 30), 200, 100, area, 4), (796, 30));
        // Taller than the screen: from the top.
        assert_eq!(place(Anchor::Below(10, 30), 200, 900, area, 4), (10, 4));
    }
}
