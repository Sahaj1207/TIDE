//! TIDE's Settings, laid out as macOS lays out System Settings: sections
//! down the side, and rows in rounded groups with a switch, a slider or a
//! pop-up choice at the end. A change works at once and is saved.
//!
//! A plain window, drawn only when something in it changes; it's made the
//! first time it's opened and forgets its picture when closed.

use crate::bar::Palette;
use crate::dockwin::{self, StageView};
use crate::kit::{paint, rgba, Kit, ShadowShape};
use crate::menu::{self, Anchor, Pick, Row};
use crate::prefs::{self, Prefs};
use crate::{elog, extras, info, login, taskbar, Pump};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result, PCWSTR};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateRoundRectRgn, DeleteObject, ScreenToClient, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{DropShadow, SpriteVisual};

pub const CLASS: PCWSTR = w!("TIDE.Settings");
const SHADE_CLASS: PCWSTR = w!("TIDE.Shade");
const WM_SETTINGS_FRAME: u32 = WM_APP + 60;

/// The sections, by place.
const SECTIONS: [&str; 7] = ["General", "Appearance", "Dock", "Menu Bar", "Windows", "Desktop", "Search"];
pub const GENERAL: usize = 0;
const LOOKS: usize = 1;
pub const DOCK: usize = 2;
pub const MENU_BAR: usize = 3;
const WINDOWS: usize = 4;
pub const DESKTOP: usize = 5;

// Sizes, points.
const W: f32 = 700.0;
const H: f32 = 540.0;
/// The sidebar: a rounded panel this far inside the window.
const INSET: f32 = 8.0;
const SIDE_W: f32 = 204.0;
const SIDE_R: f32 = 14.0;
/// The window's corners, around the sidebar's: macOS 26's are this big.
const WINDOW_R: f32 = SIDE_R + INSET;
/// The window's shadow: how soft, how far down, and the room it needs.
const SHADE_BLUR: f32 = 44.0;
const SHADE_Y: f32 = 16.0;
const SHADE_ROOM: f32 = 64.0;
const SECTION_Y: f32 = 58.0;
const SECTION_H: f32 = 32.0;
const SHADE_IN_FRONT: f32 = 0.42;
const SHADE_BEHIND: f32 = 0.22;
/// The window can be dragged by its top.
const TOP: f32 = 52.0;
const LEFT: f32 = INSET + SIDE_W + 20.0;
const RIGHT: f32 = W - 20.0;
const ROW_H: f32 = 40.0;
/// A row with a note under its title, or a slider.
const TALL_H: f32 = 52.0;
/// A row of cards to choose from: its height, a card's place in it and size,
/// and from one card to the next.
const CARDS_H: f32 = 93.0;
const CARD_Y: f32 = 31.0;
const CARD: (f32, f32) = (52.0, 36.0);
const CARD_STEP: f32 = 61.3;
/// A row of colours: how far apart, and how big.
const DOT_STEP: f32 = 25.0;
const DOT_R: f32 = 8.0;
const GROUP_GAP: f32 = 14.0;
const GROUP_R: f32 = 12.0;
const PAD: f32 = 14.0;
const SLIDER_W: f32 = 200.0;
const SWITCH: (f32, f32) = (38.0, 18.0);
/// Close, minimize, zoom: their middles from the left, and across.
const LIGHTS: [f32; 3] = [28.0, 48.0, 68.0];
const LIGHT_Y: f32 = 28.0;
const LIGHT_R: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Control {
    Switch(bool),
    /// From 0 to 1, with words for its ends.
    Slider(f32, &'static str, &'static str),
    /// Which of these.
    Choice(&'static [&'static str], usize),
    /// The same, as pictures side by side.
    Cards(&'static [&'static str], usize),
    /// The same, as `prefs::COLORS`' dots.
    Dots(usize),
    Button(&'static str),
}

/// A row: `name` is the setting's (`prefs::NAMES`, or one of `set`'s own).
#[derive(Clone, Debug, PartialEq)]
struct Line {
    name: &'static str,
    title: &'static str,
    note: String,
    control: Control,
    on: bool,
}

impl Line {
    fn height(&self) -> f32 {
        if matches!(self.control, Control::Cards(..)) {
            return CARDS_H;
        }
        if self.note.is_empty() && !matches!(self.control, Control::Slider(..)) { ROW_H } else { TALL_H }
    }
}

/// What the window shows that isn't in `Prefs`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Facts {
    login: bool,
    taskbar: bool,
    /// The shortcut that works now (`prefs::SHORTCUT`).
    shortcut: Option<u8>,
    /// Another app has the keys for these.
    overview_taken: bool,
    snap_taken: bool,
    /// The user has a theme of their own.
    yours: bool,
    /// The desktop syncs to other PCs, and so many of its shortcuts are for
    /// everyone on this one.
    synced: bool,
    shared: usize,
    /// It has no battery to show.
    plugged: bool,
}

/// What a slider's setting runs between.
fn range(name: &str) -> (f32, f32) {
    match name {
        "size" => prefs::SIZE,
        "peak" => prefs::PEAK,
        "wait" => prefs::WAIT,
        "tint" => prefs::TINT,
        _ => (0.0, 1.0),
    }
}

/// A slider's setting from its place, in steps that make sense.
fn slid(name: &str, at: f32) -> f32 {
    let (low, high) = range(name);
    let v = low + at.clamp(0.0, 1.0) * (high - low);
    match name {
        "size" => v.round(),
        "wait" => (v / 10.0).round() * 10.0,
        _ => (v * 20.0).round() / 20.0,
    }
}

