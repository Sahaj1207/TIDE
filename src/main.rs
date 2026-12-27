//! TIDE: a Mac-style launcher for Windows.
//!
//! One hidden window stays ready; Alt+Space shows it in the same frame,
//! with the text field focused. Typing finds apps, Settings pages, sums
//! and web searches (search.rs); arrows choose, Enter opens. Esc clears
//! the text, then closes; clicking elsewhere closes. Mac glass comes from
//! FLOAT's renderer (lens.rs).
//!
//! Running tide.exe again talks to the running copy:
//!   tide                 show or hide the bar
//!   tide --show | --hide | --quit
//!   tide --type "text"   type into the bar (for tests: no real keyboard)
//!   tide --key NAME      press a key in the bar: esc, enter, left, right,
//!                        up, down, home, end, back, del, selectall,
//!                        wordleft, undo, quicklook, actions, reveal
//!   tide --dock-hover N  put a pretend pointer over the Dock's tile N (2.5:
//!                        between the third and fourth); --dock-leave takes
//!                        it away; --dock-bounce N, --dock-attention N and
//!                        --dock-press N (-1 lets go) show those, for tests;
//!                        --dock-menu N opens its menu (-1: the Dock's own),
//!                        --dock-settings N the Settings window's Nth section,
//!                        --dock-show N slides a hidden Dock in; --dock-lift N, --dock-carry N,
//!                        --dock-away and --dock-drop drag an icon
//!   tide --bar-menu N    open the menu of the Menu Bar's Nth item, for tests
//!   tide --set NAME V    change a setting (prefs.rs has their names): a
//!                        number, on or off, or a choice's place from 0
//! Starting options:
//!   --stage              draw over a stand-in desktop (glass visible in screenshots)
//!   --bench N            open and close N times, then log the timings
//!   --light              light appearance for the stage
//!   --query TEXT         start with TEXT typed
//!   --slow               motion at an eighth of the speed
//!   --no-dock            without the Dock
//!   --taskbar hide|show  hide Windows' taskbar while the Dock runs, or not

#![windows_subsystem = "windows"]

mod actions;
mod banner;
mod bar;
mod beam;
mod calc;
mod chosen;
mod clips;
mod commands;
mod control;
mod deskicons;
mod dock;
mod dockwin;
mod drag;
mod drops;
mod extras;
mod files;
mod float;
mod glass;
mod guard;
mod helper;
mod index;
mod keys;
mod kit;
mod lens;
mod log;
mod login;
mod look;
mod menu;
mod menubar;
mod net;
mod overview;
mod phonedrop;
mod power;
mod prefs;
mod qr;
mod preview;
mod rank;
mod screen;
mod search;
mod settings;
mod shade;
mod sight;
mod signs;
mod snap;
mod spring;
mod stage;
mod standin;
mod style;
mod switcher;
mod system;
mod taskbar;
mod tasks;
mod text;
mod timer;
mod welcome;
mod widgets;
mod zip;

use std::cell::RefCell;
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, HMONITOR, LOGFONTW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("TIDE.Bar");
const WM_TOGGLE: u32 = WM_APP + 1;
const WM_LENS: u32 = WM_APP + 2;
const WM_HIDDEN: u32 = WM_APP + 3;
const WM_ACCESS: u32 = WM_APP + 4;
const WM_CLOSE_BAR: u32 = WM_APP + 5;
const WM_SHOW_BAR: u32 = WM_APP + 6;
const WM_QUIT_TIDE: u32 = WM_APP + 7;
/// A key from `tide --key`: wparam = virtual key, lparam bit 0 = Ctrl, bit 1 = Shift.
const WM_TEST_KEY: u32 = WM_APP + 8;
/// The app index is ready: lparam = Box<Vec<index::Item>>.
const WM_INDEX: u32 = WM_APP + 9;
/// An icon is ready: lparam = Box<index::Pixels>.
const WM_ICON: u32 = WM_APP + 10;
/// Files found: lparam = Box<files::Found>.
const WM_FILES: u32 = WM_APP + 11;
/// A file's facts for the preview card arrived (`Box<preview::Preview>`).
const WM_PREVIEW: u32 = WM_APP + 12;
/// The display is about to show a new frame: move the glass on.
const WM_FRAME: u32 = WM_APP + 13;
/// Every window at once, or back.
const WM_OVERVIEW: u32 = WM_APP + 14;
/// The front window takes a place (`snap::SPOTS`).
const WM_SNAP: u32 = WM_APP + 15;
/// Do what was chosen (`App::after`) and stay open.
const WM_AFTER: u32 = WM_APP + 16;
/// Something was copied.
const WM_CLIPS: u32 = WM_APP + 17;
/// Show the welcome: wparam 1 at the first start.
const WM_WELCOME: u32 = WM_APP + 18;
/// The graphics card's driver was reset (lens.rs).
const WM_GLASS_LOST: u32 = WM_APP + 19;
/// The wallpaper's colour is another one (shade.rs). 20 is `keys::WM_KEYS`.
const WM_SHADE: u32 = WM_APP + 21;
/// Phone Drop: opened or closed, and more on the stage (`phonedrop::test`).
const WM_PHONE: u32 = WM_APP + 22;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The PC's own values are looked at again after this long.
const VALUES_AFTER_S: u64 = 20;
/// The chosen thing's picture in the Clipboard view's card, logical px.
const CARD_CLIP: f32 = 268.0;
/// The preview card's picture, logical px.
const CARD_IMAGE: f32 = 128.0;
const CARD_ICON: f32 = 96.0;
/// Apps installed since are found when the bar opens after this long.
const REINDEX_AFTER_S: u64 = 5 * 60;
const HOTKEY: i32 = 1;
/// Every window, and the front app's.
const OVERVIEW_KEYS: [i32; 2] = [2, 3];
/// Left, right, up, down, Enter, Backspace: window places.
const SNAP_KEYS: [i32; 6] = [10, 11, 12, 13, 14, 15];
const BENCH_TIMER: usize = 2;
/// Stops the capture once the bar has been closed for a while.
const COOL_TIMER: usize = 3;
/// Opens anyway if Mac glass is slow to arrive.
const APPEAR_TIMER: usize = 4;
/// What Search kept to be quick goes after this long closed.
const TIDY_TIMER: usize = 5;
/// Mac glass tries again after a driver reset.
const GLASS_TIMER: usize = 6;
const TIDY_MS: u32 = 3000;
/// How long the capture stays ready after the bar closes, so reopening is
/// instant. While the bar is hidden nothing is drawn.
const KEEP_WARM_MS: u32 = 60 * 1000;
/// The longest a cold open waits for its first Mac glass frame.
const APPEAR_WAIT_MS: u32 = 80;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Hidden,
    Shown,
    Hiding,
}

/// Timings for one opening, ms after the key.
#[derive(Default, Clone, Copy)]
struct Opening {
    work: f32,
    glass: Option<f32>,
}

struct Bench {
    left: u32,
    openings: Vec<Opening>,
}

/// What to do once the bar is away and the app before has the keyboard.
enum After {
    Do(commands::Do),
    Paste,
    /// Send this file or folder to a phone.
    Phone(String),
}

struct App {
    hwnd: HWND,
    bar: bar::Bar,
    lens: Option<lens::Lens>,
    /// What everything but the glass is drawn with.
    kit: kit::Kit,
    field: text::Field,
    state: State,
    generation: usize,
    /// Where focus goes back to when the bar closes.
    previous: HWND,
    /// The window on the desktop, px.
    window: RECT,
    scale: f32,
    stage: Option<stage::Stage>,
    high_surrogate: Option<u16>,
    dragging: bool,
    opened_at: Option<Instant>,
    opening: Opening,
    bench: Option<Bench>,
    motion: bool,
    /// The bar is shown but waits for its first Mac glass frame to fade in.
    waiting_for_glass: bool,
    items: Vec<index::Item>,
    indexed_at: Option<Instant>,
    usage: index::Usage,
    worker: index::Worker,
    /// The default browser's program, for the web search's icon.
    browser: Option<String>,
    results: search::Results,
    file_search: files::FileSearch,
    /// Files from the index, and the search they were found for.
    files: Vec<files::FileHit>,
    files_for: Option<String>,
    /// What's looked through, and what the results are for.
    view: search::View,
    searched: Option<(search::View, String)>,
    after: Option<After>,
    /// Choosing a quick key: for what (its key and name), and what was
    /// typed before.
    naming: Option<(String, String, text::Field)>,
    /// The view button pointed at.
    hot: Option<usize>,
    /// When the PC's own values were last asked for.
    valued: Option<Instant>,
    selected: usize,
    /// Icons asked for and not yet back.
    asked: std::collections::HashSet<(index::Icon, u32)>,
    /// Quick Look: the preview card beside the results (Ctrl+Y), and
    /// beside what was copied.
    quick_look: bool,
    clip_look: bool,
    preview: preview::Loader,
    /// The chosen file's facts, once read.
    facts: Option<preview::Preview>,
    /// The actions menu (Ctrl+K): what it offers and which is chosen.
    menu: Option<(Vec<actions::Action>, usize)>,
    /// Frames, one per screen refresh, while the glass is moving.
    pump: Pump,
    last_frame: Instant,
    frames: u32,
    frame_work: f32,
    /// The pointer's last position on screen, so a list appearing or
    /// changing under a still pointer doesn't move the selection.
    mouse_at: POINT,
    pressed_row: Option<usize>,
}

thread_local! {
    static APP: RefCell<Option<App>> = RefCell::new(None);
}

/// Run `f` on the app, unless it's already in use further up the stack
/// (Windows calls back into the window procedure from inside some calls).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        slot.as_mut().map(f)
    })
}

fn post(hwnd: HWND, msg: u32) {
    unsafe {
        PostMessageW(hwnd, msg, WPARAM(0), LPARAM(0));
    }
}

/// Windows' app theme: dark unless "AppsUseLightTheme" is 1.
fn dark_theme() -> bool {
    let mut value = 0u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
        .is_ok()
    };
    !(ok && value == 1)
}

fn ui_settings() -> (windows::UI::Color, bool) {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let fallback = windows::UI::Color { A: 255, R: 0, G: 120, B: 212 };
    match UISettings::new() {
        Ok(s) => {
            let accent = s.GetColorValue(UIColorType::Accent).unwrap_or(fallback);
            let motion = s.AnimationsEnabled().unwrap_or(true) && prefs::get().motion != 2;
            (accent, motion)
        }
        Err(_) => (fallback, prefs::get().motion != 2),
    }
}

/// Open the search bar, or close it.
fn toggle_search() {
    if let Some(hwnd) = with_app(|app| app.hwnd) {
        post(hwnd, WM_TOGGLE);
    }
}

/// End the process here and now, with nothing taken apart first.
fn end() -> ! {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    unsafe {
        TerminateProcess(GetCurrentProcess(), guard::exit_code());
    }
    std::process::abort()
}

/// Quit TIDE.
fn quit() {
    if let Some(hwnd) = with_app(|app| app.hwnd) {
        post(hwnd, WM_QUIT_TIDE);
    }
}

/// Quit, and have the guard start TIDE again.
fn start_afresh(why: &str) {
    elog!("TIDE starts again: {why}");
    guard::ask_again();
    quit();
}

/// The colour the user chose, or Windows' accent.
fn accent() -> windows::UI::Color {
    match prefs::get().color as usize {
        0 => ui_settings().0,
        n => {
            let [r, g, b] = if n == prefs::FROM_WALLPAPER as usize { shade::colour() } else { prefs::COLOR_VALUES[n] };
            windows::UI::Color { A: 255, R: r, G: g, B: b }
        }
    }
}

/// App icons look as the settings say from now on.
fn restyle(palette: &bar::Palette) {
    let a = accent();
    if style::use_style(style::Style::new(prefs::get().icons, palette.dark, [a.R, a.G, a.B])) {
        restyle_all();
    }
}

/// Draw every app's icon again.
fn restyle_all() {
    dockwin::restyle();
    switcher::restyle();
    with_app(|app| {
        app.asked.clear();
        app.bar.restyle();
        if app.state == State::Shown {
            app.redraw();
            app.draw_results(false);
        }
    });
}

fn palette(stage_light: Option<bool>) -> bar::Palette {
    let accent = accent();
    let dark = match prefs::get().look {
        1 => false,
        2 => true,
        _ => stage_light.map(|l| !l).unwrap_or_else(dark_theme),
    };
    bar::Palette::new(dark, accent)
}

