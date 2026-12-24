//! Widgets on the desktop, as macOS has them: a clock, the month, the
//! battery, what's playing, and how busy the PC is. They lie on the desktop
//! under every window, can be dragged about and keep their places, and they
//! look the way app icons do (`prefs::ICONS`).
//!
//! Each is a small window with one picture, drawn again only when what it
//! shows has changed: the clock once a minute, the calendar once a day.
//! "Clear" ones are made of the wallpaper, blurred once.

use crate::bar::Palette;
use crate::control::Pen;
use crate::dockwin::{self, StageView};
use crate::kit::{paint, rgba, Kit};
use crate::menu::{self, Anchor, Pick, Row};
use crate::prefs::{self, WIDGETS};
use crate::system::{self, Ask, Song};
use crate::{elog, info, Pump};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::SpriteVisual;

pub const CLASS: PCWSTR = w!("TIDE.Widget");
const WM_FRAME: u32 = WM_APP + 60;
/// Another song.
const WM_NEWS: u32 = WM_APP + 61;
/// lparam = Box<Wall>.
const WM_WALL: u32 = WM_APP + 62;
const TICK: usize = 1;
const LIFT: usize = 2;

// Points.
const S: f32 = 164.0;
const GAP: f32 = 16.0;
/// Widgets keep to a grid this fine.
const STEP: f32 = (S + GAP) / 2.0;
const R: f32 = 26.0;
/// How often the processor is looked at, ms.
const BUSY_MS: u32 = 3000;

const CLOCK: usize = 0;
const CALENDAR: usize = 1;
const BATTERY: usize = 2;
const MUSIC: usize = 3;
const PC: usize = 4;
/// The order they're put in when they have no places yet.
const ORDER: [usize; 5] = [CALENDAR, CLOCK, MUSIC, BATTERY, PC];

/// Steps from the top right corner: to the left, and down.
type Spot = (i32, i32);

/// How many steps wide and high.
fn steps(kind: usize) -> (i32, i32) {
    (if kind == MUSIC { 4 } else { 2 }, 2)
}

fn size(kind: usize) -> (f32, f32) {
    let (w, h) = steps(kind);
    (w as f32 * STEP - GAP, h as f32 * STEP - GAP)
}

fn overlap(a: (Spot, usize), b: (Spot, usize)) -> bool {
    let ((ax, ay), (aw, ah)) = (a.0, steps(a.1));
    let ((bx, by), (bw, bh)) = (b.0, steps(b.1));
    ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
}

/// The free spot nearest to `want` on a grid `grid` steps wide and high.
fn nearest(want: Spot, kind: usize, taken: &[(Spot, usize)], grid: (i32, i32)) -> Spot {
    let (w, h) = steps(kind);
    let mut best = None;
    for y in 0..=(grid.1 - h).max(0) {
        for x in 0..=(grid.0 - w).max(0) {
            if taken.iter().any(|t| overlap(((x, y), kind), *t)) {
                continue;
            }
            let far = (x - want.0).pow(2) + (y - want.1).pow(2);
            if best.map_or(true, |(b, _)| far < b) {
                best = Some((far, (x, y)));
            }
        }
    }
    best.map_or(want, |b| b.1)
}

/// A place for each of `kinds`: the one it has, else the next free pair of
/// steps, along from the right and then down.
fn settle(kinds: &[usize], kept: &HashMap<usize, Spot>, grid: (i32, i32)) -> HashMap<usize, Spot> {
    let mut out: Vec<(Spot, usize)> = Vec::new();
    for k in kinds.iter().filter(|k| kept.contains_key(k)) {
        let spot = nearest(kept[k], *k, &out, grid);
        out.push((spot, *k));
    }
    for k in ORDER.iter().filter(|k| kinds.contains(k) && !kept.contains_key(k)) {
        let (w, h) = steps(*k);
        // Two columns, as Notification Center's.
        let mut spots = (0..=(grid.1 - h) / 2).flat_map(|y| (0..2).map(move |x| (x * 2, y * 2))).filter(|s| s.0 + w <= 4.min(grid.0));
        let spot = spots.find(|s| !out.iter().any(|t| overlap((*s, *k), *t))).unwrap_or_else(|| nearest((0, 0), *k, &out, grid));
        out.push((spot, *k));
    }
    out.into_iter().map(|(s, k)| (k, s)).collect()
}

fn file() -> std::path::PathBuf {
    crate::index::usage_path().with_file_name("widgets.tsv")
}

/// What a widget shows; drawn again when it's another.
#[derive(Clone, Debug, PartialEq)]
enum Shows {
    Nothing,
    /// Hour and minute.
    Clock(u32, u32),
    /// Year, month, day.
    Calendar(i32, u32, u32),
    /// Percent, and plugged in.
    Battery(u8, bool),
    Music(Option<Song>),
    /// Processor, memory, disk: percent.
    Pc([u8; 3]),
}

struct Widget {
    kind: usize,
    hwnd: HWND,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    /// Its window's top left, px.
    at: (i32, i32),
    shows: Shows,
    /// The button of Now Playing that's held down.
    pressed: Option<usize>,
}

/// The wallpaper, small and blurred.
struct Wall {
    px: Vec<u8>,
    w: u32,
    h: u32,
}

impl Wall {
    /// How bright a part of it is, 0 to 1.
    fn brightness(&self, at: (f32, f32), size: (f32, f32)) -> f32 {
        let part = |from: f32, long: f32, n: u32| {
            let a = (from.max(0.0) as u32).min(n - 1);
            a..((from + long).ceil().max(0.0) as u32).clamp(a + 1, n)
        };
        let (mut sum, mut count) = (0.0, 0);
        for y in part(at.1, size.1, self.h) {
            for x in part(at.0, size.0, self.w) {
                let i = ((y * self.w + x) * 4) as usize;
                sum += 0.114 * self.px[i] as f32 + 0.587 * self.px[i + 1] as f32 + 0.299 * self.px[i + 2] as f32;
                count += 1;
            }
        }
        sum / 255.0 / count as f32
    }
}

enum Move {
    /// The button's down at this place in the widget, px.
    Held(usize, (i32, i32)),
    Dragged(usize, (i32, i32)),
}

