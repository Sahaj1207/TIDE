//! Every open window at once, as a Mac's Mission Control shows them: they
//! shrink from where they are until each one can be seen whole, and the one
//! picked goes back to its place in front. Or only one app's windows.
//! Typing narrows them down to the ones whose names match.
//!
//! Two windows cover the screen. The lower one holds the desktop picture,
//! the windows' live pictures (Windows draws those itself, from the windows
//! as they are, for next to nothing) and their shadows. Such pictures always
//! cover what their own window draws, so everything over them (the outline,
//! names, the desktops) is in the upper one, which also takes the pointer
//! and the keyboard.

use crate::bar::Palette;
use crate::control::Pen;
use crate::dockwin::{self, StageView};
use crate::kit::{paint, rgba, timespan, Kit, ShadowShape};
use crate::rank::{fold, Name};
use crate::spring::Spring;
use crate::{elog, info, menu, prefs, tasks, Pump};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{GetSysColor, MonitorFromWindow, COLOR_BACKGROUND, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The lower window, and the one over it.
const UNDER: PCWSTR = w!("TIDE.Overview");
pub const CLASS: PCWSTR = w!("TIDE.OverviewTop");
const WM_OVERVIEW_FRAME: u32 = WM_APP + 70;
/// The desktop picture has been read: lparam = `Box<Paper>`.
const WM_PAPER: u32 = WM_APP + 71;
const LOOK_TIMER: usize = 1;
/// How often to see whether a window has gone, ms.
const LOOK_MS: u32 = 300;

/// The strip with the desktops' names, points.
const STRIP: f32 = 46.0;
const PILL: f32 = 28.0;
/// Around all the windows, and between them (across, down).
const ROOM: f32 = 44.0;
const GAPS: (f32, f32) = (34.0, 50.0);
/// No bigger than they are.
const MOST: f32 = 0.92;
const OUTLINE: f32 = 4.0;
const CORNER: f32 = 9.0;
const BADGE: f32 = 24.0;
const NAME_H: f32 = 28.0;

/// x, y, width, height.
type Place = (f32, f32, f32, f32);

fn mix(a: Place, b: Place, t: f32) -> Place {
    let m = |a: f32, b: f32| a + (b - a) * t;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2), m(a.3, b.3))
}

fn holds(p: Place, x: f32, y: f32) -> bool {
    x >= p.0 && x < p.0 + p.2 && y >= p.1 && y < p.1 + p.3
}

/// Where each window goes so all can be seen: rows that keep who is above
/// whom and who is left of whom, all shrunk alike (small windows a little
/// less, or they'd be specks), as large as fits in `area`.
pub fn arrange(at: &[Place], area: Place, gaps: (f32, f32)) -> Vec<Place> {
    let n = at.len();
    if n == 0 {
        return Vec::new();
    }
    // A window a tenth of the area's height counts as nearly 1.5 times it.
    let grown: Vec<(f32, f32)> = at
        .iter()
        .map(|p| {
            let k = 1.5 - 0.5 * (p.3 / area.3.max(1.0)).clamp(0.0, 1.0);
            (p.2.max(1.0) * k, p.3.max(1.0) * k)
        })
        .collect();
    let mut by_height: Vec<usize> = (0..n).collect();
    by_height.sort_by(|a, b| (at[*a].1 + at[*a].3 / 2.0).total_cmp(&(at[*b].1 + at[*b].3 / 2.0)));
    let total: f32 = grown.iter().map(|g| g.0).sum();
    let mut best: Option<(f32, Vec<Vec<usize>>)> = None;
    for count in 1..=n {
        // Fill each row to about its share of the width.
        let share = total / count as f32;
        let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
        let mut width = 0.0;
        for &i in &by_height {
            let w = grown[i].0;
            let fits = width + w <= share * 1.001 || (1.0 - (width + w) / share).abs() < (1.0 - width / share).abs();
            if !(fits || rows.len() == count || rows.last().unwrap().is_empty()) {
                rows.push(Vec::new());
                width = 0.0;
            }
            rows.last_mut().unwrap().push(i);
            width += w;
        }
        let across = rows
            .iter()
            .map(|r| (area.2 - gaps.0 * (r.len() - 1) as f32) / r.iter().map(|i| grown[*i].0).sum::<f32>())
            .fold(f32::MAX, f32::min);
        let tall: f32 = rows.iter().map(|r| r.iter().map(|i| grown[*i].1).fold(0.0, f32::max)).sum();
        let down = (area.3 - gaps.1 * (rows.len() - 1) as f32) / tall;
        // At their share they'd be 1.5 times too big at most.
        let k = across.min(down).max(0.01);
        if best.as_ref().map_or(true, |b| k > b.0 * 1.001) {
            best = Some((k, rows));
        }
    }
    let (k, mut rows) = best.unwrap();
    let size = |i: usize| {
        // Never bigger than it is.
        let k = (k * grown[i].0 / at[i].2.max(1.0)).min(MOST);
        (at[i].2 * k, at[i].3 * k)
    };
    let heights: Vec<f32> = rows.iter().map(|r| r.iter().map(|i| size(*i).1).fold(0.0, f32::max)).collect();
    let tall = heights.iter().sum::<f32>() + gaps.1 * (rows.len() - 1) as f32;
    let mut y = area.1 + (area.3 - tall) / 2.0;
    let mut out = vec![(0.0, 0.0, 0.0, 0.0); n];
    for (r, h) in rows.iter_mut().zip(heights) {
        r.sort_by(|a, b| (at[*a].0 + at[*a].2 / 2.0).total_cmp(&(at[*b].0 + at[*b].2 / 2.0)));
        let wide = r.iter().map(|i| size(*i).0).sum::<f32>() + gaps.0 * (r.len() - 1) as f32;
        let mut x = area.0 + (area.2 - wide) / 2.0;
        for &i in r.iter() {
            let (w, own) = size(i);
            out[i] = (x, y + (h - own) / 2.0, w, own);
            x += w + gaps.0;
        }
        y += h + gaps.1;
    }
    out
}

/// The window next to `from` in a direction (x or y is -1 or 1).
fn toward(places: &[Place], from: usize, dx: f32, dy: f32) -> usize {
    let mid = |p: Place| (p.0 + p.2 / 2.0, p.1 + p.3 / 2.0);
    let (x, y) = mid(places[from]);
    let mut best = (f32::MAX, from);
    for (i, p) in places.iter().enumerate() {
        let (a, b) = mid(*p);
        let (along, aside) = if dx != 0.0 { ((a - x) * dx, (b - y).abs()) } else { ((b - y) * dy, (a - x).abs()) };
        if i != from && along > 1.0 {
            let far = along + 2.0 * aside;
            if far < best.0 {
                best = (far, i);
            }
        }
    }
    best.1
}

