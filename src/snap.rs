//! Moving windows into place: halves, quarters, thirds, all of the screen,
//! and several at once, as a Mac's Window menu does. From the keyboard two
//! arrows make a quarter, and the same arrow again takes two thirds, then
//! one. A window remembers where it was and can go back.

use crate::{prefs, tasks};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Kept free around windows, points at Windows' own scale.
const GAP: f32 = 8.0;
/// Close enough to be where it was put: apps round their sizes.
const NEAR: i32 = 3;

/// A place: its name, and the part of the screen it takes (x, y, width,
/// height, from 0 to 1).
pub struct Spot {
    pub name: &'static str,
    pub part: (f32, f32, f32, f32),
}

const fn s(name: &'static str, x: f32, y: f32, w: f32, h: f32) -> Spot {
    Spot { name, part: (x, y, w, h) }
}

const T: f32 = 1.0 / 3.0;

pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;
pub const TOP: usize = 2;
pub const BOTTOM: usize = 3;
pub const TOP_LEFT: usize = 4;
pub const TOP_RIGHT: usize = 5;
pub const BOTTOM_LEFT: usize = 6;
pub const BOTTOM_RIGHT: usize = 7;
pub const FILL: usize = 8;
/// In the middle, at its own size.
pub const CENTER: usize = 9;
pub const LEFT_THIRD: usize = 10;
pub const MIDDLE_THIRD: usize = 11;
pub const RIGHT_THIRD: usize = 12;
pub const LEFT_TWO_THIRDS: usize = 13;
pub const RIGHT_TWO_THIRDS: usize = 14;
/// Several windows, the front ones first.
pub const SIDE_BY_SIDE: usize = 15;
pub const STACKED: usize = 16;
pub const QUARTERS: usize = 17;
/// Where it was before.
pub const BACK: usize = 18;

pub const SPOTS: [Spot; 19] = [
    s("Left Half", 0.0, 0.0, 0.5, 1.0),
    s("Right Half", 0.5, 0.0, 0.5, 1.0),
    s("Top Half", 0.0, 0.0, 1.0, 0.5),
    s("Bottom Half", 0.0, 0.5, 1.0, 0.5),
    s("Top Left Quarter", 0.0, 0.0, 0.5, 0.5),
    s("Top Right Quarter", 0.5, 0.0, 0.5, 0.5),
    s("Bottom Left Quarter", 0.0, 0.5, 0.5, 0.5),
    s("Bottom Right Quarter", 0.5, 0.5, 0.5, 0.5),
    s("Fill Screen", 0.0, 0.0, 1.0, 1.0),
    s("Center Window", 0.2, 0.2, 0.6, 0.6),
    s("Left Third", 0.0, 0.0, T, 1.0),
    s("Middle Third", T, 0.0, T, 1.0),
    s("Right Third", 2.0 * T, 0.0, T, 1.0),
    s("Left Two Thirds", 0.0, 0.0, 2.0 * T, 1.0),
    s("Right Two Thirds", T, 0.0, 2.0 * T, 1.0),
    s("Arrange Side by Side", 0.0, 0.0, 0.0, 0.0),
    s("Arrange Top and Bottom", 0.0, 0.0, 0.0, 0.0),
    s("Arrange in Quarters", 0.0, 0.0, 0.0, 0.0),
    s("Return to Previous Size", 0.0, 0.0, 0.0, 0.0),
];

