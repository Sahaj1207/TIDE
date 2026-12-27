//! The Dock's window: where it sits, what it shows, and what clicking does.
//!
//! The window runs the width of the main display, tall enough for grown
//! icons and names, but only the glass takes clicks (a window region), and
//! the rest only while the pointer is on the Dock. It never takes the
//! keyboard. Windows keeps room for it, as for the taskbar (an app bar), so
//! windows that fill the screen stop above it, as on a Mac; it goes away
//! while something plays full screen.
//!
//! With hiding on, the Dock slides off the bottom of the screen when the
//! pointer leaves it and comes back when the pointer rests on the bottom
//! edge; nothing is kept free for it then.
//!
//! What's open comes from Windows' shell hook (a window opened, closed, was
//! activated, or asks for attention): nothing runs while nothing changes.

use crate::dock::{self, Dock, Kind, TileInfo};
use crate::drag::DragIcon;
use crate::index::{self, Icon, Item};
use crate::kit::Kit;
use crate::menu::{self, Anchor, Pick, Row};
use crate::prefs::{self, Prefs};
use crate::tasks::{self, Pin, Win};
use crate::{info, elog, lens, login, Pump};
use std::cell::RefCell;
use std::rc::Rc;
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::Graphics::Gdi::{CreateDCW, CreateRectRgn, DeleteDC, ScreenToClient, GetDeviceCaps, GetMonitorInfoW, MonitorFromWindow, SetWindowRgn, HMONITOR, HORZSIZE, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture, VK_LBUTTON, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{SHAppBarMessage, SHEmptyRecycleBinW, SHQueryRecycleBinW, SHQueryUserNotificationState, SHQUERYRBINFO, APPBARDATA, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.Dock");
const BADGES: PCWSTR = w!("TIDE.Badges");
const WM_DOCK_LENS: u32 = WM_APP + 30;
const WM_DOCK_FRAME: u32 = WM_APP + 31;
const WM_DOCK_ICON: u32 = WM_APP + 32;
/// From `tide --dock-...`: wparam = what (see `test`), lparam = a number x100.
pub const WM_DOCK_TEST: u32 = WM_APP + 33;
/// Windows' app bar news (wparam: ABN_*).
const WM_DOCK_BAR: u32 = WM_APP + 34;
/// `tide --taskbar hide|show` for a running TIDE: wparam 1 hides.
pub const WM_DOCK_TASKBAR: u32 = WM_APP + 35;
/// `tide --set NAME VALUE`: wparam = its place in `prefs::NAMES`, lparam x100.
pub const WM_DOCK_SET: u32 = WM_APP + 36;
/// What's open was looked at: lparam = Box<tasks::Seen>.
const WM_DOCK_SEEN: u32 = WM_APP + 37;
/// An app has another picture: draw the icons again.
const WM_DOCK_RESTYLE: u32 = WM_APP + 39;
const REFRESH_TIMER: usize = 1;
/// While Windows' taskbar is hidden: check it stays hidden.
const TASKBAR_TIMER: usize = 2;
const TASKBAR_MS: u32 = 2000;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
/// What's open is looked at again this long after the shell's news.
const REFRESH_MS: u32 = 120;
/// Hiding: the pointer rests on the bottom edge this long, then the Dock
/// comes (measured on the Mac: 0.18-0.19 s; `Prefs::wait`).
const EDGE_TIMER: usize = 3;
/// At start the Dock shows for a moment before it hides.
const PEEK_TIMER: usize = 4;
/// Files have rested on the edge.
const FILES_TIMER: usize = 5;
const PEEK_MS: u32 = 1800;
/// How long it stays out after a change in its settings.
const TRY_MS: u32 = 1200;
/// More than this between two frames can be seen (60 Hz: 0.017).
const LATE_S: f32 = 0.026;
/// Pressed and moved this far, an icon comes off the Dock (points).
const DRAG_FROM: f32 = 5.0;

/// The menus' choices.
mod cmd {
    pub const OPEN: u32 = 1;
    pub const NEW_WINDOW: u32 = 2;
    pub const SHOW_ALL: u32 = 3;
    pub const HIDE: u32 = 4;
    pub const QUIT: u32 = 5;
    pub const KEEP: u32 = 6;
    pub const LOGIN: u32 = 7;
    pub const REVEAL: u32 = 8;
    pub const EMPTY: u32 = 9;
    pub const CLOSE: u32 = 10;
    pub const ICON: u32 = 11;
    pub const ICON_BACK: u32 = 12;
    pub const HIDING: u32 = 20;
    pub const MAGNIFY: u32 = 21;
    pub const SETTINGS: u32 = 22;
    pub const QUIT_TIDE: u32 = 23;
    pub const PHONE_OFF: u32 = 24;
    /// 100 on: the app's windows, in the menu's order.
    pub const WINDOW: u32 = 100;
}

const ABM_NEW: u32 = 0;
const ABM_REMOVE: u32 = 1;
const ABM_QUERYPOS: u32 = 2;
const ABM_SETPOS: u32 = 3;
const ABE_BOTTOM: u32 = 3;
const ABN_POSCHANGED: usize = 1;
const ABN_FULLSCREENAPP: usize = 2;

const HSHELL_WINDOWCREATED: usize = 1;
const HSHELL_WINDOWDESTROYED: usize = 2;
const HSHELL_WINDOWACTIVATED: usize = 4;
const HSHELL_RUDEAPPACTIVATED: usize = 0x8004;
const HSHELL_FLASH: usize = 0x8006;
const HSHELL_WINDOWREPLACED: usize = 13;

/// A minimized window's picture, kept by Windows.
struct Thumb {
    id: isize,
    /// Where it was last put.
    at: Option<dock::Mini>,
}

/// An app on the Dock: kept or open, with its open windows.
struct Entry {
    key: String,
    pin: Pin,
    wins: Vec<HWND>,
}

/// An app with windows open, for the app switcher.
#[derive(Clone)]
pub struct OpenApp {
    pub key: String,
    pub name: String,
    pub icon: Option<Icon>,
    /// Front to back.
    pub wins: Vec<HWND>,
    pub in_front: bool,
}

/// The stand-in desktop, for screenshots: where it is and its picture.
pub struct StageView {
    pub area: RECT,
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What the pressed button is doing.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    No,
    /// Pressed on tile i, at (x, y): a click, unless it moves.
    Icon(usize, f32, f32),
    /// Dragging the divider: from this y, at this size.
    Size(f32, f32),
    /// An icon is off the Dock, held this far from its middle.
    Lifted(f32, f32),
}

struct DockApp {
    hwnd: HWND,
    kit: Kit,
    dock: Dock,
    palette: crate::bar::Palette,
    prefs: Prefs,
    drag: Option<DragIcon>,
    hold: Hold,
    /// The lifted icon's key.
    lifted: Option<String>,
    /// Whose menu is open.
    menu_for: Option<String>,
    /// That menu's windows.
    menu_wins: Vec<HWND>,
    /// The pointer is on the bottom edge, the Dock about to come.
    waiting: bool,
    lens: Option<lens::Lens>,
    pump: Pump,
    worker: index::Worker,
    asked: HashSet<(Icon, u32)>,
    looker: tasks::Looker,
    /// What was open at the last look.
    seen: tasks::Seen,
    pins: Option<Vec<Pin>>,
    entries: Vec<Entry>,
    /// Open apps that aren't kept, in the order they opened.
    extra_order: Vec<String>,
    /// The open apps' keys, the one used last first.
    recent: Vec<String>,
    /// The window on the desktop, px.
    window: RECT,
    scale: f32,
    stage: Option<Rc<StageView>>,
    appbar: bool,
    /// The screen's bottom edge is kept free for the Dock.
    kept_free: bool,
    /// The part of the window that takes clicks now.
    area: Option<(i32, i32, i32, i32)>,
    tracking: bool,
    /// Apps opened from the Dock and not yet showing a window.
    launching: Vec<(String, Instant)>,
    /// Apps whose icon has jumped for attention and that haven't been
    /// looked at since.
    called: HashSet<String>,
    /// Minimized windows shown beside the divider, oldest first.
    minis: Vec<HWND>,
    thumbs: HashMap<isize, Thumb>,
    /// The click-through window above the Dock's, for their badges.
    badges: Option<(HWND, DesktopWindowTarget)>,
    /// Mac glass is on: TIDE's windows stay out of what it captures.
    glass_ok: bool,
    /// Files are held over it: the phone's icon comes to take them.
    files: bool,
    /// Put away with Hide: those don't show there, as on a Mac.
    put_away: HashSet<isize>,
    /// Whose menu just closed, for its choice.
    last_menu: Option<String>,
    /// Where the tests' pretend pointer has dragged to.
    dragged: (f32, f32),
    shell_msg: u32,
    /// Explorer's "the taskbar was made again" message.
    taskbar_msg: u32,
    last_frame: Instant,
    frames: u32,
    frame_work: f32,
    /// The longest wait between two frames, ms, and how many were late.
    frame_gap: f32,
    late: u32,
    hidden: bool,
    saver: bool,
    /// Everything in slow motion (`--slow`), to look at it closely.
    slow: bool,
}

thread_local! {
    static DOCK: RefCell<Option<DockApp>> = RefCell::new(None);
}

fn with_dock<R>(f: impl FnOnce(&mut DockApp) -> R) -> Option<R> {
    DOCK.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        slot.as_mut().map(f)
    })
}

/// Screen changes that reach the glass: in its band or just beside it (the
/// blur reads a little past its edge).
fn watch_area(band: RECT) -> RECT {
    RECT { left: band.left - 24, top: band.top - 24, right: band.right + 24, bottom: band.bottom + 24 }
}

fn primary() -> HMONITOR {
    unsafe { MonitorFromWindow(HWND(0), MONITOR_DEFAULTTOPRIMARY) }
}