/// The desktops' names, and which is showing.
fn desktops() -> (Vec<String>, usize) {
    const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops";
    let bytes = |name: PCWSTR| -> Vec<u8> {
        unsafe {
            let mut size = 0u32;
            let key = HSTRING::from(KEY);
            if RegGetValueW(HKEY_CURRENT_USER, &key, name, RRF_RT_REG_BINARY, None, None, Some(&mut size)).is_err() {
                return Vec::new();
            }
            let mut buf = vec![0u8; size as usize];
            let ok = RegGetValueW(HKEY_CURRENT_USER, &key, name, RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).is_ok();
            buf.truncate(if ok { size as usize } else { 0 });
            buf
        }
    };
    let all = bytes(w!("VirtualDesktopIDs"));
    let now = bytes(w!("CurrentVirtualDesktop"));
    let ids: Vec<&[u8]> = all.chunks_exact(16).collect();
    let current = ids.iter().position(|i| *i == now.as_slice()).unwrap_or(0);
    let named = |i: usize, id: &[u8]| -> String {
        let mut buf = [0u16; 128];
        let mut size = 256u32;
        let key = HSTRING::from(format!("{KEY}\\Desktops\\{}", guid(id)));
        let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, w!("Name"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) }.is_ok();
        let name = if ok { String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]) } else { String::new() };
        if name.is_empty() { format!("Desktop {}", i + 1) } else { name }
    };
    if ids.is_empty() {
        return (vec!["Desktop 1".into()], 0);
    }
    (ids.iter().enumerate().map(|(i, id)| named(i, id)).collect(), current)
}

fn guid(b: &[u8]) -> String {
    let n = |r: std::ops::Range<usize>| b[r].iter().rev().map(|x| format!("{x:02X}")).collect::<String>();
    let m = |r: std::ops::Range<usize>| b[r].iter().map(|x| format!("{x:02X}")).collect::<String>();
    format!("{{{}-{}-{}-{}-{}}}", n(0..4), n(4..6), n(6..8), m(8..10), m(10..16))
}

/// Press keys together, for what Windows only does that way.
pub fn press(keys: &[VIRTUAL_KEY]) {
    if crate::only_staged("press keys") {
        return;
    }
    let one = |vk: VIRTUAL_KEY, up: bool| {
        let far = matches!(vk, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN);
        let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
        if far {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } } }
    };
    let all: Vec<INPUT> = keys.iter().map(|k| one(*k, false)).chain(keys.iter().rev().map(|k| one(*k, true))).collect();
    unsafe { SendInput(&all, std::mem::size_of::<INPUT>() as i32) };
}

type Paper = (Vec<u8>, u32, u32);

struct Shown {
    hwnd: HWND,
    title: String,
    /// What it's found by: its title and its program's name.
    names: Vec<Name>,
    picture: isize,
    /// Where it was put away to: there's nothing on screen to shrink from.
    minimized: bool,
    start: Place,
    at: Place,
    goal: Place,
    clear: (f32, f32, f32),
    shadow: SpriteVisual,
    drop: DropShadow,
    shape: ShadowShape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    Window(usize),
    Close(usize),
    Desktop(usize),
    NewDesktop,
}

struct Overview {
    under: HWND,
    hwnd: HWND,
    kit: Kit,
    _targets: (DesktopWindowTarget, DesktopWindowTarget),
    palette: Palette,
    stage: Option<Rc<StageView>>,
    /// The desktop's own picture, behind the shadows.
    ground: SpriteVisual,
    /// Which file that is, read ahead of time.
    paper: (String, Option<CompositionSurfaceBrush>),
    /// Had the keyboard before.
    previous: HWND,
    shadows: ContainerVisual,
    desktop: Option<isize>,
    strip: ContainerVisual,
    strip_tint: SpriteVisual,
    strip_words: SpriteVisual,
    outline: ShapeVisual,
    outline_shape: CompositionRoundedRectangleGeometry,
    outline_sprite: CompositionSpriteShape,
    name: SpriteVisual,
    badge: SpriteVisual,
    typed_visual: SpriteVisual,
    area: RECT,
    scale: f32,
    open: bool,
    closing: bool,
    windows: Vec<Shown>,
    /// All of them arrived: 0 to 1.
    way: Spring,
    over: Option<Over>,
    /// Chosen with the keyboard, or the pointer's.
    chosen: Option<usize>,
    typed: String,
    desktops: (Vec<String>, usize),
    /// Each name's place in the strip, px; the last is the "+".
    pills: Vec<Place>,
    pump: Pump,
    last: Instant,
    asked: Instant,
    frames: u32,
}

thread_local! {
    static OVERVIEW: RefCell<Option<Overview>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Overview) -> R) -> Option<R> {
    OVERVIEW.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

struct Parts(Kit, Palette, Option<Rc<StageView>>);

const CORNER_CLASS: PCWSTR = w!("TIDE.Corner");

thread_local! {
    /// A few unseen px in the screen's corner that notice the pointer.
    static CORNER_WINDOW: std::cell::Cell<HWND> = std::cell::Cell::new(HWND(0));
}

/// Open when the pointer goes into this corner (`prefs::CORNER`).
pub fn set_corner(n: u8) {
    let old = CORNER_WINDOW.with(|c| c.replace(HWND(0)));
    if old.0 != 0 {
        unsafe { DestroyWindow(old) };
    }
    if n == 0 || PARTS.with(|p| p.borrow().as_ref().map_or(true, |p| p.2.is_some())) {
        return;
    }
    let (m, _) = dockwin::main_display();
    const PX: i32 = 2;
    let x = if n % 2 == 1 { m.left } else { m.right - PX };
    let y = if n <= 2 { m.top } else { m.bottom - PX };
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(corner_proc), hInstance: instance.into(), lpszClassName: CORNER_CLASS, ..Default::default() });
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        let hwnd = CreateWindowExW(ex, CORNER_CLASS, w!(""), WS_POPUP, x, y, PX, PX, None, None, instance, None);
        // Nearly see-through, so it still notices the pointer.
        SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 1, LWA_ALPHA);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        CORNER_WINDOW.with(|c| c.set(hwnd));
    }
}

unsafe extern "system" fn corner_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    thread_local!(static INSIDE: std::cell::Cell<bool> = std::cell::Cell::new(false));
    match msg {
        WM_MOUSEMOVE => {
            // Once each time it comes; not while something's being dragged,
            // nor over something full screen.
            if !INSIDE.with(|i| i.replace(true)) {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
                let held = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|b| GetAsyncKeyState(b.0 as i32) < 0);
                if !held && !dockwin::full_screen() {
                    toggle();
                }
            }
            LRESULT(0)
        }
        dockwin::WM_MOUSELEAVE => {
            INSIDE.with(|i| i.set(false));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

thread_local! {
    static PARTS: RefCell<Option<Parts>> = RefCell::new(None);
}

/// Keep what it will be made with, the first time it's asked for.
pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) {
    PARTS.with(|p| *p.borrow_mut() = Some(Parts(kit.clone(), palette, stage)));
}