struct All {
    kit: Kit,
    palette: Palette,
    stage: Option<Rc<StageView>>,
    list: Vec<Widget>,
    places: HashMap<usize, Spot>,
    scale: f32,
    /// The display under the Menu Bar, px.
    area: RECT,
    wall: Option<Wall>,
    moving: Option<Move>,
    /// Let go: on its way to its place.
    gliding: Vec<(usize, (f32, f32))>,
    pump: Option<Pump>,
    last: Instant,
    /// Idle, kernel and user time when last looked.
    times: Option<[u64; 3]>,
    busy: u8,
    /// In front of the desktop, which "Show desktop" has brought forward.
    lifted: bool,
    menu_for: Option<usize>,
}

thread_local! {
    static ALL: RefCell<Option<All>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut All) -> R) -> Option<R> {
    ALL.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) {
    let places = if stage.is_some() { HashMap::new() } else { std::fs::read_to_string(file()).map(|t| read_places(&t)).unwrap_or_default() };
    let all = All {
        kit: kit.clone(),
        palette,
        stage,
        list: Vec::new(),
        places,
        scale: 1.0,
        area: RECT::default(),
        wall: None,
        moving: None,
        gliding: Vec::new(),
        pump: None,
        last: Instant::now(),
        times: None,
        busy: 0,
        lifted: false,
        menu_for: None,
    };
    ALL.with(|a| *a.borrow_mut() = Some(all));
    follow();
}

fn read_places(text: &str) -> HashMap<usize, Spot> {
    text.lines()
        .filter_map(|l| {
            let mut v = l.split('\t');
            let name = v.next()?;
            let kind = WIDGETS.iter().position(|w| *w == name)?;
            let (x, y) = (v.next()?.parse().ok()?, v.next()?.parse().ok()?);
            (0..400).contains(&x).then_some(())?;
            (0..400).contains(&y).then_some((kind, (x, y)))
        })
        .collect()
}

pub fn battery() -> Option<(u8, bool)> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) };
    // 128: no battery; 255: can't tell.
    (s.BatteryFlag & 128 == 0 && s.BatteryLifePercent <= 100).then_some((s.BatteryLifePercent, s.ACLineStatus == 1))
}

/// Show the widgets the settings say.
pub fn follow() {
    let p = prefs::get();
    let staged = with(|a| a.stage.is_some()).unwrap_or(true);
    let want: Vec<usize> = (0..WIDGETS.len()).filter(|k| p.widgets && p.widget[*k] && (*k != BATTERY || staged || battery().is_some())).collect();
    let gone = with(|a| {
        let gone: Vec<HWND> = a.list.iter().filter(|w| !want.contains(&w.kind)).map(|w| w.hwnd).collect();
        if gone.iter().any(|h| a.list.first().is_some_and(|w| w.hwnd == *h)) {
            // The first one's window keeps the time for all.
            a.pump = None;
        }
        a.list.retain(|w| want.contains(&w.kind));
        gone
    });
    for h in gone.into_iter().flatten() {
        unsafe { DestroyWindow(h) };
    }
    for kind in want {
        if with(|a| a.list.iter().any(|w| w.kind == kind)).unwrap_or(true) {
            continue;
        }
        let Some(kit) = with(|a| a.kit.clone()) else { return };
        match make(&kit, kind) {
            Ok(w) => {
                with(|a| a.list.push(w));
            }
            Err(e) => elog!("a widget failed to open: {}", e.message()),
        }
    }
    let Some(any) = with(|a| {
        if let Some(first) = a.list.first() {
            if a.pump.is_none() {
                a.pump = Some(Pump::start(first.hwnd, WM_FRAME));
            }
        } else {
            a.wall = None;
        }
        a.place();
        a.look_at_wallpaper();
        a.list.iter().any(|w| w.kind == MUSIC)
    }) else {
        return;
    };
    if any {
        if let Some(h) = with(|a| a.list[0].hwnd) {
            system::tell(h, WM_NEWS);
        }
        system::ask(Ask::Song);
    }
    tick();
}

/// The colours changed, or the icons' style.
pub fn set_palette(palette: Palette) {
    with(|a| {
        a.palette = palette;
        a.look_at_wallpaper();
        a.draw_all();
    });
}

pub fn wallpaper_changed() {
    with(|a| {
        a.wall = None;
        a.look_at_wallpaper();
    });
}

/// The Dock saw what's in front: the desktop itself, or not.
pub fn front_changed(desktop: bool) {
    let Some(h) = with(|a| {
        if a.stage.is_some() {
            return None;
        }
        a.lift(desktop);
        a.list.first().map(|w| w.hwnd)
    })
    .flatten() else {
        return;
    };
    if desktop {
        // "Show desktop" may still be at it.
        unsafe { SetTimer(h, LIFT, 300, None) };
    }
}

/// Look at the time and the rest, and draw what has changed.
fn tick() {
    with(|a| {
        let Some(first) = a.list.first().map(|w| w.hwnd) else { return };
        let staged = a.stage.is_some();
        let now = if staged { SYSTEMTIME { wYear: 2026, wMonth: 12, wDay: 24, wHour: 9, wMinute: 41, ..Default::default() } } else { unsafe { GetLocalTime() } };
        // Under a window that fills the screen nobody sees them.
        if a.list.iter().any(|w| w.kind == PC) && (staged || !covered()) {
            a.look_at_processor();
        }
        for i in 0..a.list.len() {
            let shows = match a.list[i].kind {
                CLOCK => Shows::Clock(now.wHour as u32, now.wMinute as u32),
                CALENDAR => Shows::Calendar(now.wYear as i32, now.wMonth as u32, now.wDay as u32),
                BATTERY if staged => Shows::Battery(82, false),
                BATTERY => battery().map_or(Shows::Nothing, |(p, c)| Shows::Battery(p, c)),
                MUSIC => Shows::Music(system::values().song),
                _ if staged => Shows::Pc([18, 62, 47]),
                _ => Shows::Pc([a.busy, memory(), disk()]),
            };
            if a.list[i].shows != shows {
                a.list[i].shows = shows;
                a.draw(i);
            }
        }
        let to_minute = 60_000 - (now.wSecond as u32 * 1000 + now.wMilliseconds as u32).min(59_000) + 30;
        let wait = if a.list.iter().any(|w| w.kind == PC) { BUSY_MS.min(to_minute) } else { to_minute };
        unsafe { SetTimer(first, TICK, wait, None) };
    });
}

fn covered() -> bool {
    dockwin::full_screen() || unsafe { IsZoomed(GetForegroundWindow()).as_bool() }
}

fn memory() -> u8 {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) };
    m.dwMemoryLoad.min(100) as u8
}