/// The appearance or the accent colour changed.
fn repaint() {
    let light = with_app(|app| app.stage.as_ref().map(|s| s.light)).flatten();
    let now = palette(light);
    banner::set_palette(now);
    welcome::set_palette(now);
    phonedrop::set_palette(now);
    with_app(|app| {
        let _ = app.bar.set_palette(now);
        if app.state == State::Shown {
            app.redraw();
            app.render_glass();
        }
    });
    dockwin::set_palette(now);
    menu::set_palette(now);
    settings::set_palette(now);
    control::set_palette(now);
    overview::set_palette(now);
    switcher::set_palette(now);
    look::set_palette(now);
    widgets::set_palette(now);
    restyle(&now);
    deskicons::follow();
}

/// Use Mac glass where it's allowed and wanted, else Windows' own blur.
fn choose_glass() {
    let Some(staged) = with_app(|app| app.stage.is_some()) else { return };
    use_liquid((staged || lens::available()) && prefs::get().liquid());
}

fn use_liquid(on: bool) {
    dockwin::set_liquid(on);
    menu::set_liquid(on);
    menubar::set_liquid(on);
    control::set_liquid(on);
    banner::set_liquid(on);
    switcher::set_liquid(on);
    look::set_liquid(on);
    welcome::set_liquid(on);
    phonedrop::set_liquid(on);
    with_app(|app| app.set_liquid(on));
}

/// The graphics card's driver was updated or reset, and what Mac glass drew
/// with is gone. Windows' own blur stands in while it starts anew: at once
/// if it can, else a little later, as the driver takes its time.
fn glass_lost(hwnd: HWND, again: u32, test: bool) {
    if again == 0 {
        if lens::card_gone().is_none() && !test {
            // Told twice, and it's back already.
            return;
        }
        elog!("the graphics driver was reset{}: glass starts again", lens::card_gone().map(|e| format!(" ({})", e.message())).unwrap_or_default());
    }
    use_liquid(false);
    screen::close();
    if with_app(|app| unsafe { app.kit.device.GetDeviceRemovedReason() }.is_err()).unwrap_or(false) {
        // Everything else is drawn with this one: nothing left to save.
        return start_afresh("what TIDE draws with is gone");
    }
    choose_glass();
    let wanted = prefs::get().liquid() && with_app(|app| app.stage.is_some() || lens::available()).unwrap_or(false);
    let there = with_app(|app| app.lens.is_some()).unwrap_or(false);
    if wanted && !there && again < 5 {
        GLASS_TRIES.store(again + 1, std::sync::atomic::Ordering::Relaxed);
        unsafe { SetTimer(hwnd, GLASS_TIMER, 400 << again, None) };
    } else if wanted {
        info!("glass is back: {there}");
    }
}

static GLASS_TRIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The settings changed (see `settings::change`).
fn changed(was: prefs::Prefs, p: prefs::Prefs) {
    if was.color != p.color {
        follow_wallpaper();
    }
    if was.look != p.look || was.color != p.color || was.icons != p.icons {
        repaint();
    }
    if was.glass != p.glass {
        choose_glass();
    }
    if was.files != p.files {
        // Search afresh next time.
        with_app(|app| {
            app.searched = None;
            app.files.clear();
            app.files_for = None;
        });
    }
    if was.shortcut != p.shortcut {
        if let Some((hwnd, false)) = with_app(|app| (app.hwnd, app.stage.is_some())) {
            info!("shortcut {}", take_shortcut(hwnd));
        }
    }
    if was.overview != p.overview || was.snap != p.snap {
        if let Some((hwnd, false)) = with_app(|app| (app.hwnd, app.stage.is_some())) {
            take_window_keys(hwnd);
        }
    }
    if was.switcher != p.switcher || was.quick_look != p.quick_look {
        listen();
        switcher::follow();
    }
    if was.corner != p.corner {
        overview::set_corner(p.corner);
    }
    if was.widgets != p.widgets || was.widget != p.widget {
        widgets::follow();
    }
    if was.desk_icons != p.desk_icons {
        deskicons::follow();
    }
    if was.clips != p.clips {
        clips::set_on(p.clips != 0);
    }
}

static ON_STAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A test on the stand-in desktop: nothing real may be read or changed.
pub fn on_stage() -> bool {
    ON_STAGE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Asked by everything that opens, presses or changes something real. On the
/// stage it's only noted, never done: a test can't reach the user's desktop.
pub fn only_staged(what: &str) -> bool {
    if on_stage() {
        info!("stage: would {what}");
    }
    on_stage()
}

/// The PC's own values changed or came in: the actions' names follow.
fn system_news() {
    with_app(|app| {
        let about = |r: &search::Results| r.sections.iter().flat_map(|s| &s.hits).any(|h| matches!(h.action, search::Action::Do(_)));
        if app.state == State::Shown && app.naming.is_none() && (app.view == search::View::Actions || about(&app.results)) {
            app.look_again();
        }
    });
}

/// The shortcut that opens Search now: its place in `prefs::SHORTCUT`, or
/// more than those if none could be had.
static SHORTCUT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

fn shortcut() -> Option<u8> {
    let n = SHORTCUT.load(std::sync::atomic::Ordering::Relaxed);
    ((n as usize) < prefs::SHORTCUT.len()).then_some(n)
}

/// Listen for the shortcut the user chose, or if another app holds it, the
/// first that's free. Says which.
fn take_shortcut(hwnd: HWND) -> String {
    const KEYS: [HOT_KEY_MODIFIERS; 4] = [MOD_ALT, MOD_CONTROL, HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_ALT.0), HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0)];
    let chosen = prefs::get().shortcut as usize;
    unsafe {
        UnregisterHotKey(hwnd, HOTKEY);
    }
    // Alt+Space's stand-in is Win+Alt+Space, then the others.
    let order = [chosen, 2, 3, 0, 1];
    let got = order.into_iter().find(|&i| unsafe { RegisterHotKey(hwnd, HOTKEY, KEYS[i] | MOD_NOREPEAT, VK_SPACE.0 as u32) }.as_bool());
    SHORTCUT.store(got.map_or(u8::MAX, |i| i as u8), std::sync::atomic::Ordering::Relaxed);
    match got {
        Some(i) if i == chosen => prefs::SHORTCUT[i].into(),
        Some(i) => format!("{} ({} is taken by another app)", prefs::SHORTCUT[i], prefs::SHORTCUT[chosen]),
        None => "none (all are taken; run tide.exe to open)".into(),
    }
}

static TAKEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Another app has some of the overview's keys, or the window places'.
fn keys_taken() -> (bool, bool) {
    let t = TAKEN.load(std::sync::atomic::Ordering::Relaxed);
    (t & 1 != 0, t & 2 != 0)
}

/// Listen for the overview's and the window places' keys, as chosen.
fn take_window_keys(hwnd: HWND) {
    let p = prefs::get();
    let mut taken = 0u8;
    unsafe {
        for id in OVERVIEW_KEYS.into_iter().chain(SNAP_KEYS) {
            UnregisterHotKey(hwnd, id);
        }
        let with = match p.overview {
            0 => Some(HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_WIN.0)),
            1 => Some(MOD_CONTROL),
            _ => None,
        };
        if let Some(m) = with {
            for (id, vk) in OVERVIEW_KEYS.into_iter().zip([VK_UP, VK_DOWN]) {
                if !RegisterHotKey(hwnd, id, m | MOD_NOREPEAT, vk.0 as u32).as_bool() {
                    taken |= 1;
                }
            }
        }
        if p.snap {
            for (id, vk) in SNAP_KEYS.into_iter().zip([VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_RETURN, VK_BACK]) {
                if !RegisterHotKey(hwnd, id, HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0) | MOD_NOREPEAT, vk.0 as u32).as_bool() {
                    taken |= 2;
                }
            }
        }
    }
    TAKEN.store(taken, std::sync::atomic::Ordering::Relaxed);
    if taken != 0 {
        info!("some window keys are taken by another app ({taken})");
    }
}

/// If the highlight colour is the wallpaper's, look at that again.
fn follow_wallpaper() {
    if prefs::get().color == prefs::FROM_WALLPAPER {
        if let Some(hwnd) = with_app(|app| app.hwnd) {
            shade::learn(hwnd, WM_SHADE);
        }
    }
}

/// Hear Alt+Tab and Space in File Explorer, as chosen.
fn listen() {
    let p = prefs::get();
    if let Some(hwnd) = with_app(|app| app.hwnd) {
        keys::listen(hwnd, p.switcher, p.quick_look);
    }
}

/// A shortcut other than Search's was pressed.
fn window_key(id: i32) {
    use snap::Arrow;
    match id {
        2 => overview::toggle(),
        3 => overview::toggle_app(),
        10 => snap::arrow(Arrow::Left),
        11 => snap::arrow(Arrow::Right),
        12 => snap::arrow(Arrow::Up),
        13 => snap::arrow(Arrow::Down),
        14 => snap::to(snap::FILL),
        15 => snap::to(snap::BACK),
        _ => {}
    }
}

/// Ask Windows to run TIDE at full speed. Its windows are never the ones in
/// front, so on a busy laptop Windows would slow it down as background
/// work, and the Dock would stutter. It only works while something moves.
fn stay_quick() {
    use windows::Win32::System::Threading::*;
    let state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
    unsafe {
        SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &state as *const _ as *const _, std::mem::size_of_val(&state) as u32);
    }
    drawing_thread();
}

/// This thread draws (or says when to): it goes before background work.
fn drawing_thread() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

/// The monitor the user is working on: the active window's, else the primary.
fn active_monitor() -> HMONITOR {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0 != 0 {
            MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(HWND(0), MONITOR_DEFAULTTOPRIMARY)
        }
    }
}

/// `monitor`'s work area and display scale.
fn monitor_frame(monitor: HMONITOR) -> (RECT, f32) {
    unsafe {
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(monitor, &mut info);
        (info.rcWork, dx as f32 / 96.0)
    }
}

/// The window's top-left in `work`: centred, the bar a little above the
/// upper third, as Spotlight sits. The window grows down from there.
fn placement(work: RECT, scale: f32) -> (i32, i32) {
    let w = ((bar::BAR_W + 2.0 * bar::MARGIN) * scale).round() as i32;
    let x = work.left + ((work.right - work.left) - w) / 2;
    let bar_top = work.top + ((work.bottom - work.top) as f32 * 0.24) as i32;
    (x, bar_top - (bar::MARGIN * scale) as i32)
}

impl App {
    fn tone(&self) -> lens::Tone {
        lens::Tone { light: if self.bar.palette().dark { 0.0 } else { 1.0 }, tint: prefs::get().tint }
    }

    fn lens_shapes(&self) -> Vec<lens::LensShape> {
        let (x, y, w, h) = self.bar.rect();
        let drop = |(_, x, y, size): (usize, f32, f32, f32)| {
            let r = size / 2.0;
            lens::LensShape { cx: x + r, cy: y + r, half_width: r, half_height: r, top_radius: r, bottom_radius: r, power: 2.0 }
        };
        let mut shapes = vec![lens::LensShape { cx: x + w / 2.0, cy: y + h / 2.0, half_width: w / 2.0, half_height: h / 2.0, top_radius: h / 2.0, bottom_radius: h / 2.0, power: 2.0 }];
        if let Some((x, y, w, h)) = self.bar.panel_rect() {
            let r = 26.0 * self.scale;
            shapes.push(lens::LensShape { cx: x + w / 2.0, cy: y + h / 2.0, half_width: w / 2.0, half_height: h / 2.0, top_radius: r, bottom_radius: r, power: 2.0 });
        }
        if let Some((x, y, w, h)) = self.bar.card_rect() {
            let r = 26.0 * self.scale;
            shapes.push(lens::LensShape { cx: x + w / 2.0, cy: y + h / 2.0, half_width: w / 2.0, half_height: h / 2.0, top_radius: r, bottom_radius: r, power: 2.0 });
        }
        shapes.extend(self.bar.bud_rects().into_iter().map(drop));
        shapes
    }

    fn redraw(&mut self) {
        if self.state == State::Shown {
            self.update_buds();
        }
        self.bar.set_prompt(self.prompt());
        if let Err(e) = self.bar.draw(&self.field) {
            elog!("draw failed: {}", e.message());
        }
        let _ = self.bar.blink();
        self.refresh_results();
    }