/// The display's rect, work area and px per Dock point.
///
/// Dock sizes are a Mac's points, and a point should measure on screen
/// what it measures on a MacBook of the same size: macOS lays its screens
/// out at about 5.05 points per mm (a 16" MacBook Pro: 1728 points over
/// 345 mm; a 13" Air: 1470 over 286), while Windows at 125% on a 16"
/// laptop gives only 4.5. Without this the Dock would take 15% more of the
/// screen than on the Mac. Displays that don't say their size keep
/// Windows' own scale.
pub fn monitor_rects(m: HMONITOR) -> (RECT, RECT, f32) {
    unsafe {
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        GetMonitorInfoW(m, &mut info as *mut _ as *mut MONITORINFO);
        let r = info.monitorInfo.rcMonitor;
        let px_per_mm = {
            let dc = CreateDCW(w!("DISPLAY"), PCWSTR(info.szDevice.as_ptr()), PCWSTR::null(), None);
            let mm = if dc.0 != 0 { GetDeviceCaps(dc, HORZSIZE) } else { 0 };
            if dc.0 != 0 {
                let _ = DeleteDC(dc);
            }
            (mm > 100).then(|| (r.right - r.left) as f32 / mm as f32)
        };
        let windows_scale = dx as f32 / 96.0;
        let scale = px_per_mm.map(|p| mac_scale(p, windows_scale)).unwrap_or(windows_scale);
        (r, info.monitorInfo.rcWork, scale)
    }
}

/// macOS's points per mm on its laptops' screens.
const MAC_POINTS_PER_MM: f32 = 5.05;

/// px per Mac point on a display with `px_per_mm`, near Windows' `scale`
/// (kept within reason, for odd sizes a display may report).
fn mac_scale(px_per_mm: f32, scale: f32) -> f32 {
    (px_per_mm / MAC_POINTS_PER_MM).clamp(scale * 0.75, scale * 1.25)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_flashing_app_jumps_once_until_looked_at() {
        let mut called = std::collections::HashSet::new();
        assert_eq!(super::answer(&mut called, "a", false, 1), Some(1));
        // Windows says so again and again.
        assert_eq!(super::answer(&mut called, "a", false, 1), None);
        assert_eq!(super::answer(&mut called, "b", false, 2), Some(u32::MAX));
        called.remove("a");
        assert_eq!(super::answer(&mut called, "a", false, 1), Some(1));
        // Already in front, or not wanted: never, and it doesn't count.
        assert_eq!(super::answer(&mut called, "c", true, 1), None);
        assert_eq!(super::answer(&mut called, "c", false, 0), None);
        assert_eq!(super::answer(&mut called, "c", false, 1), Some(1));
    }

    #[test]
    fn a_point_measures_what_it_does_on_a_mac() {
        // 1920 px over 344 mm at 125%: 1.105 px per point, not 1.25.
        let s = super::mac_scale(1920.0 / 344.0, 1.25);
        assert!((s - 1.105).abs() < 0.01, "{s}");
        // A 64 pt Dock tile then takes the screen's height as on a 16" MacBook Pro.
        let on_mac = 64.0 / 1117.0;
        let here = 64.0 * s / 1200.0;
        assert!((here - on_mac).abs() / on_mac < 0.03, "{here} {on_mac}");
    }
}

/// Energy saver is on: the glass stays still (Windows' own blur, which
/// Windows then draws solid), as FLOAT does.
fn energy_saver() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).as_bool() && s.SystemStatusFlag == 1 }
}

/// The main display's place and px per Mac point.
pub fn main_display() -> (RECT, f32) {
    let (monitor, _, scale) = monitor_rects(primary());
    (monitor, scale)
}

/// The Dock's window, or none.
pub fn window() -> HWND {
    with_dock(|d| d.hwnd).unwrap_or(HWND(0))
}

/// Something full screen is in front (a game, a film).
pub fn full_screen() -> bool {
    with_dock(|d| d.hidden).unwrap_or(false)
}

/// The front app's windows, minimized ones too.
pub fn front_windows() -> Vec<HWND> {
    let front = match tasks::front() {
        tasks::Front::App(w) => w,
        _ => return Vec::new(),
    };
    with_dock(|d| d.entries.iter().find(|e| e.wins.contains(&front)).map(|e| e.wins.clone())).flatten().unwrap_or_default()
}

/// The open apps, the one used last first.
pub fn open_apps() -> Vec<OpenApp> {
    if crate::on_stage() {
        return pretend_apps();
    }
    let front = match tasks::front() {
        tasks::Front::App(w) => Some(w),
        _ => None,
    };
    with_dock(|d| {
        let of = |key: &String| d.entries.iter().find(|e| e.key == *key);
        let app = |e: &Entry| {
            // Front to back as they are now, and only those still there.
            let mut wins: Vec<HWND> = e.wins.iter().copied().filter(|w| unsafe { IsWindow(*w) }.as_bool()).collect();
            if let Some(i) = front.and_then(|f| wins.iter().position(|w| *w == f)) {
                let w = wins.remove(i);
                wins.insert(0, w);
            }
            let in_front = front.is_some_and(|f| wins.contains(&f));
            OpenApp { key: e.key.clone(), name: e.pin.name.clone(), icon: e.pin.icon(), wins, in_front }
        };
        d.recent.iter().filter_map(of).map(app).filter(|a| !a.wins.is_empty()).collect()
    })
    .unwrap_or_default()
}

/// On the stage: apps every PC has, each with one of the test windows.
fn pretend_apps() -> Vec<OpenApp> {
    const APPS: [(&str, &str); 7] = [
        ("File Explorer", "Microsoft.Windows.Explorer"),
        ("Calculator", index::CALCULATOR_APP),
        ("Settings", index::SETTINGS_APP),
        ("Notepad", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
        ("Paint", "Microsoft.Paint_8wekyb3d8bbwe!App"),
        ("Photos", "Microsoft.Windows.Photos_8wekyb3d8bbwe!App"),
        ("Microsoft Store", "Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
    ];
    let n = std::env::var("TIDE_STAGE_APPS").ok().and_then(|n| n.parse().ok()).unwrap_or(APPS.len());
    let tests: Vec<HWND> = tasks::open_windows().into_iter().filter(|w| tasks::class_name(*w) == "TIDE.Test").collect();
    (0..n)
        .map(|i| {
            let (name, app) = APPS[i % APPS.len()];
            OpenApp { key: format!("stage:{i}"), name: name.into(), icon: Some(Icon::App(app.into())), wins: tests.get(i).copied().into_iter().collect(), in_front: i == 0 }
        })
        .collect()
}

/// How much of the screen's bottom it keeps for itself, px.
pub fn room_kept() -> f32 {
    with_dock(|d| if d.prefs.auto_hide || d.hidden { 0.0 } else { (dock::BOTTOM_GAP * 2.0 + d.dock.metrics().height) * d.scale }).unwrap_or(0.0)
}

/// Put windows away without showing them beside the divider.
pub fn hide_windows(wins: &[HWND]) {
    with_dock(|d| d.put_away.extend(wins.iter().filter(|w| !tasks::is_minimized(**w)).map(|w| w.0)));
    tasks::minimize(wins);
}

fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: WM_DOCK_BAR, uEdge: ABE_BOTTOM, ..Default::default() }
}

/// Start the Dock (`stage`: over the stand-in desktop, for screenshots).
pub fn start(kit: &Kit, palette: crate::bar::Palette, stage: Option<Rc<StageView>>) -> windows::core::Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(dock_proc), hInstance: instance.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("TIDE Dock"), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
        if hwnd.0 == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
        let mut dock = Dock::new(hwnd, palette, kit)?;
        let prefs = prefs::get();
        dock.set_motion(crate::ui_settings().1, prefs.speed());
        dock.set_dots(prefs.dots);
        let lens = stage.as_ref().and_then(|st| stage_lens(dock.compositor(), hwnd, st));
        let shell_msg = RegisterWindowMessageW(w!("SHELLHOOK"));
        let taskbar_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let app = DockApp {
            hwnd,
            kit: kit.clone(),
            dock,
            palette,
            prefs,
            drag: DragIcon::new(kit).ok(),
            hold: Hold::No,
            lifted: None,
            menu_for: None,
            menu_wins: Vec::new(),
            waiting: false,
            lens,
            pump: Pump::start(hwnd, WM_DOCK_FRAME),
            worker: index::Worker::icons_only(hwnd, WM_DOCK_ICON),
            asked: HashSet::new(),
            looker: tasks::Looker::start(hwnd, WM_DOCK_SEEN),
            seen: tasks::Seen::look(&[], &HashMap::new()),
            pins: tasks::saved_pins(),
            entries: Vec::new(),
            extra_order: Vec::new(),
            recent: Vec::new(),
            window: RECT::default(),
            scale: 1.0,
            appbar: false,
            stage,
            kept_free: false,
            area: None,
            tracking: false,
            launching: Vec::new(),
            called: HashSet::new(),
            minis: Vec::new(),
            thumbs: HashMap::new(),
            badges: None,
            glass_ok: false,
            files: false,
            put_away: HashSet::new(),
            last_menu: None,
            dragged: (0.0, 0.0),
            shell_msg,
            taskbar_msg,
            last_frame: Instant::now(),
            frames: 0,
            frame_work: 0.0,
            frame_gap: 0.0,
            late: 0,
            hidden: false,
            saver: energy_saver(),
            slow: std::env::args().any(|a| a == "--slow"),
        };
        let real = app.stage.is_none();
        DOCK.with(|cell| *cell.borrow_mut() = Some(app));
        if real {
            // Windows' taskbar goes first, so the Dock appears once, in its
            // place, instead of above the taskbar and then jumping down
            // while the taskbar slides away over it.
            if with_dock(|d| d.prefs.auto_hide).unwrap_or(false) {
                // It takes no room: out of sight will do.
                crate::taskbar::wait_until_away();
            } else {
                crate::taskbar::settle();
                if crate::taskbar::wanted() {
                    crate::taskbar::wait_for_room();
                }
            }
        }
        with_dock(|d| {
            d.look(false);
            d.place();
            d.show_open();
        });
        // The shell hook doesn't say when a window's minimized.
        SetWinEventHook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, None, Some(on_minimize), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        if !RegisterShellHookWindow(hwnd).as_bool() {
            elog!("dock: no shell hook; open apps show when the pointer comes by");
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        crate::drops::accept(hwnd, dragged);
        with_dock(|d| {
            let _ = d.dock.appear();
            d.render_glass();
            if d.prefs.auto_hide {
                SetTimer(hwnd, PEEK_TIMER, PEEK_MS, None);
            }
        });
        if real && crate::taskbar::wanted() {
            SetTimer(hwnd, TASKBAR_TIMER, TASKBAR_MS, None);
        }
        Ok(())
    }
}