/// How full the disk Windows is on is.
fn disk() -> u8 {
    let (mut free, mut all) = (0u64, 0u64);
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(format!("{drive}\\")), None, Some(&mut all), Some(&mut free)) };
    if all == 0 { 0 } else { ((all - free.min(all)) * 100 / all) as u8 }
}

/// How busy it was between two looks, percent. Kernel time holds idle time.
fn load(was: [u64; 3], now: [u64; 3]) -> u8 {
    let d = |i: usize| now[i].saturating_sub(was[i]);
    let all = d(1) + d(2);
    if all == 0 { 0 } else { (all.saturating_sub(d(0)) * 100 / all).min(100) as u8 }
}

fn make(kit: &Kit, kind: usize) -> Result<Widget> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(widget_proc), hInstance: instance.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("TIDE Widget"), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
        if hwnd.0 == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let target = kit.target(hwnd)?;
        let content = kit.compositor.CreateSpriteVisual()?;
        content.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&content)?;
        Ok(Widget { kind, hwnd, _target: target, content, at: (0, 0), shows: Shows::Nothing, pressed: None })
    }
}

/// How a widget is coloured.
struct Skin {
    top: D2D1_COLOR_F,
    bottom: D2D1_COLOR_F,
    fg: D2D1_COLOR_F,
    faint: D2D1_COLOR_F,
    track: D2D1_COLOR_F,
    /// Its one colour, if it has only one.
    mono: Option<D2D1_COLOR_F>,
    /// Writing on that colour.
    on_mono: D2D1_COLOR_F,
    glass: bool,
}

/// `behind`: how bright the wallpaper is there, for a clear one.
fn skin(icons: u8, palette: &Palette, behind: f32) -> Skin {
    let grey = |v: f32, a: f32| rgba(v, v, v, a);
    let t = palette.highlight();
    let part = |k: f32, white: f32| rgba((t.r + (1.0 - t.r) * white) * k, (t.g + (1.0 - t.g) * white) * k, (t.b + (1.0 - t.b) * white) * k, 1.0);
    let night = (rgba(0.185, 0.185, 0.205, 1.0), rgba(0.095, 0.095, 0.105, 1.0));
    match icons {
        3 if behind > BRIGHT => Skin { top: grey(1.0, 0.50), bottom: grey(1.0, 0.36), fg: grey(0.06, 1.0), faint: grey(0.0, 0.62), track: grey(0.0, 0.13), mono: Some(grey(0.10, 1.0)), on_mono: grey(1.0, 1.0), glass: true },
        3 => Skin { top: grey(1.0, 0.26), bottom: grey(1.0, 0.13), fg: grey(1.0, 0.98), faint: grey(1.0, 0.70), track: grey(1.0, 0.24), mono: Some(grey(1.0, 0.95)), on_mono: grey(0.15, 0.85), glass: true },
        4 if palette.dark => Skin { top: night.0, bottom: night.1, fg: part(1.0, 0.45), faint: D2D1_COLOR_F { a: 0.78, ..part(1.0, 0.35) }, track: D2D1_COLOR_F { a: 0.26, ..part(1.0, 0.1) }, mono: Some(part(1.0, 0.18)), on_mono: grey(0.0, 0.85), glass: false },
        4 => Skin { top: part(1.0, 0.16), bottom: part(0.88, 0.0), fg: grey(1.0, 1.0), faint: grey(1.0, 0.74), track: grey(1.0, 0.26), mono: Some(grey(1.0, 1.0)), on_mono: part(0.9, 0.0), glass: false },
        i if i == 2 || palette.dark => Skin { top: night.0, bottom: night.1, fg: grey(1.0, 0.96), faint: rgba(0.92, 0.92, 0.96, 0.56), track: grey(1.0, 0.13), mono: None, on_mono: grey(1.0, 1.0), glass: false },
        _ => Skin { top: grey(1.0, 1.0), bottom: rgba(0.965, 0.965, 0.975, 1.0), fg: grey(0.12, 1.0), faint: rgba(0.24, 0.24, 0.26, 0.62), track: grey(0.0, 0.09), mono: None, on_mono: grey(1.0, 1.0), glass: false },
    }
}

/// Above this, clear widgets write in dark.
const BRIGHT: f32 = 0.66;

const RED: [f32; 3] = [1.0, 0.24, 0.20];
const GREEN: [f32; 3] = [0.20, 0.78, 0.35];

/// Now Playing's buttons, points: the middle of each.
const BUTTONS: [(f32, f32); 3] = [(196.0, 122.0), (246.0, 122.0), (296.0, 122.0)];

fn button(x: f32, y: f32) -> Option<usize> {
    BUTTONS.iter().position(|b| (x - b.0).hypot(y - b.1) <= 23.0)
}

impl All {
    fn grid(&self) -> (i32, i32) {
        let k = STEP * self.scale;
        (((self.area.right - self.area.left) as f32 / k) as i32, ((self.area.bottom - self.area.top) as f32 / k) as i32)
    }

    /// The top left of a widget at `spot`, px.
    fn corner(&self, spot: Spot, kind: usize) -> (i32, i32) {
        let (s, w) = (self.scale, size(kind).0);
        let x = self.area.right as f32 - (GAP + spot.0 as f32 * STEP + w) * s;
        let y = self.area.top as f32 + (GAP + spot.1 as f32 * STEP) * s;
        (x.round() as i32, y.round() as i32)
    }

    fn spot_at(&self, at: (i32, i32), kind: usize) -> Spot {
        let (s, w) = (self.scale, size(kind).0);
        let x = ((self.area.right - at.0) as f32 / s - w - GAP) / STEP;
        let y = ((at.1 - self.area.top) as f32 / s - GAP) / STEP;
        (x.round().max(0.0) as i32, y.round().max(0.0) as i32)
    }

    /// Put every widget in its place.
    fn place(&mut self) {
        let (screen, scale) = dockwin::main_display();
        self.scale = scale;
        self.area = self.stage.as_ref().map_or(screen, |s| s.area);
        self.area.top += (crate::menubar::HEIGHT * scale).round() as i32;
        let kinds: Vec<usize> = self.list.iter().map(|w| w.kind).collect();
        let places = settle(&kinds, &self.places, self.grid());
        for i in 0..self.list.len() {
            let kind = self.list[i].kind;
            let at = self.corner(places[&kind], kind);
            let (w, h) = size(kind);
            let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
            let new = self.list[i].shows == Shows::Nothing;
            self.list[i].at = at;
            let hwnd = self.list[i].hwnd;
            unsafe {
                // Its corners take no clicks; a little outside the drawn
                // ones, as a region's edge isn't soft.
                let r = ((R * scale - 2.0) * 2.0) as i32;
                SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r), true);
                let _ = SetWindowPos(hwnd, if self.stage.is_some() { HWND_TOPMOST } else { HWND_BOTTOM }, at.0, at.1, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            if !new {
                self.draw(i);
            }
        }
    }