    /// The view buttons are out while there's nothing else to show.
    fn update_buds(&mut self) {
        let out = self.view == search::View::All && self.field.is_empty() && self.menu.is_none() && self.naming.is_none();
        if !out {
            self.hot = None;
        }
        let _ = self.bar.set_hot(self.hot);
        let _ = self.bar.set_buds(out);
        self.start_motion();
    }

    /// What the empty field says.
    fn prompt(&self) -> bar::Prompt {
        use search::View;
        let plain = |sign, text: String| bar::Prompt { sign, text, keys: String::new() };
        if let Some((_, name, _)) = &self.naming {
            return plain(signs::Sign::Actions, format!("Quick key for {name}"));
        }
        match (self.view, self.hot) {
            (View::All, Some(i)) => bar::Prompt { sign: signs::Sign::Search, text: View::BUTTONS[i].name().into(), keys: format!("Ctrl+{}", i + 1) },
            (View::All, None) => plain(signs::Sign::Search, View::All.name().into()),
            (v, _) => plain(v.sign(), format!("Search {}", v.name())),
        }
    }

    /// Point at a view button, or none.
    fn point_at(&mut self, hot: Option<usize>) {
        let hot = hot.filter(|_| self.bar.buds_out());
        if self.hot == hot {
            return;
        }
        self.hot = hot;
        let _ = self.bar.set_hot(hot);
        self.bar.set_prompt(self.prompt());
        let _ = self.bar.draw(&self.field);
    }

    /// Look through something else, with nothing typed.
    fn set_view(&mut self, view: search::View) {
        self.view = view;
        self.hot = None;
        self.menu = None;
        self.naming = None;
        self.field.clear();
        self.redraw();
    }

    /// Search again if the text changed, then draw the results; the window
    /// follows the panel's size.
    fn refresh_results(&mut self) {
        let query = self.field.string();
        let now = (self.view, query.clone());
        if self.naming.is_some() {
            self.results = search::Results { note: "Type a few letters, then Enter. Typing them finds it first.".into(), ..Default::default() };
            self.searched = None;
        } else if self.searched.as_ref() != Some(&now) {
            let t = Instant::now();
            let typed = query.trim();
            let files = match self.view {
                search::View::All => typed.chars().count() >= 2 && calc::answer(typed).is_none() && prefs::get().files,
                search::View::Files => true,
                _ => false,
            };
            if files {
                self.look_for_files(typed);
            }
            self.freshen_values();
            self.results = self.find(&query);
            self.selected = 0;
            self.menu = None;
            self.mouse_at = cursor();
            self.searched = Some(now);
            let ms = t.elapsed().as_secs_f32() * 1000.0;
            if ms > 2.0 {
                info!("search took {ms:.1} ms");
            }
        }
        self.draw_results(true);
    }

    fn look_for_files(&mut self, typed: &str) {
        // The stage has files of its own (its pictures get shared), unless
        // asked with --files.
        if self.stage.is_some() && !std::env::args().any(|a| a == "--files") {
            if self.view == search::View::Files {
                self.files = files::pretend(typed);
                self.files_for = Some(typed.to_string());
            }
            return;
        }
        self.file_search.search(typed);
    }

    /// Wi-Fi, sound and the like, as they are now, before an action is
    /// named after them.
    fn freshen_values(&mut self) {
        let wanted = match self.view {
            search::View::All => !self.field.is_empty(),
            view => view == search::View::Actions,
        };
        if wanted && self.stage.is_none() && self.valued.map_or(true, |t| t.elapsed().as_secs() > VALUES_AFTER_S) {
            self.valued = Some(Instant::now());
            system::ask(system::Ask::All);
        }
    }

    fn find(&self, query: &str) -> search::Results {
        let fresh = self.files_for.as_deref() == Some(query.trim());
        let mut state = commands::State::now();
        if self.stage.is_some() {
            state.dark = self.bar.palette().dark;
        }
        match self.view {
            search::View::All => search::search(&self.items, &self.usage, query, self.browser.as_deref(), &self.files, fresh, &state),
            view => {
                let kept = if view == search::View::Clipboard { clips::list() } else { Vec::new() };
                search::view(view, &self.items, &self.usage, query, &self.files, fresh, &state, &kept)
            }
        }
    }

    /// The same search again, keeping the chosen row chosen.
    fn look_again(&mut self) {
        let query = self.field.string();
        // A row chosen by the user stays chosen; otherwise the Top Hit is.
        let chosen = (self.selected > 0).then(|| self.results.hit(self.selected).map(|h| h.action.clone())).flatten();
        let was = self.selected;
        self.results = self.find(&query);
        self.selected = match chosen {
            Some(a) => (0..self.results.len()).find(|&i| self.results.hit(i).map(|h| h.action == a).unwrap_or(false)).unwrap_or(was.min(self.results.len().saturating_sub(1))),
            None => 0,
        };
        if self.state == State::Shown {
            self.draw_results(false);
        }
    }

    /// Files arrived: show them.
    fn files_found(&mut self, found: files::Found) {
        if self.naming.is_some() || found.query != self.field.string().trim() {
            return;
        }
        info!("files: {} found ({} by contents)", found.hits.len(), found.hits.iter().filter(|h| h.by_content).count());
        self.files = found.hits;
        self.files_for = Some(found.query);
        self.look_again();
    }

    /// Draw the results (or the actions menu) and the preview card; the
    /// window follows their size. `follow`: scroll to the chosen one.
    fn draw_results(&mut self, follow: bool) {
        let mut resized = false;
        let mut missing = Vec::new();
        let drawn = match &self.menu {
            Some((list, chosen)) => self.bar.draw_results(&menu_results(list), *chosen, true),
            None => self.bar.draw_results(&self.results, self.selected, follow),
        };
        match drawn {
            Ok((r, m)) => {
                resized |= r;
                missing.extend(m);
            }
            Err(e) => elog!("results draw failed: {}", e.message()),
        }
        let card = self.card();
        match self.bar.draw_card(card.as_ref()) {
            Ok((r, m)) => {
                resized |= r;
                missing.extend(m);
            }
            Err(e) => elog!("card draw failed: {}", e.message()),
        }
        for (icon, size) in missing {
            if self.asked.insert((icon.clone(), size)) {
                self.worker.icon(icon, size);
            }
        }
        if resized {
            self.fit_window();
        }
        self.start_motion();
    }

    /// Something started moving: frames until it settles.
    fn start_motion(&mut self) {
        if self.bar.moving() && self.state != State::Hidden && !self.pump.running() {
            self.last_frame = Instant::now();
            self.frames = 0;
            self.frame_work = 0.0;
            self.pump.run(true);
        }
    }

    /// One display frame while the glass moves.
    fn frame(&mut self) {
        let now = self.pump.beat();
        let mut dt = now.saturating_duration_since(self.last_frame).as_secs_f32().clamp(0.001, 0.05) * prefs::get().speed();
        // --slow: an eighth of the speed, to watch (and screenshot) motion.
        static SLOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *SLOW.get_or_init(|| std::env::args().any(|a| a == "--slow")) {
            dt /= 8.0;
        }
        self.last_frame = now;
        let work = Instant::now();
        let moving = self.bar.step(dt).unwrap_or(false);
        if self.bar.using_lens || self.stage.is_some() {
            self.render_glass();
        }
        let ms = work.elapsed().as_secs_f32() * 1000.0;
        self.frame_work = self.frame_work.max(ms);
        self.frames += 1;
        if !moving || self.state == State::Hidden {
            info!("motion: settled after {} frames, longest frame's work {:.1} ms", self.frames, self.frame_work);
            self.pump.run(false);
            // Settled: the window shrinks to what's left.
            self.fit_window();
        }
    }

    /// What the actions are about: the chosen result.
    fn subject(&self) -> Option<Subject> {
        let hit = self.results.hit(self.selected)?;
        Some(match &hit.action {
            search::Action::Open(i) => {
                let item = self.items.get(*i)?;
                match item.kind {
                    index::Kind::App => Subject::App(item.target.clone(), item.program.clone(), item.target.contains('!')),
                    index::Kind::Setting => Subject::Setting,
                }
            }
            search::Action::File(p) => Subject::File(p.clone(), std::path::Path::new(p).is_dir()),
            search::Action::Copy(answer) => Subject::Sum(answer.clone(), self.field.string().trim().to_string()),
            search::Action::Web(url) => Subject::Web(url.clone()),
            search::Action::Do(_) => Subject::Command,
            search::Action::Clip(id) => {
                let clip = clips::get(*id)?;
                match &clip.what {
                    clips::What::Text { text, .. } => Subject::Clip(true, clips::link(text), None),
                    clips::What::Files(f) => Subject::Clip(false, None, f.first().cloned()),
                    clips::What::Picture { .. } => Subject::Clip(false, None, None),
                }
            }
            search::Action::Menu(_) => return None,
        })
    }

    /// What a quick key can lead to: the chosen app, page or action, by its
    /// key in what's remembered, and its name.
    fn named(&self) -> Option<(String, String)> {
        let hit = self.results.hit(self.selected)?;
        let key = match &hit.action {
            search::Action::Open(i) => self.items.get(*i)?.key(),
            search::Action::Do(act) => commands::key(act),
            _ => return None,
        };
        Some((key, hit.title.clone()))
    }

    /// The preview card for the chosen result, when Quick Look is on.
    fn card(&mut self) -> Option<bar::Card> {
        let on = if self.view == search::View::Clipboard { self.clip_look } else { self.quick_look };
        if !on || self.results.is_empty() || self.naming.is_some() {
            return None;
        }
        let hit = self.results.hit(self.selected)?.clone();
        let mut card = bar::Card { title: hit.title.clone(), ..Default::default() };
        match &hit.action {
            search::Action::File(path) => {
                let folder = std::path::Path::new(path).is_dir();
                match self.facts.as_ref().filter(|f| &f.path == path) {
                    Some(f) => {
                        card.kind = f.kind.clone();
                        card.facts = f.facts.clone();
                        card.text = f.text.clone();
                    }
                    None => {
                        self.preview.request(path, folder);
                        card.kind = String::new();
                    }
                }
                if card.text.is_none() {
                    card.image = Some((index::Icon::File(path.clone()), CARD_IMAGE));
                }
            }
            search::Action::Open(i) => {
                let item = self.items.get(*i)?.clone();
                card.image = Some((item.icon(), CARD_ICON));
                match item.kind {
                    index::Kind::App => {
                        card.kind = "Application".into();
                        if let Some(p) = &item.program {
                            if let Ok(m) = std::fs::metadata(p) {
                                card.facts.push(("Size".into(), preview::size_text(m.len())));
                            }
                            card.facts.push(("Where".into(), p.rsplit_once('\\').map(|(d, _)| d.to_string()).unwrap_or_default()));
                        } else if item.target.contains('!') {
                            card.facts.push(("From".into(), "Microsoft Store".into()));
                        }
                    }
                    index::Kind::Setting => {
                        card.kind = "Settings".into();
                        card.facts.push(("Opens".into(), item.target.clone()));
                    }
                }
                if let Some((times, at)) = self.usage.opened(&item.key()) {
                    card.facts.push(("Last opened".into(), preview::ago(at)));
                    card.facts.push(("Opened".into(), if times == 1 { "Once".into() } else { format!("{times} times") }));
                }
            }
            search::Action::Copy(answer) => {
                card.title = self.field.string().trim().to_string();
                card.kind = "Calculator".into();
                card.big = Some(format!("= {answer}"));
                card.facts.push(("Enter".into(), "Copies the answer".into()));
            }
            search::Action::Web(_) => {
                card.title = self.field.string().trim().to_string();
                card.kind = "Web search".into();
                card.image = hit.icon.clone().map(|i| (i, CARD_ICON));
                card.facts.push(("Enter".into(), "Opens your browser".into()));
            }
            search::Action::Do(act) => {
                card.kind = "Action".into();
                card.image = hit.icon.clone().map(|i| (i, CARD_ICON));
                let key = commands::key(act);
                let own = commands::all(&commands::State::now()).into_iter().find(|c| commands::key(&c.act) == key).map(|c| c.quick);
                if let Some(k) = self.usage.quick(&key).or(own) {
                    card.facts.push(("Quick key".into(), k.to_uppercase()));
                }
                if let Some(k) = commands::shortcut(act) {
                    card.facts.push(("Shortcut".into(), k));
                }
            }
            search::Action::Clip(id) => {
                let clip = clips::get(*id)?;
                match &clip.what {
                    clips::What::Text { text, .. } => {
                        card.kind = if clips::link(text).is_some() { "Link".into() } else { "Text".into() };
                        card.title = String::new();
                        card.prose = true;
                        card.text = Some(text.chars().take(1500).collect());
                        card.facts.push(("Characters".into(), preview::group(text.chars().count() as u64)));
                    }
                    clips::What::Files(f) => {
                        card.kind = if f.len() == 1 { "File".into() } else { format!("{} files", f.len()) };
                        card.image = hit.icon.clone().map(|i| (i, CARD_IMAGE));
                        if let Some((dir, _)) = f.first().and_then(|p| p.rsplit_once('\\')) {
                            card.facts.push(("Where".into(), dir.to_string()));
                        }
                    }
                    clips::What::Picture { png, .. } => {
                        card.kind = "Picture".into();
                        card.title = String::new();
                        card.image = Some((index::Icon::Clip(*id), CARD_CLIP));
                        card.facts.push(("Size".into(), preview::size_text(png.len() as u64)));
                    }
                }
                if let Some((app, _)) = &clip.from {
                    card.facts.push(("From".into(), app.clone()));
                }
                card.facts.push(("Copied".into(), preview::ago(clip.when)));
            }
            search::Action::Menu(_) => return None,
        }
        Some(card)
    }