pub fn set_palette(palette: Palette) {
    PARTS.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.1 = palette;
        }
    });
    with(|o| {
        o.palette = palette;
        let _ = o.dress();
    });
}

pub fn is_open() -> bool {
    with(|o| o.open && !o.closing).unwrap_or(false)
}

/// Every window, or go back.
pub fn toggle() {
    if is_open() {
        close(None);
    } else {
        open(None);
    }
}

/// The front app's windows, or go back.
pub fn toggle_app() {
    if is_open() {
        close(None);
    } else {
        let wins = dockwin::front_windows();
        open((!wins.is_empty()).then_some(wins));
    }
}

/// Every window, or only these.
pub fn open(only: Option<Vec<HWND>>) {
    if with(|_| ()).is_none() {
        let made = PARTS.with(|p| p.borrow().as_ref().map(|p| make(&p.0, p.1, p.2.clone())));
        match made {
            Some(Ok(o)) => OVERVIEW.with(|c| *c.borrow_mut() = Some(o)),
            Some(Err(e)) => return elog!("overview failed to start: {}", e.message()),
            None => return,
        }
    }
    menu::close(false);
    crate::control::close(false);
    crate::put_search_away();
    let ready = with(|o| match o.open(only) {
        Ok(()) => Some((o.hwnd, o.stage.is_some())),
        Err(e) => {
            elog!("overview failed to open: {}", e.message());
            o.finish();
            None
        }
    });
    if let Some(Some((hwnd, false))) = ready {
        crate::glass::Sheet::take_keyboard(hwnd);
    }
}

/// Go back, with `pick` in front if there is one.
pub fn close(pick: Option<HWND>) {
    let left = with(|o| {
        let going = o.open && !o.closing;
        if going {
            o.leave(pick);
        }
        (going && o.stage.is_none()).then_some((o.hwnd, o.previous))
    });
    // It takes its place in front under the overview, unseen; or the one
    // that was in front has the keyboard again.
    match (pick, left.flatten()) {
        (Some(w), Some(_)) => tasks::restore(w),
        (None, Some((me, before))) if before.0 != 0 && unsafe { GetForegroundWindow() } == me => unsafe {
            SetForegroundWindow(before);
        },
        _ => {}
    }
}

fn make(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) -> Result<Overview> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let mut made = [HWND(0); 2];
        for (i, (class, proc, title)) in [(UNDER, under_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT, w!("TIDE overview")), (CLASS, top_proc, w!("Windows"))].into_iter().enumerate() {
            RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: instance.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP | if i == 0 { WS_EX_NOACTIVATE } else { WINDOW_EX_STYLE(0) };
            let hwnd = CreateWindowExW(ex, class, title, WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
            if hwnd.0 == 0 {
                return Err(windows::core::Error::from_win32());
            }
            let on = BOOL(1);
            for what in [DWMWA_USE_HOSTBACKDROPBRUSH, DWMWA_TRANSITIONS_FORCEDISABLED] {
                let _ = DwmSetWindowAttribute(hwnd, what, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
            }
            made[i] = hwnd;
        }
        let [under, hwnd] = made;
        let c = &kit.compositor;
        let all = Vector2 { X: 1.0, Y: 1.0 };
        let below = kit.target(under)?;
        let floor = c.CreateContainerVisual()?;
        floor.SetRelativeSizeAdjustment(all)?;
        below.SetRoot(&floor)?;
        let ground = c.CreateSpriteVisual()?;
        ground.SetRelativeSizeAdjustment(all)?;
        floor.Children()?.InsertAtTop(&ground)?;
        let shadows = c.CreateContainerVisual()?;
        floor.Children()?.InsertAtTop(&shadows)?;

        let above = kit.target(hwnd)?;
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(all)?;
        above.SetRoot(&root)?;
        let strip = c.CreateContainerVisual()?;
        let blur = c.CreateSpriteVisual()?;
        blur.SetRelativeSizeAdjustment(all)?;
        blur.SetBrush(&c.CreateHostBackdropBrush()?)?;
        strip.Children()?.InsertAtTop(&blur)?;
        let strip_tint = c.CreateSpriteVisual()?;
        strip_tint.SetRelativeSizeAdjustment(all)?;
        strip.Children()?.InsertAtTop(&strip_tint)?;
        let strip_words = c.CreateSpriteVisual()?;
        strip_words.SetRelativeSizeAdjustment(all)?;
        strip.Children()?.InsertAtTop(&strip_words)?;
        root.Children()?.InsertAtTop(&strip)?;
        let outline = c.CreateShapeVisual()?;
        let outline_shape = c.CreateRoundedRectangleGeometry()?;
        let outline_sprite = c.CreateSpriteShapeWithGeometry(&outline_shape)?;
        outline.Shapes()?.Append(&outline_sprite)?;
        root.Children()?.InsertAtTop(&outline)?;
        let sprite = || -> Result<SpriteVisual> {
            let v = c.CreateSpriteVisual()?;
            v.SetIsVisible(false)?;
            root.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let (name, badge, typed_visual) = (sprite()?, sprite()?, sprite()?);
        let o = Overview {
            under,
            hwnd,
            kit: kit.clone(),
            _targets: (below, above),
            palette,
            stage,
            ground,
            paper: (String::new(), None),
            previous: HWND(0),
            shadows,
            desktop: None,
            strip,
            strip_tint,
            strip_words,
            outline,
            outline_shape,
            outline_sprite,
            name,
            badge,
            typed_visual,
            area: RECT::default(),
            scale: 1.0,
            open: false,
            closing: false,
            windows: Vec::new(),
            way: Spring::new(0.36, 0.95).fine(),
            over: None,
            chosen: None,
            typed: String::new(),
            desktops: (Vec::new(), 0),
            pills: Vec::new(),
            pump: Pump::start(hwnd, WM_OVERVIEW_FRAME),
            last: Instant::now(),
            asked: Instant::now(),
            frames: 0,
        };
        Ok(o)
    }
}

/// What a window shows of itself on the screen, without the see-through
/// border Windows keeps around it. Its picture leaves that out too.
fn frame_of(hwnd: HWND) -> RECT {
    let mut seen = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() {
            GetWindowRect(hwnd, &mut seen);
        }
    }
    seen
}

/// Where a minimized window would come back to.
fn home_of(hwnd: HWND) -> RECT {
    let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(hwnd, &mut p) };
    if p.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 {
        let (m, _) = dockwin::main_display();
        return m;
    }
    p.rcNormalPosition
}

impl Overview {
    /// A desktop rect as a place in the overview.
    fn place(&self, r: RECT) -> Place {
        ((r.left - self.area.left) as f32, (r.top - self.area.top) as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32)
    }