/// A section's rows, in groups.
fn page(section: usize, p: &Prefs, f: &Facts) -> Vec<Vec<Line>> {
    let line = |name, title, control| Line { name, title, note: String::new(), control, on: true };
    let noted = |name, title, note: &str, control| Line { name, title, note: note.into(), control, on: true };
    let switch = |name| Control::Switch(p.number(name) == 1.0);
    let slider = |name: &str, low, high| {
        let (a, b) = range(name);
        Control::Slider((p.number(name) - a) / (b - a), low, high)
    };
    let choice = |name: &str, list| Control::Choice(list, p.number(name) as usize);
    let when = |on: bool, l: Line| Line { on, ..l };
    match section {
        GENERAL => vec![
            vec![line("login", "Open TIDE at login", Control::Switch(f.login)), line("taskbar", "Hide the Windows taskbar", Control::Switch(f.taskbar))],
            vec![line("motion", "Animations", choice("motion", &prefs::MOTION))],
            vec![
                line("defaults", "Start again with TIDE’s own settings", Control::Button("Reset…")),
                line("quit", "Quit TIDE and go back to Windows’ own look", Control::Button("Quit")),
            ],
        ],
        LOOKS => vec![
            vec![line("theme", "Theme", Control::Cards(&prefs::THEMES[..if f.yours { prefs::YOURS + 1 } else { prefs::YOURS }], p.theme_now()))],
            vec![line("look", "Appearance", choice("look", &prefs::LOOK)), {
                let note = if p.color == prefs::FROM_WALLPAPER { "Follows your wallpaper." } else { "The last one follows your wallpaper." };
                noted("color", "Color", note, Control::Dots(p.color as usize))
            }, line("icons", "Icon and widget style", Control::Cards(&prefs::ICONS, p.icons as usize))],
            vec![
                noted("glass", "Glass", if p.liquid() { "Bends and blurs what’s behind it, live." } else { "Lighter on the PC, and shows in screen recordings." }, choice("glass", &prefs::GLASS)),
                when(p.liquid(), line("tint", "Tint", slider("tint", "Clear", "Tinted"))),
            ],
        ],
        DESKTOP => vec![
            vec![{
                let note = match f.shared {
                    _ if p.icons == 0 => "Choose an icon style in Appearance first.".to_string(),
                    _ if f.synced && !p.desk_icons => "OneDrive syncs your desktop. On other PCs they\u{2019}d look blank.".to_string(),
                    1 if p.desk_icons => "One shortcut is for everyone on this PC and stays as it is.".to_string(),
                    n if n > 0 && p.desk_icons => format!("{n} shortcuts are for everyone on this PC and stay as they are."),
                    _ => "Your app shortcuts take this style. Off puts yours back.".to_string(),
                };
                when(p.icons > 0, noted("deskicons", "Match the icons on the desktop", &note, switch("deskicons")))
            }],
            vec![line("widgets", "Show widgets on the desktop", switch("widgets"))],
            vec![
                when(p.widgets, line("wclock", "Clock", switch("wclock"))),
                when(p.widgets, line("wcalendar", "Calendar", switch("wcalendar"))),
                when(p.widgets && !f.plugged, line("wbattery", "Battery", switch("wbattery"))),
                when(p.widgets, line("wmusic", "Now Playing", switch("wmusic"))),
                when(p.widgets, line("wpc", "Processor, memory and disk", switch("wpc"))),
            ],
        ],
        DOCK => vec![
            vec![
                line("size", "Size", slider("size", "Small", "Large")),
                line("magnify", "Magnify icons under the pointer", switch("magnify")),
                when(p.magnify, line("peak", "Magnification", slider("peak", "Small", "Large"))),
            ],
            vec![
                line("autohide", "Automatically hide and show the Dock", switch("autohide")),
                when(p.auto_hide, line("wait", "Wait before it shows", slider("wait", "None", "Long"))),
            ],
            vec![
                line("attention", "When an app wants attention", choice("attention", &prefs::ATTENTION)),
                line("bounce", "Animate opening apps", switch("bounce")),
                line("dots", "Show dots under open apps", switch("dots")),
                line("intoicon", "Minimize windows into their app’s icon", switch("intoicon")),
            ],
        ],
        MENU_BAR => vec![
            vec![line("menubar", "Show the Menu Bar", switch("menubar"))],
            vec![
                when(p.menu_bar, line("date", "Show the date", switch("date"))),
                when(p.menu_bar, line("clock", "Time", choice("clock", &prefs::CLOCK))),
                when(p.menu_bar, line("seconds", "Show seconds", switch("seconds"))),
            ],
            vec![when(p.menu_bar, line("percent", "Show battery percentage", switch("percent")))],
            {
                let note = if f.taskbar { "Apps that keep running without a window." } else { "They\u{2019}re on the Windows taskbar while that shows." };
                vec![
                    when(p.menu_bar && f.taskbar, noted("extras", "Show background apps", note, switch("extras"))),
                    when(p.menu_bar && f.taskbar && p.extras, noted("kept", "Apps that stay in view", "The others are behind the arrow.", Control::Button("Choose…"))),
                ]
            },
        ],
        WINDOWS => {
            let keys = match p.overview {
                _ if f.overview_taken => "Another app has those keys. Choose others.",
                0 => "Ctrl+Win+\u{2193} shows only the front app\u{2019}s windows.",
                1 => "As on a Mac. Ctrl+\u{2193} shows only the front app\u{2019}s windows.",
                _ => "It\u{2019}s in Control Center and Search too.",
            };
            let snap = if f.snap_taken { "Another app has some of those keys." } else { "Two arrows make a quarter. Enter fills, Backspace puts it back." };
            vec![
                vec![noted("overview", "See every window", keys, choice("overview", &prefs::OVERVIEW)), line("corner", "By moving the pointer into a corner", choice("corner", &prefs::CORNER))],
                vec![noted("snap", "Move windows with Ctrl+Alt+arrows", snap, switch("snap")), line("gaps", "Leave a margin around moved windows", switch("gaps"))],
                vec![
                    noted("switcher", "Alt+Tab shows one icon for each app", "While holding Alt: Q quits, H hides, \u{2193} shows the app\u{2019}s windows.", switch("switcher")),
                    noted("quicklook", "Quick Look with the Space key", "Select a file in File Explorer, then press Space to see it.", switch("quicklook")),
                ],
            ]
        }
        _ => {
            let note = match f.shortcut {
                Some(n) if n == p.shortcut => "Opens Search from anywhere.".to_string(),
                Some(n) => format!("Another app has that one. {} works for now.", prefs::SHORTCUT[n as usize]),
                None => "Another app has that one. Choose another.".to_string(),
            };
            vec![vec![
                noted("shortcut", "Keyboard shortcut", &note, choice("shortcut", &prefs::SHORTCUT)),
                noted("files", "Find files and folders too", "By name and contents, from Windows’ own index.", switch("files")),
                noted("clips", "Clipboard history", "Kept in memory, never saved or sent. No passwords.", choice("clips", &prefs::CLIPS)),
            ]]
        }
    }
}

/// Each group's top and height, and each row's, points.
fn places(groups: &[Vec<Line>]) -> (Vec<(f32, f32)>, Vec<(f32, f32)>) {
    let mut y = TOP + 6.0;
    let (mut boxes, mut rows) = (Vec::new(), Vec::new());
    for g in groups {
        let top = y;
        for l in g {
            rows.push((y, l.height()));
            y += l.height();
        }
        boxes.push((top, y - top));
        y += GROUP_GAP;
    }
    (boxes, rows)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Light(usize),
    Section(usize),
    /// A row, by its place in the section.
    Line(usize),
}

/// What's at (x, y), points in the window.
fn spot(x: f32, y: f32, rows: &[(f32, f32)]) -> Option<Spot> {
    if let Some(i) = LIGHTS.iter().position(|l| (x - l).hypot(y - LIGHT_Y) <= LIGHT_R + 3.0) {
        return Some(Spot::Light(i));
    }
    if x >= INSET + 8.0 && x < INSET + SIDE_W - 8.0 {
        let i = (y - SECTION_Y) / SECTION_H;
        return (i >= 0.0 && (i as usize) < SECTIONS.len()).then_some(Spot::Section(i as usize));
    }
    (x >= LEFT && x < RIGHT).then(|| rows.iter().position(|(t, h)| y >= *t && y < t + h)).flatten().map(Spot::Line)
}

/// Where card `i` is in its row, points from the window's left.
fn card_x(i: usize) -> f32 {
    LEFT + PAD + i as f32 * CARD_STEP
}

/// Where colour `i`'s middle is.
fn dot_x(i: usize) -> f32 {
    RIGHT - PAD - DOT_R - 2.0 - (prefs::COLORS.len() - 1 - i) as f32 * DOT_STEP
}

/// A slider's track in its row, points.
fn track() -> (f32, f32) {
    (RIGHT - PAD - SLIDER_W, RIGHT - PAD)
}

struct Window {
    hwnd: HWND,
    kit: Kit,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    stage: Option<Rc<StageView>>,
    palette: Palette,
    scale: f32,
    section: usize,
    prefs: Prefs,
    facts: Facts,
    shown: bool,
    active: bool,
    /// The pointer is over the close and minimize buttons.
    over_lights: bool,
    tracking: bool,
    /// The slider being dragged.
    dragging: Option<&'static str>,
    /// The background apps to choose from: program, name, in the bar.
    apps: Vec<(String, String, bool)>,
    /// Whose choices are open.
    choosing: Option<&'static str>,
    /// Switches on their way: how far on, 0 to 1.
    knobs: HashMap<&'static str, f32>,
    /// A sample icon in every style, and what it was drawn for.
    samples: RefCell<Option<(u32, [u8; 4], Vec<Vec<u8>>)>>,
    pump: Pump,
    last_frame: Instant,
}

/// The window's shadow, in a window of its own right behind it that takes
/// no clicks.
struct Shade {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    shape: SpriteVisual,
    shadow: DropShadow,
    scale: f32,
}