    /// A file's facts arrived from the preview reader.
    fn facts_read(&mut self, facts: preview::Preview) {
        self.facts = Some(facts);
        if self.state == State::Shown && self.quick_look {
            self.draw_results(false);
        }
    }

    /// Ctrl+Y: Quick Look on or off, remembered between openings.
    fn toggle_quick_look(&mut self) {
        let on = if self.view == search::View::Clipboard { &mut self.clip_look } else { &mut self.quick_look };
        *on = !*on;
        info!("quick look {}", if *on { "on" } else { "off" });
        self.draw_results(true);
    }

    /// Ctrl+K: the actions for the chosen result, or back to the results.
    fn toggle_menu(&mut self) {
        if self.menu.take().is_none() {
            let Some(subject) = self.subject() else { return };
            let mut list = actions::for_subject(&subject.borrow());
            if let Some((key, _)) = self.named() {
                list.push(actions::Action { title: "Set Quick Key\u{2026}", keys: "", act: actions::Act::QuickKey });
                if self.usage.quick(&key).is_some() {
                    list.push(actions::Action { title: "Remove Quick Key", keys: "", act: actions::Act::NoQuickKey });
                }
            }
            self.menu = Some((list, 0));
        }
        self.draw_results(true);
    }

    /// Choose what to type for the chosen result from now on.
    fn start_naming(&mut self) {
        let Some((key, name)) = self.named() else { return };
        let typed = std::mem::take(&mut self.field);
        self.menu = None;
        self.naming = Some((key, name, typed));
        self.redraw();
    }

    /// Back to the search; `keep`: with what was typed as the quick key.
    fn end_naming(&mut self, keep: bool) {
        let Some((key, _, typed)) = self.naming.take() else { return };
        let quick = std::mem::replace(&mut self.field, typed).string();
        if keep {
            self.usage.set_quick(&key, &quick);
            self.usage.save();
            info!("quick key set");
        }
        self.searched = None;
        self.redraw();
    }

    /// The chosen kept copy.
    fn chosen_clip(&self) -> Option<u64> {
        match self.results.hit(self.selected)?.action {
            search::Action::Clip(id) => Some(id),
            _ => None,
        }
    }

    /// Paste a kept copy into the app before, once the bar is away.
    fn paste(&mut self, id: u64, plain: bool) -> Option<bool> {
        if !clips::put_back(self.hwnd, id, plain) {
            return None;
        }
        info!("paste from the clipboard history");
        self.after = Some(After::Paste);
        Some(true)
    }

    /// Do an action. Returns whether the bar should close and, if so,
    /// whether focus goes back to where it was.
    fn act(&mut self, act: actions::Act) -> Option<bool> {
        use actions::Act;
        match act {
            Act::Open => return self.open_selected(),
            Act::RunAsAdmin(target) => {
                info!("open as administrator");
                launch_verb("runas", format!("shell:AppsFolder\\{target}"), String::new());
            }
            Act::Reveal(path) => {
                info!("show in explorer");
                launch_with("explorer.exe".to_string(), format!("/select,\"{path}\""));
            }
            Act::OpenWith(path) => {
                launch_with("rundll32.exe".to_string(), format!("shell32.dll,OpenAs_RunDLL {path}"));
            }
            Act::Phone(path) => {
                self.after = Some(After::Phone(path));
                return Some(false);
            }
            Act::CopyFile(path) => {
                clips::put_file(self.hwnd, &path);
                info!("copied a file");
                return Some(true);
            }
            Act::CopyText(text) => {
                clips::put_text(self.hwnd, &text);
                info!("copied text");
                return Some(true);
            }
            Act::Properties(path) => unsafe {
                let _ = windows::Win32::UI::Shell::SHObjectProperties(self.hwnd, windows::Win32::UI::Shell::SHOP_FILEPATH, &HSTRING::from(path.as_str()), PCWSTR::null());
            },
            Act::Terminal(path) => launch_with("wt.exe".to_string(), format!("-d \"{path}\"")),
            Act::Uninstall => launch("ms-settings:appsfeatures".to_string()),
            Act::Calculator => launch(format!("shell:AppsFolder\\{}", index::CALCULATOR_APP)),
            Act::PastePlain => return self.paste(self.chosen_clip()?, true),
            Act::CopyClip => {
                clips::put_back(self.hwnd, self.chosen_clip()?, false);
                return Some(true);
            }
            Act::RemoveClip => {
                clips::remove(self.chosen_clip()?);
                self.menu = None;
                self.look_again();
                return None;
            }
            Act::ClearClips => {
                clips::clear();
                self.menu = None;
                self.look_again();
                return None;
            }
            Act::Link(url) => launch(url),
            Act::QuickKey => {
                self.start_naming();
                return None;
            }
            Act::NoQuickKey => {
                let (key, _) = self.named()?;
                self.usage.set_quick(&key, "");
                self.usage.save();
                self.menu = None;
                self.searched = None;
                self.redraw();
                return None;
            }
        }
        Some(false)
    }

    /// A shortcut that does an action straight away ("Ctrl+Enter" ...).
    fn shortcut(&mut self, keys: &str) -> Option<Option<bool>> {
        let subject = self.subject()?;
        let act = actions::for_keys(&subject.borrow(), keys)?;
        Some(self.act(act))
    }