/// The apps in Start arrived (or changed).
pub fn index_ready(items: &[Item]) {
    with_dock(|d| {
        if d.pins.is_none() {
            let pins = tasks::first_pins(items);
            info!("dock: {} apps to start with", pins.len());
            for p in &pins {
                info!("dock: kept {} / {:?}", p.key(), p.program());
            }
            tasks::save_pins(&pins);
            d.pins = Some(pins);
            d.show_open();
        }
        // Another look, to name open apps as Start does.
        d.looker.items(items);
    });
}

/// The Dock's Mac glass over the stand-in desktop.
fn stage_lens(c: &windows::UI::Composition::Compositor, hwnd: HWND, st: &StageView) -> Option<lens::Lens> {
    let mut l = lens::Lens::new(c, hwnd, WM_DOCK_LENS).ok()?;
    l.show_still(&st.pixels, st.width, st.height, (st.area.left, st.area.top)).ok()?;
    Some(l)
}

/// Mac glass may be used (or no longer): make the Dock's.
pub fn set_liquid(on: bool) {
    with_dock(|d| {
        if d.lens.is_some() == on {
            return;
        }
        if let (Some(st), true) = (d.stage.clone(), on) {
            // Never left out of captures there: pictures are what it's for.
            d.lens = stage_lens(d.dock.compositor(), d.hwnd, &st);
            d.render_glass();
            return;
        }
        if !on {
            d.lens = None;
            d.glass_ok = false;
            let _ = d.dock.set_glass(None);
            let others = [d.badges.as_ref().map(|b| b.0), d.drag.as_ref().map(|g| g.hwnd())];
            lens::exclude_from_capture(&[d.hwnd], false);
            lens::exclude_from_capture(&others.into_iter().flatten().collect::<Vec<_>>(), false);
            return;
        }
        if !lens::exclude_from_capture(&[d.hwnd], true) {
            return;
        }
        d.glass_ok = true;
        if let Some((b, _)) = &d.badges {
            lens::exclude_from_capture(&[*b], true);
        }
        if let Some(g) = &d.drag {
            lens::exclude_from_capture(&[g.hwnd()], true);
        }
        match lens::Lens::new(d.dock.compositor(), d.hwnd, WM_DOCK_LENS) {
            Ok(l) => {
                d.lens = Some(l);
                d.start_capture();
            }
            Err(e) => elog!("dock: mac glass unavailable: {}", e.message()),
        }
    });
}

pub fn set_palette(palette: crate::bar::Palette) {
    with_dock(|d| {
        d.palette = palette;
        let _ = d.dock.set_palette(palette);
        d.render_glass();
        d.start_motion();
    });
}

/// TIDE is quitting: give the room back.
pub fn quit() {
    if let Some((h, true)) = with_dock(|d| (d.hwnd, d.stage.is_none())) {
        // Gone at once; Explorer can take its time over the taskbar.
        unsafe { ShowWindow(h, SW_HIDE) };
        crate::taskbar::settle();
        if crate::taskbar::wanted() {
            crate::taskbar::restore();
        }
    }
    let hwnd = with_dock(|d| {
        if d.appbar {
            let mut abd = appbar_data(d.hwnd);
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut abd) };
            d.appbar = false;
        }
        d.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = DeregisterShellHookWindow(h);
            DestroyWindow(h);
        }
    }
}

