//! The Menu Bar: across the top of the screen, as on a Mac.
//!
//! On the left the TIDE menu (a Mac's Apple menu) and the front app's name
//! with its menus; on the right Wi-Fi, battery, search, quick settings and
//! the clock. It has no background: the wallpaper shows through, and the
//! text is black or white by how bright that part of the wallpaper is.
//!
//! Windows' apps keep their own File and Edit menus inside their windows,
//! so these menus hold what can truly be done from outside: the app's
//! windows, where they go, hiding and quitting.
//!
//! Its height (28 pt) comes from the recording in docs/mac-dock-research.md.

use crate::dockwin::{self, StageView};
use crate::extras::{self, Button, Extra, Press};
use crate::kit::{paint, rgba, small_icon, Kit};
use crate::menu::{self, Anchor, Pick, Row};
use crate::prefs::{self, Prefs};
use crate::signs::{self, Sign};
use crate::{elog, info, lens, power, tasks, timer};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::sync::Arc;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, LOCALE_SSHORTDATE, TIME_FORMAT_FLAGS, TIME_NOSECONDS};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.MenuBar");
/// Windows' app bar news.
const WM_BAR_NEWS: u32 = WM_APP + 50;
/// The network changed: look again.
const WM_BAR_NET: u32 = WM_APP + 51;
/// What it is now: wparam = `Net::code`.
const WM_BAR_NET_IS: u32 = WM_APP + 53;
/// How bright the wallpaper is up there: wparam = 0 to 1000.
const WM_BAR_LIGHT: u32 = WM_APP + 54;
/// Test commands (`tide --bar-menu N`): open the menu of slot wparam.
pub const WM_BAR_TEST: u32 = WM_APP + 52;
/// Explorer said where the bar goes (`ROOM`).
const WM_BAR_ROOM: u32 = WM_APP + 55;
/// Background apps' icons changed.
const WM_BAR_EXTRAS: u32 = WM_APP + 56;
const CLOCK_TIMER: usize = 1;
/// Icons can change many times a second: drawn this often at most.
const EXTRAS_TIMER: usize = 2;
const EXTRAS_MS: u32 = 60;
const ABN_POSCHANGED: usize = 1;

/// Points.
pub const HEIGHT: f32 = 28.0;
const TEXT: f32 = 13.0;
/// Either side of a title; its highlight fills this.
const PAD: f32 = 10.0;
const ICON_PAD: f32 = 8.0;
const EDGE: f32 = 10.0;
const HOT_H: f32 = 23.0;
/// Between the menus and the icons, at least.
const GAP: f32 = 24.0;
/// The arrow before the background apps.
const ARROW: f32 = 9.0;
/// The bar's text turns black over a wallpaper brighter than this.
const BRIGHT: f32 = 0.62;

mod cmd {
    pub const ABOUT: u32 = 1;
    pub const SETTINGS: u32 = 2;
    pub const STORE: u32 = 3;
    pub const FORCE_QUIT: u32 = 4;
    pub const TIDE_SETTINGS: u32 = 5;
    pub const TASKBAR: u32 = 6;
    pub const SLEEP: u32 = 7;
    pub const RESTART: u32 = 8;
    pub const SHUT_DOWN: u32 = 9;
    pub const LOCK: u32 = 10;
    pub const LOG_OUT: u32 = 11;
    pub const QUIT_TIDE: u32 = 12;
    pub const HIDE: u32 = 20;
    pub const HIDE_OTHERS: u32 = 21;
    pub const SHOW_ALL: u32 = 22;
    pub const QUIT: u32 = 23;
    pub const NEW_WINDOW: u32 = 24;
    pub const CLOSE: u32 = 25;
    pub const MINIMIZE: u32 = 26;
    pub const ZOOM: u32 = 27;
    pub const OVERVIEW: u32 = 28;
    pub const ALL_FRONT: u32 = 30;
    pub const BATTERY: u32 = 40;
    pub const WIFI: u32 = 41;
    pub const MINUTE: u32 = 42;
    pub const MINUTES: u32 = 43;
    pub const STOP: u32 = 44;
    /// Yes to restarting, shutting down or logging out: + 100.
    pub const SURE: u32 = 100;
    /// 150 on: window places (`snap::SPOTS`).
    pub const PLACE: u32 = 150;
    /// 200 on: folders of the Go menu.
    pub const GO: u32 = 200;
    /// 300 on: the app's windows.
    pub const WINDOW: u32 = 300;
    pub const BAR_SETTINGS: u32 = 45;
    /// 100000 on: background apps, by their number.
    pub const EXTRA: u32 = 100_000;
}

/// Window > Move & Resize, as a Mac has it.
fn places(hwnd: HWND, staged: bool) -> Vec<Row> {
    use crate::snap::*;
    let can = staged || tasks::can_resize(hwnd);
    let snap = crate::prefs::get().snap;
    let one = |n: usize, title: &str, keys: &str| Row::pic(title, cmd::PLACE + n as u32, can || n == CENTER, if snap { keys } else { "" }, picture(n));
    vec![
        one(LEFT, "Left", "Ctrl+Alt+←"),
        one(RIGHT, "Right", "Ctrl+Alt+→"),
        one(TOP, "Top", "Ctrl+Alt+↑"),
        one(BOTTOM, "Bottom", "Ctrl+Alt+↓"),
        Row::Line,
        one(TOP_LEFT, "Top Left", ""),
        one(TOP_RIGHT, "Top Right", ""),
        one(BOTTOM_LEFT, "Bottom Left", ""),
        one(BOTTOM_RIGHT, "Bottom Right", ""),
        Row::Line,
        one(LEFT_THIRD, "Left Third", ""),
        one(MIDDLE_THIRD, "Middle Third", ""),
        one(RIGHT_THIRD, "Right Third", ""),
        Row::Line,
        one(FILL, "Fill", "Ctrl+Alt+Enter"),
        one(CENTER, "Center", ""),
        Row::Line,
        one(SIDE_BY_SIDE, "Left & Right", ""),
        one(STACKED, "Top & Bottom", ""),
        one(QUARTERS, "Quarters", ""),
        Row::Line,
        Row::keyed("Return to Previous Size", cmd::PLACE + BACK as u32, if snap { "Ctrl+Alt+Bksp" } else { "" }),
    ]
}

fn overview_keys() -> &'static str {
    match crate::prefs::get().overview {
        n @ (0 | 1) => crate::prefs::OVERVIEW[n as usize],
        _ => "",
    }
}

const FOLDERS: [(&str, &str); 8] = [
    ("Home", "shell:Profile"),
    ("Desktop", "shell:Desktop"),
    ("Documents", "shell:Personal"),
    ("Downloads", "shell:Downloads"),
    ("Pictures", "shell:My Pictures"),
    ("This PC", "shell:MyComputerFolder"),
    ("Network", "shell:NetworkPlacesFolder"),
    ("Recycle Bin", "shell:RecycleBinFolder"),
];

/// The app in front.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub name: String,
    pub hwnd: HWND,
    /// Its windows, front to back.
    pub wins: Vec<HWND>,
    /// What starts it, if it can be started again.
    pub open: Option<String>,
    /// File Explorer, or the bare desktop: a Mac's Finder.
    pub explorer: bool,
}