    fn dress(&mut self) -> Result<()> {
        let c = &self.kit.compositor;
        let mut tint = self.palette.tint;
        tint.A = tint.A.saturating_sub(40);
        self.strip_tint.SetBrush(&c.CreateColorBrushWithColor(tint)?)?;
        let h = self.palette.highlight();
        let accent = Color { A: 255, R: (h.r * 255.0) as u8, G: (h.g * 255.0) as u8, B: (h.b * 255.0) as u8 };
        self.outline_sprite.SetStrokeBrush(&c.CreateColorBrushWithColor(accent)?)?;
        if self.open {
            self.draw_strip()?;
        }
        Ok(())
    }

    fn open(&mut self, only: Option<Vec<HWND>>) -> Result<()> {
        self.asked = Instant::now();
        self.frames = 0;
        if self.open {
            self.finish();
        }
        let (monitor, scale) = dockwin::main_display();
        self.scale = scale;
        self.area = self.stage.as_ref().map_or(monitor, |s| s.area);
        self.closing = false;
        self.typed.clear();
        self.over = None;
        self.chosen = None;
        self.desktops = if self.stage.is_some() { (vec!["Desktop 1".into(), "Desktop 2".into()], 0) } else { desktops() };
        self.dress()?;
        let staged = self.stage.is_some();
        let front = unsafe { GetForegroundWindow() };
        self.previous = front;
        let here = unsafe { MonitorFromWindow(dockwin::window(), MONITOR_DEFAULTTONEAREST) };
        let list: Vec<HWND> = tasks::open_windows()
            .into_iter()
            .filter(|w| match &only {
                Some(o) => o.contains(w),
                None => !tasks::is_minimized(*w) && unsafe { MonitorFromWindow(*w, MONITOR_DEFAULTTONEAREST) } == here,
            })
            // The stage's screenshots get shared: never a real window there.
            .filter(|w| !staged || tasks::class_name(*w) == "TIDE.Test")
            .collect();
        self.ground()?;
        // The pictures: the last one registered is on top.
        for &w in list.iter().rev() {
            self.add(w)?;
        }
        self.windows.reverse();
        self.chosen = self.windows.iter().position(|w| w.hwnd == front);
        self.open = true;
        self.draw_strip()?;
        self.settle(true);
        self.frame_to(0.0);
        self.show_marks();
        let a = self.area;
        let (w, h) = (a.right - a.left, a.bottom - a.top);
        let s = self.scale;
        self.strip.SetSize(Vector2 { X: w as f32, Y: (STRIP * s).round() })?;
        self.strip.SetOffset(Vector3 { X: 0.0, Y: 0.0, Z: 0.0 })?;
        unsafe {
            // Under the Dock, which stays in use, and over everything else.
            let after = if staged || dockwin::window().0 == 0 { HWND_TOPMOST } else { dockwin::window() };
            let quiet = SWP_SHOWWINDOW | SWP_NOACTIVATE;
            let still = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let bar = crate::menubar::window();
            if !staged && bar.0 != 0 && after.0 != 0 {
                // The Menu Bar too goes under it.
                let _ = SetWindowPos(bar, after, 0, 0, 0, 0, still);
            }
            let corner = CORNER_WINDOW.with(|c| c.get());
            if corner.0 != 0 {
                // Over it, so the corner closes it as well.
                let _ = SetWindowPos(corner, HWND_TOPMOST, 0, 0, 0, 0, still);
            }
            let _ = SetWindowPos(self.hwnd, after, a.left, a.top, w, h, quiet);
            let _ = SetWindowPos(self.under, self.hwnd, a.left, a.top, w, h, quiet);
            SetTimer(self.hwnd, LOOK_TIMER, LOOK_MS, None);
        }
        self.fade_strip(1.0)?;
        info!("overview: {} windows, up in {:.1} ms", self.windows.len(), self.asked.elapsed().as_secs_f32() * 1000.0);
        self.go();
        Ok(())
    }

    fn paint_paper(&self, px: &[u8], w: u32, h: u32) -> Result<CompositionSurfaceBrush> {
        let surface = self.kit.surface(w as f32, h as f32)?;
        let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        paint(&surface, |dc| unsafe {
            let b = dc.CreateBitmap2(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr() as *const _), w * 4, &what)?;
            let rect = D2D_RECT_F { left: 0.0, top: 0.0, right: w as f32, bottom: h as f32 };
            dc.DrawBitmap(&b, Some(&rect), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            Ok(())
        })?;
        let brush = self.kit.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        // As Windows' "Fill" does.
        brush.SetStretch(CompositionStretch::UniformToFill)?;
        Ok(brush)
    }