/// The parts to fill in a small picture of a place.
pub fn picture(n: usize) -> Vec<(f32, f32, f32, f32)> {
    match n {
        SIDE_BY_SIDE => vec![SPOTS[LEFT].part, SPOTS[RIGHT].part],
        STACKED => vec![SPOTS[TOP].part, SPOTS[BOTTOM].part],
        QUARTERS => (TOP_LEFT..=BOTTOM_RIGHT).map(|i| SPOTS[i].part).collect(),
        BACK => Vec::new(),
        n => vec![SPOTS[n].part],
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

/// Where an arrow takes a window that's at `now`.
fn next(now: Option<usize>, key: Arrow) -> usize {
    use Arrow::*;
    match (key, now) {
        (Left, Some(LEFT)) => LEFT_TWO_THIRDS,
        (Left, Some(LEFT_TWO_THIRDS)) => LEFT_THIRD,
        (Right, Some(RIGHT)) => RIGHT_TWO_THIRDS,
        (Right, Some(RIGHT_TWO_THIRDS)) => RIGHT_THIRD,
        (Left, Some(TOP | TOP_RIGHT)) => TOP_LEFT,
        (Left, Some(BOTTOM | BOTTOM_RIGHT)) => BOTTOM_LEFT,
        (Right, Some(TOP | TOP_LEFT)) => TOP_RIGHT,
        (Right, Some(BOTTOM | BOTTOM_LEFT)) => BOTTOM_RIGHT,
        (Up, Some(LEFT | BOTTOM_LEFT)) => TOP_LEFT,
        (Up, Some(RIGHT | BOTTOM_RIGHT)) => TOP_RIGHT,
        (Down, Some(LEFT | TOP_LEFT)) => BOTTOM_LEFT,
        (Down, Some(RIGHT | TOP_RIGHT)) => BOTTOM_RIGHT,
        (Up, Some(TOP)) => FILL,
        (Left, _) => LEFT,
        (Right, _) => RIGHT,
        (Up, _) => TOP,
        (Down, _) => BOTTOM,
    }
}

/// A part of `work` in px, `gap` px from its edges and other windows.
fn rect(part: (f32, f32, f32, f32), work: RECT, gap: i32) -> RECT {
    let (w, h) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
    let (x, y, pw, ph) = part;
    // Between two windows: half from each, so it's as wide as at an edge.
    let near = |at: f32| if at < 0.001 || at > 0.999 { gap } else { gap / 2 };
    let far = |at: f32| if at < 0.001 || at > 0.999 { gap } else { gap - gap / 2 };
    RECT {
        left: work.left + (x * w).round() as i32 + far(x),
        top: work.top + (y * h).round() as i32 + far(y),
        right: work.left + ((x + pw) * w).round() as i32 - near(x + pw),
        bottom: work.top + ((y + ph) * h).round() as i32 - near(y + ph),
    }
}

/// Where a window goes to look like it's `at`: its real edges (`outer`)
/// reach past the ones it shows (`seen`).
fn outside(at: RECT, outer: RECT, seen: RECT) -> RECT {
    RECT { left: at.left + outer.left - seen.left, top: at.top + outer.top - seen.top, right: at.right + outer.right - seen.right, bottom: at.bottom + outer.bottom - seen.bottom }
}

/// In the middle of `work`, no larger than it.
fn middle(size: (i32, i32), work: RECT, gap: i32) -> RECT {
    let (w, h) = (size.0.min(work.right - work.left - 2 * gap), size.1.min(work.bottom - work.top - 2 * gap));
    let (x, y) = (work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

struct Put {
    spot: usize,
    /// Where that was, as the window shows itself.
    at: RECT,
    /// Where it was before the first move.
    before: WINDOWPLACEMENT,
}

thread_local! {
    static PUT: RefCell<HashMap<isize, Put>> = RefCell::new(HashMap::new());
    static STAGE: RefCell<Option<RECT>> = RefCell::new(None);
}

/// The test stage: only my own stand-in windows move, and only on it.
pub fn pretend(area: RECT) {
    STAGE.with(|s| *s.borrow_mut() = Some(area));
}

fn may(hwnd: HWND) -> bool {
    STAGE.with(|s| s.borrow().is_none()) || tasks::class_name(hwnd) == "TIDE.Test"
}

/// The window to move: the one in front.
fn front() -> Option<HWND> {
    if STAGE.with(|s| s.borrow().is_some()) {
        return tasks::open_windows().into_iter().find(|w| may(*w));
    }
    match tasks::front() {
        tasks::Front::App(w) => Some(w),
        // TIDE's own window is in front (Search, say): the one behind it.
        _ => tasks::open_windows().into_iter().find(|w| !tasks::is_minimized(*w)),
    }
}

fn work_of(hwnd: HWND) -> RECT {
    if let Some(a) = STAGE.with(|s| *s.borrow()) {
        return a;
    }
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) };
    info.rcWork
}

/// A window's real edges, and the ones it shows.
fn edges(hwnd: HWND) -> (RECT, RECT) {
    let (mut outer, mut seen) = (RECT::default(), RECT::default());
    unsafe {
        GetWindowRect(hwnd, &mut outer);
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() {
            seen = outer;
        }
    }
    (outer, seen)
}

fn gap_for(hwnd: HWND) -> i32 {
    if !prefs::get().gaps {
        return 0;
    }
    (GAP * unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0).round() as i32
}

/// Where it is now, if it's still where it was put.
fn spot_of(hwnd: HWND) -> Option<usize> {
    let seen = edges(hwnd).1;
    PUT.with(|p| {
        let p = p.borrow();
        let put = p.get(&hwnd.0)?;
        let near = |a: i32, b: i32| (a - b).abs() <= NEAR;
        (near(put.at.left, seen.left) && near(put.at.top, seen.top) && unsafe { !IsZoomed(hwnd).as_bool() }).then_some(put.spot)
    })
}

/// The front window takes a place, or several do.
pub fn to(n: usize) {
    if let Some(w) = front() {
        put(w, n);
    }
}

/// An arrow for the front window.
pub fn arrow(key: Arrow) {
    if let Some(w) = front() {
        put(w, next(spot_of(w), key));
    }
}

/// `hwnd` takes a place (`SPOTS`), or it and the windows behind it do.
pub fn put(hwnd: HWND, n: usize) {
    let parts: &[usize] = match n {
        SIDE_BY_SIDE => &[LEFT, RIGHT],
        STACKED => &[TOP, BOTTOM],
        QUARTERS => &[TOP_LEFT, TOP_RIGHT, BOTTOM_LEFT, BOTTOM_RIGHT],
        BACK => return back(hwnd),
        n if n < SIDE_BY_SIDE => return put_one(hwnd, n),
        _ => return,
    };
    let here = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let others = tasks::open_windows().into_iter().filter(|w| *w != hwnd && !tasks::is_minimized(*w) && may(*w) && tasks::can_resize(*w) && unsafe { MonitorFromWindow(*w, MONITOR_DEFAULTTONEAREST) } == here);
    let all: Vec<HWND> = std::iter::once(hwnd).chain(others).take(parts.len()).collect();
    // Three windows: two quarters and a half.
    let parts: Vec<usize> = match (n, all.len()) {
        (QUARTERS, 1) => vec![FILL],
        (QUARTERS, 2) => vec![LEFT, RIGHT],
        (QUARTERS, 3) => vec![LEFT, TOP_RIGHT, BOTTOM_RIGHT],
        _ => parts.to_vec(),
    };
    // The front one last, so it stays in front.
    for (w, p) in all.iter().zip(parts).collect::<Vec<_>>().into_iter().rev() {
        put_one(*w, p);
    }
}

fn put_one(hwnd: HWND, n: usize) {
    if !may(hwnd) || !tasks::can_resize(hwnd) && n != CENTER {
        return;
    }
    let already = spot_of(hwnd).is_some();
    let mut before = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        GetWindowPlacement(hwnd, &mut before);
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let (outer, seen) = edges(hwnd);
    let (work, gap) = (work_of(hwnd), gap_for(hwnd));
    let at = if n == CENTER { middle((seen.right - seen.left, seen.bottom - seen.top), work, gap) } else { rect(SPOTS[n].part, work, gap) };
    let r = outside(at, outer, seen);
    unsafe {
        let _ = SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE);
    }
    PUT.with(|p| {
        let mut p = p.borrow_mut();
        p.retain(|w, _| unsafe { IsWindow(HWND(*w)).as_bool() });
        let before = if already { p.get(&hwnd.0).map_or(before, |o| o.before) } else { before };
        p.insert(hwnd.0, Put { spot: n, at, before });
    });
}

/// To where it was before it was put anywhere.
fn back(hwnd: HWND) {
    if let Some(p) = PUT.with(|p| p.borrow_mut().remove(&hwnd.0)) {
        unsafe { SetWindowPlacement(hwnd, &p.before) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT { left: 0, top: 31, right: 1920, bottom: 1200 };

    #[test]
    fn places_leave_the_same_room_everywhere() {
        let gap = 10;
        let (l, r) = (rect(SPOTS[LEFT].part, WORK, gap), rect(SPOTS[RIGHT].part, WORK, gap));
        assert_eq!((l.left, l.top, l.bottom), (10, 41, 1190));
        assert_eq!(r.right, 1910);
        assert_eq!(r.left - l.right, gap);
        let q: Vec<RECT> = (TOP_LEFT..=BOTTOM_RIGHT).map(|i| rect(SPOTS[i].part, WORK, gap)).collect();
        assert_eq!(q[1].left - q[0].right, gap);
        assert_eq!(q[2].top - q[0].bottom, gap);
        // Without a margin they touch and cover it all.
        let t: Vec<RECT> = [LEFT_THIRD, MIDDLE_THIRD, RIGHT_THIRD].map(|i| rect(SPOTS[i].part, WORK, 0)).to_vec();
        assert_eq!((t[0].left, t[0].right, t[1].right, t[2].right), (0, t[1].left, t[2].left, 1920));
        // An odd gap is still one gap.
        assert_eq!(rect(SPOTS[RIGHT].part, WORK, 9).left - rect(SPOTS[LEFT].part, WORK, 9).right, 9);
    }

    #[test]
    fn windows_look_like_they_fill_their_place() {
        // An invisible 7 px border left, right and below, as Windows has.
        let (outer, seen) = (RECT { left: 93, top: 100, right: 507, bottom: 407 }, RECT { left: 100, top: 100, right: 500, bottom: 400 });
        assert_eq!(outside(rect(SPOTS[LEFT].part, WORK, 0), outer, seen), RECT { left: -7, top: 31, right: 967, bottom: 1207 });
        assert_eq!(outside(rect(SPOTS[RIGHT].part, WORK, 0), outer, seen), RECT { left: 953, top: 31, right: 1927, bottom: 1207 });
    }

    #[test]
    fn arrows_add_up() {
        use Arrow::*;
        let go = |keys: &[Arrow]| keys.iter().fold(None, |now, k| Some(next(now, *k))).unwrap();
        assert_eq!(go(&[Left]), LEFT);
        assert_eq!(go(&[Left, Up]), TOP_LEFT);
        assert_eq!(go(&[Up, Left]), TOP_LEFT);
        assert_eq!(go(&[Right, Down]), BOTTOM_RIGHT);
        assert_eq!(go(&[Left, Up, Right]), TOP_RIGHT);
        assert_eq!(go(&[Left, Up, Down]), BOTTOM_LEFT);
        assert_eq!(go(&[Left, Left]), LEFT_TWO_THIRDS);
        assert_eq!(go(&[Left, Left, Left]), LEFT_THIRD);
        assert_eq!(go(&[Left, Left, Left, Left]), LEFT);
        assert_eq!(go(&[Up, Up]), FILL);
        assert_eq!(go(&[Left, Right]), RIGHT);
    }

    #[test]
    fn the_middle_keeps_its_size() {
        assert_eq!(middle((800, 600), WORK, 10), RECT { left: 560, top: 315, right: 1360, bottom: 915 });
        assert_eq!(middle((4000, 600), WORK, 10).left, 10);
    }
}