impl Default for Front {
    fn default() -> Front {
        Front { name: "File Explorer".into(), hwnd: HWND(0), wins: Vec::new(), open: Some("explorer.exe".into()), explorer: true }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Tide,
    App,
    File,
    Go,
    Window,
    Wifi,
    Battery,
    Search,
    Controls,
    Clock,
    /// Only while one runs.
    Timer,
    /// A background app's icon, by its number.
    Extra(u32),
    /// The arrow, with the background apps that aren't in the bar.
    More,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Net {
    Off,
    /// Signal, 0 to 3 arcs beyond the dot.
    Wifi(u8),
    Wired,
}

impl Net {
    fn code(self) -> usize {
        match self {
            Net::Off => 0,
            Net::Wired => 1,
            Net::Wifi(n) => 2 + n as usize,
        }
    }

    fn from_code(c: usize) -> Net {
        match c {
            0 => Net::Off,
            1 => Net::Wired,
            n => Net::Wifi((n - 2).min(2) as u8),
        }
    }
}

/// Look at the network off the window's thread: Windows can be slow to say.
fn ask_network(hwnd: HWND) {
    let to = hwnd.0;
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        PostMessageW(HWND(to), WM_BAR_NET_IS, WPARAM(network().code()), LPARAM(0));
    });
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Power {
    percent: u8,
    charging: bool,
}

struct Bar {
    hwnd: HWND,
    kit: Kit,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    stage: Option<Rc<StageView>>,
    window: RECT,
    scale: f32,
    /// Black text: the wallpaper is bright up here.
    dark_text: bool,
    appbar: bool,
    hidden: bool,
    front: Front,
    clock: String,
    net: Net,
    power: Option<Power>,
    /// Background apps, and how often they've changed.
    extras: Vec<Extra>,
    extras_change: u32,
    /// Those behind the arrow, as last drawn.
    behind: Vec<Extra>,
    /// The icon being pressed, and with which button.
    held: Option<(u32, Button)>,
    /// Each slot's left and width, px.
    slots: Vec<(Slot, f32, f32)>,
    open: Option<Slot>,
    /// What a menu's choice acts on: the app that was in front.
    target: Front,
    /// To repaint only for a change.
    painted: Option<(String, String, Net, Option<Power>, Option<Slot>, bool, i32, Option<String>, u32)>,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = RefCell::new(None);
    /// Made only when first shown.
    static PARTS: RefCell<Option<(Kit, Option<Rc<StageView>>)>> = RefCell::new(None);
    static FRONT: RefCell<Front> = RefCell::new(Front::default());
    static GLASS: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

fn with<R>(f: impl FnOnce(&mut Bar) -> R) -> Option<R> {
    BAR.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        slot.as_mut().map(f)
    })
}

/// Keep what the bar is made with, and show it if that's the setting.
pub fn start(kit: &Kit, stage: Option<Rc<StageView>>, shown: bool) {
    PARTS.with(|p| *p.borrow_mut() = Some((kit.clone(), stage)));
    set_shown(shown);
}

/// Turn the Menu Bar on or off.
pub fn set_shown(on: bool) {
    let is = BAR.with(|b| b.borrow().is_some());
    if on == is {
        return;
    }
    if !on {
        return quit();
    }
    let Some((kit, stage)) = PARTS.with(|p| p.borrow().clone()) else { return };
    match make(kit, stage) {
        Ok(()) => {}
        Err(e) => elog!("menu bar failed to start: {}", e.message()),
    }
}

fn make(kit: Kit, stage: Option<Rc<StageView>>) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(bar_proc), hInstance: instance.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("TIDE Menu Bar"), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
        if hwnd.0 == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let target = kit.target(hwnd)?;
        let content = kit.compositor.CreateSpriteVisual()?;
        content.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&content)?;
        let bar = Bar {
            hwnd,
            kit,
            _target: target,
            content,
            stage,
            window: RECT::default(),
            scale: 1.0,
            dark_text: false,
            appbar: false,
            hidden: false,
            front: FRONT.with(|f| f.borrow().clone()),
            clock: String::new(),
            net: Net::Off,
            power: None,
            extras: Vec::new(),
            extras_change: 0,
            behind: Vec::new(),
            held: None,
            slots: Vec::new(),
            open: None,
            target: Front::default(),
            painted: None,
        };
        BAR.with(|b| *b.borrow_mut() = Some(bar));
        extras::tell(hwnd, WM_BAR_EXTRAS);
        let staged = with(|b| {
            b.place();
            b.look_at_wallpaper();
            b.look_at_system();
            b.look_at_extras();
            b.paint();
            b.stage.is_some()
        })
        .unwrap_or(true);
        if !staged {
            if GLASS.with(|g| g.get()) {
                lens::exclude_from_capture(&[hwnd], true);
            }
            let to = hwnd.0;
            std::thread::spawn(move || {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let changed = NetworkStatusChangedEventHandler::new(move |_| {
                    PostMessageW(HWND(to), WM_BAR_NET, WPARAM(0), LPARAM(0));
                    Ok(())
                });
                let _ = NetworkInformation::NetworkStatusChanged(&changed);
            });
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        under_float(hwnd);
        next_tick(hwnd);
        Ok(())
    }
}

/// Take the bar away and give its room back.
pub fn quit() {
    // Dropped outside the borrow: destroying the window sends messages.
    let bar = BAR.with(|b| b.borrow_mut().take());
    if let Some(bar) = bar {
        extras::tell(HWND(0), 0);
        unsafe {
            ShowWindow(bar.hwnd, SW_HIDE);
            if bar.appbar {
                SHAppBarMessage(ABM_REMOVE, &mut appbar(bar.hwnd));
            }
            DestroyWindow(bar.hwnd);
        }
    }
}

/// Mac glass is used or not: keep the bar out of what it captures.
pub fn set_liquid(on: bool) {
    GLASS.with(|g| g.set(on));
    with(|b| {
        if b.stage.is_none() {
            lens::exclude_from_capture(&[b.hwnd], on);
        }
    });
}

/// The settings changed.
pub fn changed(was: Prefs, p: Prefs) {
    if (was.menu_bar, was.extras) != (p.menu_bar, p.extras) {
        set_shown(p.menu_bar);
        with(|b| {
            b.look_at_extras();
            b.paint();
        });
        extras::follow();
    }
    let mine = |p: &Prefs| (p.percent, p.date, p.seconds, p.clock);
    if mine(&was) != mine(&p) {
        with(|b| {
            b.look_at_system();
            b.painted = None;
            b.paint();
            next_tick(b.hwnd);
        });
    }
}

/// The bar's window, or none.
pub fn window() -> HWND {
    with(|b| b.hwnd).unwrap_or(HWND(0))
}

/// Something went full screen (or stopped).
pub fn set_hidden(hidden: bool) {
    with(|b| {
        if b.hidden != hidden {
            b.hidden = hidden;
            unsafe { ShowWindow(b.hwnd, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE }) };
        }
    });
}

/// The Dock saw another app come to the front.
pub fn set_front(front: Front) {
    FRONT.with(|f| *f.borrow_mut() = front.clone());
    with(|b| {
        if b.stage.is_none() {
            b.front = front;
            b.paint();
        }
    });
}

/// The wallpaper or a display changed.
pub fn refresh_look() {
    with(|b| {
        b.look_at_wallpaper();
        b.paint();
    });
}

fn appbar(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: WM_BAR_NEWS, uEdge: ABE_TOP, ..Default::default() }
}

/// Ask Explorer for the top `h` px of `monitor`, and keep them.
fn room_for(hwnd: HWND, monitor: RECT, h: i32) -> RECT {
    let mut abd = appbar(hwnd);
    abd.rc = RECT { bottom: monitor.top + h, ..monitor };
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        abd.rc.bottom = abd.rc.top + h;
        SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
    abd.rc
}

/// Where Explorer last said the bar goes.
static ROOM: Mutex<Option<RECT>> = Mutex::new(None);