impl Shade {
    fn new(kit: &Kit, over_stage: bool) -> Result<Shade> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(shade_proc), hInstance: instance.into(), lpszClassName: SHADE_CLASS, ..Default::default() });
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP | if over_stage { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
            let hwnd = CreateWindowExW(ex, SHADE_CLASS, w!(""), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
            if hwnd.0 == 0 {
                return Err(windows::core::Error::from_win32());
            }
            let target = kit.target(hwnd)?;
            let shape = kit.compositor.CreateSpriteVisual()?;
            let shadow = kit.compositor.CreateDropShadow()?;
            shadow.SetColor(windows::UI::Color { A: 255, R: 0, G: 0, B: 0 })?;
            shadow.SetOpacity(SHADE_IN_FRONT)?;
            shape.SetShadow(&shadow)?;
            target.SetRoot(&shape)?;
            Ok(Shade { hwnd, _target: target, shape, shadow, scale: 0.0 })
        }
    }

    fn set_scale(&mut self, kit: &Kit, s: f32) -> Result<()> {
        if self.scale == s {
            return Ok(());
        }
        self.scale = s;
        self.shape.SetOffset(Vector3 { X: SHADE_ROOM * s, Y: SHADE_ROOM * s, Z: 0.0 })?;
        self.shape.SetSize(Vector2 { X: (W * s).round(), Y: (H * s).round() })?;
        self.shadow.SetBlurRadius(SHADE_BLUR * s)?;
        self.shadow.SetOffset(Vector3 { X: 0.0, Y: SHADE_Y * s, Z: 0.0 })?;
        ShadowShape::new().fit(&kit.compositor, &kit.graphics, &self.shadow, W * s, H * s, WINDOW_R * s)
    }

    /// Follow the window: where it is, right behind it, gone when it is.
    fn follow(&self, window: HWND) {
        unsafe {
            if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
                ShowWindow(self.hwnd, SW_HIDE);
                return;
            }
            let mut r = RECT::default();
            GetWindowRect(window, &mut r);
            let room = (SHADE_ROOM * self.scale) as i32;
            let _ = SetWindowPos(self.hwnd, window, r.left - room, r.top - room, r.right - r.left + 2 * room, r.bottom - r.top + 2 * room, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

unsafe extern "system" fn shade_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

struct Parts {
    kit: Kit,
    palette: Palette,
    stage: Option<Rc<StageView>>,
}

thread_local! {
    static PARTS: RefCell<Option<Parts>> = RefCell::new(None);
    static WINDOW: RefCell<Option<Window>> = RefCell::new(None);
    static SHADE: RefCell<Option<Shade>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    WINDOW.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_shade(f: impl FnOnce(&mut Shade)) {
    SHADE.with(|cell| {
        if let Ok(mut s) = cell.try_borrow_mut() {
            if let Some(s) = s.as_mut() {
                f(s);
            }
        }
    });
}

fn staged() -> bool {
    PARTS.with(|p| p.borrow().as_ref().map_or(true, |p| p.stage.is_some()))
}

/// Keep what the window will be made with.
pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) {
    PARTS.with(|p| *p.borrow_mut() = Some(Parts { kit: kit.clone(), palette, stage }));
}

pub fn set_palette(palette: Palette) {
    PARTS.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.palette = palette;
        }
    });
    with(|w| {
        w.palette = palette;
        w.dress();
        w.draw();
    });
}

/// Open the window at a section, or bring it forward.
pub fn open(section: usize) {
    if with(|_| ()).is_none() {
        let made = PARTS.with(|p| p.borrow().as_ref().map(|p| make(&p.kit, p.palette, p.stage.clone())));
        match made {
            Some(Ok(w)) => WINDOW.with(|cell| *cell.borrow_mut() = Some(w)),
            Some(Err(e)) => return elog!("settings failed to open: {}", e.message()),
            None => return,
        }
    }
    let ready = with(|w| {
        w.section = section.min(SECTIONS.len() - 1);
        w.read();
        if !w.shown {
            w.place();
        }
        w.draw();
        w.shown = true;
        (w.hwnd, w.stage.is_some())
    });
    if let Some((hwnd, stage)) = ready {
        unsafe {
            if stage {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
                SetForegroundWindow(hwnd);
            }
        }
    }
}

/// Settings may have changed elsewhere: show them as they are.
pub fn look_again() {
    with(|w| {
        if w.shown {
            w.read();
            w.draw();
            w.move_knobs();
        }
    });
}

/// Change a setting by name. `dragging`: more to come.
pub fn set(name: &str, value: f32, dragging: bool) {
    if !dragging {
        info!("settings: {name} set to {value}");
    }
    match name {
        "login" if !staged() => login::set_tide(value == 1.0),
        "taskbar" => dockwin::set_taskbar(value == 1.0),
        "defaults" => change(Prefs::default(), false),
        "kept" => {
            if let Some((app, _, on)) = with(|w| w.apps.get(value as usize).cloned()).flatten() {
                extras::keep(&app, !on);
            }
        }
        "theme" => {
            if let Some(t) = prefs::theme(value as usize) {
                change(prefs::get().dressed(t), dragging);
                dockwin::try_out(false);
            }
        }
        _ => {
            let mut p = prefs::get();
            if !p.set(name, value) {
                return;
            }
            change(p, dragging);
            // Come out and show what it does.
            match name {
                "peak" | "magnify" => dockwin::try_out(p.magnify),
                "size" | "autohide" | "dots" | "intoicon" | "tint" | "glass" | "icons" | "color" | "look" => dockwin::try_out(false),
                _ => {}
            }
        }
    }
    look_again();
}

/// Use `p` from now on, everywhere.
fn change(p: Prefs, dragging: bool) {
    let was = prefs::get();
    prefs::put(p, !dragging);
    dockwin::changed(p, dragging);
    if !dragging {
        crate::changed(was, p);
        crate::menubar::changed(was, p);
    }
}

fn make(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) -> Result<Window> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(settings_proc), hInstance: instance.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        // A usual window, so it minimizes, has a shadow and shows in
        // Alt+Tab; its own frame is taken off (WM_NCCALCSIZE).
        let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("TIDE Settings"), WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, 0, 0, 100, 100, None, None, instance, None);
        if hwnd.0 == 0 {
            return Err(windows::core::Error::from_win32());
        }
        // Its corners and shadow are TIDE's, not Windows' small ones.
        let square = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &square as *const _ as _, 4);
        match Shade::new(kit, stage.is_some()) {
            Ok(s) => SHADE.with(|cell| *cell.borrow_mut() = Some(s)),
            Err(e) => elog!("settings: no shadow: {}", e.message()),
        }
        let target = kit.target(hwnd)?;
        let content = kit.compositor.CreateSpriteVisual()?;
        content.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&content)?;
        // For Alt+Tab and the taskbar.
        for (which, size) in [(ICON_BIG, 48), (ICON_SMALL, 24)] {
            if let Some(icon) = window_icon(kit, size) {
                SendMessageW(hwnd, WM_SETICON, WPARAM(which as usize), LPARAM(icon.0));
            }
        }
        let w = Window {
            hwnd,
            kit: kit.clone(),
            _target: target,
            content,
            stage,
            palette,
            scale: 1.0,
            section: GENERAL,
            prefs: prefs::get(),
            facts: Facts::default(),
            shown: false,
            active: true,
            over_lights: false,
            tracking: false,
            dragging: None,
            apps: Vec::new(),
            choosing: None,
            knobs: HashMap::new(),
            samples: RefCell::new(None),
            pump: Pump::start(hwnd, WM_SETTINGS_FRAME),
            last_frame: Instant::now(),
        };
        w.dress();
        Ok(w)
    }
}

fn window_icon(kit: &Kit, size: i32) -> Option<HICON> {
    let bits = kit.pixels(size as u32, size as u32, |dc| crate::kit::settings_icon(dc, size as f32)).ok()?;
    let see_through = vec![0u8; (size * size / 8) as usize];
    unsafe {
        let (colour, mask) = (CreateBitmap(size, size, 1, 32, Some(bits.as_ptr() as _)), CreateBitmap(size, size, 1, 1, Some(see_through.as_ptr() as _)));
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: colour });
        let _ = (DeleteObject(colour), DeleteObject(mask));
        icon.ok()
    }
}