impl DockApp {
    /// Find the Dock's place on the main display and size the window.
    fn place(&mut self) {
        let (monitor, work, scale) = monitor_rects(primary());
        self.scale = scale;
        let s = scale;
        let height = (dock::WINDOW_H * s).round() as i32;
        let (left, right, bottom) = match self.stage.clone() {
            // The stage stands in for this display: the same points.
            Some(st) => (st.area.left, st.area.right, st.area.bottom.min(work.bottom)),
            None => (monitor.left, monitor.right, self.keep_free(monitor)),
        };
        self.window = RECT { left, top: bottom - height, right, bottom };
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, left, bottom - height, right - left, height, SWP_NOACTIVATE);
            if let Some((b, _)) = &self.badges {
                let _ = SetWindowPos(*b, HWND_TOPMOST, left, bottom - height, right - left, height, SWP_NOACTIVATE);
            }
        }
        let _ = self.dock.layout((right - left) as f32, height as f32, s);
        self.area = None;
        self.settle_region();
        let (top, bottom) = self.dock.lens_band();
        let band = self.band();
        if let Some(l) = self.lens.as_mut() {
            l.set_cover(right - left, (bottom - top) as i32);
            l.watch(Some(watch_area(band)));
        }
        self.use_lens_brush();
        self.render_glass();
    }

    /// Keep the bottom of the screen free for the Dock, as on a Mac, so
    /// windows reach down to the glass's top; or, when it hides, give it
    /// back. Returns the bottom edge to stand on.
    fn keep_free(&mut self, monitor: RECT) -> i32 {
        let hides = self.prefs.auto_hide;
        let mut abd = appbar_data(self.hwnd);
        unsafe {
            if self.appbar && self.kept_free && hides {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
                self.appbar = false;
            }
            // Registered either way: that's how Windows tells of full screen.
            if !self.appbar {
                self.appbar = SHAppBarMessage(ABM_NEW, &mut abd) != 0;
            }
            self.kept_free = !hides;
            if hides {
                return monitor.bottom;
            }
            let strip = ((dock::BOTTOM_GAP + self.dock.settled_metrics().height + 2.0) * self.scale).round() as i32;
            abd.rc = RECT { top: monitor.bottom - strip, ..monitor };
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.top = abd.rc.bottom - strip;
            SHAppBarMessage(ABM_SETPOS, &mut abd);
            abd.rc.bottom
        }
    }

    /// Take the size and magnification from the settings.
    fn look(&mut self, dragging: bool) {
        let peak = if self.prefs.magnify { self.prefs.peak } else { 1.0 };
        self.dock.set_look(self.prefs.size, peak, dragging);
    }

    /// Settings changed. `dragging`: more to come, so don't move windows
    /// about yet.
    fn set_prefs(&mut self, p: Prefs, dragging: bool) {
        let was = self.prefs;
        self.prefs = p;
        let mine = |p: &Prefs| (p.size, p.magnify, p.peak, p.auto_hide, p.into_icon, p.dots, p.motion, p.tint);
        if !dragging && was != p && mine(&was) == mine(&p) {
            return;
        }
        if was.tint != p.tint {
            self.render_glass();
        }
        self.look(dragging);
        if dragging {
            self.start_motion();
            return;
        }
        if (was.motion, was.dots) != (p.motion, p.dots) {
            self.dock.set_motion(crate::ui_settings().1, p.speed());
            self.dock.set_dots(p.dots);
        }
        if was.into_icon != p.into_icon {
            self.show_open();
        }
        self.place();
        self.ask_icons();
        if was.auto_hide != p.auto_hide {
            if p.auto_hide {
                self.leave_unless_over();
            } else {
                self.dock.show(None);
            }
        }
        self.start_motion();
    }

    /// A setting of the Dock's own is changing: out it comes, to be seen,
    /// for a moment. `grown`: as under the pointer.
    fn try_out(&mut self, grown: bool) {
        let middle = grown.then_some((self.window.right - self.window.left) as f32 / 2.0);
        self.reveal(middle);
        unsafe { SetTimer(self.hwnd, PEEK_TIMER, TRY_MS, None) };
    }

    /// The window's part that takes clicks: everything the Dock may draw on
    /// while it's in use, else the glass; the screen's edge while it's away.
    fn settle_region(&mut self) {
        let area = if self.dock.calling() || (self.busy() || self.dock.inside() || self.dock.moving() && self.area.is_some()) && !self.dock.gone() {
            self.dock.reach_area()
        } else if self.dock.gone() {
            self.dock.edge_area()
        } else {
            self.dock.rest_area()
        };
        self.set_area(area);
    }

    fn set_area(&mut self, area: (i32, i32, i32, i32)) {
        if self.area == Some(area) {
            return;
        }
        self.area = Some(area);
        unsafe {
            SetWindowRgn(self.hwnd, CreateRectRgn(area.0, area.1, area.2, area.3), true);
        }
    }

    /// Room to draw everything: grown icons, bounces, names.
    fn widen(&mut self) {
        let area = self.dock.reach_area();
        self.set_area(area);
    }

    /// In the middle of something that keeps the Dock out.
    fn busy(&self) -> bool {
        self.hold != Hold::No || self.menu_for.is_some()
    }

    /// The pointer, px in the window.
    fn cursor(&self) -> (f32, f32) {
        let mut p = crate::cursor();
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        (p.x as f32, p.y as f32)
    }

    /// The Dock comes, under the pointer at `x` px.
    fn reveal(&mut self, x: Option<f32>) {
        self.waiting = false;
        if self.hidden {
            return;
        }
        self.fresh_glass();
        self.dock.show(x);
        self.widen();
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        self.start_motion();
    }

    /// Capture the screen again if that stopped while the Dock was away.
    fn fresh_glass(&mut self) {
        if self.lens.as_ref().is_some_and(|l| !l.capturing()) {
            self.start_capture();
        }
    }

    /// Files are held at (x, y), desktop px. Above the Dock, where only its
    /// icons grow, they aren't its business: it steps aside for what's there.
    fn files_at(&mut self, x: i32, y: i32) -> bool {
        let mut p = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        let on = if self.dock.is_out() { self.dock.over(p.x as f32, p.y as f32) } else { p.y >= self.dock.edge_area().1 };
        if on != self.files {
            if on {
                self.files_in();
            } else {
                self.files_out();
            }
        }
        on
    }

    /// Files are held over the Dock, or over the edge it comes from.
    fn files_in(&mut self) {
        self.files = true;
        self.show_open();
        if self.dock.is_out() {
            self.point_at_phone();
        } else {
            self.waiting = false;
            self.fresh_glass();
            unsafe { SetTimer(self.hwnd, FILES_TIMER, self.prefs.wait.max(1.0) as u32, None) };
        }
    }

    /// Wherever they're let go, it's the phone they go to: its icon grows
    /// and says so.
    fn point_at_phone(&mut self) {
        let at = (0..200).find(|&i| self.dock.key(i) == Some(PHONE)).map(|i| self.dock.tile_px(i as f32));
        if !self.dock.is_out() {
            self.reveal(at);
        }
        self.widen();
        self.dock.pointer(at);
        self.start_motion();
    }

    /// They went away, or were let go.
    fn files_out(&mut self) {
        self.files = false;
        unsafe {
            let _ = KillTimer(self.hwnd, FILES_TIMER);
        }
        self.leave();
        self.show_open();
    }

    /// The pointer left the Dock: it goes, or its icons shrink back.
    fn leave(&mut self) {
        if self.busy() {
            return;
        }
        if self.prefs.auto_hide && self.dock.is_out() {
            self.dock.hide();
        } else if self.dock.inside() {
            self.dock.pointer(None);
        }
        self.start_motion();
    }

    fn leave_unless_over(&mut self) {
        let (x, y) = self.cursor();
        if self.stage.is_some() || !self.dock.over(x, y) {
            self.leave();
        }
    }

    /// The strip of screen (desktop px) the glass is drawn from.
    fn band(&self) -> RECT {
        let (top, bottom) = self.dock.lens_band();
        RECT { left: self.window.left, top: self.window.top + top as i32, right: self.window.right, bottom: self.window.top + bottom as i32 }
    }

    fn start_capture(&mut self) {
        if self.stage.is_some() || self.hidden {
            return;
        }
        let saver = self.saver;
        let band = self.band();
        let Some(l) = self.lens.as_mut() else { return };
        l.watch(Some(watch_area(band)));
        if saver {
            l.stop();
            let _ = self.dock.set_glass(None);
            return;
        }
        if !l.start(primary()) {
            self.lens = None;
            let _ = self.dock.set_glass(None);
            return;
        }
        if l.take_frame() {
            self.render_glass();
        }
    }

    /// Away from the screen: nothing to capture for.
    fn rest_glass(&mut self) {
        if self.stage.is_none() && self.dock.gone() && !self.waiting {
            if let Some(l) = self.lens.as_mut() {
                l.stop();
            }
        }
    }

    fn use_lens_brush(&mut self) {
        let Some(l) = self.lens.as_ref() else { return };
        if !l.ready() {
            return;
        }
        let (top, _) = self.dock.lens_band();
        if let Ok(b) = l.brush_at(self.dock.compositor(), 0.0, top) {
            let _ = self.dock.set_glass(Some(b));
        }
    }

    fn render_glass(&mut self) {
        if self.dock.gone() {
            return;
        }
        let (gx, gy, gw, gh) = self.dock.glass_rect();
        let (band_top, _) = self.dock.lens_band();
        let r = self.dock.radius();
        let light = if self.palette.dark { 0.0 } else { 1.0 };
        let window = self.band();
        let scale = self.scale;
        // The whole band can be drawn on; a little more for rounding.
        let own = RECT { left: self.window.left - 2, top: window.top - 2, right: self.window.right + 2, bottom: window.bottom + 2 };
        let Some(l) = self.lens.as_mut() else { return };
        l.own(Some(own));
        l.watch(Some(watch_area(window)));
        let shape = lens::LensShape { cx: gx + gw / 2.0, cy: gy - band_top + gh / 2.0, half_width: gw / 2.0, half_height: gh / 2.0, top_radius: r, bottom_radius: r, power: 2.0 };
        l.render(window, &[shape], 0.0, scale, lens::Tone { light, tint: self.prefs.tint });
        if l.ready() && !self.dock.using_lens {
            self.use_lens_brush();
        }
    }

    /// Look at what's open again; it's shown when that's done.
    fn refresh(&mut self) {
        self.looker.look();
    }

    /// Show the kept apps and what was open at the last look.
    fn show_open(&mut self) {
        if self.lifted.is_some() {
            // Once the icon's put down.
            return;
        }
        let t = Instant::now();
        let Some(pins) = self.pins.clone() else { return };
        let wins = self.seen.wins.clone();
        let programs: Vec<Option<String>> = pins.iter().map(|p| p.program()).collect();
        let mut entries: Vec<Entry> = pins.into_iter().map(|p| Entry { key: p.key(), pin: p, wins: Vec::new() }).collect();
        let mut extras: Vec<(String, Pin, Vec<HWND>)> = Vec::new();
        for w in &wins {
            if let Some((e, _)) = entries.iter_mut().zip(&programs).find(|(e, p)| w.belongs_to(&e.pin, p.as_deref())) {
                e.wins.push(w.hwnd);
                continue;
            }
            let group = w.group();
            match extras.iter_mut().find(|(g, _, _)| *g == group) {
                Some((_, _, hw)) => hw.push(w.hwnd),
                None => extras.push((group, self.seen.describe(w), vec![w.hwnd])),
            }
        }
        // Open apps that aren't kept: in the order they opened.
        for (g, pin, _) in &extras {
            if !self.extra_order.contains(g) {
                self.extra_order.push(g.clone());
                info!("dock: open, not kept: {g} ({:?})", pin.program);
            }
        }
        self.extra_order.retain(|g| extras.iter().any(|(x, _, _)| x == g));
        extras.sort_by_key(|(g, _, _)| self.extra_order.iter().position(|x| x == g));
        for (g, pin, hw) in extras {
            entries.push(Entry { key: format!("open:{g}"), pin, wins: hw });
        }
        // Started from the Dock and now showing a window: stop bouncing.
        let now = Instant::now();
        let mut landed = Vec::new();
        self.launching.retain(|(k, at)| {
            let up = entries.iter().any(|e| e.key == *k && !e.wins.is_empty());
            if up || now.duration_since(*at).as_secs_f32() > dock::BOUNCE_LIMIT_S {
                landed.push(k.clone());
                false
            } else {
                true
            }
        });
        for k in landed {
            self.dock.landed(&k);
        }
        let mut tiles: Vec<TileInfo> = entries.iter().map(|e| TileInfo { key: e.key.clone(), kind: Kind::App, name: e.pin.name.clone(), icon: e.pin.icon(), running: !e.wins.is_empty() }).collect();
        tiles.push(TileInfo { key: "divider:trash".into(), kind: Kind::Divider, name: String::new(), icon: None, running: false });
        self.find_minis(&wins);
        for &w in &self.minis {
            let app = entries.iter().find(|e| e.wins.contains(&w));
            let name = if self.stage.is_some() { "Window".into() } else { tasks::title(w) };
            tiles.push(TileInfo { key: mini_key(w), kind: Kind::Window, name, icon: app.and_then(|e| e.pin.icon()), running: false });
        }
        if self.files || crate::phonedrop::is_on() {
            tiles.push(TileInfo { key: PHONE.into(), kind: Kind::App, name: "Phone Drop".into(), icon: Some(Icon::Sign(crate::signs::Sign::Phone)), running: crate::phonedrop::is_on() });
        }
        tiles.push(TileInfo { key: "trash".into(), kind: Kind::App, name: "Recycle Bin".into(), icon: Some(Icon::Item(tasks::RECYCLE_BIN.into())), running: false });
        // Apps that opened behind the others were used before them all.
        self.recent.retain(|k| entries.iter().any(|e| e.key == *k && !e.wins.is_empty()));
        for w in &wins {
            if let Some(e) = entries.iter().find(|e| e.wins.contains(&w.hwnd)) {
                if !self.recent.contains(&e.key) {
                    self.recent.push(e.key.clone());
                }
            }
        }
        self.called.retain(|k| entries.iter().any(|e| e.key == *k && !e.wins.is_empty()));
        self.entries = entries;
        if let tasks::Front::App(w) = tasks::front() {
            self.used(w);
        }
        let _ = self.dock.set_tiles(tiles);
        self.shape_minis();
        self.tell_front();
        self.ask_icons();
        // The glass's room changed: clicks follow it once things settle.
        self.settle_region();
        self.start_motion();
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        if ms > 8.0 {
            info!("dock: showed {} windows in {ms:.1} ms", wins.len());
        }
    }

    /// Which windows are minimized, in the order that happened.
    fn find_minis(&mut self, wins: &[Win]) {
        let down: Vec<HWND> = wins.iter().map(|w| w.hwnd).filter(|w| tasks::is_minimized(*w)).collect();
        self.put_away.retain(|w| down.iter().any(|d| d.0 == *w));
        let shown = |w: &HWND| {
            // The stage's screenshots get shared: never a real window there.
            let safe = self.stage.is_none() || tasks::class_name(*w) == "TIDE.Test";
            safe && !self.prefs.into_icon && !self.put_away.contains(&w.0)
        };
        let now: Vec<HWND> = down.into_iter().filter(shown).collect();
        self.minis.retain(|w| now.contains(w));
        for w in now {
            if !self.minis.contains(&w) {
                self.minis.push(w);
            }
        }
        if !self.minis.is_empty() && self.badges.is_none() {
            if let Err(e) = self.make_badges() {
                elog!("no badges for minimized windows: {}", e.message());
            }
        }
        // Windows keeps the pictures; it draws them on the Dock's window.
        let minis = &self.minis;
        self.thumbs.retain(|w, t| {
            let keep = minis.iter().any(|m| m.0 == *w);
            if !keep {
                unsafe {
                    let _ = DwmUnregisterThumbnail(t.id);
                }
            }
            keep
        });
        for w in &self.minis {
            if !self.thumbs.contains_key(&w.0) {
                if let Ok(id) = unsafe { DwmRegisterThumbnail(self.hwnd, *w) } {
                    self.thumbs.insert(w.0, Thumb { id, at: None });
                }
            }
        }
    }

    fn make_badges(&mut self) -> windows::core::Result<()> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(badges_proc), hInstance: instance.into(), lpszClassName: BADGES, ..Default::default() });
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
            let r = self.window;
            // Owned by the Dock's window: always just above it.
            let hwnd = CreateWindowExW(ex, BADGES, w!("TIDE Badges"), WS_POPUP, r.left, r.top, r.right - r.left, r.bottom - r.top, self.hwnd, None, instance, None);
            if hwnd.0 == 0 {
                return Err(windows::core::Error::from_win32());
            }
            if self.glass_ok {
                lens::exclude_from_capture(&[hwnd], true);
            }
            let target = self.kit.target(hwnd)?;
            let root = self.kit.compositor.CreateContainerVisual()?;
            target.SetRoot(&root)?;
            self.dock.set_badges(root);
            self.badges = Some((hwnd, target));
            if !self.hidden {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            Ok(())
        }
    }

    /// Tell the Dock each picture's shape. A window that was minimized
    /// before it ever drew has none: its app's icon stands for it.
    fn shape_minis(&mut self) {
        for w in &self.minis {
            let size = self.thumbs.get(&w.0).and_then(|t| unsafe { DwmQueryThumbnailSourceSize(t.id) }.ok());
            let aspect = size.filter(|s| s.cx > 60 && s.cy > 60).map(|s| (s.cx as f32 / s.cy as f32).clamp(0.4, 3.0));
            self.dock.set_aspect(&mini_key(*w), aspect);
        }
    }

    /// Move the pictures to where their tiles are now.
    fn place_minis(&mut self) {
        for m in self.dock.minis() {
            let Some(t) = m.key.strip_prefix("win:").and_then(|w| w.parse().ok()).and_then(|w: isize| self.thumbs.get_mut(&w)) else { continue };
            if t.at.as_ref() == Some(m) {
                continue;
            }
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: RECT { left: m.left, top: m.top, right: m.right, bottom: m.bottom },
                opacity: (m.opacity.clamp(0.0, 1.0) * 255.0) as u8,
                fVisible: BOOL::from(m.opacity > 0.0),
                ..Default::default()
            };
            let _ = unsafe { DwmUpdateThumbnailProperties(t.id, &props) };
            t.at = Some(m.clone());
        }
    }

    /// Tell the Menu Bar which app is in front. TIDE's own windows don't
    /// count; the bare desktop is File Explorer's, as a Mac's is Finder's.
    fn tell_front(&self) {
        if self.stage.is_some() {
            return;
        }
        let front = tasks::front();
        let open = |pin: &Pin| if pin.app.as_deref() == Some(tasks::EXPLORER_APP) { Some("explorer.exe".into()) } else { pin.open_target() };
        let is_explorer = |pin: &Pin| pin.app.as_deref() == Some(tasks::EXPLORER_APP);
        match front {
            tasks::Front::App(w) => {
                crate::widgets::front_changed(false);
                if let Some(e) = self.entries.iter().find(|e| e.wins.contains(&w)) {
                    crate::menubar::set_front(crate::menubar::Front { name: e.pin.name.clone(), hwnd: w, wins: e.wins.clone(), open: open(&e.pin), explorer: is_explorer(&e.pin) });
                }
            }
            tasks::Front::Desktop => {
                crate::widgets::front_changed(true);
                let e = self.entries.iter().find(|e| is_explorer(&e.pin));
                crate::menubar::set_front(crate::menubar::Front { wins: e.map(|e| e.wins.clone()).unwrap_or_default(), ..Default::default() });
            }
            tasks::Front::Other => {}
        }
    }

    fn ask_icons(&mut self) {
        for (icon, size) in self.dock.icons_needed() {
            let own = match icon {
                Icon::Own => Some(crate::style::settings_icon(&self.kit, size)),
                Icon::Sign(sign) => Some(crate::style::sign_icon(&self.kit, sign, size)),
                _ => None,
            };
            if let Some(own) = own {
                if let Ok(bgra) = own {
                    self.dock.add_icon(index::Pixels { icon, size, bgra });
                }
            } else if self.asked.insert((icon.clone(), size)) {
                self.worker.icon(icon, size);
            }
        }
    }

    fn start_motion(&mut self) {
        if self.dock.moving() && !self.pump.running() {
            self.last_frame = Instant::now();
            self.frames = 0;
            self.frame_work = 0.0;
            self.frame_gap = 0.0;
            self.late = 0;
            self.pump.run(true);
        }
    }

    fn frame(&mut self) {
        // By the display's beat, not by when this thread got to it, so
        // things move evenly even when the PC is busy.
        let now = self.pump.beat();
        let gap = now.saturating_duration_since(self.last_frame).as_secs_f32();
        let mut dt = gap.clamp(0.001, 0.05);
        if self.frames > 0 {
            self.frame_gap = self.frame_gap.max(gap * 1000.0);
            if gap > LATE_S {
                self.late += 1;
            }
        }
        if self.slow {
            dt /= 8.0;
        }
        self.last_frame = now;
        let work = Instant::now();
        let moving = self.dock.step(dt).unwrap_or(false);
        self.place_minis();
        self.render_glass();
        self.frame_work = self.frame_work.max(work.elapsed().as_secs_f32() * 1000.0);
        self.frames += 1;
        if !moving {
            self.pump.run(false);
            self.settle_region();
            self.ask_icons();
            self.rest_glass();
            if self.frames > 2 {
                info!("dock motion: {} frames, {} late, longest gap {:.0} ms, longest frame's work {:.1} ms", self.frames, self.late, self.frame_gap, self.frame_work);
            }
        }
    }

    fn pointer_moved(&mut self, x: f32, y: f32) {
        match self.hold {
            Hold::Icon(i, px, py) => {
                let far = (x - px).hypot(y - py) > DRAG_FROM * self.scale;
                if far && self.lift(i, px, py) {
                    self.drag_to(x, y);
                }
                return;
            }
            Hold::Size(from, size) => {
                // The glass's top follows the pointer.
                let m = dock::Metrics::new(1.0, 1.0);
                let grown = size + (from - y) / self.scale / m.height;
                let p = Prefs { size: grown.clamp(prefs::SIZE.0, prefs::SIZE.1).round(), ..self.prefs };
                if p != self.prefs {
                    prefs::put(p, false);
                    self.set_prefs(p, true);
                }
                return;
            }
            Hold::Lifted(..) => return self.drag_to(x, y),
            Hold::No => {}
        }
        if self.menu_for.is_some() {
            if menu::is_open() {
                return;
            }
            // It closed without word: don't stay out for it.
            self.menu_for = None;
            self.dock.set_quiet(false);
        }
        if self.dock.gone() || !self.dock.is_out() && !self.dock.over(x, y) {
            // On the bottom edge: the Dock comes if it stays there.
            if !self.waiting {
                self.waiting = true;
                // The glass is ready by the time the Dock comes.
                self.fresh_glass();
                if self.prefs.wait < 10.0 {
                    return self.edge();
                }
                unsafe { SetTimer(self.hwnd, EDGE_TIMER, self.prefs.wait as u32, None) };
            }
            return;
        }
        if self.dock.over(x, y) || (self.dock.inside() && self.dock.tile_at(x, y).is_some()) {
            if !self.dock.is_out() {
                // Back on it while it was going.
                self.reveal(Some(x));
            }
            self.widen();
            self.dock.pointer(Some(x));
            self.start_motion();
        } else {
            self.leave();
        }
    }

    fn pointer_left(&mut self) {
        self.tracking = false;
        if self.waiting {
            self.waiting = false;
            unsafe {
                let _ = KillTimer(self.hwnd, EDGE_TIMER);
            }
            self.rest_glass();
        }
        if self.hold == Hold::No {
            self.leave();
        }
    }

    /// The pointer has rested on the bottom edge.
    fn edge(&mut self) {
        let waited = std::mem::take(&mut self.waiting);
        // Not while something is being dragged down there.
        let dragging = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
        let (x, y) = self.cursor();
        let (l, t, r, _) = self.dock.edge_area();
        if waited && !dragging && x >= l as f32 && x < r as f32 && y >= t as f32 {
            self.reveal(Some(x));
        }
    }

    fn press(&mut self, x: f32, y: f32) {
        if self.dock.gone() {
            return;
        }
        if self.dock.divider_at(x, y) {
            self.hold = Hold::Size(y, self.prefs.size);
        } else if let Some(i) = self.dock.tile_at(x, y) {
            self.hold = Hold::Icon(i, x, y);
            let key = self.dock.key(i).map(String::from);
            self.dock.press(key);
        }
        self.start_motion();
    }

    fn release(&mut self, x: f32, y: f32) {
        let held = std::mem::replace(&mut self.hold, Hold::No);
        self.dock.press(None);
        match held {
            Hold::Icon(i, ..) => {
                if self.dock.tile_at(x, y) == Some(i) {
                    self.activate(i);
                }
            }
            Hold::Size(..) => {
                self.keep_prefs(self.prefs);
            }
            Hold::Lifted(gx, gy) => self.put_down(x - gx, y - gy),
            Hold::No => {}
        }
        self.start_motion();
        if held != Hold::No {
            self.leave_unless_over();
        }
    }

    /// Settings changed on the Dock itself: use them, save them, and tell
    /// the Settings window.
    fn keep_prefs(&mut self, p: Prefs) {
        prefs::put(p, true);
        self.set_prefs(p, false);
        crate::settings::look_again();
    }

    /// Take tile `i`'s icon off the Dock with the pointer. The Recycle Bin
    /// and minimized windows stay.
    fn lift(&mut self, i: usize, x: f32, y: f32) -> bool {
        let Some(key) = self.dock.key(i).map(String::from) else { return false };
        if !self.entries.iter().any(|e| e.key == key) {
            return false;
        }
        let (Some((cx, cy, size)), Some(picture)) = (self.dock.drawn_at(&key), self.dock.picture(&key)) else { return false };
        let (left, top, scale, palette) = (self.window.left, self.window.top, self.scale, self.palette);
        let Some(g) = self.drag.as_mut() else { return false };
        if g.show(&picture, size, &palette, scale, left + cx as i32, top + cy as i32).is_err() {
            return false;
        }
        self.dock.lift(&key);
        self.lifted = Some(key);
        self.hold = Hold::Lifted(x - cx, y - cy);
        true
    }

    fn is_kept(&self, key: &str) -> bool {
        self.pins.iter().flatten().any(|p| p.key() == key)
    }

    fn drag_to(&mut self, x: f32, y: f32) {
        let Hold::Lifted(gx, gy) = self.hold else { return };
        let (cx, cy) = (x - gx, y - gy);
        // Off the Dock once its middle is most of an icon above the glass.
        let m = self.dock.metrics();
        let top = self.window.bottom as f32 - self.window.top as f32 - (dock::BOTTOM_GAP + m.height) * self.scale;
        let away = cy < top - m.icon * 0.6 * self.scale;
        self.dock.lift_over((!away).then_some(cx));
        let kept = self.lifted.as_deref().is_some_and(|k| self.is_kept(k));
        if let Some(g) = &self.drag {
            g.move_to(self.window.left + cx as i32, self.window.top + cy as i32);
            g.away(away && kept);
        }
        self.start_motion();
    }

    /// Let go of the lifted icon, its middle at `x`, `y`.
    fn put_down(&mut self, x: f32, y: f32) {
        let Some(key) = self.lifted.take() else { return };
        let away = self.dock.lift_away();
        let order = self.dock.put_down(x, y);
        if let Some(g) = &self.drag {
            if away && self.is_kept(&key) {
                let _ = g.vanish();
            } else {
                g.hide();
            }
        }
        if away {
            self.let_go(&key);
        } else {
            self.keep(&key, Some(&order));
        }
    }

    /// Keep `key`'s app in the Dock, in `order` (tiles' keys) if given, else
    /// after the others.
    fn keep(&mut self, key: &str, order: Option<&[String]>) {
        let Some(mut pins) = self.pins.clone() else { return };
        let mut renamed = None;
        if !self.is_kept(key) {
            let Some(e) = self.entries.iter().find(|e| e.key == key) else { return };
            renamed = Some(e.pin.key());
            pins.push(e.pin.clone());
        }
        if let Some(order) = order {
            let place = |p: &Pin| {
                let k = p.key();
                order.iter().position(|o| *o == k || (o == key && renamed.as_deref() == Some(k.as_str()))).unwrap_or(usize::MAX)
            };
            pins.sort_by_key(place);
        }
        if let Some(new) = renamed {
            self.dock.rename(key, &new);
        }
        self.save_pins(pins);
    }

    /// Stop keeping `key`'s app; it stays while it's open.
    fn let_go(&mut self, key: &str) {
        let Some(mut pins) = self.pins.clone() else { return };
        pins.retain(|p| p.key() != key);
        if let Some(first) = self.entries.iter().find(|e| e.key == key).and_then(|e| e.wins.first().copied()) {
            if let Some(group) = self.seen.wins.iter().find(|w| w.hwnd == first).map(|w| w.group()) {
                self.dock.rename(key, &format!("open:{group}"));
                self.extra_order.insert(0, group);
            }
        }
        self.save_pins(pins);
    }

    fn save_pins(&mut self, pins: Vec<Pin>) {
        if self.stage.is_none() && self.pins.as_ref() != Some(&pins) {
            tasks::save_pins(&pins);
        }
        self.pins = Some(pins);
        self.show_open();
    }

    /// The menu for a right click at `x`, `y`: an app's, the Recycle Bin's,
    /// or the Dock's own.
    fn menu_at(&mut self, x: f32, y: f32) -> Option<(Vec<Row>, Anchor, f32)> {
        if self.dock.gone() || !self.dock.over(x, y) {
            return None;
        }
        let tile = self.dock.tile_at(x, y);
        let (ax, ay) = tile.and_then(|i| self.dock.anchor(i)).unwrap_or((x, self.window.bottom as f32 - self.window.top as f32 - (dock::BOTTOM_GAP + self.dock.metrics().height) * self.scale));
        let key = tile.and_then(|i| self.dock.key(i).map(String::from));
        self.menu_wins.clear();
        let rows = match key.as_deref() {
            None => self.dock_rows(),
            Some("trash") => vec![Row::item("Open", cmd::OPEN), Row::Line, if bin_is_empty() { Row::off("Empty Recycle Bin…") } else { Row::item("Empty Recycle Bin…", cmd::EMPTY) }],
            Some(PHONE) => vec![Row::item("Open", cmd::OPEN), Row::Line, Row::item("Turn Off Phone Drop", cmd::PHONE_OFF)],
            Some(k) if k.starts_with("win:") => vec![Row::item("Open", cmd::OPEN), Row::Line, Row::item("Close", cmd::CLOSE)],
            Some(k) => self.app_rows(k)?,
        };
        self.menu_for = Some(key.unwrap_or_else(|| "dock".into()));
        self.hold = Hold::No;
        self.dock.set_quiet(true);
        self.start_motion();
        let m = self.dock.metrics();
        // Clear of the grown icon.
        let above = ((m.peak - 1.0) * m.icon - m.top).max(0.0) + 8.0;
        Some((rows, Anchor::Above(self.window.left + ax as i32, self.window.top + (ay - above * self.scale) as i32), self.scale))
    }

    fn dock_rows(&self) -> Vec<Row> {
        let turn = |on: bool| if on { "Off" } else { "On" };
        vec![
            Row::item(format!("Turn Hiding {}", turn(self.prefs.auto_hide)), cmd::HIDING),
            Row::item(format!("Turn Magnification {}", turn(self.prefs.magnify)), cmd::MAGNIFY),
            Row::Line,
            Row::item("Dock Settings…", cmd::SETTINGS),
            Row::Line,
            Row::item("Quit TIDE", cmd::QUIT_TIDE),
        ]
    }

    fn app_rows(&mut self, key: &str) -> Option<Vec<Row>> {
        let kept = self.is_kept(key);
        let e = self.entries.iter().find(|e| e.key == key)?;
        let mut options = vec![if e.wins.is_empty() { Row::item("Remove from Dock", cmd::KEEP) } else { Row::check("Keep in Dock", cmd::KEEP, kept) }];
        if e.pin.open_target().is_some() {
            options.push(Row::check("Open at Login", cmd::LOGIN, login::is_on(&e.pin.name)));
        }
        if e.pin.file().is_some() {
            options.push(Row::item("Show in File Explorer", cmd::REVEAL));
        }
        if let Some(icon) = e.pin.icon().filter(|i| crate::style::app_key(i).is_some()) {
            options.push(Row::Line);
            options.push(Row::item("Change Icon\u{2026}", cmd::ICON));
            if crate::style::own_picture(&icon).is_some() {
                options.push(Row::item("Use Its Own Icon", cmd::ICON_BACK));
            }
        }
        if e.wins.is_empty() {
            return Some(vec![Row::sub("Options", options), Row::Line, Row::item("Open", cmd::OPEN)]);
        }
        let front = unsafe { GetForegroundWindow() };
        let mut rows: Vec<Row> = Vec::new();
        for (n, w) in e.wins.iter().take(12).enumerate() {
            // Never real titles on the stage: its screenshots get shared.
            let title = if self.stage.is_some() { format!("Window {}", n + 1) } else { tasks::title(*w) };
            rows.push(Row::check(title, cmd::WINDOW + n as u32, *w == front));
        }
        self.menu_wins = e.wins.clone();
        rows.push(Row::Line);
        if e.pin.open_target().is_some() {
            rows.push(Row::item("New Window", cmd::NEW_WINDOW));
            rows.push(Row::Line);
        }
        rows.push(Row::sub("Options", options));
        rows.push(Row::Line);
        rows.push(Row::item("Show All Windows", cmd::SHOW_ALL));
        rows.push(Row::item("Hide", cmd::HIDE));
        rows.push(Row::item("Quit", cmd::QUIT));
        Some(rows)
    }

    /// A menu's choice. What must wait until the Dock isn't in use comes
    /// back to be done by the caller.
    fn picked(&mut self, p: Pick) -> Option<After> {
        let mut now = self.prefs;
        match p {
            Pick::Closed => {
                self.last_menu = self.menu_for.take();
                self.dock.set_quiet(false);
                self.leave_unless_over();
                self.settle_region();
                self.start_motion();
                return None;
            }
            Pick::Item(cmd::HIDING) => {
                now.auto_hide = !now.auto_hide;
                self.keep_prefs(now);
                return None;
            }
            Pick::Item(cmd::MAGNIFY) => {
                now.magnify = !now.magnify;
                self.keep_prefs(now);
                return None;
            }
            Pick::Item(cmd::SETTINGS) => return Some(After::Settings),
            Pick::Item(cmd::QUIT_TIDE) => return Some(After::QuitTide),
            Pick::Item(_) => {}
        }
        let Pick::Item(id) = p else { return None };
        let key = self.last_menu.take()?;
        if key == "trash" {
            match id {
                cmd::OPEN => crate::launch("shell:RecycleBinFolder".into()),
                cmd::EMPTY => return Some(After::EmptyBin),
                _ => {}
            }
            return None;
        }
        if key == PHONE {
            return Some(After::Phone(id == cmd::OPEN));
        }
        if let Some(w) = self.minis.iter().find(|w| mini_key(**w) == key) {
            match id {
                cmd::OPEN => tasks::restore(*w),
                cmd::CLOSE => tasks::quit(&[*w]),
                _ => {}
            }
            return None;
        }
        if id >= cmd::WINDOW {
            if let Some(w) = self.menu_wins.get((id - cmd::WINDOW) as usize) {
                tasks::bring_forward(&[*w]);
            }
            return None;
        }
        let e = self.entries.iter().find(|e| e.key == key)?;
        let (pin, wins) = (e.pin.clone(), e.wins.clone());
        match id {
            cmd::OPEN => self.start_app(&key),
            cmd::NEW_WINDOW => {
                if let Some(t) = pin.open_target() {
                    crate::launch(t);
                }
            }
            cmd::SHOW_ALL => return Some(After::Overview(wins)),
            cmd::HIDE => return Some(After::Hide(wins)),
            cmd::QUIT => tasks::quit(&wins),
            cmd::KEEP => {
                if self.is_kept(&key) {
                    self.let_go(&key);
                } else {
                    self.keep(&key, None);
                }
            }
            cmd::LOGIN => {
                if let Some(t) = pin.open_target() {
                    login::set(&pin.name, &t, !login::is_on(&pin.name));
                }
            }
            cmd::ICON => return pin.icon().map(|i| After::Icon(i, pin.name.clone())),
            cmd::ICON_BACK => {
                if let Some(icon) = pin.icon() {
                    let _ = crate::style::set_own(&icon, None);
                    return Some(After::Restyle);
                }
            }
            cmd::REVEAL => {
                if let Some(f) = pin.file() {
                    crate::launch_with("explorer.exe".into(), format!("/select,\"{f}\""));
                }
            }
            _ => {}
        }
        None
    }

    /// Click on tile `i`: bring its app forward, or open it.
    fn activate(&mut self, i: usize) {
        let Some(key) = self.dock.key(i).map(String::from) else { return };
        if key == "trash" {
            crate::launch("shell:RecycleBinFolder".into());
            return;
        }
        if key == PHONE {
            // Once the Dock isn't in use.
            unsafe { PostMessageW(self.hwnd, WM_DOCK_TEST, WPARAM(16), LPARAM(0)) };
            return;
        }
        if let Some(w) = self.minis.iter().find(|w| mini_key(**w) == key) {
            return tasks::restore(*w);
        }
        let Some(e) = self.entries.iter().find(|e| e.key == key) else { return };
        if !e.wins.is_empty() {
            tasks::bring_forward(&e.wins);
            return;
        }
        self.start_app(&key);
    }

    /// Start `key`'s app; its icon bounces until its window shows.
    fn start_app(&mut self, key: &str) {
        let Some(pin) = self.entries.iter().find(|e| e.key == key).map(|e| e.pin.clone()) else { return };
        if pin.is_own() {
            // Once the Dock isn't in use.
            unsafe { PostMessageW(self.hwnd, WM_DOCK_TEST, WPARAM(12), LPARAM(crate::settings::GENERAL as isize * 100)) };
            return;
        }
        let Some(target) = pin.open_target() else { return };
        info!("dock: opening an app");
        crate::launch(target);
        self.launching.push((key.to_string(), Instant::now()));
        if !self.prefs.bounce {
            return;
        }
        // The window's region would cut the jump off: room for it.
        self.widen();
        self.dock.bounce(key);
        self.start_motion();
    }

    /// An app asks for attention (its taskbar button would flash). Windows
    /// says so at every flash, twice a second for as long as it goes on:
    /// the icon answers the first only, until the app's been looked at.
    fn attention(&mut self, hwnd: HWND) {
        let Some(e) = self.entries.iter().find(|e| e.wins.contains(&hwnd)) else { return };
        let front = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) };
        let (key, in_front) = (e.key.clone(), e.wins.contains(&front));
        self.call(key, in_front);
    }

    fn call(&mut self, key: String, in_front: bool) {
        let Some(jumps) = answer(&mut self.called, &key, in_front, self.prefs.attention) else { return };
        info!("dock: an app asked for attention");
        self.dock.call(&key, jumps);
        self.widen();
        self.start_motion();
    }

    /// Its app was used last of all.
    fn used(&mut self, hwnd: HWND) {
        if let Some(e) = self.entries.iter().find(|e| e.wins.contains(&hwnd)) {
            self.recent.retain(|k| *k != e.key);
            self.recent.insert(0, e.key.clone());
        }
    }

    fn activated(&mut self, hwnd: HWND) {
        self.used(hwnd);
        if let Some(e) = self.entries.iter().find(|e| e.wins.contains(&hwnd)) {
            let key = e.key.clone();
            self.dock.landed(&key);
            self.called.remove(&key);
        }
        self.tell_front();
        self.check_full_screen();
    }

    fn check_full_screen(&mut self) {
        if self.stage.is_some() {
            return;
        }
        let full = unsafe { SHQueryUserNotificationState() }.map(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE).unwrap_or(false);
        self.set_hidden(full);
    }

    fn set_hidden(&mut self, hidden: bool) {
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        crate::menubar::set_hidden(hidden);
        info!("dock: {}", if hidden { "hidden for something full screen" } else { "back" });
        unsafe {
            let how = if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE };
            ShowWindow(self.hwnd, how);
            if let Some((b, _)) = &self.badges {
                ShowWindow(*b, how);
            }
        }
        if hidden {
            if let Some(l) = self.lens.as_mut() {
                l.stop();
            }
            let _ = self.dock.set_glass(None);
        } else {
            self.start_capture();
            self.refresh();
        }
    }

    /// Test commands (`tide --dock-...`): the pointer's work without one.
    fn test(&mut self, what: usize, n: f32) {
        let x = self.dock.tile_px(n);
        let m = self.dock.metrics();
        let icons = self.window.bottom as f32 - self.window.top as f32 - (dock::BOTTOM_GAP + m.height / 2.0) * self.scale;
        let key = (n >= 0.0).then(|| self.dock.key(n as usize).map(String::from)).flatten();
        match (what, key) {
            (1, _) => {
                self.widen();
                self.dock.pointer(Some(x));
            }
            (2, _) => self.leave(),
            (3, Some(k)) => {
                self.widen();
                self.dock.bounce(&k);
                self.launching.push((k, Instant::now() - std::time::Duration::from_secs(7)));
            }
            (4, k) => self.dock.press(k),
            (5, Some(k)) => self.call(k, false),
            (6, _) => self.reveal(Some(x)),
            // Lift tile n; carry it to n; carry it away; let go.
            (8, Some(_)) => {
                self.lift(n as usize, x, icons);
            }
            (9, _) => {
                self.dragged = (x, icons);
                self.drag_to(x, icons);
            }
            (10, _) => {
                self.dragged = (x, icons - 150.0 * self.scale);
                self.drag_to(self.dragged.0, self.dragged.1);
            }
            // Drag the divider up by n points (down if negative).
            (13, _) => {
                let i = (0..200).find(|&i| self.dock.key(i).is_some_and(|k| k.starts_with("divider"))).unwrap_or(0);
                let x = self.dock.tile_px(i as f32);
                self.press(x, icons);
                for k in 1..=4 {
                    self.pointer_moved(x, icons - n * self.scale * k as f32 / 4.0);
                }
                self.release(x, icons - n * self.scale);
            }
            (11, _) => {
                let (x, y) = self.dragged;
                self.release(x, y);
            }
            _ => {}
        }
        self.start_motion();
    }
}