/// Other bars came or went: ask for the room again, off this thread.
/// Explorer is busy just then, and may take a quarter of a second to answer.
fn ask_for_room(hwnd: HWND) {
    /// 0: nobody's asking, 1: asking, 2: asking, and it changed since.
    static ASKING: AtomicU8 = AtomicU8::new(0);
    if ASKING.swap(2, Ordering::AcqRel) != 0 {
        return;
    }
    std::thread::spawn(move || {
        loop {
            ASKING.store(1, Ordering::Release);
            let (monitor, scale) = dockwin::main_display();
            let r = room_for(hwnd, monitor, (HEIGHT * scale).round() as i32);
            *ROOM.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            if ASKING.compare_exchange(1, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                break;
            }
        }
        unsafe {
            PostMessageW(hwnd, WM_BAR_ROOM, WPARAM(0), LPARAM(0));
        }
    });
}

/// FLOAT's island hangs over the Menu Bar, as a MacBook's notch does.
unsafe fn under_float(hwnd: HWND) {
    // Behind FLOAT would be behind the stand-in desktop.
    if with(|b| b.stage.is_some()).unwrap_or(true) {
        return;
    }
    let float = FindWindowW(PCWSTR::null(), w!("FLOAT"));
    let ex = GetWindowLongW(float, GWL_EXSTYLE) as u32;
    if float.0 != 0 && ex & WS_EX_TOPMOST.0 != 0 {
        let _ = SetWindowPos(hwnd, float, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Wake when the clock changes next: at the next minute, or second; or
/// when a timer's seconds do.
fn next_tick(hwnd: HWND) {
    unsafe {
        let t = GetLocalTime();
        let ms = if prefs::get().seconds { 1000 - (t.wMilliseconds as u32).min(999) } else { 60_000 - (t.wSecond as u32 * 1000 + t.wMilliseconds as u32).min(59_999) };
        let ms = timer::next_ms().map_or(ms, |n| ms.min(n));
        SetTimer(hwnd, CLOCK_TIMER, ms + 20, None);
    }
}

fn wide(f: impl Fn(Option<&mut [u16]>) -> i32) -> String {
    let mut buf = [0u16; 80];
    let n = f(Some(&mut buf));
    String::from_utf16_lossy(&buf[..(n - 1).max(0) as usize])
}

/// "Thu 24 Dec  2:05 PM", day and month in the order Windows is set to,
/// and what the user chose to see.
fn clock(p: &Prefs) -> String {
    unsafe {
        let own = HSTRING::from(match (p.clock, p.seconds) {
            (1, false) => "h:mm tt",
            (1, true) => "h:mm:ss tt",
            (_, false) => "HH:mm",
            _ => "HH:mm:ss",
        });
        // Windows' own way, with or without the seconds.
        let (flags, format) = match (p.clock, p.seconds) {
            (0, true) => (TIME_FORMAT_FLAGS(0), PCWSTR::null()),
            (0, false) => (TIME_NOSECONDS, PCWSTR::null()),
            _ => (TIME_FORMAT_FLAGS(0), PCWSTR(own.as_ptr())),
        };
        let time = wide(|b| GetTimeFormatEx(PCWSTR::null(), flags, None, format, b));
        if !p.date {
            return time;
        }
        let short = wide(|b| GetLocaleInfoEx(PCWSTR::null(), LOCALE_SSHORTDATE, b));
        let format = HSTRING::from(date_format(&short));
        let date = wide(|b| GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), None, &format, b, PCWSTR::null()));
        format!("{date}  {time}")
    }
}

fn date_format(short: &str) -> &'static str {
    match (short.find(['M', 'm']), short.find(['d', 'D'])) {
        (Some(m), Some(d)) if m < d => "ddd MMM d",
        _ => "ddd d MMM",
    }
}

fn network() -> Net {
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return Net::Off };
    if profile.GetNetworkConnectivityLevel().map(|l| l == NetworkConnectivityLevel::None).unwrap_or(true) {
        return Net::Off;
    }
    if !profile.IsWlanConnectionProfile().unwrap_or(false) {
        return Net::Wired;
    }
    let bars = profile.GetSignalBars().and_then(|b| b.Value()).unwrap_or(5);
    Net::Wifi(arcs(bars))
}

/// Windows' 0 to 5 bars as the Mac's 0 to 2 arcs past the dot.
fn arcs(bars: u8) -> u8 {
    match bars {
        0 | 1 => 0,
        2 | 3 => 1,
        _ => 2,
    }
}

/// None: no battery.
fn battery() -> Option<Power> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) };
    // 128: no battery; 255: can't tell.
    if s.BatteryFlag & 128 != 0 || s.BatteryLifePercent > 100 {
        return None;
    }
    Some(Power { percent: s.BatteryLifePercent, charging: s.ACLineStatus == 1 })
}