    fn save(&self) {
        if self.stage.is_some() {
            return;
        }
        let text: String = self.places.iter().map(|(k, (x, y))| format!("{}\t{x}\t{y}\n", WIDGETS[*k])).collect();
        if let Err(e) = std::fs::write(file(), text) {
            elog!("couldn't save the widgets' places: {e}");
        }
    }

    /// Over the desktop when it has come forward, else under every window.
    fn lift(&mut self, desktop: bool) {
        let mut hidden = false;
        if desktop {
            unsafe {
                // From the top down: the desktop, or one of these, first?
                let mut h = GetTopWindow(None);
                while h.0 != 0 {
                    if self.list.iter().any(|w| w.hwnd == h) {
                        break;
                    }
                    if IsWindowVisible(h).as_bool() && matches!(crate::tasks::class_name(h).as_str(), "Progman" | "WorkerW") && self.under(h) {
                        hidden = true;
                        break;
                    }
                    h = GetWindow(h, GW_HWNDNEXT);
                }
            }
        }
        let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        if desktop && hidden {
            self.lifted = true;
            for w in &self.list {
                unsafe {
                    let _ = SetWindowPos(w.hwnd, HWND_TOPMOST, 0, 0, 0, 0, how);
                    let _ = SetWindowPos(w.hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, how);
                }
            }
        } else if !desktop && self.lifted {
            self.lifted = false;
            for w in &self.list {
                unsafe {
                    let _ = SetWindowPos(w.hwnd, HWND_BOTTOM, 0, 0, 0, 0, how);
                }
            }
        }
    }

    /// Does this window lie where the first widget is?
    fn under(&self, h: HWND) -> bool {
        let mut r = RECT::default();
        unsafe { GetWindowRect(h, &mut r) };
        self.list.first().is_some_and(|w| r.left <= w.at.0 && w.at.0 < r.right && r.top <= w.at.1 && w.at.1 < r.bottom)
    }

    fn look_at_processor(&mut self) {
        let mut t = [FILETIME::default(); 3];
        let [idle, kernel, user] = &mut t;
        unsafe { GetSystemTimes(Some(idle), Some(kernel), Some(user)) };
        let now = t.map(|t| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64);
        if let Some(was) = self.times.replace(now) {
            self.busy = load(was, now);
        }
    }