/// What's left to do after a menu's choice, once the Dock isn't in use.
enum After {
    Hide(Vec<HWND>),
    /// Only these windows, all at once.
    Overview(Vec<HWND>),
    Settings,
    EmptyBin,
    QuitTide,
    /// Open Phone Drop, or turn it off.
    Phone(bool),
    /// Choose a picture for this app, and its name.
    Icon(index::Icon, String),
    Restyle,
}

unsafe extern "system" fn badges_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// The phone's icon, there while Phone Drop is on or files are held here.
const PHONE: &str = "phone";

/// Phone Drop was turned on or off.
pub fn phone_changed() {
    with_dock(|d| d.show_open());
}

/// Files held over the Dock.
fn dragged(_: HWND, d: crate::drops::Drag) -> bool {
    use crate::drops::Drag;
    match d {
        Drag::At(x, y) => return with_dock(|d| d.files_at(x, y)).unwrap_or(false),
        Drag::Out => {
            with_dock(|d| d.files_out());
        }
        Drag::Dropped(files) => {
            with_dock(|d| d.files_out());
            if !crate::only_staged("send dropped files") {
                crate::phonedrop::send(files, true);
            }
        }
    }
    true
}

fn mini_key(w: HWND) -> String {
    format!("win:{}", w.0)
}