/// The desktop picture's file, if there is one.
pub fn wallpaper_file() -> Option<String> {
    let mut path = [0u16; 260];
    let ok = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, 260, Some(path.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.as_bool();
    let end = path.iter().position(|c| *c == 0).unwrap_or(0);
    (ok && end > 0).then(|| String::from_utf16_lossy(&path[..end]))
}

/// The desktop picture, no more than `most` px across: BGRA, and its size.
pub fn wallpaper(file: &str, most: u32) -> Result<(Vec<u8>, u32, u32)> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let file = wic.CreateDecoderFromFilename(&windows::core::HSTRING::from(file), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = file.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let k = (most as f32 / w.max(1) as f32).min(1.0);
        let (sw, sh) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
        let small = wic.CreateBitmapScaler()?;
        small.Initialize(&frame, sw, sh, WICBitmapInterpolationModeLinear)?;
        let rgb = wic.CreateFormatConverter()?;
        rgb.Initialize(&small, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut px = vec![0u8; (sw * sh * 4) as usize];
        rgb.CopyPixels(std::ptr::null(), sw * 4, &mut px)?;
        Ok((px, sw, sh))
    }
}

/// How bright the top of the wallpaper is, 0 to 1.
fn wallpaper_brightness(screen: (i32, i32), strip: f32) -> f32 {
    use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_BACKGROUND};
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    let plain = || {
        let c = unsafe { GetSysColor(COLOR_BACKGROUND) };
        brightness((c & 255) as f32, (c >> 8 & 255) as f32, (c >> 16 & 255) as f32)
    };
    let mut path = [0u16; 260];
    let ok = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, 260, Some(path.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.as_bool();
    if !ok || path[0] == 0 {
        return plain();
    }
    let read = || -> Result<f32> {
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let file = wic.CreateDecoderFromFilename(PCWSTR(path.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frame = file.GetFrame(0)?;
            let (mut w, mut h) = (0u32, 0u32);
            frame.GetSize(&mut w, &mut h)?;
            // Small, but with a few rows for the strip.
            let (sw, sh) = (160u32, 160u32);
            let small = wic.CreateBitmapScaler()?;
            small.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
            let rgb = wic.CreateFormatConverter()?;
            rgb.Initialize(&small, &GUID_WICPixelFormat32bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut px = vec![0u8; (sw * sh * 4) as usize];
            rgb.CopyPixels(std::ptr::null(), sw * 4, &mut px)?;
            let (from, to) = strip_rows((w as f32, h as f32), (screen.0 as f32, screen.1 as f32), strip);
            let (a, b) = ((from * sh as f32) as usize, ((to * sh as f32).ceil() as usize).min(sh as usize));
            let rows = &px[a * sw as usize * 4..b.max(a + 1) * sw as usize * 4];
            Ok(rows.chunks(4).map(|p| brightness(p[2] as f32, p[1] as f32, p[0] as f32)).sum::<f32>() / (rows.len() / 4) as f32)
        }
    };
    read().unwrap_or_else(|e| {
        elog!("menu bar: couldn't read the wallpaper: {}", e.message());
        plain()
    })
}

fn brightness(r: f32, g: f32, b: f32) -> f32 {
    (0.299 * r + 0.587 * g + 0.114 * b) / 255.0
}

/// Which part of a picture's height (0 to 1) shows in the top `strip` px of
/// the screen, when it fills the screen (its overflow cut evenly).
fn strip_rows(picture: (f32, f32), screen: (f32, f32), strip: f32) -> (f32, f32) {
    let scale = (screen.0 / picture.0).max(screen.1 / picture.1);
    let shown = screen.1 / (picture.1 * scale);
    let top = (1.0 - shown) / 2.0;
    (top, top + strip / (picture.1 * scale))
}

impl Bar {
    fn look_at_wallpaper(&mut self) {
        let light = match &self.stage {
            Some(st) => {
                let rows = (HEIGHT * self.scale) as usize * st.width as usize * 4;
                let px = &st.pixels[..rows.min(st.pixels.len())];
                px.chunks(4).map(|p| brightness(p[2] as f32, p[1] as f32, p[0] as f32)).sum::<f32>() / (px.len() / 4).max(1) as f32
            }
            None => {
                // Off this thread: a wallpaper can take a while to open.
                let (screen, strip, to) = (unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }, HEIGHT * self.scale, self.hwnd.0);
                std::thread::spawn(move || unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let light = wallpaper_brightness(screen, strip);
                    PostMessageW(HWND(to), WM_BAR_LIGHT, WPARAM((light * 1000.0) as usize), LPARAM(0));
                });
                return;
            }
        };
        self.dark_text = light > BRIGHT;
    }

    fn look_at_extras(&mut self) {
        let now = if prefs::get().extras { extras::list() } else { Vec::new() };
        // A new name alone (a meter says it every second) isn't drawn.
        let same = now.len() == self.extras.len() && now.iter().zip(&self.extras).all(|(a, b)| a.id == b.id && a.kept == b.kept && Arc::ptr_eq(&a.picture, &b.picture));
        self.extras_change = self.extras_change.wrapping_add(!same as u32);
        self.extras = now;
    }

    fn look_at_system(&mut self) {
        // The stage always shows the same: its screenshots get shared.
        if self.stage.is_some() {
            let p = prefs::get();
            let time = match (p.clock, p.seconds) {
                (2, false) => "09:41",
                (2, true) => "09:41:07",
                (_, true) => "9:41:07 AM",
                _ => "9:41 AM",
            };
            self.clock = if p.date { format!("Thu 24 Dec  {time}") } else { time.into() };
            self.net = Net::Wifi(2);
            self.power = Some(Power { percent: 82, charging: std::env::args().any(|a| a == "--charging") });
            return;
        }
        self.clock = clock(&prefs::get());
        ask_network(self.hwnd);
        self.power = battery();
    }

    fn place(&mut self) {
        let (monitor, scale) = dockwin::main_display();
        self.scale = scale;
        let h = (HEIGHT * scale).round() as i32;
        let r = match &self.stage {
            Some(st) => RECT { bottom: st.area.top + h, ..st.area },
            None => unsafe {
                let mut abd = appbar(self.hwnd);
                if !self.appbar {
                    self.appbar = SHAppBarMessage(ABM_NEW, &mut abd) != 0;
                }
                room_for(self.hwnd, monitor, h)
            },
        };
        self.stand_at(r);
    }

    fn stand_at(&mut self, r: RECT) {
        let moved = self.window != r;
        self.window = r;
        if moved {
            unsafe {
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
            }
        }
        self.paint();
    }

    fn paint(&mut self) {
        let left = timer::left().map(|t| t.0);
        let now = (self.front.name.clone(), self.clock.clone(), self.net, self.power, self.open, self.dark_text, self.window.right - self.window.left, left.clone(), self.extras_change);
        if self.painted.as_ref() == Some(&now) || self.window.right <= self.window.left {
            return;
        }
        match self.draw(left) {
            Ok(()) => self.painted = Some(now),
            Err(e) => elog!("menu bar: {}", e.message()),
        }
    }

    /// `timer`: how long is left on it.
    fn draw(&mut self, timer: Option<String>) -> Result<()> {
        let s = self.scale;
        let (w, h) = ((self.window.right - self.window.left) as f32, (self.window.bottom - self.window.top) as f32);
        let plain = self.kit.format(TEXT * s, DWRITE_FONT_WEIGHT_NORMAL)?;
        let bold = self.kit.format(TEXT * s, DWRITE_FONT_WEIGHT_BOLD)?;
        let name = self.kit.text(&self.front.name, &bold, 260.0 * s, h)?;
        let word = |t: &str| self.kit.text(t, &plain, 400.0 * s, h);
        let mut left = vec![(Slot::Tide, None, 15.0 * s + 2.0 * PAD * s), (Slot::App, Some(name.0), name.1.min(260.0 * s) + 2.0 * PAD * s)];
        for (slot, t) in [(Slot::File, "File"), (Slot::Go, "Go"), (Slot::Window, "Window")] {
            if slot != Slot::Go || self.front.explorer {
                let (l, tw) = word(t)?;
                left.push((slot, Some(l), tw + 2.0 * PAD * s));
            }
        }
        let (clock, cw) = word(&self.clock)?;
        let icon = |iw: f32| (iw + 2.0 * ICON_PAD) * s;
        // From the right edge in.
        let mut right = vec![(Slot::Clock, Some(clock), cw + 2.0 * PAD * s), (Slot::Controls, None, icon(16.0)), (Slot::Search, None, icon(14.0))];
        if let Some(p) = self.power {
            if prefs::get().percent {
                // The number to the icon's left, a little smaller.
                let small = self.kit.format((TEXT - 1.0) * s, DWRITE_FONT_WEIGHT_NORMAL)?;
                let (l, tw) = self.kit.text(&format!("{}%", p.percent), &small, 100.0 * s, h)?;
                right.push((Slot::Battery, Some(l), icon(26.0) + tw + 3.0 * s));
            } else {
                right.push((Slot::Battery, None, icon(26.0)));
            }
        }
        right.push((Slot::Wifi, None, icon(17.0)));
        if let Some(t) = timer {
            let (l, _) = word(&t)?;
            // As wide whatever the digits, so nothing jumps each second.
            let wide = word(&t.replace(|c: char| c.is_ascii_digit(), "0"))?.1;
            right.push((Slot::Timer, Some(l), icon(15.0) + wide + 4.0 * s));
        }
        // Background apps: as many as there's room for beside the menus, the
        // arrow and all others behind it.
        let one = icon(16.0);
        let taken = |v: &[(Slot, Option<IDWriteTextLayout>, f32)]| v.iter().map(|x| x.2).sum::<f32>();
        let room = w - taken(&left) - taken(&right) - (2.0 * EDGE + GAP) * s - icon(ARROW);
        let (shown, behind) = divide(&self.extras, (room / one).max(0.0) as usize);
        // The first is the leftmost.
        right.extend(shown.iter().rev().map(|e| (Slot::Extra(e.id), None, one)));
        if !behind.is_empty() {
            right.push((Slot::More, None, icon(ARROW)));
        }
        self.behind = behind;
        let mut drawn: Vec<(Slot, Option<IDWriteTextLayout>, f32, f32)> = Vec::new();
        let mut x = EDGE * s;
        for (slot, l, sw) in left {
            drawn.push((slot, l, x, sw));
            x += sw;
        }
        let mut x = w - EDGE * 0.4 * s;
        for (slot, l, sw) in right {
            x -= sw;
            drawn.push((slot, l, x, sw));
        }
        self.slots = drawn.iter().map(|d| (d.0, d.2, d.3)).collect();
        self.say_where();
        let surface = self.kit.surface(w, h)?;
        let (net, power, open) = (self.net, self.power, self.open);
        let tone = if self.dark_text { 0.0 } else { 1.0 };
        paint(&surface, |dc| unsafe {
            let colour = rgba(tone, tone, tone, if tone == 0.0 { 0.88 } else { 0.98 });
            let ink = dc.CreateSolidColorBrush(&colour, None)?;
            let faint = dc.CreateSolidColorBrush(&rgba(tone, tone, tone, 0.38), None)?;
            let hot = dc.CreateSolidColorBrush(&rgba(tone, tone, tone, if tone == 0.0 { 0.12 } else { 0.24 }), None)?;
            for (slot, text, x, sw) in &drawn {
                if open == Some(*slot) {
                    let r = HOT_H / 2.0 * s;
                    let rect = D2D_RECT_F { left: *x, top: h / 2.0 - r, right: x + sw, bottom: h / 2.0 + r };
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: r, radiusY: r }, &hot);
                }
                let (cx, cy) = (x + sw / 2.0, h / 2.0);
                match slot {
                    Slot::Tide => waves(dc, &ink, cx, cy, s)?,
                    Slot::Wifi => network_icon(dc, &ink, &faint, cx, cy, s, net)?,
                    Slot::Battery => {
                        if let Some(l) = text {
                            dc.DrawTextLayout(D2D_POINT_2F { x: (x + ICON_PAD * s).round(), y: 0.0 }, l, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        }
                        battery_icon(dc, &ink, &faint, x + sw - (ICON_PAD + 13.0) * s, cy, s, power.unwrap_or(Power { percent: 0, charging: false }))?
                    }
                    Slot::Search => {
                        let r = 4.8 * s;
                        let (x, y) = (cx - 1.3 * s, cy - 1.3 * s);
                        dc.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r, radiusY: r }, &ink, 1.6 * s, None);
                        let d = r * 0.7071 + 0.6 * s;
                        dc.DrawLine(D2D_POINT_2F { x: x + d, y: y + d }, D2D_POINT_2F { x: x + d + 3.4 * s, y: y + d + 3.4 * s }, &ink, 1.9 * s, None);
                    }
                    Slot::Controls => controls_icon(dc, &ink, cx, cy, s),
                    Slot::Extra(id) => {
                        if let Some(e) = shown.iter().find(|e| e.id == *id) {
                            small_icon(dc, &e.picture, cx, cy, 16.0 * s, &colour)?;
                        }
                    }
                    Slot::More => {
                        let (across, down) = (4.2 * s, 2.2 * s);
                        for side in [-1.0f32, 1.0] {
                            dc.DrawLine(D2D_POINT_2F { x: cx + side * across, y: cy - down }, D2D_POINT_2F { x: cx - side * 0.35 * s, y: cy + down }, &ink, 1.6 * s, None);
                        }
                    }
                    Slot::Timer => {
                        signs::glyph(dc, Sign::Timer, &ink, x + (ICON_PAD + 7.5) * s, cy, 0.68 * s)?;
                        if let Some(l) = text {
                            dc.DrawTextLayout(D2D_POINT_2F { x: (x + (ICON_PAD + 19.0) * s).round(), y: 0.0 }, l, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
                        }
                    }
                    _ => {
                        if let Some(l) = text {
                            dc.DrawTextLayout(D2D_POINT_2F { x: (x + PAD * s).round(), y: 0.0 }, l, &ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                        }
                    }
                }
            }
            Ok(())
        })?;
        self.content.SetBrush(&self.kit.picture(&surface)?)
    }

    /// Apps may ask where their icon is, to open beside it.
    fn say_where(&self) {
        if self.extras.is_empty() {
            return;
        }
        let place = |slot: Slot| self.slots.iter().find(|x| x.0 == slot).map(|(_, x, w)| RECT { left: self.window.left + *x as i32, top: self.window.top, right: self.window.left + (x + w) as i32, bottom: self.window.bottom });
        let at: Vec<(u32, RECT)> = self.extras.iter().filter_map(|e| Some((e.id, place(Slot::Extra(e.id)).or(place(Slot::More))?))).collect();
        extras::placed(&at);
    }

    fn slot_at(&self, x: f32) -> Option<Slot> {
        self.slots.iter().find(|(_, l, w)| x >= *l && x < l + w).map(|s| s.0)
    }

    /// The menu under a title, and where it goes. None: the slot does
    /// something else.
    fn menu(&mut self, slot: Slot) -> Option<(Vec<Row>, Anchor, f32)> {
        self.target = self.front.clone();
        let f = &self.target;
        let staged = self.stage.is_some();
        let rows = match slot {
            Slot::Tide => {
                let taskbar = if crate::taskbar::wanted() { "Show Windows Taskbar" } else { "Hide Windows Taskbar" };
                vec![
                    Row::item("About This PC", cmd::ABOUT),
                    Row::Line,
                    Row::item("System Settings…", cmd::SETTINGS),
                    Row::item("Microsoft Store…", cmd::STORE),
                    Row::Line,
                    Row::item("TIDE Settings…", cmd::TIDE_SETTINGS),
                    Row::item(taskbar, cmd::TASKBAR),
                    Row::item("Quit TIDE", cmd::QUIT_TIDE),
                    Row::Line,
                    Row::item("Force Quit…", cmd::FORCE_QUIT),
                    Row::Line,
                    Row::item("Sleep", cmd::SLEEP),
                    Row::item("Restart…", cmd::RESTART),
                    Row::item("Shut Down…", cmd::SHUT_DOWN),
                    Row::Line,
                    Row::keyed("Lock Screen", cmd::LOCK, "Win+L"),
                    Row::item("Log Out…", cmd::LOG_OUT),
                ]
            }
            Slot::App => {
                let on = |t: String, id| if f.wins.is_empty() { Row::off(t) } else { Row::item(t, id) };
                vec![
                    on(format!("Hide {}", f.name), cmd::HIDE),
                    Row::item("Hide Others", cmd::HIDE_OTHERS),
                    on("Show All".into(), cmd::SHOW_ALL),
                    Row::Line,
                    on(format!("Quit {}", f.name), cmd::QUIT),
                ]
            }
            Slot::File => vec![
                if f.open.is_some() { Row::item("New Window", cmd::NEW_WINDOW) } else { Row::off("New Window") },
                Row::Line,
                if f.hwnd.0 != 0 { Row::keyed("Close Window", cmd::CLOSE, "Alt+F4") } else { Row::off("Close Window") },
            ],
            Slot::Go => FOLDERS.iter().enumerate().map(|(i, (n, _))| Row::item(*n, cmd::GO + i as u32)).collect(),
            Slot::Window => {
                let on = |t: &str, id, keys: &str| if f.hwnd.0 != 0 { Row::keyed(t, id, keys) } else { Row::off(t) };
                let mut rows = vec![
                    on("Minimize", cmd::MINIMIZE, ""),
                    on("Zoom", cmd::ZOOM, "Win+↑"),
                    Row::Line,
                    if f.hwnd.0 != 0 || staged { Row::sub("Move & Resize", places(f.hwnd, staged)) } else { Row::off("Move & Resize") },
                    Row::Line,
                    Row::keyed("Show All Windows", cmd::OVERVIEW, overview_keys()),
                    on("Bring All to Front", cmd::ALL_FRONT, ""),
                ];
                if !f.wins.is_empty() {
                    rows.push(Row::Line);
                    for (i, w) in f.wins.iter().take(12).enumerate() {
                        let title = if staged { format!("Window {}", i + 1) } else { tasks::title(*w) };
                        rows.push(Row::check(title, cmd::WINDOW + i as u32, *w == f.hwnd));
                    }
                }
                rows
            }
            Slot::Wifi => {
                let state = match self.net {
                    Net::Off => "Not connected",
                    Net::Wifi(_) => "Wi-Fi: connected",
                    Net::Wired => "Ethernet: connected",
                };
                vec![Row::off(state), Row::Line, Row::item("Network Settings…", cmd::WIFI)]
            }
            Slot::Battery => {
                let p = self.power?;
                vec![
                    Row::off(format!("Battery: {}%", p.percent)),
                    Row::off(if p.charging { "Power source: power adapter" } else { "Power source: battery" }),
                    Row::Line,
                    Row::item("Battery Settings…", cmd::BATTERY),
                ]
            }
            Slot::Timer => {
                let label = timer::left()?.1;
                vec![
                    Row::off(if label.is_empty() { "Timer".into() } else { label }),
                    Row::Line,
                    Row::item("Add 1 Minute", cmd::MINUTE),
                    Row::item("Add 5 Minutes", cmd::MINUTES),
                    Row::Line,
                    Row::item("Stop Timer", cmd::STOP),
                ]
            }
            Slot::More => {
                extras::prune();
                let newest = |e: &Extra| self.extras.iter().find(|n| n.id == e.id).unwrap_or(e).clone();
                let mut rows: Vec<Row> = self.behind.iter().map(newest).map(|e| Row::icon(e.name.clone(), cmd::EXTRA + e.id, e.picture.clone())).collect();
                rows.extend([Row::Line, Row::item("Menu Bar Settings…", cmd::BAR_SETTINGS)]);
                rows
            }
            Slot::Search | Slot::Controls | Slot::Clock | Slot::Extra(_) => return None,
        };
        let (_, x, _) = *self.slots.iter().find(|(s, _, _)| *s == slot)?;
        self.open = Some(slot);
        self.paint();
        let at = Anchor::Below(self.window.left + x as i32, self.window.bottom + (3.0 * self.scale) as i32);
        Some((rows, at, self.scale))
    }
}