    /// Size the window to the bar and panel, keeping its top-left.
    fn fit_window(&mut self) {
        let (w, h) = self.bar.window_size(self.scale);
        if (w, h) == (self.window.right - self.window.left, self.window.bottom - self.window.top) {
            if self.bar.using_lens || self.stage.is_some() {
                self.render_glass();
            }
            return;
        }
        self.window.right = self.window.left + w;
        self.window.bottom = self.window.top + h;
        if self.state != State::Hidden {
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        if self.bar.using_lens || self.stage.is_some() {
            self.render_glass();
        }
    }

    /// Choose a row; `follow`: scroll to it (not under the pointer).
    fn select(&mut self, i: usize, follow: bool) {
        if let Some((list, chosen)) = self.menu.as_mut() {
            if i != *chosen && i < list.len() {
                *chosen = i;
                self.draw_results(follow);
            }
            return;
        }
        if i != self.selected && i < self.results.len() {
            self.selected = i;
            self.draw_results(follow);
        }
    }

    /// Left or right among icons that stand side by side.
    fn sideways(&mut self, right: bool) {
        let to = if right { self.selected + 1 } else { self.selected.saturating_sub(1) };
        self.select(to.min(self.results.len().saturating_sub(1)), true);
    }

    /// The wheel over the list.
    fn wheel(&mut self, notches: f32) {
        if self.bar.scroll_by(-notches * 110.0) {
            self.start_motion();
        }
    }

    /// Up or down a row, or with Ctrl a group, as Cmd+arrows on a Mac.
    fn step(&mut self, down: bool, by_group: bool) {
        if let Some((list, chosen)) = &self.menu {
            let to = if down { (*chosen + 1).min(list.len().saturating_sub(1)) } else { chosen.saturating_sub(1) };
            self.select(to, true);
            return;
        }
        let n = self.results.len();
        if n == 0 {
            return;
        }
        let to = if by_group {
            let starts = self.results.section_starts();
            if down {
                starts.iter().copied().find(|&s| s > self.selected).unwrap_or(self.selected)
            } else {
                // The start of this group, or of the one before.
                let here = starts.iter().copied().filter(|&s| s <= self.selected).last().unwrap_or(0);
                if here < self.selected { here } else { starts.iter().copied().filter(|&s| s < here).last().unwrap_or(0) }
            }
        } else {
            self.bar.line(self.selected, down)
        };
        self.select(to, true);
    }

    /// Open the chosen result. Returns whether focus should go back to
    /// where it was (true after copying, false when something opens).
    fn open_selected(&mut self) -> Option<bool> {
        let hit = self.results.hit(self.selected)?.clone();
        let query = self.field.string();
        match hit.action {
            search::Action::Open(i) => {
                let item = self.items.get(i)?.clone();
                self.usage.record(&item.key(), &query);
                self.usage.save();
                let target = match item.kind {
                    index::Kind::App => format!("shell:AppsFolder\\{}", item.target),
                    index::Kind::Setting => item.target.clone(),
                };
                info!("open: {}", item.name);
                launch(target);
                Some(false)
            }
            search::Action::File(path) => {
                self.usage.record(&format!("file:{path}"), &query);
                self.usage.save();
                info!("open a file");
                launch(path);
                Some(false)
            }
            search::Action::Copy(text) => {
                clips::put_text(self.hwnd, &text);
                info!("copied a calculator answer");
                Some(true)
            }
            search::Action::Web(url) => {
                info!("web search");
                launch(url);
                Some(false)
            }
            search::Action::Clip(id) => self.paste(id, false),
            // More to type.
            search::Action::Do(commands::Do::Type(words)) => {
                self.set_view(search::View::All);
                self.field.insert(words);
                self.redraw();
                None
            }
            search::Action::Do(act) => {
                self.usage.record(&commands::key(&act), &query);
                self.usage.save();
                let stay = act == commands::Do::KeepClips;
                self.after = Some(After::Do(act));
                if stay {
                    post(self.hwnd, WM_AFTER);
                    return None;
                }
                Some(true)
            }
            search::Action::Menu(_) => None,
        }
    }


    /// Mac glass may be used, or no longer.
    fn set_liquid(&mut self, on: bool) {
        if self.lens.is_some() == on {
            return;
        }
        if !on {
            self.lens = None;
            let _ = self.bar.set_glass(None);
            lens::exclude_from_capture(&[self.hwnd], false);
            return;
        }
        if let Some(st) = &self.stage {
            // Never left out of captures there: pictures are what it's for.
            let made = lens::Lens::new(self.bar.compositor(), self.hwnd, WM_LENS).and_then(|mut l| l.show_still(&st.pixels, st.width, st.height, st.origin).map(|_| l));
            self.lens = made.ok();
            if self.state == State::Shown {
                self.render_glass();
            }
            return;
        }
        if !lens::exclude_from_capture(&[self.hwnd], true) {
            return;
        }
        match lens::Lens::new(self.bar.compositor(), self.hwnd, WM_LENS) {
            Ok(l) => {
                l.prepare(active_monitor());
                self.lens = Some(l);
                info!("memory with mac glass {:.1} MB", memory_mb());
            }
            Err(e) => elog!("mac glass unavailable: {}", e.message()),
        }
    }

    /// Mac glass for every piece, each from its own brush.
    fn use_lens_brushes(&mut self) {
        let Some(lens) = self.lens.as_ref() else { return };
        let c = self.bar.compositor().clone();
        if let Err(e) = self.bar.set_glass(Some(&|| lens.brush_at(&c, 0.0, 0.0))) {
            elog!("glass: {}", e.message());
        }
    }

    fn render_glass(&mut self) {
        let shapes = self.lens_shapes();
        let (window, scale, tone) = (self.window, self.scale, self.tone());
        let Some(lens) = self.lens.as_mut() else { return };
        // The most the window grows to: the bar, the tallest panel, the card.
        let most = |v: f32| (v * scale).ceil() as i32;
        lens.set_cover(most(bar::BAR_W + 8.0 + bar::PREVIEW_W + 2.0 * bar::MARGIN), most(bar::BAR_H + 8.0 + 600.0 + 2.0 * bar::MARGIN));
        lens.render(window, &shapes, 0.0, scale, tone);
        if lens.ready() && !self.bar.using_lens {
            self.use_lens_brushes();
            if let Some(at) = self.opened_at {
                self.opening.glass = Some(at.elapsed().as_secs_f32() * 1000.0);
            }
        }
        if self.waiting_for_glass && self.bar.using_lens {
            self.start_appearing();
        }
    }

    fn start_appearing(&mut self) {
        self.waiting_for_glass = false;
        unsafe {
            let _ = KillTimer(self.hwnd, APPEAR_TIMER);
        }
        let _ = self.bar.appear(self.motion);
        self.update_buds();
    }

    /// Everything before the window shows. Returns where to put it.
    fn prepare_show(&mut self, started: Instant) -> RECT {
        let mut marks = Marks::new();
        let monitor = active_monitor();
        let scale_before = self.bar.scale();
        let scale = match &self.stage {
            Some(_) => self.scale,
            None => {
                let (work, scale) = monitor_frame(monitor);
                let (x, y) = placement(work, scale);
                self.window.left = x;
                self.window.top = y;
                scale
            }
        };
        self.scale = scale;
        marks.mark("place");
        let _ = self.bar.layout(scale);
        if self.bar.using_lens && (scale - scale_before).abs() > 1e-3 {
            self.use_lens_brushes();
        }
        marks.mark("layout");
        self.previous = unsafe { GetForegroundWindow() };
        if self.stage.is_none() && self.indexed_at.map(|t| t.elapsed().as_secs() > REINDEX_AFTER_S).unwrap_or(false) {
            self.indexed_at = Some(Instant::now());
            self.worker.reindex();
        }
        // Like Spotlight: the last search comes back, selected, with its
        // results; a view doesn't.
        self.naming = None;
        self.after = None;
        self.hot = None;
        if self.view != search::View::All {
            self.view = search::View::All;
            self.field.clear();
        }
        self.field.select_all();
        self.selected = 0;
        self.menu = None;
        self.mouse_at = cursor();
        self.redraw();
        let (w, h) = self.bar.window_size(scale);
        self.window.right = self.window.left + w;
        self.window.bottom = self.window.top + h;
        let rect = self.window;
        marks.mark("draw");
        unsafe {
            let _ = KillTimer(self.hwnd, COOL_TIMER);
            let _ = KillTimer(self.hwnd, TIDY_TIMER);
            helper::hold(helper::Holder::Search, true);
        }
        self.state = State::Shown;
        self.generation += 1;
        self.opened_at = Some(started);
        self.opening = Opening::default();
        let (_, motion) = ui_settings();
        self.motion = motion;
        self.bar.set_motion(motion);
        marks.mark("settings");
        if self.stage.is_none() {
            if let Some(lens) = self.lens.as_mut() {
                if !lens.start(monitor) {
                    self.lens = None;
                    let _ = self.bar.set_glass(None);
                }
            }
        }
        marks.mark("capture");
        // A warm capture has a frame waiting: glass from the first frame.
        if self.lens.as_mut().map(|l| l.take_frame()).unwrap_or(false) || self.stage.is_some() {
            self.render_glass();
        }
        if self.bar.using_lens && self.opening.glass.is_none() {
            self.opening.glass = Some(started.elapsed().as_secs_f32() * 1000.0);
        }
        marks.mark("glass");
        if self.lens.is_some() && !self.bar.using_lens {
            // Cold: fade in once Mac glass arrives, so it never swaps mid-open.
            self.waiting_for_glass = true;
            let _ = self.bar.hold_hidden();
            unsafe {
                SetTimer(self.hwnd, APPEAR_TIMER, APPEAR_WAIT_MS, None);
            }
        } else {
            self.waiting_for_glass = false;
            let _ = self.bar.appear(motion);
            self.update_buds();
        }
        marks.mark("animate");
        info!("show: {}", marks.line());
        rect
    }

    fn close(&mut self, restore_focus: bool) -> Option<HWND> {
        if self.state != State::Shown {
            return None;
        }
        self.state = State::Hiding;
        self.generation += 1;
        self.dragging = false;
        self.waiting_for_glass = false;
        let _ = self.bar.disappear(self.motion, self.hwnd, WM_HIDDEN, self.generation);
        let previous = self.previous;
        (restore_focus && previous.0 != 0 && unsafe { IsWindow(previous).as_bool() }).then_some(previous)
    }

    fn hidden(&mut self, generation: usize) -> bool {
        if generation != self.generation || self.state != State::Hiding {
            return false;
        }
        self.state = State::Hidden;
        self.pump.run(false);
        let _ = self.bar.reset_motion();
        unsafe { SetTimer(self.hwnd, TIDY_TIMER, TIDY_MS, None) };
        helper::hold(helper::Holder::Search, false);
        if self.stage.is_none() && self.lens.is_some() {
            unsafe {
                SetTimer(self.hwnd, COOL_TIMER, KEEP_WARM_MS, None);
            }
        }
        true
    }

    /// Closed for a while: stop capturing and let the memory go.
    fn cool_down(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, COOL_TIMER);
        }
        if self.state != State::Hidden || self.stage.is_some() {
            return;
        }
        if let Some(lens) = self.lens.as_mut() {
            lens.stop();
        }
        let _ = self.bar.set_glass(None);
        info!("capture stopped after {} s closed", KEEP_WARM_MS / 1000);
    }

    fn copy(&self) {
        if self.field.has_selection() {
            clips::put_text(self.hwnd, &self.field.selected());
        }
    }

    /// A key. Returns true when the bar should close.
    fn key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Option<bool> {
        let f = &mut self.field;
        match vk {
            VK_ESCAPE if self.menu.is_some() => {
                self.menu = None;
            }
            VK_ESCAPE if self.naming.is_some() => {
                self.end_naming(false);
                return Some(false);
            }
            // Out of a view, as out of a folder.
            VK_ESCAPE | VK_BACK if f.is_empty() && self.view != search::View::All => {
                self.set_view(search::View::All);
                return Some(false);
            }
            VK_ESCAPE => {
                // Esc clears the search first, then closes, as in Spotlight.
                if f.is_empty() {
                    return Some(true);
                }
                f.clear();
            }
            VK_RETURN => {
                return Some(true);
            }
            VK_UP | VK_DOWN if !self.results.is_empty() => {
                self.step(vk == VK_DOWN, ctrl);
                return Some(false);
            }
            VK_LEFT | VK_RIGHT if !ctrl && !shift && self.menu.is_none() && self.bar.is_grid(self.selected) => {
                self.sideways(vk == VK_RIGHT);
                return Some(false);
            }
            // Along the view buttons, and back to the field.
            VK_LEFT | VK_RIGHT | VK_TAB if self.bar.buds_out() => {
                let back = vk == VK_LEFT || (vk == VK_TAB && shift);
                let to = match (self.hot, back) {
                    (None, false) => Some(0),
                    (None, true) => None,
                    (Some(i), false) => Some((i + 1).min(bar::BUDS - 1)),
                    (Some(i), true) => i.checked_sub(1),
                };
                self.point_at(to);
                return Some(false);
            }
            VK_TAB => return Some(false),
            VK_DELETE if !ctrl && !shift && self.view == search::View::Clipboard && self.menu.is_none() && f.caret() == f.text().len() => {
                self.act(actions::Act::RemoveClip);
                return Some(false);
            }
            VK_LEFT => f.left(ctrl, shift),
            VK_RIGHT => f.right(ctrl, shift),
            VK_HOME | VK_UP => f.home(shift),
            VK_END | VK_DOWN => f.end(shift),
            VK_BACK => f.backspace(ctrl),
            VK_DELETE if shift && !ctrl => {
                if let Some(s) = f.cut() {
                    clips::put_text(self.hwnd, &s);
                }
            }
            VK_DELETE => f.delete(ctrl),
            VK_INSERT if ctrl => self.copy(),
            VK_INSERT if shift => {
                if let Some(s) = clips::text_now(self.hwnd) {
                    self.field.paste(&s);
                }
            }
            _ if ctrl => match vk.0 as u8 {
                n @ b'1'..=b'4' => {
                    self.set_view(search::View::BUTTONS[(n - b'1') as usize]);
                    return Some(false);
                }
                b'K' if self.naming.is_none() => {
                    self.toggle_menu();
                    return Some(false);
                }
                b'Y' if !shift && !self.results.is_empty() => {
                    self.toggle_quick_look();
                    return Some(false);
                }
                b'A' => f.select_all(),
                b'X' => {
                    if let Some(s) = f.cut() {
                        clips::put_text(self.hwnd, &s);
                    }
                }
                b'V' => {
                    if let Some(s) = clips::text_now(self.hwnd) {
                        self.field.paste(&s);
                    }
                }
                b'Z' if shift => {
                    f.redo();
                }
                b'Z' => {
                    f.undo();
                }
                b'Y' => {
                    f.redo();
                }
                b'C' => self.copy(),
                _ => return None,
            },
            _ => return None,
        }
        Some(false)
    }

    /// Put the input method's windows at the caret.
    fn place_ime(&self) {
        let (x, y, h) = self.bar.caret_point();
        let (bx, by, _, _) = self.bar.rect();
        unsafe {
            let imc = ImmGetContext(self.hwnd);
            if imc.0 == 0 {
                return;
            }
            let at = POINT { x: (bx + x) as i32, y: (by + y) as i32 };
            let _ = ImmSetCompositionWindow(imc, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, ..Default::default() });
            let below = POINT { x: at.x, y: at.y + h as i32 };
            let _ = ImmSetCandidateWindow(imc, &CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_CANDIDATEPOS, ptCurrentPos: below, ..Default::default() });
            let mut font = LOGFONTW { lfHeight: -((22.0 * self.scale) as i32), ..Default::default() };
            for (i, c) in "Segoe UI".encode_utf16().enumerate() {
                font.lfFaceName[i] = c;
            }
            let _ = ImmSetCompositionFontW(imc, &font);
            ImmReleaseContext(self.hwnd, imc);
        }
    }
}

/// Private memory of this process, MB (for the log).
pub fn memory_mb() -> f32 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut _, std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
    }
    c.PrivateUsage as f32 / 1048576.0
}