    /// Clear widgets need the wallpaper.
    fn look_at_wallpaper(&mut self) {
        let Some(to) = self.list.first().map(|w| w.hwnd.0) else { return };
        if prefs::get().icons != 3 {
            self.wall = None;
            return;
        }
        if self.wall.is_some() {
            return;
        }
        if let Some(st) = &self.stage {
            let k = (st.width / 320).max(1);
            let (w, h) = (st.width / k, st.height / k);
            let px = (0..h).flat_map(|y| (0..w).flat_map(move |x| [x, y])).collect::<Vec<u32>>();
            let px = px.chunks_exact(2).flat_map(|c| { let i = ((c[1] * k * st.width + c[0] * k) * 4) as usize; [st.pixels[i], st.pixels[i + 1], st.pixels[i + 2], 255] }).collect();
            self.wall = Some(blurred(Wall { px, w, h }));
            self.draw_all();
            return;
        }
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let read = crate::menubar::wallpaper_file().and_then(|f| crate::menubar::wallpaper(&f, 320).ok());
            // No picture: the desktop's plain colour.
            let (px, w, h) = read.unwrap_or_else(|| {
                let c = windows::Win32::Graphics::Gdi::GetSysColor(windows::Win32::Graphics::Gdi::COLOR_BACKGROUND);
                (vec![(c >> 16) as u8, (c >> 8) as u8, c as u8, 255], 1, 1)
            });
            let p = Box::into_raw(Box::new(blurred(Wall { px, w, h })));
            if !PostMessageW(HWND(to), WM_WALL, WPARAM(0), LPARAM(p as isize)).as_bool() {
                drop(Box::from_raw(p));
            }
        });
    }

    fn draw_all(&mut self) {
        for i in 0..self.list.len() {
            self.draw(i);
        }
    }

    fn draw(&mut self, i: usize) {
        if let Err(e) = self.picture(i) {
            elog!("a widget couldn't be drawn: {}", e.message());
        }
    }

    fn picture(&self, i: usize) -> Result<()> {
        let w = &self.list[i];
        let (a, b) = size(w.kind);
        let s = self.scale;
        let surface = self.kit.surface((a * s).round(), (b * s).round())?;
        paint(&surface, |dc| self.put(dc, w))?;
        w.content.SetBrush(&self.kit.picture(&surface)?)
    }

    /// Hear of the mouse outside the widget too. Not on the stage: the real
    /// pointer would join in there.
    fn hold_mouse(&self, hwnd: HWND) {
        if self.stage.is_none() {
            unsafe { SetCapture(hwnd) };
        }
    }

    /// How the wallpaper's small picture lies over a widget at `at`: how
    /// many times larger, and its corner from the widget's, px. It fills the
    /// display, what's too much cut off evenly.
    fn over(&self, wall: &Wall, at: (i32, i32)) -> (f32, f32, f32) {
        let screen = self.stage.as_ref().map_or_else(|| dockwin::main_display().0, |s| s.area);
        let (sw, sh) = ((screen.right - screen.left) as f32, (screen.bottom - screen.top) as f32);
        let z = (sw / wall.w as f32).max(sh / wall.h as f32);
        let from = |o: i32, from: i32, room: f32, n: u32| from as f32 + (room - n as f32 * z) / 2.0 - o as f32;
        (z, from(at.0, screen.left, sw, wall.w), from(at.1, screen.top, sh, wall.h))
    }

    fn put(&self, dc: &ID2D1DeviceContext, w: &Widget) -> Result<()> {
        let s = self.scale;
        let (wide, high) = size(w.kind);
        let behind = self.wall.as_ref().map(|wall| (wall, self.over(wall, w.at)));
        let light = behind.as_ref().map_or(0.0, |(wall, (z, x, y))| wall.brightness((-x / z, -y / z), (wide * s / z, high * s / z)));
        let k = skin(prefs::get().icons, &self.palette, light);
        // By day, a clock's face is white on black.
        let day = w.kind == CLOCK && k.mono.is_none() && k.top.r > 0.9;
        let (top, bottom) = if day { (rgba(0.185, 0.185, 0.205, 1.0), rgba(0.095, 0.095, 0.105, 1.0)) } else { (k.top, k.bottom) };
        unsafe {
            let mut m = Matrix3x2::default();
            dc.GetTransform(&mut m);
            let ink = |c: D2D1_COLOR_F| dc.CreateSolidColorBrush(&c, None);
            let edge = 0.5;
            let r = R * s - edge;
            let all = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: edge, top: edge, right: (wide * s).round() - edge, bottom: (high * s).round() - edge }, radiusX: r, radiusY: r };
            if let (true, Some((wall, (z, x, y)))) = (k.glass, behind) {
                let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
                let bmp = dc.CreateBitmap2(D2D_SIZE_U { width: wall.w, height: wall.h }, Some(wall.px.as_ptr() as *const _), wall.w * 4, &what)?;
                let brush = dc.CreateBitmapBrush(&bmp, None, None)?;
                brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                brush.SetExtendModeX(D2D1_EXTEND_MODE_CLAMP);
                brush.SetExtendModeY(D2D1_EXTEND_MODE_CLAMP);
                brush.SetTransform(&Matrix3x2 { M11: z, M12: 0.0, M21: 0.0, M22: z, M31: x, M32: y });
                dc.FillRoundedRectangle(&all, &brush);
            }
            let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: top }, D2D1_GRADIENT_STOP { position: 1.0, color: bottom }];
            let stops = dc.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F::default(), endPoint: D2D_POINT_2F { x: 0.0, y: high * s } };
            dc.FillRoundedRectangle(&all, &dc.CreateLinearGradientBrush(&ends, None, &stops)?);
            let light = top.r > 0.9 && !k.glass && k.mono.is_none();
            let rim = if light || k.glass && k.fg.r < 0.5 { rgba(0.0, 0.0, 0.0, 0.10) } else { rgba(1.0, 1.0, 1.0, if k.glass { 0.42 } else { 0.13 }) };
            dc.DrawRoundedRectangle(&all, &ink(rim)?, 1.0, None);

            let pen = Pen { dc, s, x: 0.0, y: 0.0 };
            let (fg, faint, track, on) = (ink(k.fg)?, ink(k.faint)?, ink(k.track)?, ink(k.on_mono)?);
            let colour = |c: [f32; 3]| ink(k.mono.unwrap_or(rgba(c[0], c[1], c[2], 1.0)));
            let font = |size: f32, weight: DWRITE_FONT_WEIGHT| self.kit.format_in(w!("Segoe UI Variable Display"), size * s, weight);
            // Text whose middle, or left when `x` is, is at x, points; y: the
            // box's top, of height h.
            let text = |t: &str, f: &IDWriteTextFormat, x: f32, y: f32, room: f32, h: f32, middle: bool, b: &ID2D1SolidColorBrush| -> Result<f32> {
                let (l, tw) = self.kit.text(t, f, room * s, h * s)?;
                let left = if middle { x * s - tw / 2.0 } else { (x * s).round() };
                dc.DrawTextLayout(D2D_POINT_2F { x: left, y: y * s }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                Ok(tw / s)
            };
            match &w.shows {
                Shows::Nothing => {}
                Shows::Clock(h, m) => {
                    let c = S / 2.0;
                    let white = ink(rgba(1.0, 1.0, 1.0, 1.0))?;
                    pen.disc(c, c, 73.0, if day { &white } else { &track });
                    for i in 0..60 {
                        let (sin, cos) = (i as f32 * 6.0f32).to_radians().sin_cos();
                        let hour = i % 5 == 0;
                        let (from, to) = if hour { (64.5, 69.5) } else { (67.0, 69.5) };
                        pen.line(c + sin * from, c - cos * from, c + sin * to, c - cos * to, if hour { 1.7 } else { 1.0 }, if hour { &fg } else { &faint });
                    }
                    let numbers = font(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
                    for n in 1..=12 {
                        let (sin, cos) = (n as f32 * 30.0f32).to_radians().sin_cos();
                        text(&n.to_string(), &numbers, c + sin * 52.0, c - cos * 52.0 - 13.0, 40.0, 26.0, true, &fg)?;
                    }
                    let hand = |turn: f32, long: f32| {
                        let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
                        pen.line(c, c, c + sin * 12.0, c - cos * 12.0, 2.2, &fg);
                        pen.line(c + sin * 13.0, c - cos * 13.0, c + sin * long, c - cos * long, 6.0, &fg);
                    };
                    hand((*h % 12) as f32 / 12.0 + *m as f32 / 720.0, 34.0);
                    hand(*m as f32 / 60.0, 60.0);
                    pen.disc(c, c, 4.2, &fg);
                    pen.disc(c, c, 2.4, &colour([1.0, 0.58, 0.0])?);
                }
                Shows::Calendar(year, month, day) => {
                    let staged = self.stage.is_some();
                    let accent = colour(RED)?;
                    text(&month_name(*year, *month, staged), &font(12.5, DWRITE_FONT_WEIGHT_BOLD)?, 17.0, 12.0, 130.0, 18.0, false, &accent)?;
                    let monday = !staged && first_day_is_monday();
                    let letters = font(10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
                    let days = font(11.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
                    let column = |i: usize| 21.5 + i as f32 * 20.15;
                    for i in 0..7usize {
                        // Of the week from Sunday.
                        let d = (i + monday as usize) % 7;
                        text(&day_letter(d, staged), &letters, column(i), 32.0, 30.0, 14.0, true, &faint)?;
                    }
                    let first = weekday(*year, *month, 1);
                    let lead = (first + 7 - monday as usize) % 7;
                    let count = days_in(*year, *month);
                    let rows = (lead + count as usize + 6) / 7;
                    let step = if rows > 5 { 16.6 } else { 19.6 };
                    for d in 1..=count {
                        let at = lead + d as usize - 1;
                        let (x, y) = (column(at % 7), 57.0 + (at / 7) as f32 * step);
                        let end = matches!((at + monday as usize) % 7, 0 | 6);
                        if d == *day {
                            pen.disc(x, y, if rows > 5 { 8.6 } else { 9.6 }, &accent);
                        }
                        text(&d.to_string(), &days, x, y - 9.3, 30.0, 18.0, true, if d == *day { &on } else if end { &faint } else { &fg })?;
                    }
                }
                Shows::Battery(percent, plugged) => {
                    let level = colour(if *percent <= 20 && !plugged { RED } else { GREEN })?;
                    let (x, y, r) = (48.0, 48.0, 27.0);
                    pen.circle(x, y, r, 6.5, &track);
                    if *percent >= 100 {
                        pen.circle(x, y, r, 6.5, &level);
                    } else if *percent > 0 {
                        pen.arc(x, y, r, -90.0, -90.0 + 3.6 * *percent as f32, 6.5, &level)?;
                    }
                    // A laptop.
                    pen.ring(x - 9.5, y - 8.5, 19.0, 13.0, 2.4, 1.7, &fg);
                    pen.line(x - 13.0, y + 7.6, x + 13.0, y + 7.6, 2.2, &fg);
                    if *plugged {
                        pen.shape(&[(127.0, 33.0), (117.5, 49.5), (124.5, 49.5), (122.0, 62.0), (132.5, 44.5), (125.0, 44.5)], &level)?;
                    }
                    text(&format!("{percent}%"), &font(35.0, DWRITE_FONT_WEIGHT_MEDIUM)?, 17.0, 84.0, 140.0, 44.0, false, &fg)?;
                    let how = if *plugged && *percent >= 100 { "Full" } else if *plugged { "Charging" } else { "On battery" };
                    text(how, &font(12.5, DWRITE_FONT_WEIGHT_MEDIUM)?, 18.0, 126.0, 140.0, 18.0, false, &faint)?;
                }
                Shows::Music(song) => {
                    let side = S - 32.0;
                    match song.as_ref().and_then(|s| s.cover.as_ref()) {
                        Some(px) => {
                            let n = system::COVER;
                            let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
                            let brush = dc.CreateBitmapBrush(&dc.CreateBitmap2(D2D_SIZE_U { width: n, height: n }, Some(px.as_ptr() as *const _), n * 4, &what)?, None, None)?;
                            brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                            brush.SetTransform(&Matrix3x2 { M11: side * s / n as f32, M12: 0.0, M21: 0.0, M22: side * s / n as f32, M31: 16.0 * s, M32: 16.0 * s });
                            let r = D2D_RECT_F { left: 16.0 * s, top: 16.0 * s, right: (16.0 + side) * s, bottom: (16.0 + side) * s };
                            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 14.0 * s, radiusY: 14.0 * s }, &brush);
                        }
                        None => {
                            pen.round(16.0, 16.0, side, side, 14.0, &track);
                            let (x, y) = (S / 2.0, S / 2.0);
                            pen.line(x - 11.0, y + 18.0, x - 11.0, y - 20.0, 4.0, &faint);
                            pen.line(x + 17.0, y + 12.0, x + 17.0, y - 26.0, 4.0, &faint);
                            pen.line(x - 11.0, y - 19.0, x + 17.0, y - 25.0, 7.0, &faint);
                            pen.disc(x - 17.5, y + 18.5, 8.0, &faint);
                            pen.disc(x + 10.5, y + 12.5, 8.0, &faint);
                        }
                    }
                    let (title, artist) = song.as_ref().map_or(("Not Playing", ""), |s| (s.title.as_str(), s.artist.as_str()));
                    let x = 166.0;
                    text(title, &font(16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?, x, 26.0, wide - x - 18.0, 24.0, false, if song.is_some() { &fg } else { &faint })?;
                    text(artist, &font(13.5, DWRITE_FONT_WEIGHT_REGULAR)?, x, 49.0, wide - x - 18.0, 20.0, false, &faint)?;
                    for (i, (cx, cy)) in BUTTONS.into_iter().enumerate() {
                        let can = song.as_ref().is_some_and(|s| [s.previous, true, s.next][i]);
                        let b = if can { &fg } else { &track };
                        if can && w.pressed == Some(i) {
                            pen.disc(cx, cy, 21.0, &track);
                        }
                        if i == 1 && song.as_ref().is_some_and(|s| s.playing) {
                            pen.round(cx - 9.0, cy - 12.0, 6.6, 24.0, 2.0, b);
                            pen.round(cx + 2.4, cy - 12.0, 6.6, 24.0, 2.0, b);
                        } else if i == 1 {
                            pen.shape(&[(cx - 8.0, cy - 12.5), (cx + 13.5, cy), (cx - 8.0, cy + 12.5)], b)?;
                        } else {
                            let d = i as f32 - 1.0;
                            for k in [-1.0f32, 0.0] {
                                let l = cx + d * (k * 12.0 + 0.5);
                                pen.shape(&[(l, cy - 7.4), (l + d * 12.0, cy), (l, cy + 7.4)], b)?;
                            }
                        }
                    }
                }
                Shows::Pc(all) => {
                    let (name, value) = (font(12.5, DWRITE_FONT_WEIGHT_MEDIUM)?, font(15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?);
                    let kinds = [("Processor", [0.04, 0.52, 1.0]), ("Memory", [0.69, 0.32, 0.87]), ("Disk", [1.0, 0.62, 0.04])];
                    for (i, (t, c)) in kinds.into_iter().enumerate() {
                        let y = 14.0 + i as f32 * 46.5;
                        text(t, &name, 17.0, y, 90.0, 22.0, false, &faint)?;
                        let v = format!("{}%", all[i]);
                        let (_, tw) = self.kit.text(&v, &value, 300.0, 30.0)?;
                        text(&v, &value, S - 17.0 - tw / s, y - 1.0, 70.0, 22.0, false, &fg)?;
                        let room = S - 34.0;
                        pen.round(17.0, y + 25.0, room, 7.0, 3.5, &track);
                        let bright = colour(if all[i] >= 90 { RED } else { c })?;
                        pen.round(17.0, y + 25.0, (room * all[i] as f32 / 100.0).max(7.0), 7.0, 3.5, &bright);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Soft, so what's on it can be read: three box blurs make nearly a
/// Gaussian one.
fn blurred(mut p: Wall) -> Wall {
    let (w, h) = (p.w as usize, p.h as usize);
    let r = (w / 40).max(1);
    let mut line = vec![[0u32; 3]; w.max(h)];
    let mut pass = |px: &mut [u8], n: usize, count: usize, step: usize, next: usize| {
        for j in 0..count {
            for (i, l) in line[..n].iter_mut().enumerate() {
                let at = (j * next + i * step) * 4;
                *l = [px[at] as u32, px[at + 1] as u32, px[at + 2] as u32];
            }
            let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
            let mut sum = [0u32; 3];
            for i in -(r as isize)..=r as isize {
                (0..3).for_each(|k| sum[k] += at(i)[k]);
            }
            for i in 0..n {
                let to = (j * next + i * step) * 4;
                for k in 0..3 {
                    px[to + k] = (sum[k] / (2 * r as u32 + 1)) as u8;
                    sum[k] = sum[k] + at(i as isize + r as isize + 1)[k] - at(i as isize - r as isize)[k];
                }
            }
        }
    };
    for _ in 0..3 {
        pass(&mut p.px, w, h, 1, w);
        pass(&mut p.px, h, w, w, 1);
    }
    p
}

/// The day of the week, from Sunday.
fn weekday(year: i32, month: u32, day: u32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = year - (month < 3) as i32;
    (y + y / 4 - y / 100 + y / 400 + T[month as usize - 1] + day as i32).rem_euclid(7) as usize
}

fn days_in(year: i32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn locale(what: u32) -> String {
    let mut b = [0u16; 80];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut b)) };
    String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize])
}

fn first_day_is_monday() -> bool {
    // 0: Monday. (Saturday, 5, is shown from Sunday.)
    locale(LOCALE_IFIRSTDAYOFWEEK) == "0"
}

fn day_letter(from_sunday: usize, staged: bool) -> String {
    if staged {
        return "SMTWTFS"[from_sunday..=from_sunday].to_string();
    }
    let name = locale(LOCALE_SSHORTESTDAYNAME1 + ((from_sunday + 6) % 7) as u32);
    name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

fn month_name(year: i32, month: u32, staged: bool) -> String {
    if staged {
        return "DECEMBER".into();
    }
    let mut b = [0u16; 80];
    let day = SYSTEMTIME { wYear: year as u16, wMonth: month as u16, wDay: 1, ..Default::default() };
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(&day), w!("MMMM"), Some(&mut b), PCWSTR::null()) };
    String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize]).to_uppercase()
}