/// Which icons stand in the bar when there's room for `most`, and which are
/// behind the arrow.
fn divide(all: &[Extra], most: usize) -> (Vec<Extra>, Vec<Extra>) {
    let (mut shown, mut behind): (Vec<Extra>, Vec<Extra>) = all.iter().cloned().partition(|e| e.kept);
    if shown.len() > most {
        let rest = shown.split_off(most);
        behind.splice(0..0, rest);
    }
    (shown, behind)
}

/// TIDE's mark: three waves.
unsafe fn waves(dc: &ID2D1DeviceContext, ink: &ID2D1SolidColorBrush, cx: f32, cy: f32, s: f32) -> Result<()> {
    let factory: ID2D1Factory = dc.GetFactory()?;
    let round = factory.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() }, None)?;
    for row in [-1.0f32, 0.0, 1.0] {
        let y = cy + row * 4.3 * s;
        let half = 6.4 * s;
        let up = 2.6 * s;
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let p = |x: f32, y: f32| D2D_POINT_2F { x, y };
        sink.BeginFigure(p(cx - half, y + up * 0.35), D2D1_FIGURE_BEGIN_HOLLOW);
        // One long swell: up, then down.
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(cx - half * 0.55, y - up), point2: p(cx - half * 0.35, y - up), point3: p(cx, y) });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(cx + half * 0.35, y + up), point2: p(cx + half * 0.55, y + up), point3: p(cx + half, y - up * 0.35) });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        dc.DrawGeometry(&path, ink, 1.7 * s, &round);
    }
    Ok(())
}