impl Window {
    /// Windows' own edge around the window, light or dark.
    fn dress(&self) {
        let dark = BOOL::from(self.palette.dark);
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        }
    }

    fn read(&mut self) {
        self.prefs = prefs::get();
        // The stage shows no facts about this PC.
        self.facts = match self.stage {
            Some(_) => Facts { login: false, taskbar: true, shortcut: Some(self.prefs.shortcut), yours: prefs::theme(prefs::YOURS).is_some(), ..Facts::default() },
            None => {
                let (overview_taken, snap_taken) = crate::keys_taken();
                let (synced, shared) = if self.section == DESKTOP { crate::deskicons::facts() } else { (self.facts.synced, self.facts.shared) };
                Facts { login: login::tide_is_on(), taskbar: taskbar::wanted(), shortcut: crate::shortcut(), overview_taken, snap_taken, yours: prefs::theme(prefs::YOURS).is_some(), synced, shared, plugged: crate::widgets::battery().is_none() }
            }
        };
    }

    /// In the middle of the screen, a little high, as macOS puts windows.
    fn place(&mut self) {
        let (screen, scale) = dockwin::main_display();
        self.scale = scale;
        let area = self.stage.as_ref().map(|s| s.area).unwrap_or(screen);
        let (w, h) = ((W * scale).round() as i32, (H * scale).round() as i32);
        let x = (area.left + area.right - w) / 2;
        let y = area.top + ((area.bottom - area.top - h) as f32 * 0.42) as i32;
        let shaded = self.kit.clone();
        with_shade(|s| {
            let _ = s.set_scale(&shaded, scale);
        });
        unsafe {
            // The corners take no clicks. The region has no soft edge, so
            // it's a little outside the drawn one.
            let r = ((WINDOW_R * scale - 2.0) * 2.0) as i32;
            SetWindowRgn(self.hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r), true);
            let _ = SetWindowPos(self.hwnd, HWND(0), x, y.max(area.top), w, h, SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED);
        }
    }

    fn groups(&self) -> Vec<Vec<Line>> {
        page(self.section, &self.prefs, &self.facts)
    }

    fn lines(&self) -> Vec<Line> {
        self.groups().into_iter().flatten().collect()
    }

    fn at(&self, x: f32, y: f32) -> Option<Spot> {
        spot(x / self.scale, y / self.scale, &places(&self.groups()).1)
    }

    /// Switches that changed glide over.
    fn move_knobs(&mut self) {
        let goals: Vec<(&'static str, f32)> = self.lines().iter().filter_map(|l| if let Control::Switch(on) = l.control { Some((l.name, if on { 1.0 } else { 0.0 })) } else { None }).collect();
        if self.prefs.motion == 2 {
            self.knobs.clear();
        }
        self.knobs.retain(|n, _| goals.iter().any(|g| g.0 == *n));
        let moving = goals.iter().any(|(n, to)| self.knobs.get(n).is_some_and(|k| k != to));
        if moving && !self.pump.running() {
            self.last_frame = Instant::now();
            self.pump.run(true);
        }
    }

    fn frame(&mut self) {
        let now = self.pump.beat();
        let dt = now.saturating_duration_since(self.last_frame).as_secs_f32().clamp(0.001, 0.05);
        self.last_frame = now;
        let goals: HashMap<&'static str, f32> = self.lines().iter().filter_map(|l| if let Control::Switch(on) = l.control { Some((l.name, if on { 1.0 } else { 0.0 })) } else { None }).collect();
        let mut moving = false;
        for (n, k) in self.knobs.iter_mut() {
            let to = goals.get(n).copied().unwrap_or(0.0);
            *k += (to - *k) * (1.0 - (-dt / 0.045).exp());
            if (to - *k).abs() < 0.01 {
                *k = to;
            } else {
                moving = true;
            }
        }
        if !moving {
            self.knobs.clear();
            self.pump.run(false);
        }
        self.draw();
    }

    fn draw(&mut self) {
        if let Err(e) = self.paint() {
            elog!("settings: {}", e.message());
        }
    }

    fn paint(&self) -> Result<()> {
        let surface = self.kit.surface(W * self.scale, H * self.scale)?;
        paint(&surface, |dc| self.put(dc))?;
        self.content.SetBrush(&self.kit.picture(&surface)?)
    }

    fn put(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let s = self.scale;
        let kit = &self.kit;
        let plain = kit.format(13.0 * s, DWRITE_FONT_WEIGHT_REGULAR)?;
        let bold = kit.format(15.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let small = kit.format(10.5 * s, DWRITE_FONT_WEIGHT_REGULAR)?;
        let groups = self.groups();
        let (boxes, rows) = places(&groups);
        let dark = self.palette.dark;
        unsafe {
            let ink = |c: D2D1_COLOR_F| dc.CreateSolidColorBrush(&c, None);
            let grey = |v: f32, a: f32| rgba(v, v, v, a);
            let accent = self.palette.highlight();
            let fg = ink(self.palette.label)?;
            let faint = ink(self.palette.secondary)?;
            let white = ink(grey(1.0, 1.0))?;
            let accent = ink(D2D1_COLOR_F { a: 1.0, ..accent })?;
            let hair = ink(if dark { grey(1.0, 0.10) } else { grey(0.0, 0.09) })?;
            let group = ink(if dark { grey(1.0, 0.055) } else { grey(0.0, 0.035) })?;
            let well = ink(if dark { grey(1.0, 0.16) } else { grey(0.0, 0.12) })?;
            let at = |x: f32, y: f32| D2D_POINT_2F { x: x * s, y: y * s };
            let rect = |x: f32, y: f32, w: f32, h: f32| D2D_RECT_F { left: x * s, top: y * s, right: (x + w) * s, bottom: (y + h) * s };
            let round = |r: D2D_RECT_F, c: f32| D2D1_ROUNDED_RECT { rect: r, radiusX: c * s, radiusY: c * s };
            // Text in a box of height `h` whose top is `y`.
            let text = |t: &str, f: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, b: &ID2D1SolidColorBrush| -> Result<f32> {
                let (l, tw) = kit.text(t, f, w * s, h * s)?;
                dc.DrawTextLayout(D2D_POINT_2F { x: (x * s).round(), y: y * s }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                Ok(tw / s)
            };
            let wide = |t: &str, f: &IDWriteTextFormat| -> Result<f32> { Ok(kit.text(t, f, 2000.0, 50.0)?.1 / s) };

            let edge = 0.5 / s;
            let window = round(rect(edge, edge, W - 2.0 * edge, H - 2.0 * edge), WINDOW_R - edge);
            dc.Clear(Some(&grey(0.0, 0.0)));
            dc.FillRoundedRectangle(&window, &ink(if dark { rgba(0.118, 0.118, 0.125, 1.0) } else { grey(1.0, 1.0) })?);
            dc.DrawRoundedRectangle(&window, &ink(if dark { grey(1.0, 0.16) } else { grey(0.0, 0.14) })?, 1.0, None);
            let side = ink(if dark { rgba(0.175, 0.175, 0.185, 1.0) } else { rgba(0.955, 0.955, 0.965, 1.0) })?;
            let panel = round(rect(INSET, INSET, SIDE_W, H - 2.0 * INSET), SIDE_R);
            dc.FillRoundedRectangle(&panel, &side);
            dc.DrawRoundedRectangle(&panel, &hair, 1.0, None);

            // Close and minimize; there's no zoom, so it's grey.
            let colours = [rgba(1.0, 0.373, 0.341, 1.0), rgba(0.996, 0.737, 0.180, 1.0)];
            for (i, x) in LIGHTS.iter().enumerate() {
                let live = i < 2 && (self.active || self.over_lights);
                let disc = D2D1_ELLIPSE { point: at(*x, LIGHT_Y), radiusX: LIGHT_R * s, radiusY: LIGHT_R * s };
                if live {
                    dc.FillEllipse(&disc, &ink(colours[i])?);
                } else {
                    dc.FillEllipse(&disc, &well);
                }
                if live && self.over_lights {
                    let mark = ink(grey(0.0, 0.55))?;
                    let d = 2.6;
                    if i == 0 {
                        dc.DrawLine(at(x - d, LIGHT_Y - d), at(x + d, LIGHT_Y + d), &mark, 1.2 * s, None);
                        dc.DrawLine(at(x - d, LIGHT_Y + d), at(x + d, LIGHT_Y - d), &mark, 1.2 * s, None);
                    } else {
                        dc.DrawLine(at(x - 3.2, LIGHT_Y), at(x + 3.2, LIGHT_Y), &mark, 1.3 * s, None);
                    }
                }
            }

            // Sections.
            for (i, name) in SECTIONS.iter().enumerate() {
                let y = SECTION_Y + i as f32 * SECTION_H;
                let chosen = i == self.section;
                if chosen {
                    let bar = round(rect(INSET + 8.0, y, SIDE_W - 16.0, SECTION_H), 8.0);
                    if self.active {
                        dc.FillRoundedRectangle(&bar, &accent);
                    } else {
                        dc.FillRoundedRectangle(&bar, &well);
                    }
                }
                let (ix, iy) = (INSET + 16.0, y + (SECTION_H - 20.0) / 2.0);
                let tile = ink(match i {
                    GENERAL => rgba(0.56, 0.56, 0.58, 1.0),
                    LOOKS => rgba(0.10, 0.10, 0.11, 1.0),
                    DESKTOP => rgba(0.16, 0.66, 0.74, 1.0),
                    DOCK => rgba(0.10, 0.10, 0.11, 1.0),
                    MENU_BAR => rgba(0.20, 0.47, 0.96, 1.0),
                    WINDOWS => rgba(0.36, 0.34, 0.90, 1.0),
                    _ => rgba(0.45, 0.45, 0.48, 1.0),
                })?;
                dc.FillRoundedRectangle(&round(rect(ix, iy, 20.0, 20.0), 5.5), &tile);
                if dark {
                    dc.DrawRoundedRectangle(&round(rect(ix, iy, 20.0, 20.0), 5.5), &hair, 1.0, None);
                }
                match i {
                    GENERAL => {
                        crate::kit::gear(dc, &white, (ix + 10.0) * s, (iy + 10.0) * s, 7.2 * s);
                    }
                    LOOKS => {
                        let ring = D2D1_ELLIPSE { point: at(ix + 10.0, iy + 10.0), radiusX: 5.4 * s, radiusY: 5.4 * s };
                        dc.PushAxisAlignedClip(&rect(ix + 10.0, iy, 10.0, 20.0), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        dc.FillEllipse(&ring, &white);
                        dc.PopAxisAlignedClip();
                        dc.DrawEllipse(&ring, &white, 1.3 * s, None);
                    }
                    DESKTOP => {
                        dc.DrawRoundedRectangle(&round(rect(ix + 3.2, iy + 4.2, 13.6, 9.6), 2.0), &white, 1.2 * s, None);
                        dc.FillRoundedRectangle(&round(rect(ix + 5.2, iy + 6.2, 3.8, 3.8), 1.0), &white);
                        dc.FillRoundedRectangle(&round(rect(ix + 7.0, iy + 15.4, 6.0, 1.4), 0.7), &white);
                    }
                    DOCK => {
                        dc.FillRoundedRectangle(&round(rect(ix + 3.0, iy + 12.0, 14.0, 5.0), 1.8), &white);
                        for k in 0..3 {
                            dc.FillRoundedRectangle(&round(rect(ix + 4.6 + k as f32 * 3.9, iy + 13.3, 2.6, 2.4), 0.7), &tile);
                        }
                        dc.DrawRoundedRectangle(&round(rect(ix + 4.5, iy + 3.5, 11.0, 6.5), 1.4), &white, 1.1 * s, None);
                    }
                    MENU_BAR => {
                        dc.DrawRoundedRectangle(&round(rect(ix + 3.5, iy + 4.5, 13.0, 11.0), 2.4), &white, 1.2 * s, None);
                        dc.FillRoundedRectangle(&round(rect(ix + 3.5, iy + 4.5, 13.0, 3.6), 1.6), &white);
                    }
                    WINDOWS => {
                        for (x, y, w, h) in [(3.2, 4.4, 7.8, 5.2), (12.2, 4.4, 4.6, 5.2), (3.2, 10.8, 4.6, 5.2), (9.0, 10.8, 7.8, 5.2)] {
                            dc.FillRoundedRectangle(&round(rect(ix + x, iy + y, w, h), 1.3), &white);
                        }
                    }
                    _ => {
                        let (cx, cy, r) = (ix + 8.8, iy + 8.8, 4.0);
                        dc.DrawEllipse(&D2D1_ELLIPSE { point: at(cx, cy), radiusX: r * s, radiusY: r * s }, &white, 1.5 * s, None);
                        dc.DrawLine(at(cx + 3.1, cy + 3.1), at(cx + 6.4, cy + 6.4), &white, 1.8 * s, None);
                    }
                }
                text(name, &plain, INSET + 44.0, y, 140.0, SECTION_H, if chosen && self.active { &white } else { &fg })?;
            }

            // The section: its name, and its rows in rounded boxes.
            text(SECTIONS[self.section], &bold, LEFT + 2.0, 12.0, 300.0, 32.0, &fg)?;
            for (y, h) in &boxes {
                dc.FillRoundedRectangle(&round(rect(LEFT, *y, RIGHT - LEFT, *h), GROUP_R), &group);
            }
            let mut n = 0;
            for g in &groups {
                for (k, l) in g.iter().enumerate() {
                    let (y, h) = rows[n];
                    n += 1;
                    if k > 0 {
                        let ly = (y * s).round();
                        dc.FillRectangle(&D2D_RECT_F { left: (LEFT + PAD) * s, top: ly, right: (RIGHT - PAD) * s, bottom: ly + 1.0 }, &hair);
                    }
                    let (title, b) = if l.on { (&fg, 1.0) } else { (&faint, 0.45) };
                    if matches!(l.control, Control::Cards(..)) {
                        text(l.title, &plain, LEFT + PAD, y + 6.0, 300.0, 20.0, title)?;
                    } else if l.note.is_empty() {
                        text(l.title, &plain, LEFT + PAD, y, 300.0, h, title)?;
                    } else {
                        text(l.title, &plain, LEFT + PAD, y + 6.0, 300.0, 22.0, title)?;
                        // A switch leaves more room than a choice does.
                        let room = if matches!(l.control, Control::Switch(_)) { 360.0 } else { 300.0 };
                        text(&l.note, &small, LEFT + PAD, y + 26.0, room, 18.0, &faint)?;
                    }
                    let mid = y + h / 2.0;
                    let end = RIGHT - PAD;
                    accent.SetOpacity(b);
                    white.SetOpacity(if l.on { 1.0 } else { 0.6 });
                    match l.control {
                        Control::Switch(on) => {
                            let k = self.knobs.get(l.name).copied().unwrap_or(if on { 1.0 } else { 0.0 });
                            let (sw, sh) = SWITCH;
                            let (x, y) = (end - sw, mid - sh / 2.0);
                            let path = round(rect(x, y, sw, sh), sh / 2.0);
                            dc.FillRoundedRectangle(&path, &well);
                            accent.SetOpacity(b * k);
                            dc.FillRoundedRectangle(&path, &accent);
                            // Tahoe's knob is a capsule.
                            let (kw, kh) = (22.0, sh - 4.0);
                            dc.FillRoundedRectangle(&round(rect(x + 2.0 + k * (sw - 4.0 - kw), y + 2.0, kw, kh), kh / 2.0), &white);
                        }
                        Control::Slider(v, low, high) => {
                            let (x0, x1) = track();
                            let cy = y + 20.0;
                            let kx = x0 + (x1 - x0) * v.clamp(0.0, 1.0);
                            dc.FillRoundedRectangle(&round(rect(x0, cy - 2.0, x1 - x0, 4.0), 2.0), &well);
                            dc.FillRoundedRectangle(&round(rect(x0, cy - 2.0, kx - x0, 4.0), 2.0), &accent);
                            let knob = round(rect(kx - 10.0, cy - 7.0, 20.0, 14.0), 7.0);
                            // Its soft shadow, so it shows on white too.
                            for (grow, a) in [(2.0, 0.035), (1.2, 0.055), (0.5, 0.10)] {
                                let r = rect(kx - 10.0 - grow, cy - 7.0 - grow + 0.6, 20.0 + 2.0 * grow, 14.0 + 2.0 * grow);
                                dc.FillRoundedRectangle(&round(r, 7.0 + grow), &ink(grey(0.0, a))?);
                            }
                            white.SetOpacity(1.0);
                            dc.FillRoundedRectangle(&knob, &white);
                            text(low, &small, x0, y + 30.0, 80.0, 16.0, &faint)?;
                            let w = wide(high, &small)?;
                            text(high, &small, x1 - w, y + 30.0, 80.0, 16.0, &faint)?;
                        }
                        Control::Choice(names, i) => {
                            // The value, then the pop-up arrows.
                            let t = names.get(i).copied().unwrap_or("");
                            let w = wide(t, &plain)?;
                            text(t, &plain, end - 24.0 - w, mid - 14.0, 200.0, 28.0, title)?;
                            dc.FillRoundedRectangle(&round(rect(end - 17.0, mid - 9.0, 17.0, 18.0), 6.0), &well);
                            let cx = end - 8.5;
                            for up in [-1.0f32, 1.0] {
                                let (tip, foot) = (mid + up * 5.2, mid + up * 2.2);
                                dc.DrawLine(at(cx - 3.0, foot), at(cx, tip), title, 1.3 * s, None);
                                dc.DrawLine(at(cx, tip), at(cx + 3.0, foot), title, 1.3 * s, None);
                            }
                        }
                        Control::Cards(names, chosen) => {
                            for (i, t) in names.iter().enumerate() {
                                let (x, y) = (card_x(i), y + CARD_Y);
                                if l.name == "theme" {
                                    if let Some(theme) = prefs::theme(i) {
                                        self.theme_card(dc, x, y, &theme)?;
                                    }
                                } else {
                                    self.sample(dc, i, x + (CARD.0 - CARD.1) / 2.0, y)?;
                                }
                                if i == chosen {
                                    let r = if l.name == "theme" { rect(x - 2.5, y - 2.5, CARD.0 + 5.0, CARD.1 + 5.0) } else { rect(x + (CARD.0 - CARD.1) / 2.0 - 3.5, y - 3.5, CARD.1 + 7.0, CARD.1 + 7.0) };
                                    dc.DrawRoundedRectangle(&round(r, if l.name == "theme" { 9.0 } else { 12.0 }), &accent, 2.0 * s, None);
                                }
                                let w = wide(t, &small)?;
                                text(t, &small, x + (CARD.0 - w) / 2.0, y + CARD.1 + 4.0, 80.0, 16.0, if i == chosen { &fg } else { &faint })?;
                            }
                        }
                        Control::Dots(chosen) => {
                            for (i, c) in prefs::COLOR_VALUES.iter().enumerate() {
                                let own = i == prefs::FROM_WALLPAPER as usize;
                                let c = if own { crate::shade::colour() } else { *c };
                                let (x, c) = (dot_x(i), c.map(|v| v as f32 / 255.0));
                                let disc = D2D1_ELLIPSE { point: at(x, mid), radiusX: DOT_R * s, radiusY: DOT_R * s };
                                if i == 0 {
                                    // Whatever Windows has: every colour.
                                    for (k, c) in [6usize, 5, 4, 3, 2, 1, 7].iter().map(|n| prefs::COLOR_VALUES[*n].map(|v| v as f32 / 255.0)).enumerate() {
                                        let a = |t: f32| (k as f32 + t) / 7.0 * std::f32::consts::TAU;
                                        let mut around = vec![at(x, mid)];
                                        around.extend((0..=8).map(|j| at(x + DOT_R * a(j as f32 / 8.0).sin(), mid - DOT_R * a(j as f32 / 8.0).cos())));
                                        crate::kit::polygon(dc, &around, &ink(rgba(c[0], c[1], c[2], 1.0))?)?;
                                    }
                                } else {
                                    dc.FillEllipse(&disc, &ink(rgba(c[0], c[1], c[2], 1.0))?);
                                }
                                if own {
                                    // A little landscape, as a picture's sign.
                                    let hills = [(-5.6, 3.6), (-2.2, -1.2), (0.3, 2.0), (2.1, 0.2), (5.6, 3.6)].map(|(a, b)| at(x + a, mid + b));
                                    crate::kit::polygon(dc, &hills, &white)?;
                                    dc.FillEllipse(&D2D1_ELLIPSE { point: at(x + 2.4, mid - 3.4), radiusX: 1.5 * s, radiusY: 1.5 * s }, &white);
                                }
                                dc.DrawEllipse(&disc, &hair, 1.0, None);
                                if i == chosen {
                                    if !own {
                                        dc.FillEllipse(&D2D1_ELLIPSE { point: at(x, mid), radiusX: 3.0 * s, radiusY: 3.0 * s }, &white);
                                    }
                                    dc.DrawEllipse(&D2D1_ELLIPSE { point: at(x, mid), radiusX: (DOT_R + 2.6) * s, radiusY: (DOT_R + 2.6) * s }, &accent, 1.6 * s, None);
                                }
                            }
                        }
                        Control::Button(t) => {
                            let w = wide(t, &plain)?;
                            dc.FillRoundedRectangle(&round(rect(end - w - 24.0, mid - 12.0, w + 24.0, 24.0), 12.0), &well);
                            text(t, &plain, end - w - 12.0, mid - 14.0, 200.0, 28.0, title)?;
                        }
                    }
                    accent.SetOpacity(1.0);
                    white.SetOpacity(1.0);
                }
            }
            Ok(())
        }
    }

    /// A small picture of a theme: its wallpaper, menu bar and Dock.
    fn theme_card(&self, dc: &ID2D1DeviceContext, x: f32, y: f32, t: &prefs::Theme) -> Result<()> {
        let s = self.scale;
        let dark = match t.look {
            1 => false,
            2 => true,
            _ => self.palette.dark,
        };
        let of = |c: [u8; 3], a: f32| rgba(c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, a);
        let colour = if t.color == 0 { D2D1_COLOR_F { a: 1.0, ..self.palette.highlight() } } else if t.color == prefs::FROM_WALLPAPER { of(crate::shade::colour(), 1.0) } else { of(prefs::COLOR_VALUES[t.color as usize], 1.0) };
        unsafe {
            let ink = |c: D2D1_COLOR_F| dc.CreateSolidColorBrush(&c, None);
            let rect = |a: f32, b: f32, w: f32, h: f32| D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: (x + a) * s, top: (y + b) * s, right: (x + a + w) * s, bottom: (y + b + h) * s }, radiusX: 0.0, radiusY: 0.0 };
            let round = |a: f32, b: f32, w: f32, h: f32, r: f32| D2D1_ROUNDED_RECT { radiusX: r * s, radiusY: r * s, ..rect(a, b, w, h) };
            // The wallpaper takes a little of the theme's colour.
            let base = if dark { [rgba(0.10, 0.13, 0.30, 1.0), rgba(0.03, 0.04, 0.10, 1.0)] } else { [rgba(0.62, 0.80, 0.98, 1.0), rgba(0.33, 0.56, 0.92, 1.0)] };
            let some = if t.color == 0 { 0.0 } else { 0.42 };
            let mixed = base.map(|b| rgba(b.r + (colour.r - b.r) * some, b.g + (colour.g - b.g) * some, b.b + (colour.b - b.b) * some, 1.0));
            let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: mixed[0] }, D2D1_GRADIENT_STOP { position: 1.0, color: mixed[1] }];
            let stops = dc.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: x * s, y: y * s }, endPoint: D2D_POINT_2F { x: x * s, y: (y + CARD.1) * s } };
            let sky = dc.CreateLinearGradientBrush(&ends, None, &stops)?;
            dc.FillRoundedRectangle(&round(0.0, 0.0, CARD.0, CARD.1, 6.5), &sky);
            // A window in front, light or dark.
            dc.FillRoundedRectangle(&round(12.0, 7.0, 28.0, 14.0, 2.4), &ink(if dark { rgba(0.17, 0.17, 0.19, 1.0) } else { rgba(1.0, 1.0, 1.0, 1.0) })?);
            dc.FillRoundedRectangle(&round(15.0, 10.5, 12.0, 2.6, 1.3), &ink(colour)?);
            dc.FillRoundedRectangle(&round(15.0, 15.0, 20.0, 2.0, 1.0), &ink(if dark { rgba(1.0, 1.0, 1.0, 0.25) } else { rgba(0.0, 0.0, 0.0, 0.16) })?);
            // The Dock.
            dc.FillRoundedRectangle(&round(9.0, 24.5, 34.0, 9.0, 3.2), &ink(if dark { rgba(0.0, 0.0, 0.0, 0.42) } else { rgba(1.0, 1.0, 1.0, 0.55) })?);
            for (k, own) in [1usize, 7, 5, 4].iter().enumerate() {
                let own = of(prefs::COLOR_VALUES[*own], 1.0);
                let (a, b) = (11.4 + k as f32 * 7.7, 26.1);
                let tile = |c: D2D1_COLOR_F| ink(c).map(|i| dc.FillRoundedRectangle(&round(a, b, 5.8, 5.8, 1.7), &i));
                let sign = |c: D2D1_COLOR_F| ink(c).map(|i| dc.FillRoundedRectangle(&round(a + 1.5, b + 1.5, 2.8, 2.8, 1.4), &i));
                let (night, white) = (rgba(0.09, 0.09, 0.10, 1.0), rgba(1.0, 1.0, 1.0, 1.0));
                match t.icons {
                    // Every shape there is.
                    0 if k % 2 == 0 => dc.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: (x + a + 2.9) * s, y: (y + b + 2.9) * s }, radiusX: 2.9 * s, radiusY: 2.9 * s }, &ink(own)?),
                    0 => dc.FillRectangle(&rect(a + 0.4, b + 1.0, 5.0, 4.2).rect, &ink(own)?),
                    1 => {
                        tile(own)?;
                        sign(white)?;
                    }
                    2 => {
                        tile(night)?;
                        sign(own)?;
                    }
                    3 => {
                        tile(rgba(1.0, 1.0, 1.0, 0.38))?;
                        sign(white)?;
                    }
                    _ if dark => {
                        tile(night)?;
                        sign(colour)?;
                    }
                    _ => {
                        tile(colour)?;
                        sign(white)?;
                    }
                }
            }
            dc.DrawRoundedRectangle(&round(0.0, 0.0, CARD.0, CARD.1, 6.5), &ink(if self.palette.dark { rgba(1.0, 1.0, 1.0, 0.14) } else { rgba(0.0, 0.0, 0.0, 0.12) })?, 1.0, None);
        }
        Ok(())
    }

    /// A folder as each style of icon shows it.
    fn sample(&self, dc: &ID2D1DeviceContext, style: usize, x: f32, y: f32) -> Result<()> {
        const N: u32 = 144;
        let size = (CARD.1 * self.scale).round() as u32;
        let c = self.palette.highlight();
        let tint = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
        let key = [tint[0], tint[1], tint[2], self.palette.dark as u8];
        let mut kept = self.samples.borrow_mut();
        if kept.as_ref().map_or(true, |k| k.0 != size || k.1 != key) {
            let folder = self.kit.pixels(N, N, |dc| unsafe {
                let ink = |r, g, b| dc.CreateSolidColorBrush(&rgba(r, g, b, 1.0), None);
                let round = |l, t, r, b, c| D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b }, radiusX: c, radiusY: c };
                dc.FillRoundedRectangle(&round(6.0, 20.0, 80.0, 84.0, 12.0), &ink(0.88, 0.58, 0.06)?);
                dc.FillRoundedRectangle(&round(6.0, 36.0, 138.0, 100.0, 12.0), &ink(0.88, 0.58, 0.06)?);
                dc.FillRoundedRectangle(&round(6.0, 50.0, 138.0, 124.0, 12.0), &ink(1.0, 0.80, 0.26)?);
                Ok(())
            })?;
            let made = (0..prefs::ICONS.len()).map(|i| {
                let look = crate::style::Style::new(i as u8, self.palette.dark, tint);
                if look.plain() { crate::style::smaller(&folder, N, size) } else { crate::style::apply(&folder, N, size, look) }
            });
            *kept = Some((size, key, made.collect()));
        }
        let Some(px) = kept.as_ref().and_then(|k| k.2.get(style)) else { return Ok(()) };
        unsafe {
            let bmp = dc.CreateBitmap2(D2D_SIZE_U { width: size, height: size }, Some(px.as_ptr() as *const _), size * 4, &D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() })?;
            let (l, t) = ((x * self.scale).round(), (y * self.scale).round());
            if style == crate::style::CLEAR as usize + 1 {
                // Something behind the glass, or white would be on white.
                let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: rgba(0.42, 0.66, 0.96, 1.0) }, D2D1_GRADIENT_STOP { position: 1.0, color: rgba(0.53, 0.40, 0.86, 1.0) }];
                let stops = dc.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
                let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: l, y: t }, endPoint: D2D_POINT_2F { x: l, y: t + size as f32 } };
                let r = size as f32 * 0.235;
                let tile = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l + 0.5, top: t + 0.5, right: l + size as f32 - 0.5, bottom: t + size as f32 - 0.5 }, radiusX: r, radiusY: r };
                dc.FillRoundedRectangle(&tile, &dc.CreateLinearGradientBrush(&ends, None, &stops)?);
            }
            dc.DrawBitmap2(&bmp, Some(&D2D_RECT_F { left: l, top: t, right: l + size as f32, bottom: t + size as f32 }), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        Ok(())
    }

    /// The button went down at (x, y) px.
    fn press(&mut self, x: f32, y: f32) -> Option<Act> {
        match self.at(x, y)? {
            Spot::Section(i) => {
                self.section = i;
                self.read();
                self.knobs.clear();
                self.draw();
                None
            }
            Spot::Light(i) => Some(if i == 0 { Act::Close } else if i == 1 { Act::Minimize } else { return None }),
            Spot::Line(i) => {
                let l = self.lines().get(i).cloned().filter(|l| l.on)?;
                match l.control {
                    Control::Switch(on) => {
                        self.knobs.insert(l.name, if on { 1.0 } else { 0.0 });
                        Some(Act::Set(l.name, if on { 0.0 } else { 1.0 }, false))
                    }
                    Control::Slider(..) => {
                        let (x0, _) = track();
                        if x / self.scale < x0 - 12.0 {
                            return None;
                        }
                        self.dragging = Some(l.name);
                        unsafe { SetCapture(self.hwnd) };
                        self.slide(x, false)
                    }
                    Control::Choice(names, at) => {
                        self.choosing = Some(l.name);
                        let rows = names.iter().enumerate().map(|(k, n)| Row::check(*n, 1 + k as u32, k == at)).collect();
                        Some(Act::Choose(rows, self.over(i, names[at], at), self.scale))
                    }
                    Control::Cards(names, _) => {
                        let k = (0..names.len()).find(|k| (card_x(*k) - 4.0..card_x(*k) + CARD.0 + 4.0).contains(&(x / self.scale)))?;
                        Some(Act::Set(l.name, k as f32, false))
                    }
                    Control::Dots(_) => {
                        let k = (0..prefs::COLORS.len()).find(|k| (dot_x(*k) - x / self.scale).abs() <= DOT_STEP / 2.0)?;
                        Some(Act::Set(l.name, k as f32, false))
                    }
                    Control::Button(_) if l.name == "quit" => Some(Act::Quit),
                    Control::Button(_) if l.name == "kept" => {
                        self.choosing = Some(l.name);
                        self.apps = extras::apps();
                        let mut rows: Vec<Row> = self.apps.iter().enumerate().map(|(k, a)| Row::check(a.1.clone(), 1 + k as u32, a.2)).collect();
                        if rows.is_empty() {
                            rows.push(Row::off("No background apps now"));
                        }
                        Some(Act::Choose(rows, self.over(i, "", 0), self.scale))
                    }
                    Control::Button(_) => {
                        self.choosing = Some(l.name);
                        let rows = vec![Row::Title("Put every setting back as it came?".into()), Row::Line, Row::item("Reset", 1), Row::item("Cancel", 0)];
                        Some(Act::Choose(rows, self.over(i, "", 0), self.scale))
                    }
                }
            }
        }
    }

    /// Where row `i`'s choices go: the chosen one over the value, as a
    /// Mac's pop-up menus open.
    fn over(&self, i: usize, value: &str, chosen: usize) -> Anchor {
        let s = self.scale;
        let (y, h) = places(&self.groups()).1[i];
        let w = self.kit.format(13.0 * s, DWRITE_FONT_WEIGHT_REGULAR).and_then(|f| self.kit.text(value, &f, 2000.0, 50.0)).map(|t| t.1).unwrap_or(0.0);
        let left = (RIGHT - PAD - 24.0) * s - w - menu::TEXT_X * s;
        let top = (y + h / 2.0 - menu::PAD - (chosen as f32 + 0.5) * menu::ROW_H) * s;
        let mut r = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut r) };
        Anchor::Below(r.left + left as i32, r.top + top as i32)
    }

    fn slide(&mut self, x: f32, done: bool) -> Option<Act> {
        let name = self.dragging?;
        let (x0, x1) = track();
        if done {
            self.dragging = None;
        }
        Some(Act::Set(name, slid(name, (x / self.scale - x0) / (x1 - x0)), !done))
    }
}