/// Timing marks for one piece of work, logged as a breakdown.
struct Marks(Instant, Vec<(&'static str, f32)>);

impl Marks {
    fn new() -> Marks {
        Marks(Instant::now(), Vec::new())
    }
    fn mark(&mut self, what: &'static str) {
        self.1.push((what, self.0.elapsed().as_secs_f32() * 1000.0));
    }
    fn line(&self) -> String {
        self.1.iter().map(|(w, t)| format!("{w} {t:.1}")).collect::<Vec<_>>().join(", ")
    }
}

/// The actions menu as rows: no icons, each with its shortcut.
fn menu_results(list: &[actions::Action]) -> search::Results {
    let hits = list
        .iter()
        .enumerate()
        .map(|(i, a)| search::Hit { title: a.title.to_string(), detail: a.keys.to_string(), icon: None, action: search::Action::Menu(i), keys: String::new() })
        .collect();
    search::Results { sections: vec![search::Section { title: "Actions".into(), hits, grid: false }], note: String::new() }
}

/// Posts WM_FRAME once per screen refresh while running, so motion keeps
/// the display's own beat (DwmFlush waits for the next composition).
struct Pump {
    on: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    /// A frame is posted and not yet handled: don't pile them up.
    pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// When the display last showed a frame, microseconds after `since`.
    shown: std::sync::Arc<std::sync::atomic::AtomicU64>,
    since: Instant,
}

impl Pump {
    fn start(hwnd: HWND, msg: u32) -> Pump {
        use std::sync::atomic::Ordering;
        let on = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shown = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let since = Instant::now();
        let (o, p, h, at) = (on.clone(), pending.clone(), hwnd.0, shown.clone());
        std::thread::spawn(move || {
            drawing_thread();
            let mut missed = 0u32;
            loop {
                {
                    let (lock, wake) = &*o;
                    let Ok(mut running) = lock.lock() else { return };
                    while !*running {
                        running = match wake.wait(running) {
                            Ok(r) => r,
                            Err(_) => return,
                        };
                    }
                }
                if unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                at.store(since.elapsed().as_micros() as u64, Ordering::Release);
                // One that came while the window was busy with itself is never
                // handled: another goes after it, or nothing would move again.
                let waiting = p.swap(true, Ordering::AcqRel);
                missed = if waiting { missed + 1 } else { 0 };
                if missed % 12 == 0 {
                    unsafe {
                        PostMessageW(HWND(h), msg, WPARAM(0), LPARAM(0));
                    }
                }
            }
        });
        Pump { on, pending, shown, since }
    }

    /// When the display showed its last frame: what to move by, as this
    /// thread may get to it a little sooner or later each time.
    fn beat(&self) -> Instant {
        self.since + std::time::Duration::from_micros(self.shown.load(std::sync::atomic::Ordering::Acquire))
    }

    fn run(&self, on: bool) {
        let (lock, wake) = &*self.on;
        if let Ok(mut running) = lock.lock() {
            *running = on;
            wake.notify_one();
        }
    }

    fn running(&self) -> bool {
        self.on.0.lock().map(|r| *r).unwrap_or(false)
    }

    fn handled(&self) {
        self.pending.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// An owned subject for the actions (see actions::Subject).
enum Subject {
    File(String, bool),
    App(String, Option<String>, bool),
    Setting,
    Sum(String, String),
    Web(String),
    Command,
    /// Text or not, its web address, its file.
    Clip(bool, Option<String>, Option<String>),
}

impl Subject {
    fn borrow(&self) -> actions::Subject<'_> {
        match self {
            Subject::File(p, folder) => actions::Subject::File { path: p, folder: *folder },
            Subject::App(t, p, store) => actions::Subject::App { target: t, program: p.as_deref(), store: *store },
            Subject::Setting => actions::Subject::Setting,
            Subject::Sum(a, t) => actions::Subject::Sum { answer: a, typed: t },
            Subject::Web(u) => actions::Subject::Web { url: u },
            Subject::Command => actions::Subject::Command,
            Subject::Clip(text, link, file) => actions::Subject::Clip { text: *text, link: link.as_deref(), file: file.as_deref() },
        }
    }
}

/// Open a file, app (shell:AppsFolder\\id), Settings page or web address,
/// off the window's thread (some take a moment to start).
/// Every window at once.
fn show_overview() {
    overview::open(None);
}

/// Close Search, if it's open.
fn put_search_away() {
    if let Some((hwnd, true)) = with_app(|app| (app.hwnd, app.state == State::Shown && app.stage.is_none())) {
        unsafe { PostMessageW(hwnd, WM_CLOSE_BAR, WPARAM(0), LPARAM(0)) };
    }
}

fn launch(target: String) {
    launch_with(target, String::new());
}

fn launch_with(target: String, params: String) {
    launch_verb("open", target, params);
}

fn launch_verb(verb: &'static str, target: String, params: String) {
    if only_staged("open something") {
        return;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let p = HSTRING::from(params.as_str());
        let params = if params.is_empty() { PCWSTR::null() } else { PCWSTR(p.as_ptr()) };
        let r = windows::Win32::UI::Shell::ShellExecuteW(HWND(0), &HSTRING::from(verb), &HSTRING::from(target.as_str()), params, PCWSTR::null(), SW_SHOWNORMAL);
        if r.0 <= 32 {
            elog!("couldn't open {target} ({})", r.0);
        }
    });
}

fn show(hwnd: HWND) {
    let started = Instant::now();
    let Some((rect, bench)) = with_app(|app| (app.prepare_show(started), app.bench.is_some())) else { return };
    unsafe {
        // The speed test never takes the keyboard from whatever is in use.
        let activate = if bench { SWP_NOACTIVATE } else { SET_WINDOW_POS_FLAGS(0) };
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_SHOWWINDOW | activate);
        if !bench {
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
        }
    }
    with_app(|app| {
        app.opening.work = started.elapsed().as_secs_f32() * 1000.0;
        let work = app.opening.work;
        if let Ok(commit) = app.bar.compositor().RequestCommitAsync() {
            let _ = commit.SetCompleted(&windows::Foundation::AsyncActionCompletedHandler::new(move |_, _| {
                info!("opened: ready in {work:.1} ms, on screen in {:.1} ms", started.elapsed().as_secs_f32() * 1000.0);
                Ok(())
            }));
        }
    });
}

/// Close the bar, then do what was chosen (`App::after`).
fn close(restore_focus: bool) {
    let Some((previous, after, front, staged)) = with_app(|app| (app.close(restore_focus), app.after.take(), app.previous, app.stage.is_some())) else { return };
    if let Some(p) = previous {
        unsafe {
            SetForegroundWindow(p);
        }
    }
    match after {
        Some(After::Do(act)) => commands::run(act, front, staged),
        Some(After::Paste) if !staged => paste_into(front),
        Some(After::Phone(path)) => phonedrop::send_path(&path),
        _ => {}
    }
}

/// Ctrl+V in `window`, once it has the keyboard and no key is held.
fn paste_into(window: HWND) {
    let to = window.0;
    std::thread::spawn(move || unsafe {
        let held = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
        for _ in 0..60 {
            if GetForegroundWindow().0 == to && ![VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_RETURN].into_iter().any(held) {
                return overview::press(&[VK_CONTROL, VIRTUAL_KEY(b'V' as u16)]);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        info!("not pasted: the app didn't come to the front");
    });
}

fn toggle(hwnd: HWND) {
    match with_app(|app| app.state) {
        Some(State::Shown) => close(true),
        Some(_) => show(hwnd),
        None => {}
    }
}

/// The pointer's position on screen.
fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

/// Mouse position from lparam, in window px.
fn mouse(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

fn modifiers() -> (bool, bool) {
    unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0) }
}

fn handle_key(vk: VIRTUAL_KEY, ctrl: bool, shift: bool, alt: bool) -> bool {
    if vk == VK_RETURN && !alt {
        // A view button chosen with the arrows; a quick key typed.
        let here = with_app(|app| {
            if app.naming.is_some() {
                app.end_naming(true);
                return true;
            }
            match app.hot.filter(|_| app.bar.buds_out()) {
                Some(i) => {
                    app.set_view(search::View::BUTTONS[i]);
                    true
                }
                None => false,
            }
        });
        if here == Some(true) {
            return true;
        }
    }
    // In the actions menu, Enter does the chosen action.
    if vk == VK_RETURN && !ctrl && !alt {
        let chosen = with_app(|app| app.menu.as_ref().and_then(|(l, i)| l.get(*i).map(|a| a.act.clone()))).flatten();
        if let Some(act) = chosen {
            match with_app(|app| app.act(act)).flatten() {
                Some(restore) => close(restore),
                None => {}
            }
            return true;
        }
    }
    // Shortcuts that do an action straight away, as listed in the menu.
    let keys = match (vk, ctrl, shift, alt) {
        (VK_RETURN, true, false, false) => Some("Ctrl+Enter"),
        (VIRTUAL_KEY(0x50), true, true, false) => Some("Ctrl+Shift+P"),
        (VK_RETURN, true, true, false) => Some("Ctrl+Shift+Enter"),
        (VK_RETURN, false, false, true) => Some("Alt+Enter"),
        (VK_RETURN, false, true, false) if with_app(|a| a.view == search::View::Clipboard).unwrap_or(false) => Some("Shift+Enter"),
        (v, true, true, false) if v.0 == b'C' as u16 => Some("Ctrl+Shift+C"),
        // Ctrl+C copies the chosen file, unless text is selected to copy.
        (v, true, false, false) if v.0 == b'C' as u16 && with_app(|a| !a.field.has_selection()).unwrap_or(false) => Some("Ctrl+C"),
        _ => None,
    };
    if let Some(keys) = keys {
        match with_app(|app| app.shortcut(keys)).flatten() {
            Some(Some(restore)) => {
                close(restore);
                return true;
            }
            Some(None) => return true,
            None if vk == VK_RETURN => return true,
            None => {}
        }
    }
    if vk == VK_RETURN {
        // Open the chosen result; focus goes back only if nothing opened.
        match with_app(|app| if app.results.is_empty() { Some(true).filter(|_| app.view == search::View::All) } else { app.open_selected() }).flatten() {
            Some(restore) => close(restore),
            None => {}
        }
        return true;
    }
    let result = with_app(|app| {
        let r = app.key(vk, ctrl, shift);
        if r == Some(false) {
            app.redraw();
        }
        r
    })
    .flatten();
    match result {
        Some(true) => {
            close(true);
            true
        }
        Some(false) => true,
        None => false,
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam.0 as i32 != HOTKEY => {
            window_key(wparam.0 as i32);
            LRESULT(0)
        }
        WM_SHADE => {
            if prefs::get().color == prefs::FROM_WALLPAPER {
                repaint();
            }
            LRESULT(0)
        }
        keys::WM_KEYS => {
            if let Some(what) = keys::Say::from(wparam.0) {
                if what as usize >= keys::Say::Look as usize {
                    look::say(what, lparam.0);
                } else {
                    switcher::say(what);
                }
            }
            LRESULT(0)
        }
        WM_SNAP => {
            snap::to(wparam.0);
            LRESULT(0)
        }
        WM_HOTKEY | WM_TOGGLE => {
            toggle(hwnd);
            LRESULT(0)
        }
        WM_SHOW_BAR => {
            if with_app(|a| a.state) != Some(State::Shown) {
                show(hwnd);
            }
            LRESULT(0)
        }
        WM_WELCOME => {
            welcome::open(wparam.0 == 1);
            LRESULT(0)
        }
        WM_PHONE => {
            phonedrop::test(wparam.0);
            LRESULT(0)
        }
        WM_AFTER => {
            if let Some((Some(After::Do(act)), front, staged)) = with_app(|app| (app.after.take(), app.previous, app.stage.is_some())) {
                commands::run(act, front, staged);
            }
            with_app(|app| {
                app.searched = None;
                app.redraw();
            });
            LRESULT(0)
        }
        WM_CLIPS => {
            with_app(|app| {
                if app.state == State::Shown && app.view == search::View::Clipboard && app.naming.is_none() {
                    app.look_again();
                }
            });
            LRESULT(0)
        }
        WM_OVERVIEW => {
            overview::toggle();
            LRESULT(0)
        }
        WM_CLOSE_BAR => {
            close(wparam.0 == 1);
            LRESULT(0)
        }
        WM_HIDDEN => {
            if with_app(|app| app.hidden(wparam.0)) == Some(true) {
                ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_QUIT_TIDE => {
            DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let t = Instant::now();
            phonedrop::end();
            extras::quit();
            menubar::quit();
            let bar = t.elapsed().as_millis();
            dockwin::quit();
            deskicons::quit();
            info!("quit: Menu Bar {bar} ms, Dock and taskbar {} ms", t.elapsed().as_millis() - bar);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 && !on_stage() {
                phonedrop::end();
                extras::quit();
                taskbar::session_ends();
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Alt+F4 closes the bar, not TIDE.
            close(true);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Clicked elsewhere: close, leaving focus where the click
                // went. Not on the stand-in desktop, so a test keeps its bar
                // whatever else is used meanwhile.
                let (shown, stage) = with_app(|a| (a.state == State::Shown, a.stage.is_some())).unwrap_or((false, false));
                if shown && !stage {
                    info!("closed: another window took the focus");
                    PostMessageW(hwnd, WM_CLOSE_BAR, WPARAM(0), LPARAM(0));
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LENS => {
            with_app(|app| {
                // Hidden: leave frames in the pool. Once it's full Windows
                // stops copying, so a warm capture costs nothing.
                if app.state == State::Hidden {
                    return;
                }
                if app.lens.as_mut().map(|l| l.take_frame()).unwrap_or(false) {
                    app.render_glass();
                }
            });
            LRESULT(0)
        }
        WM_ACCESS => {
            choose_glass();
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let (ctrl, shift) = modifiers();
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            if handle_key(VIRTUAL_KEY(wparam.0 as u16), ctrl, shift, alt) {
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TEST_KEY => {
            handle_key(VIRTUAL_KEY(wparam.0 as u16), lparam.0 & 1 != 0, lparam.0 & 2 != 0, lparam.0 & 4 != 0);
            LRESULT(0)
        }
        WM_CHAR => {
            let unit = wparam.0 as u16;
            with_app(|app| {
                let s = if (0xD800..0xDC00).contains(&unit) {
                    app.high_surrogate = Some(unit);
                    return;
                } else if (0xDC00..0xE000).contains(&unit) {
                    match app.high_surrogate.take() {
                        Some(high) => String::from_utf16_lossy(&[high, unit]),
                        None => return,
                    }
                } else {
                    String::from_utf16_lossy(&[unit])
                };
                app.field.insert(&s);
                app.redraw();
            });
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            with_app(|app| app.place_ime());
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = mouse(lparam);
            let outside = with_app(|app| {
                if let Some(i) = app.bar.bud_at(x, y) {
                    app.set_view(search::View::BUTTONS[i]);
                    return false;
                }
                if let Some(row) = app.bar.row_at(x, y) {
                    app.select(row, false);
                    app.pressed_row = Some(row);
                    return false;
                }
                if !app.bar.contains(x, y) {
                    return !app.bar.on_glass(x, y);
                }
                let (bx, by, _, _) = app.bar.rect();
                let at = app.bar.hit(&app.field, x - bx, y - by);
                if msg == WM_LBUTTONDBLCLK {
                    app.field.select_word(at);
                } else {
                    let (_, shift) = modifiers();
                    app.field.click(at, shift);
                    app.dragging = true;
                }
                app.redraw();
                false
            });
            match outside {
                Some(true) => close(true),
                Some(false) => {
                    SetCapture(hwnd);
                }
                None => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse(lparam);
            with_app(|app| {
                // Hovering a result chooses it, as in Spotlight, but only
                // when the mouse really moves.
                let at = cursor();
                if (at.x, at.y) != (app.mouse_at.x, app.mouse_at.y) && !app.dragging {
                    app.mouse_at = at;
                    if let Some(row) = app.bar.row_at(x, y) {
                        app.select(row, false);
                    }
                    let over = app.bar.bud_at(x, y);
                    if over.is_some() {
                        let mut ask = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        TrackMouseEvent(&mut ask);
                    }
                    app.point_at(over);
                }
                if app.dragging {
                    let (bx, by, _, _) = app.bar.rect();
                    let at = app.bar.hit(&app.field, x - bx, y - by);
                    app.field.click(at, true);
                    app.redraw();
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_app(|app| app.point_at(None));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = (wparam.0 >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
            with_app(|app| app.wheel(notches));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse(lparam);
            let open = with_app(|app| {
                app.dragging = false;
                let pressed = app.pressed_row.take();
                (pressed.is_some() && pressed == app.bar.row_at(x, y)).then(|| app.open_selected()).flatten()
            })
            .flatten();
            let _ = ReleaseCapture();
            if let Some(restore) = open {
                close(restore);
            }
            LRESULT(0)
        }
        WM_INDEX => {
            let items = *Box::from_raw(lparam.0 as *mut Vec<index::Item>);
            with_app(|app| {
                app.items = items;
                dockwin::index_ready(&app.items);
                app.indexed_at = Some(Instant::now());
                app.searched = None;
                if app.state == State::Shown {
                    app.refresh_results();
                }
                info!("memory with index {:.1} MB", memory_mb());
            });
            LRESULT(0)
        }
        WM_FRAME => {
            with_app(|app| {
                app.pump.handled();
                if app.pump.running() {
                    app.frame();
                }
            });
            LRESULT(0)
        }
        WM_PREVIEW => {
            let facts = *Box::from_raw(lparam.0 as *mut preview::Preview);
            with_app(|app| app.facts_read(facts));
            LRESULT(0)
        }
        WM_FILES => {
            let found = *Box::from_raw(lparam.0 as *mut files::Found);
            with_app(|app| app.files_found(found));
            LRESULT(0)
        }
        WM_ICON => {
            let pixels = *Box::from_raw(lparam.0 as *mut index::Pixels);
            with_app(|app| {
                app.asked.remove(&(pixels.icon.clone(), pixels.size));
                app.bar.add_icon(pixels);
                if app.state == State::Shown {
                    app.draw_results(false);
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            let text = with_app(|app| {
                let (bx, _, _, _) = app.bar.rect();
                app.bar.contains(p.x as f32, p.y as f32) && app.bar.over_text(p.x as f32 - bx)
            })
            .unwrap_or(false);
            let cursor = LoadCursorW(None, if text { IDC_IBEAM } else { IDC_ARROW }).unwrap_or_default();
            SetCursor(cursor);
            LRESULT(1)
        }
        WM_SETTINGCHANGE => {
            // Dark/light or accent colour changed; or the wallpaper.
            if with_app(|app| app.stage.is_none()).unwrap_or(false) {
                repaint();
                menubar::refresh_look();
                widgets::wallpaper_changed();
                follow_wallpaper();
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DISPLAYCHANGE => {
            with_app(|app| {
                if let Some(l) = app.lens.as_mut() {
                    l.forget_monitors();
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_GLASS_LOST => {
            match wparam.0 {
                2 if on_stage() => panic!("asked to, for a test"),
                3 if on_stage() => start_afresh("asked to, for a test"),
                test => glass_lost(hwnd, 0, test == 1),
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == GLASS_TIMER => {
            let _ = KillTimer(hwnd, GLASS_TIMER);
            glass_lost(hwnd, GLASS_TRIES.load(std::sync::atomic::Ordering::Relaxed), false);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == COOL_TIMER => {
            with_app(|app| app.cool_down());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIDY_TIMER => {
            let _ = KillTimer(hwnd, TIDY_TIMER);
            with_app(|app| {
                if app.state == State::Hidden {
                    let before = memory_mb();
                    app.bar.tidy();
                    kit::tidy();
                    info!("tidied: memory {:.1} MB, was {before:.1}", memory_mb());
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == APPEAR_TIMER => {
            with_app(|app| {
                if app.waiting_for_glass {
                    info!("mac glass slow: opened with Windows blur");
                    app.start_appearing();
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == BENCH_TIMER => {
            bench_step(hwnd);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// One step of `--bench`: alternately open and close, then report.
fn bench_step(hwnd: HWND) {
    let state = with_app(|app| app.state);
    match state {
        Some(State::Hidden) => {
            let done = with_app(|app| app.bench.as_ref().map(|b| b.left == 0).unwrap_or(true)).unwrap_or(true);
            if done {
                unsafe {
                    let _ = KillTimer(hwnd, BENCH_TIMER);
                }
                with_app(|app| {
                    report(app);
                    info!("memory after bench {:.1} MB", memory_mb());
                });
            } else {
                show(hwnd);
            }
        }
        Some(State::Shown) => {
            with_app(|app| {
                let opening = app.opening;
                if let Some(b) = app.bench.as_mut() {
                    b.left -= 1;
                    b.openings.push(opening);
                }
            });
            close(false);
        }
        _ => {}
    }
}

fn report(app: &mut App) {
    let Some(b) = app.bench.take() else { return };
    let n = b.openings.len().max(1) as f32;
    let work: Vec<f32> = b.openings.iter().map(|o| o.work).collect();
    let glass: Vec<f32> = b.openings.iter().filter_map(|o| o.glass).collect();
    let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let max = |v: &[f32]| v.iter().cloned().fold(0.0, f32::max);
    info!(
        "bench: {} openings; ready avg {:.2} ms, max {:.2} ms; mac glass in {}/{} openings, avg {:.1} ms, max {:.1} ms",
        n,
        avg(&work),
        max(&work),
        glass.len(),
        b.openings.len(),
        avg(&glass),
        max(&glass)
    );
}

/// `--dock-...` test commands: (what, number).
fn dock_test(args: &[String]) -> Option<(usize, f32)> {
    let num = |i: usize| args.get(i + 1).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    for (i, a) in args.iter().enumerate() {
        let what = match a.as_str() {
            "--dock-hover" => 1,
            "--dock-leave" => 2,
            "--dock-bounce" => 3,
            "--dock-press" => 4,
            "--dock-attention" => 5,
            "--dock-show" => 6,
            "--dock-menu" => 7,
            "--dock-lift" => 8,
            "--dock-carry" => 9,
            "--dock-away" => 10,
            "--dock-drop" => 11,
            "--dock-settings" => 12,
            "--dock-resize" => 13,
            // Files held over it, and let go; the phone's icon clicked.
            "--dock-files" => 14,
            "--dock-files-drop" => 15,
            "--dock-phone" => 16,
            _ => continue,
        };
        return Some((what, num(i)));
    }
    None
}

/// The main window's name, so a stage and a real one can run together:
/// with TIDE_ON_STAGE set, commands go to the stage.
fn own_title() -> PCWSTR {
    if std::env::var_os("TIDE_ON_STAGE").is_some() || std::env::args().any(|a| a == "--stage") { w!("TIDE stage copy") } else { w!("TIDE") }
}

/// A TIDE has its windows up.
pub fn is_running() -> bool {
    running().0 != 0
}

fn running() -> HWND {
    unsafe { FindWindowW(CLASS, own_title()) }
}

/// The window of this class that belongs to the same copy as `main`.
fn window_of(main: HWND, class: PCWSTR) -> HWND {
    unsafe {
        let owner = |w: HWND| {
            let mut id = 0;
            GetWindowThreadProcessId(w, Some(&mut id));
            id
        };
        let mut w = HWND(0);
        loop {
            w = FindWindowExW(None, w, class, None);
            if w.0 == 0 || owner(w) == owner(main) {
                return w;
            }
        }
    }
}

/// Commands for a copy that's already running. True if one was sent.
fn send_to_running(args: &[String]) -> bool {
    unsafe {
        let taskbar = args.iter().position(|a| a == "--taskbar").and_then(|i| args.get(i + 1)).map(|v| v == "hide");
        let hwnd = running();
        if let Some(hide) = taskbar {
            let dock = window_of(hwnd, dockwin::CLASS);
            if dock.0 != 0 {
                PostMessageW(dock, dockwin::WM_DOCK_TASKBAR, WPARAM(hide as usize), LPARAM(0));
            } else {
                taskbar::want(hide);
            }
            return true;
        }
        if hwnd.0 == 0 {
            // Nothing to quit; a copy that was stopped may have left the
            // taskbar put away.
            if args.iter().any(|a| a == "--quit") {
                if std::env::var_os("TIDE_ON_STAGE").is_none() {
                    taskbar::restore();
                }
                return true;
            }
            return false;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
        if args.iter().any(|a| a == "--quit") {
            use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
            // Until it has gone, so its files can be replaced.
            let mut id = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut id));
            let process = OpenProcess(PROCESS_SYNCHRONIZE, false, id);
            post(hwnd, WM_QUIT_TIDE);
            if let Ok(p) = process {
                WaitForSingleObject(p, 5000);
                CloseHandle(p);
            }
        } else if args.iter().any(|a| a == "--hide") {
            PostMessageW(hwnd, WM_CLOSE_BAR, WPARAM(1), LPARAM(0));
        } else if args.iter().any(|a| a == "--show") {
            post(hwnd, WM_SHOW_BAR);
        } else if let Some(text) = arg("--type") {
            for unit in text.encode_utf16() {
                PostMessageW(hwnd, WM_CHAR, WPARAM(unit as usize), LPARAM(0));
            }
        } else if let Some((what, n)) = dock_test(args) {
            let dock = window_of(hwnd, dockwin::CLASS);
            if dock.0 != 0 {
                PostMessageW(dock, dockwin::WM_DOCK_TEST, WPARAM(what), LPARAM((n * 100.0).round() as isize));
            }
        } else if let Some(n) = arg("--bar-menu") {
            let bar = window_of(hwnd, menubar::CLASS);
            if bar.0 != 0 {
                PostMessageW(bar, menubar::WM_BAR_TEST, WPARAM(n.parse().unwrap_or(0)), LPARAM(0));
            }
        } else if args.iter().any(|a| a == "--control") {
            let control = window_of(hwnd, control::CLASS);
            if control.0 != 0 {
                PostMessageW(control, control::WM_CONTROL_TOGGLE, WPARAM(0), LPARAM(0));
            }
        } else if args.iter().any(|a| a == "--welcome") {
            PostMessageW(hwnd, WM_WELCOME, WPARAM(arg("--welcome").is_some_and(|v| v == "new") as usize), LPARAM(0));
        } else if args.iter().any(|a| a == "--phone") {
            let n = arg("--phone").and_then(|n| n.parse().ok()).unwrap_or(0);
            PostMessageW(hwnd, WM_PHONE, WPARAM(n), LPARAM(0));
        } else if args.iter().any(|a| a == "--crash" || a == "--afresh") {
            // On the stage only, for the guard's test.
            if std::env::var_os("TIDE_ON_STAGE").is_some() {
                PostMessageW(hwnd, WM_GLASS_LOST, WPARAM(if args.iter().any(|a| a == "--crash") { 2 } else { 3 }), LPARAM(0));
            }
        } else if args.iter().any(|a| a == "--lose-glass") {
            // As if the graphics driver was reset, on the stage only.
            if std::env::var_os("TIDE_ON_STAGE").is_some() {
                PostMessageW(hwnd, WM_GLASS_LOST, WPARAM(1), LPARAM(0));
            }
        } else if args.iter().any(|a| a == "--overview") {
            post(hwnd, WM_OVERVIEW);
        } else if let Some(n) = arg("--look") {
            // One of the stage's own files, by its number, or all of them.
            let (what, which) = match n.as_str() {
                "close" => (keys::Say::LookClose, 0),
                "next" => (keys::Say::LookNext, 0),
                "back" => (keys::Say::LookBack, 0),
                "all" => (keys::Say::Look, -1),
                n => (keys::Say::Look, n.parse().unwrap_or(0)),
            };
            if std::env::var_os("TIDE_ON_STAGE").is_some() {
                PostMessageW(hwnd, keys::WM_KEYS, WPARAM(what as usize), LPARAM(which));
            }
        } else if let Some(name) = arg("--press") {
            // As if it was pressed, on the stage only.
            use keys::Say;
            let what = match name.as_str() {
                "next" => Say::Next,
                "back" => Say::Back,
                "held" => Say::NextHeld,
                "done" => Say::Done,
                "cancel" => Say::Cancel,
                "quit" => Say::Quit,
                "hide" => Say::Hide,
                "windows" => Say::Windows,
                "nextwindow" => Say::NextWindow,
                "backwindow" => Say::BackWindow,
                _ => return true,
            };
            if std::env::var_os("TIDE_ON_STAGE").is_some() {
                PostMessageW(hwnd, keys::WM_KEYS, WPARAM(what as usize), LPARAM(0));
            }
        } else if let Some(n) = arg("--place") {
            PostMessageW(hwnd, WM_SNAP, WPARAM(n.parse().unwrap_or(snap::BACK)), LPARAM(0));
        } else if let Some(name) = arg("--set") {
            let value = args.iter().position(|a| a == "--set").and_then(|i| args.get(i + 2)).cloned().unwrap_or_default();
            let number = match value.as_str() {
                "on" => Some(1.0),
                "off" => Some(0.0),
                v => v.parse::<f32>().ok(),
            };
            let dock = window_of(hwnd, dockwin::CLASS);
            if let (Some(i), Some(v), true) = (prefs::NAMES.iter().chain(&["theme"]).position(|s| *s == name), number, dock.0 != 0) {
                PostMessageW(dock, dockwin::WM_DOCK_SET, WPARAM(i), LPARAM((v * 100.0).round() as isize));
            }
        } else if let Some(name) = arg("--key") {
            let (vk, mods) = match name.as_str() {
                "esc" => (VK_ESCAPE, 0),
                "enter" => (VK_RETURN, 0),
                "left" => (VK_LEFT, 0),
                "up" => (VK_UP, 0),
                "down" => (VK_DOWN, 0),
                "tab" => (VK_TAB, 0),
                "apps" => (VIRTUAL_KEY(b'1' as u16), 1),
                "files" => (VIRTUAL_KEY(b'2' as u16), 1),
                "commands" => (VIRTUAL_KEY(b'3' as u16), 1),
                "clipboard" => (VIRTUAL_KEY(b'4' as u16), 1),
                "groupdown" => (VK_DOWN, 1),
                "right" => (VK_RIGHT, 0),
                "home" => (VK_HOME, 0),
                "end" => (VK_END, 0),
                "back" => (VK_BACK, 0),
                "del" => (VK_DELETE, 0),
                "selectall" => (VIRTUAL_KEY(b'A' as u16), 1),
                "wordleft" => (VK_LEFT, 1),
                "selectwordleft" => (VK_LEFT, 3),
                "undo" => (VIRTUAL_KEY(b'Z' as u16), 1),
                "quicklook" => (VIRTUAL_KEY(b'Y' as u16), 1),
                "actions" => (VIRTUAL_KEY(b'K' as u16), 1),
                "reveal" => (VK_RETURN, 1),
                _ => return true,
            };
            PostMessageW(hwnd, WM_TEST_KEY, WPARAM(vk.0 as usize), LPARAM(mods));
        } else {
            post(hwnd, WM_TOGGLE);
        }
        true
    }
}

fn main() -> windows::core::Result<()> {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--icons") {
        helper::serve();
    }
    guard::note_panics();
    guard::run(&args);
    deskicons::run(&args);
    if send_to_running(&args) {
        return Ok(());
    }
    // Before anything of TIDE's is kept.
    let greet = (!welcome::seen()).then(welcome::brand_new);
    let stage_mode = args.iter().any(|a| a == "--stage");
    let light = args.iter().any(|a| a == "--light");
    let bench: Option<u32> = args.iter().position(|a| a == "--bench").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok());

    info!("memory at start {:.1} MB", memory_mb());
    stay_quick();
    if stage_mode {
        // The stand-in desktop always starts the same, and saves nothing.
        prefs::pretend(prefs::Prefs { auto_hide: args.iter().any(|a| a == "--autohide"), ..Default::default() });
        ON_STAGE.store(true, std::sync::atomic::Ordering::Relaxed);
        system::pretend();
    }
    if prefs::get().liquid() {
        // Ready by the time the first window wants glass.
        lens::warm();
    }
    let with_dock = bench.is_none() && !args.iter().any(|a| a == "--no-dock");
    let mut going = (with_dock && !stage_mode).then(taskbar::begin);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)?;
        let options = DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
        let _queue = CreateDispatcherQueueController(options)?;

        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, CLASS, own_title(), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
        // No Windows fade on show/hide: the bar animates itself.
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);

        info!("memory with window {:.1} MB", memory_mb());
        let device = lens::create_device()?;
        info!("memory with direct3d {:.1} MB", memory_mb());
        let kit = kit::Kit::new(&device)?;
        let colours = palette(stage_mode.then_some(light));
        restyle(&colours);
        let mut bar = bar::Bar::new(hwnd, colours, &kit)?;
        info!("memory with bar {:.1} MB", memory_mb());
        let mut stage: Option<stage::Stage> = None;
        let (mut window, mut scale) = (RECT::default(), 1.0);
        if stage_mode {
            // Lay the stand-in desktop out around where the bar opens.
            let (work, s) = monitor_frame(active_monitor());
            let (x, y) = placement(work, s);
            // The stage leaves room for the tallest results panel.
            let rect = RECT { left: x, top: y, right: x + ((bar::BAR_W + 2.0 * bar::MARGIN) * s) as i32, bottom: y + ((bar::BAR_H + 2.0 * bar::MARGIN + 600.0) * s) as i32 };
            window = rect;
            scale = s;
            let pad = (160.0 * s) as i32;
            let area = RECT { left: rect.left - pad * 2, top: rect.top - pad, right: rect.right + pad * 2, bottom: rect.bottom + pad };
            let st = stage::Stage::new(area, s, light)?;
            info!("stage at {} {} {} {}", area.left, area.top, area.right, area.bottom);
            stage = Some(st);
            bar.layout(scale)?;
        }

        let dock_palette = palette(stage_mode.then_some(light));
        let dock_stage = stage.as_ref().map(|st| std::rc::Rc::new(dockwin::StageView {
            area: RECT { left: st.origin.0, top: st.origin.1, right: st.origin.0 + st.width as i32, bottom: st.origin.1 + st.height as i32 },
            pixels: st.pixels.clone(),
            width: st.width,
            height: st.height,
        }));
        if let Some(st) = &dock_stage {
            shade::learn_from(&st.pixels);
        }
        let app = App {
            hwnd,
            bar,
            lens: None,
            kit: kit.clone(),
            field: text::Field::default(),
            state: State::Hidden,
            generation: 0,
            previous: HWND(0),
            window,
            scale,
            stage,
            high_surrogate: None,
            dragging: false,
            opened_at: None,
            opening: Opening::default(),
            bench: bench.map(|n| Bench { left: n, openings: Vec::new() }),
            motion: true,
            waiting_for_glass: false,
            items: Vec::new(),
            indexed_at: None,
            usage: index::Usage::load(),
            worker: index::Worker::start(hwnd, WM_INDEX, WM_ICON),
            browser: index::browser(),
            results: search::Results::default(),
            file_search: files::FileSearch::start(hwnd, WM_FILES),
            files: Vec::new(),
            files_for: None,
            view: search::View::All,
            searched: None,
            after: None,
            naming: None,
            hot: None,
            valued: None,
            selected: 0,
            asked: Default::default(),
            quick_look: false,
            clip_look: true,
            preview: preview::Loader::start(hwnd, WM_PREVIEW, false),
            facts: None,
            menu: None,
            pump: Pump::start(hwnd, WM_FRAME),
            last_frame: Instant::now(),
            frames: 0,
            frame_work: 0.0,
            mouse_at: cursor(),
            pressed_row: None,
        };
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        lens::tell_of_loss(hwnd, WM_GLASS_LOST);
        if stage_mode {
            with_app(|app| app.set_liquid(prefs::get().liquid()));
        }
        clips::tell(hwnd, WM_CLIPS);
        if stage_mode {
            clips::pretend();
        } else if bench.is_none() && prefs::get().clips != 0 {
            clips::set_on(true);
        }
        if with_dock {
            let t = Instant::now();
            let started = (|| -> windows::core::Result<()> {
                menu::start(&kit, dock_palette, dock_stage.clone())?;
                dockwin::start(&kit, dock_palette, dock_stage.clone())?;
                settings::start(&kit, dock_palette, dock_stage.clone());
                control::start(&kit, dock_palette, dock_stage.clone())?;
                overview::start(&kit, dock_palette, dock_stage.clone());
                banner::start(&kit, dock_palette, dock_stage.clone());
                switcher::start(&kit, dock_palette, dock_stage.clone())?;
                look::start(&kit, dock_palette, dock_stage.clone())?;
                welcome::start(&kit, dock_palette, dock_stage.clone());
                phonedrop::start(&kit, dock_palette, dock_stage.clone());
                if let Some(s) = &dock_stage {
                    snap::pretend(s.area);
                }
                overview::set_corner(prefs::get().corner);
                widgets::start(&kit, dock_palette, dock_stage.clone());
                if stage_mode {
                    extras::pretend();
                }
                menubar::start(&kit, dock_stage, prefs::get().menu_bar);
                extras::follow();
                deskicons::follow();
                Ok(())
            })();
            match started {
                Ok(()) => {
                    if let Some(g) = going.as_mut() {
                        g.keep();
                    }
                    if let (Some(new), false) = (greet, stage_mode) {
                        // Once the desktop is quiet.
                        let main = hwnd.0;
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(1200));
                            PostMessageW(HWND(main), WM_WELCOME, WPARAM(new as usize), LPARAM(0));
                        });
                    }
                    info!("dock ready in {:.1} ms, memory {:.1} MB", t.elapsed().as_secs_f32() * 1000.0, memory_mb());
                }
                Err(e) => {
                    elog!("dock failed to start: {}", e.message());
                    // Back comes the taskbar.
                    drop(going.take());
                }
            }
        }
        // `--query TEXT`: start with a search typed (for timing opens with results).
        if let Some(q) = args.iter().position(|a| a == "--query").and_then(|i| args.get(i + 1)) {
            with_app(|app| app.field.insert(q));
        }

        // On the stage only when that's what is tested.
        if (!stage_mode && bench.is_none()) || std::env::var_os("TIDE_GUARD_TEST").is_some() {
            guard::post();
        }

        // The stage is only for pictures: it takes no shortcut.
        let hotkey = if stage_mode {
            "none on the stage".into()
        } else {
            take_window_keys(hwnd);
            if with_dock {
                listen();
                follow_wallpaper();
            }
            take_shortcut(hwnd)
        };

        if !stage_mode {
            let h = hwnd.0;
            lens::request_access(move || post(HWND(h), WM_ACCESS));
        }
        info!("TIDE started in {:.1} ms; shortcut {hotkey}", started.elapsed().as_secs_f32() * 1000.0);

        if bench.is_some() {
            SetTimer(hwnd, BENCH_TIMER, 400, None);
        } else if stage_mode || args.iter().any(|a| a == "--open") {
            post(hwnd, WM_SHOW_BAR);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // The taskbar and the screen's room are back by now (WM_DESTROY). End
        // at once: the usual clean-up lets go of the drawing objects after
        // their message queue is gone, which Windows counts as a crash.
        end()
    }
}