/// The Wi-Fi fan: a dot and two arcs, those out of reach faint. On a cable,
/// two arrows; off, all faint.
pub unsafe fn network_icon(dc: &ID2D1DeviceContext, ink: &ID2D1SolidColorBrush, faint: &ID2D1SolidColorBrush, cx: f32, cy: f32, s: f32, net: Net) -> Result<()> {
    let p = |x: f32, y: f32| D2D_POINT_2F { x, y };
    if net == Net::Wired {
        // Two chevrons and dots, as macOS shows Ethernet.
        for side in [-1.0f32, 1.0] {
            dc.DrawLine(p(cx + side * 4.0 * s, cy - 4.0 * s), p(cx + side * 7.6 * s, cy), ink, 1.5 * s, None);
            dc.DrawLine(p(cx + side * 7.6 * s, cy), p(cx + side * 4.0 * s, cy + 4.0 * s), ink, 1.5 * s, None);
        }
        for i in [-1.0f32, 0.0, 1.0] {
            dc.FillEllipse(&D2D1_ELLIPSE { point: p(cx + i * 3.2 * s, cy), radiusX: 1.0 * s, radiusY: 1.0 * s }, ink);
        }
        return Ok(());
    }
    let reach = match net {
        Net::Wifi(n) => n as i32,
        _ => -1,
    };
    let factory: ID2D1Factory = dc.GetFactory()?;
    let base = cy + 5.2 * s;
    // A wedge 90 degrees wide, cut by two gaps.
    for (i, (r0, r1)) in [(0.0f32, 3.6f32), (5.0, 7.7), (9.1, 11.8)].into_iter().enumerate() {
        let k = std::f32::consts::FRAC_1_SQRT_2;
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let (a, b) = (r0 * s, r1 * s);
        sink.BeginFigure(p(cx - a * k, base - a * k), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(p(cx - b * k, base - b * k));
        sink.AddArc(&D2D1_ARC_SEGMENT { point: p(cx + b * k, base - b * k), size: D2D_SIZE_F { width: b, height: b }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL });
        sink.AddLine(p(cx + a * k, base - a * k));
        if a > 0.0 {
            sink.AddArc(&D2D1_ARC_SEGMENT { point: p(cx - a * k, base - a * k), size: D2D_SIZE_F { width: a, height: a }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        dc.FillGeometry(&path, if i as i32 <= reach { ink } else { faint }, None);
    }
    Ok(())
}

/// macOS's battery: a faint shell, a solid level, a bolt while plugged in.
unsafe fn battery_icon(dc: &ID2D1DeviceContext, ink: &ID2D1SolidColorBrush, faint: &ID2D1SolidColorBrush, cx: f32, cy: f32, s: f32, power: Power) -> Result<()> {
    let (w, h) = (22.0 * s, 11.4 * s);
    let (l, t) = (cx - w / 2.0 - 1.0 * s, cy - h / 2.0);
    let round = |rect: D2D_RECT_F, r: f32| D2D1_ROUNDED_RECT { rect, radiusX: r, radiusY: r };
    dc.DrawRoundedRectangle(&round(D2D_RECT_F { left: l, top: t, right: l + w, bottom: t + h }, 3.6 * s), faint, 1.0 * s, None);
    dc.FillRoundedRectangle(&round(D2D_RECT_F { left: l + w + 1.2 * s, top: cy - 2.0 * s, right: l + w + 2.7 * s, bottom: cy + 2.0 * s }, 0.8 * s), faint);
    let gap = 1.8 * s;
    let full = w - 2.0 * gap;
    let level = (full * power.percent as f32 / 100.0).max(1.5 * s);
    let red = dc.CreateSolidColorBrush(&rgba(1.0, 0.27, 0.23, 1.0), None)?;
    let fill = if power.percent <= 10 && !power.charging { &red } else { ink };
    dc.FillRoundedRectangle(&round(D2D_RECT_F { left: l + gap, top: t + gap, right: l + gap + level, bottom: t + h - gap }, 2.2 * s), fill);
    if power.charging {
        let factory: ID2D1Factory = dc.GetFactory()?;
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let m = l + w / 2.0;
        let p = |x: f32, y: f32| D2D_POINT_2F { x: m + x * s, y: cy + y * s };
        sink.BeginFigure(p(1.6, -7.2), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&[p(-4.0, 1.0), p(-0.4, 1.0), p(-1.6, 7.2), p(4.0, -1.2), p(0.4, -1.2)]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        // Cut out of the level, then drawn.
        dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
        let none = dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.0), None)?;
        dc.DrawGeometry(&path, &none, 2.0 * s, None);
        dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
        dc.FillGeometry(&path, ink, None);
    }
    Ok(())
}

/// Control Centre's two switches.
unsafe fn controls_icon(dc: &ID2D1DeviceContext, ink: &ID2D1SolidColorBrush, cx: f32, cy: f32, s: f32) {
    let (w, h) = (14.0 * s, 5.4 * s);
    for (row, right) in [(-1.0f32, false), (1.0, true)] {
        let y = cy + row * 3.6 * s;
        let rect = D2D_RECT_F { left: cx - w / 2.0, top: y - h / 2.0, right: cx + w / 2.0, bottom: y + h / 2.0 };
        let track = D2D1_ROUNDED_RECT { rect, radiusX: h / 2.0, radiusY: h / 2.0 };
        let knob = if right { cx + w / 2.0 - h / 2.0 } else { cx - w / 2.0 + h / 2.0 };
        let point = D2D_POINT_2F { x: knob, y };
        dc.DrawRoundedRectangle(&track, ink, 1.2 * s, None);
        dc.FillEllipse(&D2D1_ELLIPSE { point, radiusX: h / 2.0, radiusY: h / 2.0 }, ink);
    }
}

/// Press Win+`key`, as Windows' own quick settings and notification centre
/// open only that way (or from the taskbar).
pub fn win_plus(key: VIRTUAL_KEY) {
    if crate::only_staged("press Win and a key") {
        return;
    }
    let one = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } },
    };
    let keys = [one(VK_LWIN, false), one(key, false), one(key, true), one(VK_LWIN, true)];
    unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) };
}