mod cmd {
    pub const REMOVE: u32 = 1;
    pub const EDIT: u32 = 2;
}

fn on_pick(p: Pick) {
    let kind = with(|a| a.menu_for);
    match p {
        Pick::Item(cmd::REMOVE) => {
            if let Some(k) = kind.flatten() {
                crate::settings::set(WIDGETS[k], 0.0, false);
            }
        }
        Pick::Item(cmd::EDIT) => crate::settings::open(crate::settings::DESKTOP),
        _ => {}
    }
}

/// The pointer's place on the screen, from a message to this window.
fn on_screen(hwnd: HWND, lparam: LPARAM) -> (i32, i32) {
    let (x, y) = crate::mouse(lparam);
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) };
    (r.left + x as i32, r.top + y as i32)
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let of = |a: &All| a.list.iter().position(|w| w.hwnd == hwnd);
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_WINDOWPOSCHANGING => {
            // Whatever moves it, it stays under every window.
            if with(|a| a.stage.is_none() && !a.lifted).unwrap_or(false) {
                let p = &mut *(lparam.0 as *mut WINDOWPOS);
                p.hwndInsertAfter = HWND_BOTTOM;
                p.flags &= !SWP_NOZORDER;
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK => {
            tick();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == LIFT => {
            let _ = KillTimer(hwnd, LIFT);
            if matches!(crate::tasks::front(), crate::tasks::Front::Desktop) {
                with(|a| a.lift(true));
            }
            LRESULT(0)
        }
        WM_NEWS => {
            tick();
            LRESULT(0)
        }
        WM_WALL => {
            let wall = *Box::from_raw(lparam.0 as *mut Wall);
            with(|a| {
                if prefs::get().icons == 3 {
                    a.wall = Some(wall);
                    a.draw_all();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = crate::mouse(lparam);
            with(|a| {
                let Some(i) = of(a) else { return };
                let s = a.scale;
                a.gliding.retain(|g| g.0 != a.list[i].kind);
                if a.list[i].kind == MUSIC {
                    if let Some(b) = button(x / s, y / s) {
                        a.list[i].pressed = Some(b);
                        a.draw(i);
                        a.hold_mouse(hwnd);
                        return;
                    }
                }
                a.moving = Some(Move::Held(a.list[i].kind, (x as i32, y as i32)));
                a.hold_mouse(hwnd);
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let p = on_screen(hwnd, lparam);
            with(|a| {
                let Some(i) = of(a) else { return };
                let held = match a.moving {
                    Some(Move::Held(k, held)) if k == a.list[i].kind => {
                        let far = (p.0 - held.0 - a.list[i].at.0) as f32;
                        let down = (p.1 - held.1 - a.list[i].at.1) as f32;
                        if far.hypot(down) < 4.0 * a.scale {
                            return;
                        }
                        a.moving = Some(Move::Dragged(k, held));
                        held
                    }
                    Some(Move::Dragged(k, held)) if k == a.list[i].kind => held,
                    _ => return,
                };
                a.list[i].at = (p.0 - held.0, p.1 - held.1);
                let _ = SetWindowPos(hwnd, None, a.list[i].at.0, a.list[i].at.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
                if a.wall.is_some() {
                    a.draw(i);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let press = with(|a| {
                let i = of(a)?;
                if let Some(b) = a.list[i].pressed.take() {
                    a.draw(i);
                    return (button(x / a.scale, y / a.scale) == Some(b)).then_some(b);
                }
                if let Some(Move::Dragged(kind, _)) = a.moving.take() {
                    // To the nearest place that's free; the others stay.
                    let others: Vec<(Spot, usize)> = a.list.iter().filter(|w| w.kind != kind).map(|w| (a.spot_at(w.at, w.kind), w.kind)).collect();
                    let spot = nearest(a.spot_at(a.list[i].at, kind), kind, &others, a.grid());
                    a.places = others.iter().map(|o| (o.1, o.0)).collect();
                    a.places.insert(kind, spot);
                    a.save();
                    let to = a.corner(spot, kind);
                    a.gliding.push((kind, (to.0 as f32, to.1 as f32)));
                    a.last = Instant::now();
                    if let Some(p) = a.pump.as_mut() {
                        p.run(true);
                    }
                    info!("a widget was moved");
                }
                None
            })
            .flatten();
            let _ = ReleaseCapture();
            if let Some(b) = press {
                system::ask([Ask::Previous, Ask::PlayPause, Ask::Next][b].clone());
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(|a| {
                a.moving = None;
                if let Some(i) = of(a) {
                    if a.list[i].pressed.take().is_some() {
                        a.draw(i);
                    }
                }
            });
            LRESULT(0)
        }
        WM_FRAME => {
            with(|a| {
                let Some(p) = a.pump.as_mut() else { return };
                p.handled();
                if !p.running() {
                    return;
                }
                let now = p.beat();
                let dt = now.saturating_duration_since(a.last).as_secs_f32().clamp(0.001, 0.05);
                a.last = now;
                let ease = 1.0 - (-dt / 0.055).exp();
                let mut left = Vec::new();
                for (kind, to) in std::mem::take(&mut a.gliding) {
                    let Some(w) = a.list.iter_mut().find(|w| w.kind == kind) else { continue };
                    let (dx, dy) = (to.0 - w.at.0 as f32, to.1 - w.at.1 as f32);
                    let near = dx.hypot(dy) < 1.5;
                    let step = |d: f32| if d == 0.0 { 0.0 } else { d.signum() * (d.abs() * ease).max(1.0).min(d.abs()) };
                    w.at = if near { (to.0 as i32, to.1 as i32) } else { (w.at.0 + step(dx).round() as i32, w.at.1 + step(dy).round() as i32) };
                    let _ = SetWindowPos(w.hwnd, None, w.at.0, w.at.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
                    if !near {
                        left.push((kind, to));
                    }
                }
                a.gliding = left;
                if a.gliding.is_empty() {
                    if let Some(p) = a.pump.as_mut() {
                        p.run(false);
                    }
                    if a.wall.is_some() {
                        // Another part of the wallpaper is behind it.
                        a.draw_all();
                    }
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = on_screen(hwnd, lparam);
            let scale = with(|a| {
                a.menu_for = of(a).map(|i| a.list[i].kind);
                a.scale
            });
            if let Some(scale) = scale {
                menu::open(vec![Row::item("Remove Widget", cmd::REMOVE), Row::Line, Row::item("Edit Widgets\u{2026}", cmd::EDIT)], Anchor::Below(x, y), scale, on_pick);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with(|a| {
                // One of them places all.
                if of(a) == Some(0) {
                    a.gliding.clear();
                    a.moving = None;
                    a.place();
                }
            });
            LRESULT(0)
        }
        // Awake again, or another time or day.
        WM_POWERBROADCAST | WM_TIMECHANGE => {
            tick();
            LRESULT(1)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widgets_fill_two_columns_and_never_overlap() {
        let all = [CLOCK, CALENDAR, BATTERY, MUSIC, PC];
        let grid = (21, 11);
        let p = settle(&all, &HashMap::new(), grid);
        assert_eq!((p[&CALENDAR], p[&CLOCK], p[&MUSIC], p[&BATTERY], p[&PC]), ((0, 0), (2, 0), (0, 2), (0, 4), (2, 4)));
        // Every one they were given clashes: all find room.
        let bad: HashMap<usize, Spot> = all.iter().map(|k| (*k, (3, 3))).collect();
        let p = settle(&all, &bad, grid);
        for a in all {
            for b in all.iter().filter(|b| **b != a) {
                assert!(!overlap((p[&a], a), (p[b], *b)), "{a} {b}");
            }
            let (w, h) = steps(a);
            assert!(p[&a].0 >= 0 && p[&a].0 + w <= grid.0 && p[&a].1 + h <= grid.1);
        }
        // One that's kept stays, and the rest go round it.
        let p = settle(&all, &HashMap::from([(PC, (0, 0))]), grid);
        assert_eq!(p[&PC], (0, 0));
        assert_eq!(p[&CALENDAR], (2, 0));
        // A smaller display brings a far one back in.
        assert_eq!(settle(&[CLOCK], &HashMap::from([(CLOCK, (40, 30))]), grid)[&CLOCK], (19, 9));
    }

    #[test]
    fn places_read_back() {
        assert_eq!(read_places("wclock\t2\t0\nwpc\t0\t4\nwnothing\t1\t1\nwmusic\tx\t2\nwbattery\t-3\t2\n"), HashMap::from([(CLOCK, (2, 0)), (PC, (0, 4))]));
    }

    #[test]
    fn the_calendar_knows_its_days() {
        assert_eq!(weekday(2026, 12, 24), 4, "a Thursday");
        assert_eq!(weekday(2024, 2, 29), 4);
        assert_eq!(weekday(2000, 1, 1), 6);
        assert_eq!((days_in(2024, 2), days_in(2023, 2), days_in(1900, 2), days_in(2000, 2), days_in(2026, 12)), (29, 28, 28, 29, 31));
    }

    #[test]
    fn busy_is_what_is_not_idle() {
        // Kernel time counts idle time too.
        assert_eq!(load([0, 0, 0], [75, 90, 10]), 25);
        assert_eq!(load([5, 5, 5], [5, 5, 5]), 0);
        assert_eq!(load([100, 100, 0], [100, 150, 50]), 100);
    }

    #[test]
    fn blurring_keeps_an_even_colour_and_softens_an_edge() {
        let even = blurred(Wall { px: [10, 20, 30, 255].repeat(80 * 50), w: 80, h: 50 });
        assert!(even.px.chunks_exact(4).all(|c| c == [10, 20, 30, 255]));
        let px = (0..80 * 50).flat_map(|i| if i % 80 < 40 { [0, 0, 0, 255] } else { [200, 200, 200, 255] }).collect();
        let edge = blurred(Wall { px, w: 80, h: 50 });
        let at = |x: usize| edge.px[(25 * 80 + x) * 4];
        assert!(at(5) == 0 && at(75) >= 199 && (60..140).contains(&at(40)), "{} {} {}", at(5), at(40), at(75));
    }

    #[test]
    fn a_wall_knows_how_bright_a_part_is() {
        let px = (0..80 * 50).flat_map(|i| if i % 80 < 40 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let w = Wall { px, w: 80, h: 50 };
        assert!(w.brightness((0.0, 0.0), (20.0, 20.0)) < 0.01);
        assert!(w.brightness((50.0, 0.0), (20.0, 20.0)) > 0.99);
        assert!((w.brightness((30.0, 10.0), (20.0, 5.0)) - 0.5).abs() < 0.02);
        // Beyond an edge it's the edge's.
        assert!(w.brightness((90.0, 60.0), (20.0, 20.0)) > 0.99);
        assert!(w.brightness((-50.0, -50.0), (20.0, 20.0)) < 0.01);
    }

    #[test]
    fn buttons_are_where_they_are_drawn() {
        for (i, b) in BUTTONS.iter().enumerate() {
            assert_eq!(button(b.0, b.1), Some(i));
        }
        assert_eq!(button(80.0, 80.0), None);
    }
}