/// A window was minimized or came back.
unsafe extern "system" fn on_minimize(_: HWINEVENTHOOK, _: u32, _: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 {
        if let Some(dock) = with_dock(|d| d.hwnd) {
            SetTimer(dock, REFRESH_TIMER, REFRESH_MS, None);
        }
    }
}

fn bin_is_empty() -> bool {
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info).is_ok() && info.i64NumItems == 0 }
}

/// The Dock's menus report here.
fn on_pick(p: Pick) {
    match with_dock(|d| d.picked(p)).flatten() {
        Some(After::Hide(wins)) => hide_windows(&wins),
        Some(After::Settings) => crate::settings::open(crate::settings::DOCK),
        Some(After::Overview(w)) => crate::overview::open(Some(w)),
        Some(After::EmptyBin) => empty_bin(),
        Some(After::QuitTide) => crate::quit(),
        Some(After::Phone(true)) => crate::phonedrop::open(),
        Some(After::Phone(false)) => crate::phonedrop::end(),
        Some(After::Icon(icon, name)) => change_icon(icon, name),
        Some(After::Restyle) => crate::restyle_all(),
        None => {}
    }
}

/// Let the user choose a picture for an app. The dialog has a thread of its
/// own, so the Dock goes on working.
fn change_icon(icon: index::Icon, name: String) {
    let dock = with_dock(|d| d.hwnd.0).unwrap_or(0);
    std::thread::spawn(move || {
        // On the stage a stand-in picture is chosen at once.
        let chosen = if crate::on_stage() { std::env::var("TIDE_STAGE_PICTURE").ok() } else { ask_picture(&name) };
        let Some(path) = chosen else { return };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        // Only what can be shown is kept.
        let done = match index::picture(&path, 64) {
            Some(_) => crate::style::set_own(&icon, Some(std::path::Path::new(&path))).is_ok(),
            None => false,
        };
        info!("an app's icon was changed: {done}");
        unsafe { PostMessageW(HWND(dock), WM_DOCK_RESTYLE, WPARAM(0), LPARAM(0)) };
        if !done && !crate::on_stage() {
            let (text, title) = (HSTRING::from("TIDE can\u{2019}t read that picture. Try a PNG, JPEG or ICO file."), HSTRING::from("Change Icon"));
            unsafe { MessageBoxW(HWND(0), &text, &title, MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND) };
        }
    });
}