/// A slot was pressed (or, with a menu open, pointed at).
fn act(slot: Slot, pressed: bool) {
    let open = with(|b| b.open).flatten();
    if menu::is_open() && open == Some(slot) {
        if pressed {
            menu::close(true);
        }
        return;
    }
    match with(|b| b.menu(slot)).flatten() {
        Some((rows, at, scale)) => {
            menu::open(rows, at, scale, on_pick);
            // Closing the last one cleared it.
            with(|b| {
                b.open = Some(slot);
                b.paint();
            });
        }
        None if pressed && slot == Slot::Controls => crate::control::toggle(),
        None if pressed => {
            menu::close(true);
            if with(|b| b.stage.is_some()).unwrap_or(true) {
                return;
            }
            match slot {
                Slot::Search => crate::toggle_search(),
                Slot::Clock => win_plus(VK_N),
                _ => {}
            }
        }
        None => {}
    }
}

/// An icon is pressed, or let go. It's lit meanwhile.
fn hold(what: Option<(u32, Button)>) {
    let had = with(|b| {
        let had = b.held;
        if had != what {
            b.held = what;
            b.open = what.map(|h| Slot::Extra(h.0));
            b.paint();
        }
        (b.hwnd, had)
    });
    if let Some((hwnd, had)) = had {
        unsafe {
            if what.is_some() {
                // So it's heard of wherever the button comes up.
                SetCapture(hwnd);
            } else if had.is_some() && GetCapture() == hwnd {
                ReleaseCapture();
            }
        }
    }
}

/// Control Center opened or closed: its button stays lit meanwhile.
pub fn controls_open(on: bool) {
    with(|b| {
        if on || b.open == Some(Slot::Controls) {
            b.open = on.then_some(Slot::Controls);
            b.paint();
        }
    });
}

/// The middle of Control Center's button, desktop px across.
pub fn controls_at() -> Option<i32> {
    with(|b| b.slots.iter().find(|s| s.0 == Slot::Controls).map(|(_, x, w)| b.window.left + (x + w / 2.0) as i32)).flatten()
}

/// The timer started, stopped or got more time.
pub fn ticked() {
    with(|b| {
        b.paint();
        next_tick(b.hwnd);
    });
}

/// Ask, then do it.
pub fn ask_first(how: power::End) {
    match how {
        power::End::Restart => ask("Restart your PC now?", "Restart", cmd::RESTART),
        power::End::ShutDown => ask("Shut down your PC now?", "Shut Down", cmd::SHUT_DOWN),
        power::End::LogOut => ask("Log out now?", "Log Out", cmd::LOG_OUT),
    }
}

/// "Are you sure?", in the middle of the screen.
fn ask(question: &str, yes: &str, id: u32) {
    let (m, scale) = dockwin::main_display();
    let at = Anchor::Above((m.left + m.right) / 2, (m.top + m.bottom) / 2);
    let rows = vec![Row::Title(question.into()), Row::Line, Row::item(yes, id + cmd::SURE), Row::item("Cancel", 0)];
    menu::open(rows, at, scale, on_pick);
}