/// What a click asks for, once the window isn't in use.
enum Act {
    Set(&'static str, f32, bool),
    Choose(Vec<Row>, Anchor, f32),
    Close,
    Minimize,
    Quit,
}

fn act(hwnd: HWND, a: Option<Act>) {
    match a {
        Some(Act::Set(name, v, dragging)) => set(name, v, dragging),
        Some(Act::Choose(rows, at, scale)) => menu::open(rows, at, scale, on_pick),
        Some(Act::Close) => close(hwnd),
        Some(Act::Quit) if !crate::only_staged("quit TIDE") => crate::quit(),
        Some(Act::Minimize) if !staged() => unsafe {
            ShowWindow(hwnd, SW_MINIMIZE);
        },
        _ => {}
    }
}

fn close(hwnd: HWND) {
    unsafe { ShowWindow(hwnd, SW_HIDE) };
    with(|w| {
        w.shown = false;
        w.knobs.clear();
        w.pump.run(false);
        // Its picture's memory goes.
        let _ = w.content.SetBrush(None);
    });
}

fn on_pick(p: Pick) {
    let Pick::Item(id) = p else { return };
    let Some(name) = with(|w| w.choosing.take()).flatten() else { return };
    if id > 0 {
        set(name, id as f32 - 1.0, false);
    }
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // All of it is ours to draw.
        WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),
        WM_WINDOWPOSCHANGED => {
            with_shade(|s| s.follow(hwnd));
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_NCHITTEST => {
            let mut p = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut p);
            let held = with(|w| p.y as f32 / w.scale < TOP && w.at(p.x as f32, p.y as f32).is_none()).unwrap_or(false);
            LRESULT(if held { HTCAPTION } else { HTCLIENT } as isize)
        }
        // A click beside its open choices only closes them, as on a Mac.
        WM_MOUSEACTIVATE if menu::is_open() => LRESULT(MA_ACTIVATEANDEAT as isize),
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            with(|w| {
                // Its own menu took over: still in use.
                let active = active || w.stage.is_some() || menu::is_open();
                if w.active != active {
                    w.active = active;
                    // The window in front casts the deeper shadow.
                    with_shade(|s| {
                        let _ = s.shadow.SetOpacity(if active { SHADE_IN_FRONT } else { SHADE_BEHIND });
                    });
                    if w.shown {
                        w.draw();
                    }
                }
            });
            // Windows' part gives it the keyboard.
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            let a = with(|w| {
                if !w.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    w.tracking = TrackMouseEvent(&mut t).as_bool();
                }
                if w.dragging.is_some() {
                    return w.slide(x, false);
                }
                let over = matches!(w.at(x, y), Some(Spot::Light(_)));
                if over != w.over_lights {
                    w.over_lights = over;
                    w.draw();
                }
                None
            })
            .flatten();
            act(hwnd, a);
            LRESULT(0)
        }
        dockwin::WM_MOUSELEAVE => {
            with(|w| {
                w.tracking = false;
                if std::mem::take(&mut w.over_lights) {
                    w.draw();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if menu::is_open() {
                menu::close(true);
                return LRESULT(0);
            }
            let (x, y) = crate::mouse(lparam);
            let a = with(|w| w.press(x, y)).flatten();
            act(hwnd, a);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, _) = crate::mouse(lparam);
            let a = with(|w| w.slide(x, true)).flatten();
            let _ = ReleaseCapture();
            act(hwnd, a);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // Taken away mid-drag: keep what it was dragged to.
            if with(|w| w.dragging.take().is_some()).unwrap_or(false) {
                change(prefs::get(), false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            if ctrl && key == VIRTUAL_KEY(b'W' as u16) {
                close(hwnd);
            } else if key == VK_UP || key == VK_DOWN {
                with(|w| {
                    let to = if key == VK_UP { w.section.saturating_sub(1) } else { (w.section + 1).min(SECTIONS.len() - 1) };
                    if to != w.section {
                        w.section = to;
                        w.read();
                        w.knobs.clear();
                        w.draw();
                    }
                });
            }
            LRESULT(0)
        }
        WM_SETTINGS_FRAME => {
            with(|w| {
                w.pump.handled();
                if w.pump.running() {
                    w.frame();
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            close(hwnd);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            with(|w| {
                if w.shown {
                    w.place();
                    w.draw();
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(p: &Prefs) -> Vec<Line> {
        (0..SECTIONS.len()).flat_map(|i| page(i, p, &Facts::default())).flatten().collect()
    }

    #[test]
    fn every_setting_is_in_the_window_once() {
        let lines = all(&Prefs::default());
        for name in prefs::NAMES {
            assert_eq!(lines.iter().filter(|l| l.name == name).count(), 1, "{name}");
        }
        for name in ["login", "taskbar", "defaults", "quit", "theme", "kept"] {
            assert_eq!(lines.iter().filter(|l| l.name == name).count(), 1, "{name}");
        }
        assert_eq!(lines.len(), prefs::NAMES.len() + 6);
    }

    #[test]
    fn every_page_fits_the_window() {
        for i in 0..SECTIONS.len() {
            let (boxes, rows) = places(&page(i, &Prefs::default(), &Facts::default()));
            let (y, h) = *boxes.last().unwrap();
            assert!(y + h <= H - 12.0, "{} is too tall: {}", SECTIONS[i], y + h);
            for r in rows.windows(2) {
                assert!(r[1].0 >= r[0].0 + r[0].1);
            }
        }
    }

    #[test]
    fn rows_show_what_is_set() {
        let mut p = Prefs::default();
        for l in all(&p) {
            match l.control {
                Control::Switch(on) if l.name != "login" && l.name != "taskbar" => {
                    assert!(p.set(l.name, if on { 0.0 } else { 1.0 }), "{}", l.name);
                    let now = all(&p).into_iter().find(|n| n.name == l.name).unwrap();
                    assert_eq!(now.control, Control::Switch(!on), "{}", l.name);
                }
                Control::Choice(names, _) => {
                    for (i, _) in names.iter().enumerate() {
                        assert!(p.set(l.name, i as f32), "{} {i}", l.name);
                        let now = all(&p).into_iter().find(|n| n.name == l.name).unwrap();
                        assert_eq!(now.control, Control::Choice(names, i));
                    }
                }
                Control::Cards(names, _) if l.name == "icons" => {
                    for i in 0..names.len() {
                        assert!(p.set("icons", i as f32));
                        assert!(all(&p).iter().any(|n| n.control == Control::Cards(names, i)));
                    }
                    assert!(card_x(names.len() - 1) + CARD.0 <= RIGHT - PAD);
                }
                Control::Dots(_) => {
                    for i in 0..prefs::COLORS.len() {
                        assert!(p.set("color", i as f32));
                        assert!(all(&p).iter().any(|n| n.control == Control::Dots(i)));
                    }
                }
                Control::Slider(at, ..) => {
                    assert!((0.0..=1.0).contains(&at), "{} {at}", l.name);
                    assert_eq!((slid(l.name, 0.0), slid(l.name, 1.0)), range(l.name), "{}", l.name);
                }
                _ => {}
            }
        }
    }

    /// `cargo test -- --ignored pictures_of_settings`: every section, light
    /// and dark, as pictures in target/pictures.
    #[test]
    #[ignore]
    fn pictures_of_settings() {
        use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT};
        let options = DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA };
        let _queue = unsafe { CreateDispatcherQueueController(options) }.unwrap();
        let kit = Kit::new(&crate::lens::create_device().unwrap()).unwrap();
        let accent = windows::UI::Color { A: 255, R: 0, G: 122, B: 255 };
        for dark in [false, true] {
            let mut w = make(&kit, Palette::new(dark, accent), None).unwrap();
            w.scale = 2.0;
            w.facts = Facts { login: false, taskbar: true, shortcut: Some(if dark { 2 } else { 0 }), overview_taken: dark, snap_taken: false, yours: dark, ..Facts::default() };
            w.prefs = if dark { Prefs { magnify: false, glass: 1, ..Prefs::default() } } else { Prefs::default() };
            w.over_lights = dark;
            for i in 0..SECTIONS.len() {
                w.section = i;
                let name = format!("settings-{}-{i}", if dark { "dark" } else { "light" });
                crate::kit::save_picture(&kit, (W * 2.0) as u32, (H * 2.0) as u32, &name, |dc| w.put(dc)).unwrap();
            }
        }
        crate::kit::save_picture(&kit, 256, 256, "settings-icon", |dc| crate::kit::settings_icon(dc, 256.0)).unwrap();
        crate::end();
    }

    /// `cargo test -- --ignored --nocapture map_of_settings`: where every
    /// row is, for a test that clicks them all.
    #[test]
    #[ignore]
    fn map_of_settings() {
        for section in 0..SECTIONS.len() {
            let groups = page(section, &Prefs::default(), &Facts { shortcut: Some(0), ..Facts::default() });
            let rows = places(&groups).1;
            for (l, (y, h)) in groups.iter().flatten().zip(rows) {
                let (kind, n) = match l.control {
                    Control::Switch(_) => ("switch", 0),
                    Control::Slider(..) => ("slider", 0),
                    Control::Choice(names, _) => ("choice", names.len()),
                    Control::Cards(names, _) => ("cards", names.len()),
                    Control::Dots(_) => ("dots", prefs::COLORS.len()),
                    Control::Button(_) => ("button", 0),
                };
                println!("ROW {section} {} {kind} {n} {y} {h}", l.name);
            }
        }
    }

    #[test]
    fn clicks_find_their_row() {
        let rows = places(&page(DOCK, &Prefs::default(), &Facts::default())).1;
        assert_eq!(spot(LIGHTS[0], LIGHT_Y, &rows), Some(Spot::Light(0)));
        assert_eq!(spot(60.0, SECTION_Y + SECTION_H * 1.5, &rows), Some(Spot::Section(1)));
        assert_eq!(spot(60.0, SECTION_Y + SECTION_H * 9.0, &rows), None);
        // The last theme's card is inside the row, and so is the first dot.
        assert!(card_x(prefs::YOURS) + CARD.0 <= RIGHT - PAD + 0.5 && dot_x(0) > LEFT + 120.0);
        for (i, (y, h)) in rows.iter().enumerate() {
            assert_eq!(spot(RIGHT - 30.0, y + h / 2.0, &rows), Some(Spot::Line(i)));
        }
        assert_eq!(spot(LEFT + 50.0, H - 2.0, &rows), None);
    }
}