/// Windows' own "open" dialog, for one picture.
fn ask_picture(name: &str) -> Option<String> {
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ask: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        ask.SetTitle(&HSTRING::from(format!("Choose an icon for {name}"))).ok()?;
        ask.SetOkButtonLabel(w!("Use")).ok()?;
        ask.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Pictures and icons"), pszSpec: w!("*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tif;*.tiff") }]).ok()?;
        ask.SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
        ask.Show(HWND(0)).ok()?;
        let path = ask.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as _));
        text
    }
}

/// Windows asks first, as the Mac does.
pub fn empty_bin() {
    if crate::only_staged("empty the Recycle Bin") {
        return;
    }
    std::thread::spawn(|| unsafe {
        let _ = SHEmptyRecycleBinW(HWND(0), PCWSTR::null(), 0);
    });
}

/// Hide Windows' taskbar while TIDE runs, or show it again.
pub fn set_taskbar(hide: bool) {
    let Some(hwnd) = with_dock(|d| d.stage.is_none().then_some(d.hwnd)).flatten() else { return };
    unsafe {
        if hide {
            SetTimer(hwnd, TASKBAR_TIMER, TASKBAR_MS, None);
        } else {
            let _ = KillTimer(hwnd, TASKBAR_TIMER);
        }
        crate::taskbar::set(hide);
        crate::extras::follow();
    }
}