fn on_pick(p: Pick) {
    let Pick::Item(id) = p else {
        if p == Pick::Closed {
            with(|b| {
                b.open = None;
                b.paint();
            });
        }
        return;
    };
    let f = with(|b| b.target.clone()).unwrap_or_default();
    let one = [f.hwnd];
    match id {
        cmd::ABOUT => crate::launch("ms-settings:about".into()),
        cmd::SETTINGS => crate::launch("ms-settings:".into()),
        cmd::STORE => crate::launch("ms-windows-store:".into()),
        cmd::BATTERY => crate::launch("ms-settings:batterysaver".into()),
        cmd::WIFI => crate::launch("ms-settings:network".into()),
        cmd::FORCE_QUIT => crate::launch("taskmgr.exe".into()),
        cmd::TIDE_SETTINGS => crate::settings::open(crate::settings::GENERAL),
        cmd::TASKBAR => dockwin::set_taskbar(!crate::taskbar::wanted()),
        cmd::QUIT_TIDE if !crate::only_staged("quit TIDE") => crate::quit(),
        cmd::SLEEP => power::sleep(),
        cmd::LOCK => power::lock(),
        cmd::RESTART => ask_first(power::End::Restart),
        cmd::SHUT_DOWN => ask_first(power::End::ShutDown),
        cmd::LOG_OUT => ask_first(power::End::LogOut),
        cmd::MINUTE => timer::add(60),
        cmd::MINUTES => timer::add(300),
        cmd::STOP => timer::stop(),
        cmd::BAR_SETTINGS => crate::settings::open(crate::settings::MENU_BAR),
        id if id >= cmd::EXTRA => extras::click(id - cmd::EXTRA, if menu::by_right() { Button::Right } else { Button::Left }),
        x if x == cmd::RESTART + cmd::SURE => power::end(power::End::Restart),
        x if x == cmd::SHUT_DOWN + cmd::SURE => power::end(power::End::ShutDown),
        x if x == cmd::LOG_OUT + cmd::SURE => power::end(power::End::LogOut),
        cmd::HIDE => dockwin::hide_windows(&f.wins),
        cmd::HIDE_OTHERS => {
            dockwin::hide_windows(&dockwin::other_windows(&f.wins));
        }
        cmd::SHOW_ALL => tasks::show_all(&f.wins),
        cmd::QUIT => tasks::quit(&f.wins),
        cmd::NEW_WINDOW => {
            if let Some(t) = f.open {
                crate::launch(t);
            }
        }
        cmd::CLOSE => tasks::quit(&one),
        cmd::MINIMIZE => tasks::minimize(&one),
        cmd::ZOOM => tasks::zoom(f.hwnd),
        cmd::OVERVIEW => crate::overview::open(None),
        cmd::ALL_FRONT => tasks::bring_forward(&f.wins),
        id if id >= cmd::WINDOW => {
            if let Some(w) = f.wins.get((id - cmd::WINDOW) as usize) {
                tasks::restore(*w);
            }
        }
        id if (cmd::PLACE..cmd::GO).contains(&id) => crate::snap::put(f.hwnd, (id - cmd::PLACE) as usize),
        id if id >= cmd::GO => {
            if let Some((_, target)) = FOLDERS.get((id - cmd::GO) as usize) {
                crate::launch(target.to_string());
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // What's in front stays so: Search, clicked shut by its icon, would
        // have closed by itself first, and then come up again.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => {
            let (x, _) = crate::mouse(lparam);
            let slot = with(|b| b.slot_at(x)).flatten();
            let (button, twice) = match msg {
                WM_LBUTTONDOWN => (Button::Left, false),
                WM_LBUTTONDBLCLK => (Button::Left, true),
                WM_RBUTTONDOWN => (Button::Right, false),
                WM_RBUTTONDBLCLK => (Button::Right, true),
                WM_MBUTTONDOWN => (Button::Middle, false),
                _ => (Button::Middle, true),
            };
            if let Some(Slot::Extra(id)) = slot {
                crate::put_search_away();
                crate::control::close(true);
                menu::close(true);
                hold(Some((id, button)));
                extras::press(id, button, if twice { Press::Double } else { Press::Down });
                return LRESULT(0);
            }
            if button == Button::Middle || (button == Button::Right && slot != Some(Slot::More)) {
                return LRESULT(0);
            }
            if slot != Some(Slot::Search) {
                crate::put_search_away();
            }
            if slot != Some(Slot::Controls) {
                crate::control::close(true);
            }
            match slot {
                Some(slot) => act(slot, true),
                None => menu::close(true),
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let button = match msg {
                WM_LBUTTONUP => Button::Left,
                WM_RBUTTONUP => Button::Right,
                _ => Button::Middle,
            };
            if let Some((id, _)) = with(|b| b.held).flatten().filter(|h| h.1 == button) {
                let (x, y) = crate::mouse(lparam);
                let over = with(|b| b.slot_at(x) == Some(Slot::Extra(id)) && y >= 0.0 && y < (b.window.bottom - b.window.top) as f32).unwrap_or(false);
                hold(None);
                if over {
                    extras::press(id, button, Press::Up);
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            hold(None);
            LRESULT(0)
        }
        WM_BAR_EXTRAS => {
            SetTimer(hwnd, EXTRAS_TIMER, EXTRAS_MS, None);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == EXTRAS_TIMER => {
            let _ = KillTimer(hwnd, EXTRAS_TIMER);
            with(|b| {
                b.look_at_extras();
                b.paint();
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // With one menu open, pointing at another title opens that one.
            let (x, _) = crate::mouse(lparam);
            crate::control::warm();
            if menu::is_open() {
                if let Some((slot, Some(open))) = with(|b| (b.slot_at(x), b.open)) {
                    if let Some(slot) = slot.filter(|s| *s != open) {
                        act(slot, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_BAR_NEWS => {
            if wparam.0 == ABN_POSCHANGED && with(|b| b.stage.is_none()).unwrap_or(false) {
                ask_for_room(hwnd);
            }
            LRESULT(0)
        }
        WM_BAR_ROOM => {
            let room = ROOM.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(r) = room {
                with(|b| b.stand_at(r));
                under_float(hwnd);
            }
            LRESULT(0)
        }
        WM_BAR_LIGHT => {
            let light = wparam.0 as f32 / 1000.0;
            with(|b| {
                b.dark_text = light > BRIGHT;
                b.paint();
            });
            info!("menu bar: the wallpaper is {light:.2} bright up there");
            LRESULT(0)
        }
        WM_BAR_NET_IS => {
            with(|b| {
                b.net = Net::from_code(wparam.0);
                b.paint();
            });
            LRESULT(0)
        }
        WM_BAR_NET | WM_POWERBROADCAST => {
            with(|b| {
                b.look_at_system();
                b.paint();
            });
            LRESULT(1)
        }
        WM_BAR_TEST => {
            let slot = with(|b| b.slots.get(wparam.0).map(|s| s.0)).flatten();
            if let Some(slot) = slot {
                act(slot, true);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            next_tick(hwnd);
            let minute = !(prefs::get().seconds || timer::running()) || GetLocalTime().wSecond == 0;
            with(|b| {
                if minute || b.stage.is_some() {
                    b.look_at_system();
                } else {
                    b.clock = clock(&prefs::get());
                }
                b.paint();
            });
            if minute {
                under_float(hwnd);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            with(|b| {
                b.painted = None;
                b.place();
            });
            refresh_look();
            under_float(hwnd);
            info!("menu bar: the display changed");
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_windows_order() {
        assert_eq!(date_format("dd-MM-yyyy"), "ddd d MMM");
        assert_eq!(date_format("M/d/yyyy"), "ddd MMM d");
        assert_eq!(date_format("yyyy-MM-dd"), "ddd MMM d");
    }

    #[test]
    fn the_strip_is_found_in_a_picture_that_fills_the_screen() {
        // Same shape: the top.
        let (a, b) = strip_rows((3840.0, 2400.0), (1920.0, 1200.0), 30.0);
        assert!(a.abs() < 1e-6 && (b - 0.025).abs() < 1e-6);
        // A square picture on a wide screen: cut at the top and bottom.
        let (a, b) = strip_rows((1000.0, 1000.0), (2000.0, 1000.0), 100.0);
        assert!((a - 0.25).abs() < 1e-6 && (b - 0.30).abs() < 1e-6);
    }

    #[test]
    fn icons_without_room_go_behind_the_arrow() {
        let e = |id, kept| Extra { id, kept, ..Extra::blank() };
        let all = [e(1, true), e(2, false), e(3, true), e(4, true)];
        let ids = |v: &[Extra]| v.iter().map(|e| e.id).collect::<Vec<_>>();
        let (shown, behind) = divide(&all, 9);
        assert_eq!((ids(&shown), ids(&behind)), (vec![1, 3, 4], vec![2]));
        let (shown, behind) = divide(&all, 2);
        assert_eq!((ids(&shown), ids(&behind)), (vec![1, 3], vec![4, 2]));
        assert_eq!(divide(&all, 0).1.len(), 4);
    }

    #[test]
    fn signal_arcs() {
        assert_eq!((arcs(0), arcs(1), arcs(3), arcs(5)), (0, 0, 1, 2));
        for n in [Net::Off, Net::Wired, Net::Wifi(0), Net::Wifi(2)] {
            assert_eq!(Net::from_code(n.code()), n);
        }
    }

    #[test]
    fn a_wallpaper_can_be_read_whole() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Some(f) = wallpaper_file() {
            let (px, w, h) = wallpaper(&f, 960).unwrap();
            assert!(w <= 960 && px.len() == (w * h * 4) as usize);
        }
    }

    #[test]
    fn a_wallpaper_can_be_read() {
        // Whatever this PC's is: a real reading, not a failed one.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        assert!((0.0..=1.0).contains(&wallpaper_brightness((1920, 1200), 31.0)));
    }

    /// `cargo test -- --ignored --nocapture times`: how long the pieces of
    /// starting take, showing nothing.
    #[test]
    #[ignore]
    fn times_of_starting() {
        use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT};
        let mut t = std::time::Instant::now();
        let mut mark = |what: &str| {
            println!("{what}: {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
            t = std::time::Instant::now();
        };
        unsafe {
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA }).unwrap();
            let device = lens::create_device().unwrap();
            mark("direct3d");
            let kit = Kit::new(&device).unwrap();
            mark("kit");
            let palette = crate::bar::Palette::new(true, Default::default());
            menu::start(&kit, palette, None).unwrap();
            mark("menu window");
            let f = kit.format(14.0, DWRITE_FONT_WEIGHT_NORMAL).unwrap();
            kit.text("Hello", &f, 300.0, 30.0).unwrap();
            mark("first text");
            kit.text("Hello again", &f, 300.0, 30.0).unwrap();
            mark("next text");
            let _l = lens::Lens::new(&kit.compositor, HWND(0), 0).unwrap();
            mark("first lens");
            let _m = lens::Lens::new(&kit.compositor, HWND(0), 0).unwrap();
            mark("next lens");
            tasks::windows();
            mark("open windows");
            wallpaper_brightness((1920, 1200), 31.0);
            mark("wallpaper");
            network();
            mark("network");
        }
        // See `end`: the usual clean-up stalls.
        crate::end();
    }
}