    /// The desktop picture: as it is, icons and all.
    fn ground(&mut self) -> Result<()> {
        let c = &self.kit.compositor;
        if let Some(st) = &self.stage {
            let brush = self.paint_paper(&st.pixels, st.width, st.height)?;
            return self.ground.SetBrush(&brush);
        }
        // Its file first, in case Windows has no live picture of it.
        let file = crate::menubar::wallpaper_file().unwrap_or_default();
        if file != self.paper.0 {
            self.paper = (file.clone(), None);
            let to = self.hwnd.0;
            std::thread::spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                if let Ok(p) = crate::menubar::wallpaper(&file, 1280) {
                    PostMessageW(HWND(to), WM_PAPER, WPARAM(0), LPARAM(Box::into_raw(Box::new(p)) as isize));
                }
            });
        }
        let back = unsafe { GetSysColor(COLOR_BACKGROUND) };
        self.ground.SetBrush(&c.CreateColorBrushWithColor(Color { A: 255, R: back as u8, G: (back >> 8) as u8, B: (back >> 16) as u8 })?)?;
        if let Some(b) = &self.paper.1 {
            self.ground.SetBrush(b)?;
        }
        unsafe {
            let desktop = FindWindowW(w!("Progman"), None);
            if desktop.0 == 0 {
                return Ok(());
            }
            let id = DwmRegisterThumbnail(self.under, desktop)?;
            let mut all = RECT::default();
            GetWindowRect(desktop, &mut all);
            let a = self.area;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: RECT { left: 0, top: 0, right: a.right - a.left, bottom: a.bottom - a.top },
                rcSource: RECT { left: a.left - all.left, top: a.top - all.top, right: a.right - all.left, bottom: a.bottom - all.top },
                opacity: 255,
                fVisible: BOOL(1),
                ..Default::default()
            };
            DwmUpdateThumbnailProperties(id, &props)?;
            self.desktop = Some(id);
        }
        Ok(())
    }

    fn add(&mut self, hwnd: HWND) -> Result<()> {
        let c = &self.kit.compositor;
        let minimized = tasks::is_minimized(hwnd);
        let seen = if minimized { home_of(hwnd) } else { frame_of(hwnd) };
        let picture = unsafe { DwmRegisterThumbnail(self.under, hwnd)? };
        let size = unsafe { DwmQueryThumbnailSourceSize(picture) }.unwrap_or_default();
        let mut at = self.place(seen);
        if minimized && size.cx > 0 {
            // The shape of the picture there is.
            at.3 = at.2 * size.cy as f32 / size.cx as f32;
        }
        let title = tasks::title(hwnd);
        let mut names = vec![Name::new(&title)];
        if self.stage.is_none() {
            names.extend(tasks::program_name(hwnd).map(|p| Name::new(&p)));
        }
        let shadow = c.CreateSpriteVisual()?;
        let drop = c.CreateDropShadow()?;
        drop.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        drop.SetBlurRadius(30.0 * self.scale)?;
        drop.SetOffset(Vector3 { X: 0.0, Y: 12.0 * self.scale, Z: 0.0 })?;
        shadow.SetShadow(&drop)?;
        self.shadows.Children()?.InsertAtTop(&shadow)?;
        let clear = if minimized { (0.0, 0.0, 1.0) } else { (1.0, 1.0, 1.0) };
        self.windows.push(Shown { hwnd, title, names, picture, minimized, start: at, at, goal: at, clear, shadow, drop, shape: ShadowShape::new() });
        Ok(())
    }

    /// Where the windows may go, px.
    fn room(&self) -> Place {
        let s = self.scale;
        let a = self.area;
        let mut bottom = (a.bottom - a.top) as f32;
        if self.stage.is_none() {
            bottom -= dockwin::room_kept();
        }
        let top = (STRIP + if self.typed.is_empty() { 0.0 } else { 34.0 }) * s;
        let m = ROOM * s;
        (m, top + m * 0.7, (a.right - a.left) as f32 - 2.0 * m, bottom - top - m * 1.7 - 10.0 * s)
    }

    fn matching(&self) -> Vec<usize> {
        if self.typed.trim().is_empty() {
            return (0..self.windows.len()).collect();
        }
        let q = fold(self.typed.trim());
        (0..self.windows.len()).filter(|i| self.windows[*i].names.iter().any(|n| n.score(&q).is_some())).collect()
    }

    /// Work out where everything goes, and set off from where it is.
    fn settle(&mut self, first: bool) {
        let who = self.matching();
        let at: Vec<Place> = who
            .iter()
            .map(|i| {
                let w = &self.windows[*i];
                if w.minimized { w.start } else { self.place(frame_of(w.hwnd)) }
            })
            .collect();
        let s = self.scale;
        let goals = arrange(&at, self.room(), (GAPS.0 * s, GAPS.1 * s));
        for (i, w) in self.windows.iter_mut().enumerate() {
            w.start = w.at;
            w.clear.0 = w.clear.1;
            match who.iter().position(|x| *x == i) {
                Some(k) => {
                    w.goal = goals[k];
                    w.clear.2 = 1.0;
                    if first && w.minimized {
                        // It grows where it will be.
                        let g = w.goal;
                        w.start = (g.0 + g.2 * 0.1, g.1 + g.3 * 0.1, g.2 * 0.8, g.3 * 0.8);
                    }
                }
                None => {
                    // In its place, but gone.
                    let g = w.at;
                    w.goal = (g.0 + g.2 * 0.1, g.1 + g.3 * 0.1, g.2 * 0.8, g.3 * 0.8);
                    w.clear.2 = 0.0;
                }
            }
        }
    }

    fn go(&mut self) {
        // Going back is quicker: there's a window waiting to be used.
        self.way = Spring::new(if self.closing { 0.27 } else { 0.36 }, 0.95).fine();
        self.way.launch(0.0, 1.0);
        if prefs::get().motion == 2 {
            self.way.snap(1.0);
        }
        self.last = Instant::now();
        self.pump.run(true);
    }

    /// Put everything where it is `t` of the way there.
    fn frame_to(&mut self, t: f32) {
        let up = if self.closing { 1.0 - t } else { 1.0 };
        for w in &mut self.windows {
            w.at = mix(w.start, w.goal, t);
            w.clear.1 = w.clear.0 + (w.clear.2 - w.clear.0) * t.clamp(0.0, 1.0);
            let p = w.at;
            let to = RECT { left: p.0.round() as i32, top: p.1.round() as i32, right: (p.0 + p.2).round() as i32, bottom: (p.1 + p.3).round() as i32 };
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: to,
                opacity: (w.clear.1 * 255.0) as u8,
                fVisible: BOOL::from(w.clear.1 > 0.004),
                ..Default::default()
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(w.picture, &props);
            }
            let _ = w.shadow.SetOffset(Vector3 { X: p.0, Y: p.1, Z: 0.0 });
            let _ = w.shadow.SetSize(Vector2 { X: p.2, Y: p.3 });
            let _ = w.drop.SetOpacity(0.42 * w.clear.1 * up);
            let _ = w.shape.fit(&self.kit.compositor, &self.kit.graphics, &w.drop, p.2, p.3, 8.0 * self.scale);
        }
        self.place_marks();
    }

    fn beat(&mut self) {
        self.pump.handled();
        if !self.pump.running() {
            return;
        }
        let now = self.pump.beat();
        let dt = now.saturating_duration_since(self.last).as_secs_f32() * prefs::get().speed();
        self.last = now.max(self.last);
        self.frames += 1;
        self.way.step(dt.min(0.05));
        self.frame_to(self.way.value);
        // The rest is less than a px.
        if !self.way.moving() || (self.way.value - 1.0).abs() < 0.0008 {
            self.frame_to(1.0);
            self.pump.run(false);
            if self.closing {
                self.finish();
            }
        }
    }

    /// Everything back to where it was, then gone.
    fn leave(&mut self, pick: Option<HWND>) {
        self.closing = true;
        self.over = None;
        unsafe {
            let _ = KillTimer(self.hwnd, LOOK_TIMER);
            // The next click is for what's under it.
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as i32);
        }
        // The one picked goes over the others.
        if let Some(i) = pick.and_then(|p| self.windows.iter().position(|w| w.hwnd == p)) {
            let w = &mut self.windows[i];
            unsafe {
                if let Ok(id) = DwmRegisterThumbnail(self.under, w.hwnd) {
                    let _ = DwmUnregisterThumbnail(w.picture);
                    w.picture = id;
                }
            }
            if let Ok(all) = self.shadows.Children() {
                let _ = all.Remove(&w.shadow);
                let _ = all.InsertAtTop(&w.shadow);
            }
        }
        for i in 0..self.windows.len() {
            let w = &self.windows[i];
            let gone = w.minimized && Some(w.hwnd) != pick;
            let home = self.place(if w.minimized { home_of(w.hwnd) } else { frame_of(w.hwnd) });
            let w = &mut self.windows[i];
            w.start = w.at;
            w.clear.0 = w.clear.1;
            w.clear.2 = if gone { 0.0 } else { 1.0 };
            w.goal = if gone { w.at } else { home };
        }
        let _ = self.outline.SetIsVisible(false);
        for v in [&self.name, &self.badge, &self.typed_visual] {
            let _ = v.SetIsVisible(false);
        }
        let _ = self.fade_strip(0.0);
        self.go();
    }

    /// Off the screen, with nothing kept.
    fn finish(&mut self) {
        self.pump.run(false);
        unsafe {
            let _ = KillTimer(self.hwnd, LOOK_TIMER);
            ShowWindow(self.hwnd, SW_HIDE);
            ShowWindow(self.under, SW_HIDE);
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, (ex & !WS_EX_TRANSPARENT.0) as i32);
            for w in self.windows.drain(..) {
                let _ = DwmUnregisterThumbnail(w.picture);
            }
            if let Some(d) = self.desktop.take() {
                let _ = DwmUnregisterThumbnail(d);
            }
        }
        if let Ok(all) = self.shadows.Children() {
            let _ = all.RemoveAll();
        }
        let _ = self.ground.SetBrush(None);
        self.open = false;
        self.closing = false;
        info!("overview: closed, {} frames", self.frames);
    }

    fn fade_strip(&self, to: f32) -> Result<()> {
        let a = self.kit.compositor.CreateScalarKeyFrameAnimation()?;
        if to > 0.0 {
            a.InsertKeyFrame(0.0, 0.0)?;
        }
        a.InsertKeyFrame(1.0, to)?;
        a.SetDuration(timespan(if prefs::get().motion == 2 { 1.0 } else { 200.0 }))?;
        self.strip.StartAnimation(&HSTRING::from("Opacity"), &a)
    }

    /// The desktops' names, the one showing lit, and a "+" for a new one.
    fn draw_strip(&mut self) -> Result<()> {
        let s = self.scale;
        let (w, h) = ((self.area.right - self.area.left) as f32, (STRIP * s).round());
        let f = self.kit.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let mut words = Vec::new();
        for n in &self.desktops.0 {
            let (l, tw) = self.kit.text(n, &f, 220.0 * s, PILL * s)?;
            words.push((l, tw.min(220.0 * s) + 28.0 * s));
        }
        let gap = 8.0 * s;
        let total = words.iter().map(|x| x.1 + gap).sum::<f32>() + PILL * s;
        let mut x = (w - total) / 2.0;
        let y = (h - PILL * s) / 2.0;
        self.pills = words
            .iter()
            .map(|b| b.1)
            .chain([PILL * s])
            .map(|pw| {
                let p = (x, y, pw, PILL * s);
                x += pw + gap;
                p
            })
            .collect();
        let surface = self.kit.surface(w, h)?;
        let (dark, over, now) = (self.palette.dark, self.over, self.desktops.1);
        let (fg, faint) = (self.palette.label, self.palette.secondary);
        let pills = &self.pills;
        paint(&surface, |dc| unsafe {
            let t = if dark { 1.0 } else { 0.0 };
            let (fg, faint) = (dc.CreateSolidColorBrush(&fg, None)?, dc.CreateSolidColorBrush(&faint, None)?);
            let on = dc.CreateSolidColorBrush(&rgba(t, t, t, if dark { 0.20 } else { 0.12 }), None)?;
            let near = dc.CreateSolidColorBrush(&rgba(t, t, t, if dark { 0.10 } else { 0.06 }), None)?;
            let p = Pen { dc, s, x: 0.0, y: 0.0 };
            for (i, b) in pills.iter().enumerate() {
                let new = i == words.len();
                let lit = if i == now && !new { Some(&on) } else if new || over == Some(Over::Desktop(i)) { Some(&near) } else { None };
                if let Some(l) = lit {
                    p.round(b.0 / s, b.1 / s, b.2 / s, b.3 / s, PILL / 2.0, l);
                }
                if new {
                    let (cx, cy) = ((b.0 + b.2 / 2.0) / s, (b.1 + b.3 / 2.0) / s);
                    let ink = if over == Some(Over::NewDesktop) { &fg } else { &faint };
                    p.line(cx - 5.0, cy, cx + 5.0, cy, 1.7, ink);
                    p.line(cx, cy - 5.0, cx, cy + 5.0, 1.7, ink);
                } else {
                    dc.DrawTextLayout(D2D_POINT_2F { x: b.0 + 14.0 * s, y: b.1 }, &words[i].0, if i == now { &fg } else { &faint }, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
            }
            Ok(())
        })?;
        self.strip_words.SetBrush(&self.kit.picture(&surface)?)
    }

    /// Words in a rounded dark or light box: its size and picture.
    fn tag(&self, text: &str, most: f32, looking: bool) -> Result<(f32, f32, CompositionSurfaceBrush)> {
        let s = self.scale;
        let f = self.kit.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let lead = if looking { 22.0 * s } else { 0.0 };
        let (l, tw) = self.kit.text(text, &f, most.max(40.0 * s), NAME_H * s)?;
        let w = (tw.min(most.max(40.0 * s)) + 24.0 * s + lead).round();
        let h = (NAME_H * s).round();
        let surface = self.kit.surface(w, h)?;
        let (dark, label) = (self.palette.dark, self.palette.label);
        paint(&surface, |dc| unsafe {
            let back = dc.CreateSolidColorBrush(&if dark { rgba(0.13, 0.13, 0.15, 0.94) } else { rgba(0.98, 0.98, 0.99, 0.96) }, None)?;
            let fg = dc.CreateSolidColorBrush(&label, None)?;
            let p = Pen { dc, s, x: 0.0, y: 0.0 };
            p.round(0.0, 0.0, w / s, h / s, NAME_H / 2.0, &back);
            if looking {
                p.circle(17.0, NAME_H / 2.0 - 1.0, 4.4, 1.6, &fg);
                p.line(20.3, NAME_H / 2.0 + 2.3, 23.0, NAME_H / 2.0 + 5.0, 1.8, &fg);
            }
            dc.DrawTextLayout(D2D_POINT_2F { x: 12.0 * s + lead, y: 0.0 }, &l, &fg, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            Ok(())
        })?;
        Ok((w, h, self.kit.picture(&surface)?))
    }

    fn draw_badge(&self) -> Result<()> {
        let s = self.scale;
        let surface = self.kit.surface(BADGE * s, BADGE * s)?;
        let dark = self.palette.dark;
        let hot = matches!(self.over, Some(Over::Close(_)));
        paint(&surface, |dc| unsafe {
            let g = if dark { if hot { 0.42 } else { 0.30 } } else if hot { 0.80 } else { 0.93 };
            let back = dc.CreateSolidColorBrush(&rgba(g, g, g + 0.01, 0.97), None)?;
            let ink = dc.CreateSolidColorBrush(&if dark { rgba(1.0, 1.0, 1.0, 0.95) } else { rgba(0.1, 0.1, 0.1, 0.9) }, None)?;
            let p = Pen { dc, s, x: 0.0, y: 0.0 };
            let m = BADGE / 2.0;
            p.disc(m, m, m - 0.5, &back);
            p.line(m - 4.0, m - 4.0, m + 4.0, m + 4.0, 1.8, &ink);
            p.line(m - 4.0, m + 4.0, m + 4.0, m - 4.0, 1.8, &ink);
            Ok(())
        })?;
        self.badge.SetSize(Vector2 { X: BADGE * s, Y: BADGE * s })?;
        self.badge.SetBrush(&self.kit.picture(&surface)?)
    }

    /// The window the outline is around.
    fn marked(&self) -> Option<usize> {
        match self.over {
            Some(Over::Window(i) | Over::Close(i)) => Some(i),
            _ => self.chosen,
        }
        .filter(|i| self.windows.get(*i).is_some_and(|w| w.clear.2 > 0.0))
    }

    /// Draw the marks for what's pointed at or chosen now.
    fn show_marks(&mut self) {
        let m = self.marked();
        let _ = self.outline.SetIsVisible(m.is_some());
        let pointed = matches!(self.over, Some(Over::Window(_) | Over::Close(_)));
        let _ = self.badge.SetIsVisible(pointed);
        if pointed {
            let _ = self.draw_badge();
        }
        let named = m.filter(|i| !self.windows[*i].title.is_empty());
        let _ = self.name.SetIsVisible(named.is_some());
        if let Some(i) = named {
            let w = &self.windows[i];
            if let Ok((nw, nh, b)) = self.tag(&w.title, w.goal.2.max(220.0 * self.scale) - 24.0 * self.scale, false) {
                let _ = self.name.SetSize(Vector2 { X: nw, Y: nh });
                let _ = self.name.SetBrush(&b);
            }
        }
        self.place_marks();
    }

    fn place_marks(&self) {
        let Some(w) = self.marked().and_then(|i| self.windows.get(i)) else { return };
        let s = self.scale;
        let t = OUTLINE * s;
        let p = w.at;
        // Just outside the window, so it covers none of it.
        let _ = self.outline.SetOffset(Vector3 { X: p.0 - t, Y: p.1 - t, Z: 0.0 });
        let _ = self.outline.SetSize(Vector2 { X: p.2 + 2.0 * t, Y: p.3 + 2.0 * t });
        let _ = self.outline_sprite.SetStrokeThickness(t);
        let _ = self.outline_shape.SetOffset(Vector2 { X: t / 2.0, Y: t / 2.0 });
        let _ = self.outline_shape.SetSize(Vector2 { X: p.2 + t, Y: p.3 + t });
        let r = CORNER * s + t / 2.0;
        let _ = self.outline_shape.SetCornerRadius(Vector2 { X: r, Y: r });
        let _ = self.badge.SetOffset(Vector3 { X: (p.0 - BADGE * s * 0.4).round(), Y: (p.1 - BADGE * s * 0.4).round(), Z: 0.0 });
        let wide = self.name.Size().map(|v| v.X).unwrap_or(0.0);
        let _ = self.name.SetOffset(Vector3 { X: (p.0 + (p.2 - wide) / 2.0).round(), Y: (p.1 + p.3 + 10.0 * s).round(), Z: 0.0 });
    }

    fn at(&self, x: f32, y: f32) -> Option<Over> {
        if y < STRIP * self.scale {
            let i = self.pills.iter().position(|p| holds(*p, x, y))?;
            return Some(if i + 1 == self.pills.len() { Over::NewDesktop } else { Over::Desktop(i) });
        }
        // The badge sticks out of the corner of the one pointed at.
        if let Some(Over::Window(i) | Over::Close(i)) = self.over {
            if let Some(w) = self.windows.get(i) {
                let b = BADGE * self.scale;
                if holds((w.at.0 - b * 0.4, w.at.1 - b * 0.4, b, b), x, y) {
                    return Some(Over::Close(i));
                }
            }
        }
        // Front to back, as they were.
        self.windows.iter().position(|w| w.clear.2 > 0.0 && holds(w.at, x, y)).map(Over::Window)
    }

    fn point(&mut self, x: f32, y: f32) {
        if self.closing {
            return;
        }
        let over = self.at(x, y);
        if over == self.over {
            return;
        }
        let strip = |o: Option<Over>| matches!(o, Some(Over::Desktop(_) | Over::NewDesktop));
        let redraw = strip(over) || strip(self.over);
        self.over = over;
        if let Some(Over::Window(i)) = over {
            self.chosen = Some(i);
        }
        if redraw {
            let _ = self.draw_strip();
        }
        self.show_marks();
    }

    /// The typing changed: fewer windows, or more.
    fn narrow(&mut self) {
        self.settle(false);
        let who = self.matching();
        self.chosen = if self.typed.is_empty() { None } else { who.first().copied() };
        self.over = None;
        let on = !self.typed.is_empty();
        let _ = self.typed_visual.SetIsVisible(on);
        if on {
            let none = who.is_empty();
            let text = if none { format!("{}  –  no window", self.typed) } else { self.typed.clone() };
            if let Ok((w, h, b)) = self.tag(&text, 420.0 * self.scale, true) {
                let _ = self.typed_visual.SetSize(Vector2 { X: w, Y: h });
                let _ = self.typed_visual.SetBrush(&b);
                let x = ((self.area.right - self.area.left) as f32 - w) / 2.0;
                let _ = self.typed_visual.SetOffset(Vector3 { X: x.round(), Y: ((STRIP + 14.0) * self.scale).round(), Z: 0.0 });
            }
        }
        self.show_marks();
        self.go();
    }

    /// A window was closed meanwhile: the others take its room.
    fn look(&mut self) {
        let gone: Vec<usize> = (0..self.windows.len()).filter(|i| unsafe { !IsWindow(self.windows[*i].hwnd).as_bool() || !IsWindowVisible(self.windows[*i].hwnd).as_bool() }).collect();
        if gone.is_empty() {
            return;
        }
        for i in gone.into_iter().rev() {
            let w = self.windows.remove(i);
            unsafe {
                let _ = DwmUnregisterThumbnail(w.picture);
            }
            if let Ok(all) = self.shadows.Children() {
                let _ = all.Remove(&w.shadow);
            }
        }
        self.chosen = None;
        self.over = None;
        self.show_marks();
        self.settle(false);
        self.go();
    }

    fn step(&mut self, dx: f32, dy: f32) {
        let who = self.matching();
        if who.is_empty() {
            return;
        }
        let places: Vec<Place> = who.iter().map(|i| self.windows[*i].goal).collect();
        let next = match self.marked().and_then(|c| who.iter().position(|i| *i == c)) {
            Some(k) => toward(&places, k, dx, dy),
            None => 0,
        };
        self.over = None;
        self.chosen = Some(who[next]);
        self.show_marks();
    }
}

/// Go to the desktop `n`, as Ctrl+Win+Left and Right do.
fn go_to_desktop(from: usize, n: usize) {
    for _ in 0..from.abs_diff(n) {
        press(&[VK_CONTROL, VK_LWIN, if n > from { VK_RIGHT } else { VK_LEFT }]);
    }
}

fn act(o: Option<Over>) {
    let staged = with(|o| o.stage.is_some()).unwrap_or(true);
    match o {
        Some(Over::Window(i)) => close(with(|o| o.windows.get(i).map(|w| w.hwnd)).flatten()),
        Some(Over::Close(i)) => {
            if let Some(w) = with(|o| o.windows.get(i).map(|w| w.hwnd)).flatten() {
                tasks::quit(&[w]);
            }
        }
        Some(Over::Desktop(n)) => {
            let now = with(|o| o.desktops.1).unwrap_or(0);
            close(None);
            if !staged {
                go_to_desktop(now, n);
            }
        }
        Some(Over::NewDesktop) => {
            close(None);
            if !staged {
                press(&[VK_CONTROL, VK_LWIN, VIRTUAL_KEY(b'D' as u16)]);
            }
        }
        None => close(None),
    }
}

unsafe extern "system" fn under_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn top_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            with(|o| o.point(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let at = with(|o| {
                o.point(x, y);
                (!o.closing).then(|| o.over)
            });
            if let Some(Some(over)) = at {
                act(over);
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            if let Some(Some(Over::Window(i))) = with(|o| o.at(x, y)) {
                act(Some(Over::Close(i)));
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            match VIRTUAL_KEY(wparam.0 as u16) {
                VK_ESCAPE => {
                    let cleared = with(|o| {
                        let had = !o.typed.is_empty();
                        if had {
                            o.typed.clear();
                            o.narrow();
                        }
                        had
                    });
                    if cleared == Some(false) {
                        close(None);
                    }
                }
                VK_RETURN => {
                    close(with(|o| o.marked().map(|i| o.windows[i].hwnd)).flatten());
                }
                VK_LEFT => {
                    with(|o| o.step(-1.0, 0.0));
                }
                VK_RIGHT => {
                    with(|o| o.step(1.0, 0.0));
                }
                VK_UP => {
                    with(|o| o.step(0.0, -1.0));
                }
                VK_DOWN => {
                    with(|o| o.step(0.0, 1.0));
                }
                VK_DELETE => {
                    if let Some(i) = with(|o| o.marked()).flatten() {
                        act(Some(Over::Close(i)));
                    }
                }
                _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
            LRESULT(0)
        }
        WM_CHAR => {
            with(|o| {
                if o.closing {
                    return;
                }
                match char::from_u32(wparam.0 as u32) {
                    Some('\u{8}') => {
                        if o.typed.pop().is_some() {
                            o.narrow();
                        }
                    }
                    Some(c) if !c.is_control() && !(o.typed.is_empty() && c == ' ') => {
                        o.typed.push(c);
                        o.narrow();
                    }
                    _ => {}
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let left = (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE;
            if left && with(|o| o.open && !o.closing && o.stage.is_none()).unwrap_or(false) {
                close(None);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            with(|o| {
                if o.open && !o.closing {
                    o.look();
                }
            });
            LRESULT(0)
        }
        WM_PAPER => {
            let p = Box::from_raw(lparam.0 as *mut Paper);
            with(|o| {
                o.paper.1 = o.paint_paper(&p.0, p.1, p.2).ok();
                if let (true, Some(b)) = (o.open, &o.paper.1) {
                    let _ = o.ground.SetBrush(b);
                }
            });
            LRESULT(0)
        }
        WM_OVERVIEW_FRAME => {
            with(|o| o.beat());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Place = (40.0, 80.0, 1800.0, 1000.0);

    fn inside(p: &Place) -> bool {
        p.0 >= AREA.0 - 0.5 && p.1 >= AREA.1 - 0.5 && p.0 + p.2 <= AREA.0 + AREA.2 + 0.5 && p.1 + p.3 <= AREA.1 + AREA.3 + 0.5
    }

    fn apart(a: &Place, b: &Place) -> bool {
        a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1
    }

    /// Windows of many sizes in many places, always the same ones.
    fn some(n: usize, seed: u32) -> Vec<Place> {
        let mut r = seed;
        let mut next = |low: f32, high: f32| {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            low + (r >> 8) as f32 / (1 << 24) as f32 * (high - low)
        };
        (0..n).map(|_| (next(0.0, 1200.0), next(0.0, 700.0), next(120.0, 1920.0), next(80.0, 1200.0))).collect()
    }

    #[test]
    fn every_window_can_be_seen_whole() {
        for n in 1..=24 {
            for seed in 1..12 {
                let at = some(n, seed * 7 + n as u32);
                let to = arrange(&at, AREA, (30.0, 44.0));
                for (i, p) in to.iter().enumerate() {
                    assert!(inside(p), "{n} {seed}: {p:?}");
                    // Its own shape, and no bigger than it is.
                    assert!((p.2 / p.3 - at[i].2 / at[i].3).abs() < 0.02 * at[i].2 / at[i].3);
                    assert!(p.2 <= at[i].2);
                    for q in &to[i + 1..] {
                        assert!(apart(p, q), "{n} {seed}: {p:?} {q:?}");
                    }
                }
            }
        }
        assert!(arrange(&[], AREA, (30.0, 44.0)).is_empty());
    }

    #[test]
    fn neighbours_stay_neighbours() {
        // Two side by side, then two above one another.
        let side = arrange(&[(960.0, 40.0, 960.0, 1100.0), (0.0, 40.0, 960.0, 1100.0)], AREA, (30.0, 44.0));
        assert!(side[1].0 < side[0].0 && (side[0].1 - side[1].1).abs() < 1.0);
        let wide = arrange(&[(0.0, 600.0, 1800.0, 400.0), (0.0, 100.0, 1800.0, 400.0)], AREA, (30.0, 44.0));
        assert!(wide[1].1 + wide[1].3 <= wide[0].1);
    }

    #[test]
    fn the_arrows_go_where_they_point() {
        let p = [(0.0, 0.0, 100.0, 100.0), (120.0, 10.0, 100.0, 100.0), (0.0, 150.0, 100.0, 100.0), (120.0, 150.0, 100.0, 100.0)];
        assert_eq!(toward(&p, 0, 1.0, 0.0), 1);
        assert_eq!(toward(&p, 0, 0.0, 1.0), 2);
        assert_eq!(toward(&p, 3, -1.0, 0.0), 2);
        assert_eq!(toward(&p, 3, 0.0, -1.0), 1);
        // Nothing that way: stay.
        assert_eq!(toward(&p, 0, -1.0, 0.0), 0);
    }

    #[test]
    fn a_desktop_is_named_by_its_id() {
        let b: Vec<u8> = (0..16).collect();
        assert_eq!(guid(&b), "{03020100-0504-0706-0809-0A0B0C0D0E0F}");
    }
}