/// The settings changed (see `settings::change`).
pub fn changed(p: Prefs, dragging: bool) {
    with_dock(|d| d.set_prefs(p, dragging));
}

/// Icons look another way from now on.
pub fn restyle() {
    with_dock(|d| {
        d.asked.clear();
        d.dock.restyle();
        d.ask_icons();
        d.start_motion();
    });
}

/// Bring the Dock out for a moment to see a change to it.
pub fn try_out(grown: bool) {
    with_dock(|d| d.try_out(grown));
}

/// The open windows of apps other than `mine`, as last seen.
pub fn other_windows(mine: &[HWND]) -> Vec<HWND> {
    with_dock(|d| d.seen.wins.iter().map(|w| w.hwnd).filter(|w| !mine.contains(w)).collect()).unwrap_or_default()
}

/// How many times an app's icon jumps when it asks for attention: None if
/// it has already, or is in front, or the user doesn't want it to.
fn answer(called: &mut HashSet<String>, app: &str, in_front: bool, how: u8) -> Option<u32> {
    if how == 0 || in_front || !called.insert(app.to_string()) {
        return None;
    }
    Some(if how == 1 { 1 } else { u32::MAX })
}

fn open_menu(x: f32, y: f32) {
    if let Some((rows, at, scale)) = with_dock(|d| d.menu_at(x, y)).flatten() {
        menu::open(rows, at, scale, on_pick);
    }
}

unsafe extern "system" fn dock_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let shell = with_dock(|d| d.shell_msg).unwrap_or(u32::MAX);
    let taskbar_made = with_dock(|d| d.taskbar_msg).unwrap_or(u32::MAX);
    if msg == taskbar_made && taskbar_made != 0 {
        // Explorer restarted: its taskbar is back.
        if with_dock(|d| d.stage.is_none()).unwrap_or(false) {
            crate::taskbar::again();
            crate::extras::follow();
        }
        return LRESULT(0);
    }
    if msg == shell && shell != 0 {
        let code = wparam.0 & 0x7FFF | (wparam.0 & 0x8000);
        let other = HWND(lparam.0);
        match code {
            HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED | HSHELL_WINDOWREPLACED => {
                SetTimer(hwnd, REFRESH_TIMER, REFRESH_MS, None);
            }
            HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED => {
                crate::standin::check();
                crate::keys::check();
                with_dock(|d| d.activated(other));
                crate::look::front_changed(other);
                SetTimer(hwnd, REFRESH_TIMER, REFRESH_MS, None);
            }
            HSHELL_FLASH => {
                with_dock(|d| d.attention(other));
            }
            _ => {}
        }
        return LRESULT(0);
    }
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            with_dock(|d| {
                if !d.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    d.tracking = TrackMouseEvent(&mut t).as_bool();
                }
                d.pointer_moved(x, y);
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_dock(|d| d.pointer_left());
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if menu::is_open() {
                menu::close(true);
                return LRESULT(0);
            }
            let (x, y) = crate::mouse(lparam);
            with_dock(|d| d.press(x, y));
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            with_dock(|d| d.release(x, y));
            let _ = ReleaseCapture();
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            menu::close(true);
            let (x, y) = crate::mouse(lparam);
            open_menu(x, y);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // Something took the mouse away mid-drag: put things back.
            with_dock(|d| {
                if d.hold != Hold::No {
                    let (x, y) = d.cursor();
                    if matches!(d.hold, Hold::Icon(..)) {
                        d.hold = Hold::No;
                    }
                    d.release(x, y);
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let resize = with_dock(|d| {
                let (x, y) = d.cursor();
                matches!(d.hold, Hold::Size(..)) || d.hold == Hold::No && !d.dock.gone() && d.dock.divider_at(x, y)
            })
            .unwrap_or(false);
            SetCursor(LoadCursorW(None, if resize { IDC_SIZENS } else { IDC_ARROW }).unwrap_or_default());
            LRESULT(1)
        }
        WM_DOCK_FRAME => {
            with_dock(|d| {
                d.pump.handled();
                if d.pump.running() {
                    d.frame();
                }
            });
            LRESULT(0)
        }
        WM_DOCK_LENS => {
            with_dock(|d| {
                if !d.hidden && (d.waiting || !d.dock.gone()) && d.lens.as_mut().map(|l| l.take_frame()).unwrap_or(false) {
                    d.render_glass();
                }
            });
            LRESULT(0)
        }
        WM_DOCK_ICON => {
            let pixels = *Box::from_raw(lparam.0 as *mut index::Pixels);
            with_dock(|d| {
                d.asked.remove(&(pixels.icon.clone(), pixels.size));
                if pixels.bgra.is_empty() {
                    d.dock.icon_missing(&pixels.icon);
                } else {
                    d.dock.add_icon(pixels);
                }
                d.start_motion();
            });
            LRESULT(0)
        }
        WM_DOCK_RESTYLE => {
            crate::restyle_all();
            LRESULT(0)
        }
        WM_DOCK_TEST => {
            let n = lparam.0 as f32 / 100.0;
            match wparam.0 {
                // The menu of tile n (-1: the Dock's own); the settings.
                7 => {
                    let at = with_dock(|d| {
                        let m = d.dock.metrics();
                        let y = d.window.bottom as f32 - d.window.top as f32 - (dock::BOTTOM_GAP + m.height / 2.0) * d.scale;
                        let n = if n < 0.0 { (0..200).find(|&i| d.dock.key(i).is_some_and(|k| k.starts_with("divider"))).unwrap_or(0) as f32 } else { n };
                        // Where it's drawn now: the icons may be spread out.
                        let x = d.dock.anchor(n as usize).map_or(d.dock.tile_px(n), |a| a.0);
                        d.dock.show(Some(x));
                        d.widen();
                        (x, y)
                    });
                    if let Some((x, y)) = at {
                        open_menu(x, y);
                    }
                }
                12 => crate::settings::open(n as usize),
                // Held `n` px above the screen's bottom, or on the Dock.
                14 => {
                    let on = with_dock(|d| if n > 0.0 { d.files_at((d.window.left + d.window.right) / 2, d.window.bottom - n as i32) } else { d.files_in(); true });
                    info!("dock: files held here: {on:?}");
                }
                15 => {
                    with_dock(|d| d.files_out());
                    crate::phonedrop::send(Vec::new(), true);
                    crate::phonedrop::test(1);
                }
                16 => crate::phonedrop::open(),
                what => {
                    with_dock(|d| d.test(what, n));
                }
            }
            LRESULT(0)
        }
        WM_DOCK_BAR => {
            match wparam.0 {
                ABN_POSCHANGED => {
                    // One that hides takes no room, so others' don't matter.
                    with_dock(|d| {
                        if d.stage.is_none() && !d.prefs.auto_hide {
                            d.place();
                        }
                    });
                }
                ABN_FULLSCREENAPP => {
                    with_dock(|d| {
                        if d.stage.is_none() {
                            d.set_hidden(lparam.0 != 0);
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DOCK_SEEN => {
            let seen = *Box::from_raw(lparam.0 as *mut tasks::Seen);
            with_dock(|d| {
                d.seen = seen;
                d.show_open();
            });
            crate::switcher::follow();
            LRESULT(0)
        }
        WM_DOCK_TASKBAR => {
            set_taskbar(wparam.0 == 1);
            LRESULT(0)
        }
        WM_DOCK_SET => {
            // After them all, a theme.
            if let Some(name) = prefs::NAMES.iter().chain(&["theme"]).nth(wparam.0) {
                crate::settings::set(name, lparam.0 as f32 / 100.0, false);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == EDGE_TIMER => {
            let _ = KillTimer(hwnd, EDGE_TIMER);
            with_dock(|d| d.edge());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FILES_TIMER => {
            let _ = KillTimer(hwnd, FILES_TIMER);
            with_dock(|d| {
                if d.files {
                    d.point_at_phone();
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == PEEK_TIMER => {
            let _ = KillTimer(hwnd, PEEK_TIMER);
            with_dock(|d| d.leave_unless_over());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TASKBAR_TIMER => {
            crate::taskbar::keep_hidden();
            crate::standin::check();
            crate::extras::prune();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REFRESH_TIMER => {
            let _ = KillTimer(hwnd, REFRESH_TIMER);
            with_dock(|d| d.refresh());
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with_dock(|d| {
                if let Some(l) = d.lens.as_mut() {
                    l.forget_monitors();
                }
                d.place();
                d.start_capture();
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            with_dock(|d| {
                let saver = energy_saver();
                if saver != d.saver {
                    d.saver = saver;
                    info!("dock: energy saver {}", if saver { "on: still glass" } else { "off" });
                    d.start_capture();
                }
            });
            LRESULT(1)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
