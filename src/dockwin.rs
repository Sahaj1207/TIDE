//! The Dock's window: where it sits, what it shows, and what clicking does.
//!
//! The window runs the width of the main display, tall enough for grown
//! icons and names, but only the glass takes clicks (a window region), and
//! the rest only while the pointer is on the Dock. It never takes the
//! keyboard. Windows keeps room for it, as for the taskbar (an app bar), so
//! windows that fill the screen stop above it, as on a Mac; it goes away
//! while something plays full screen.
//!
//! What's open comes from Windows' shell hook (a window opened, closed, was
//! activated, or asks for attention): nothing runs while nothing changes.

use crate::dock::{self, Dock, Kind, TileInfo};
use crate::index::{self, Icon, Item};
use crate::tasks::{self, Pin, Win};
use crate::{info, elog, lens, Pump};
use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::{CreateDCW, CreateRectRgn, DeleteDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromWindow, SetWindowRgn, HMONITOR, HORZSIZE, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{SHAppBarMessage, SHQueryUserNotificationState, APPBARDATA, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.Dock");
const WM_DOCK_LENS: u32 = WM_APP + 30;
const WM_DOCK_FRAME: u32 = WM_APP + 31;
const WM_DOCK_ICON: u32 = WM_APP + 32;
/// From `tide --dock-...`: wparam = what (see `test`), lparam = a number x100.
pub const WM_DOCK_TEST: u32 = WM_APP + 33;
/// Windows' app bar news (wparam: ABN_*).
const WM_DOCK_BAR: u32 = WM_APP + 34;
/// `tide --taskbar hide|show` for a running TIDE: wparam 1 hides.
pub const WM_DOCK_TASKBAR: u32 = WM_APP + 35;
const REFRESH_TIMER: usize = 1;
/// While Windows' taskbar is hidden: check it stays hidden.
const TASKBAR_TIMER: usize = 2;
const TASKBAR_MS: u32 = 2000;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// What's open is looked at again this long after the shell's news.
const REFRESH_MS: u32 = 120;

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

/// An app on the Dock: kept or open, with its open windows.
struct Entry {
    key: String,
    pin: Pin,
    wins: Vec<HWND>,
}

/// The stand-in desktop, for screenshots: where it is and its picture.
pub struct StageView {
    pub area: RECT,
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

struct DockApp {
    hwnd: HWND,
    dock: Dock,
    lens: Option<lens::Lens>,
    pump: Pump,
    worker: index::Worker,
    asked: HashSet<(Icon, u32)>,
    items: Vec<Item>,
    pins: Option<Vec<Pin>>,
    entries: Vec<Entry>,
    /// Open apps that aren't kept, in the order they opened.
    extra_order: Vec<String>,
    /// The window on the desktop, px.
    window: RECT,
    scale: f32,
    stage: Option<StageView>,
    appbar: bool,
    /// Taking clicks above the glass too (the pointer is on the Dock).
    wide: Option<bool>,
    tracking: bool,
    pressed: Option<usize>,
    /// Apps opened from the Dock and not yet showing a window.
    launching: Vec<(String, Instant)>,
    shell_msg: u32,
    /// Explorer's "the taskbar was made again" message.
    taskbar_msg: u32,
    last_frame: Instant,
    frames: u32,
    frame_work: f32,
    hidden: bool,
    saver: bool,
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
fn monitor_rects(m: HMONITOR) -> (RECT, RECT, f32) {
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

fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: WM_DOCK_BAR, uEdge: ABE_BOTTOM, ..Default::default() }
}

/// Start the Dock (`stage`: over the stand-in desktop, for screenshots).
pub fn start(device: &ID3D11Device, palette: crate::bar::Palette, stage: Option<StageView>) -> windows::core::Result<()> {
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
        let mut dock = Dock::new(hwnd, palette, device)?;
        dock.set_motion(crate::ui_settings().1);
        let mut lens = None;
        if let Some(st) = &stage {
            let mut l = lens::Lens::new(dock.compositor(), hwnd, WM_DOCK_LENS, Some(device.clone()))?;
            l.show_still(&st.pixels, st.width, st.height, (st.area.left, st.area.top))?;
            lens = Some(l);
        }
        let shell_msg = RegisterWindowMessageW(w!("SHELLHOOK"));
        let taskbar_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let app = DockApp {
            hwnd,
            dock,
            lens,
            pump: Pump::start(hwnd, WM_DOCK_FRAME),
            worker: index::Worker::icons_only(hwnd, WM_DOCK_ICON),
            asked: HashSet::new(),
            items: Vec::new(),
            pins: tasks::saved_pins(),
            entries: Vec::new(),
            extra_order: Vec::new(),
            window: RECT::default(),
            scale: 1.0,
            appbar: false,
            stage,
            wide: None,
            tracking: false,
            pressed: None,
            launching: Vec::new(),
            shell_msg,
            taskbar_msg,
            last_frame: Instant::now(),
            frames: 0,
            frame_work: 0.0,
            hidden: false,
            saver: energy_saver(),
        };
        let real = app.stage.is_none();
        DOCK.with(|cell| *cell.borrow_mut() = Some(app));
        if real {
            // Windows' taskbar goes first, so the Dock appears once, in its
            // place, instead of above the taskbar and then jumping down
            // while the taskbar slides away over it.
            crate::taskbar::start();
            if crate::taskbar::wanted() {
                crate::taskbar::wait_for_room();
            }
        }
        with_dock(|d| {
            d.place();
            d.refresh();
        });
        if !RegisterShellHookWindow(hwnd).as_bool() {
            elog!("dock: no shell hook; open apps show when the pointer comes by");
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        with_dock(|d| {
            let _ = d.dock.appear();
            d.render_glass();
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
        d.items = items.to_vec();
        if d.pins.is_none() {
            let pins = tasks::first_pins(&d.items);
            info!("dock: {} apps to start with", pins.len());
            for p in &pins {
                info!("dock: kept {} / {:?}", p.key(), p.program());
            }
            tasks::save_pins(&pins);
            d.pins = Some(pins);
        }
        d.refresh();
    });
}

/// Mac glass may be used: make the Dock's.
pub fn glass_allowed(device: &ID3D11Device) {
    with_dock(|d| {
        if d.stage.is_some() || d.lens.is_some() {
            return;
        }
        if !lens::exclude_from_capture(&[d.hwnd], true) {
            return;
        }
        match lens::Lens::new(d.dock.compositor(), d.hwnd, WM_DOCK_LENS, Some(device.clone())) {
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
        if d.stage.is_none() {
            let _ = d.dock.set_palette(palette);
            d.start_motion();
        }
    });
}

/// TIDE is quitting: give the room back.
pub fn quit() {
    if with_dock(|d| d.stage.is_none()).unwrap_or(false) && crate::taskbar::wanted() {
        crate::taskbar::restore();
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
        let below = dock::BOTTOM_GAP + dock::DOCK_H;
        let height = ((dock::HEADROOM + below) * s).round() as i32;
        let (left, right, bottom) = match &self.stage {
            Some(st) => {
                // The stage stands in for this display: the same points.
                self.scale = scale;
                let _ = st.scale;
                (st.area.left, st.area.right, st.area.bottom.min(work.bottom) - (18.0 * st.scale) as i32)
            }
            None => {
                // As on a Mac, windows reach down to the glass's top.
                let strip = ((below + 2.0) * s).round() as i32;
                let mut abd = appbar_data(self.hwnd);
                unsafe {
                    if !self.appbar {
                        self.appbar = SHAppBarMessage(ABM_NEW, &mut abd) != 0;
                    }
                    abd.rc = RECT { top: monitor.bottom - strip, ..monitor };
                    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
                    abd.rc.top = abd.rc.bottom - strip;
                    SHAppBarMessage(ABM_SETPOS, &mut abd);
                }
                info!("dock: room kept {} {} {} {}", abd.rc.left, abd.rc.top, abd.rc.right, abd.rc.bottom);
                (monitor.left, monitor.right, abd.rc.bottom)
            }
        };
        let s = self.scale;
        let height = if self.stage.is_some() { ((dock::HEADROOM + below) * s).round() as i32 } else { height };
        self.window = RECT { left, top: bottom - height, right, bottom };
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, left, bottom - height, right - left, height, SWP_NOACTIVATE);
        }
        let _ = self.dock.layout((right - left) as f32, height as f32, s);
        self.wide = None;
        self.set_region(false);
        if let Some(l) = self.lens.as_mut() {
            let (top, bottom) = self.dock.lens_band();
            l.set_cover(right - left, (bottom - top) as i32);
        }
        let band = self.band();
        if let Some(l) = self.lens.as_mut() {
            l.watch(Some(watch_area(band)));
        }
        if let Some(l) = self.lens.as_mut() {
            // A new place: what's behind the glass is new too.
            l.invalidate();
        }
        self.use_lens_brush();
        self.render_glass();
    }

    /// Clicks go to the glass, or (`wide`) to everything near it.
    fn set_region(&mut self, wide: bool) {
        if self.wide == Some(wide) {
            return;
        }
        self.wide = Some(wide);
        let (l, t, r, b) = if wide { self.dock.reach_area() } else { self.dock.rest_area() };
        unsafe {
            let rgn = CreateRectRgn(l, t, r, b);
            SetWindowRgn(self.hwnd, rgn, true);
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
        let (gx, gy, gw, gh) = self.dock.glass_rect();
        let (band_top, _) = self.dock.lens_band();
        let r = self.dock.radius();
        let light = if self.dock_palette_dark() { 0.0 } else { 1.0 };
        let window = self.band();
        let scale = self.scale;
        // The whole band can be drawn on; a little more for rounding.
        let own = RECT { left: self.window.left - 2, top: window.top - 2, right: self.window.right + 2, bottom: window.bottom + 2 };
        let Some(l) = self.lens.as_mut() else { return };
        l.own(Some(own));
        l.watch(Some(watch_area(window)));
        let shape = lens::LensShape { cx: gx + gw / 2.0, cy: gy - band_top + gh / 2.0, half_width: gw / 2.0, half_height: gh / 2.0, top_radius: r, bottom_radius: r, power: 2.0 };
        l.render(window, &[shape], 0.0, scale, lens::Tone { light, tint: 0.45 });
        if l.ready() && !self.dock.using_lens {
            self.use_lens_brush();
        }
    }

    fn dock_palette_dark(&self) -> bool {
        match &self.stage {
            Some(_) => !std::env::args().any(|a| a == "--light"),
            None => crate::dark_theme(),
        }
    }

    /// Look at what's open again and show it.
    fn refresh(&mut self) {
        let t = Instant::now();
        let Some(pins) = self.pins.clone() else { return };
        let wins = tasks::windows();
        let mut entries: Vec<Entry> = pins.into_iter().map(|p| Entry { key: p.key(), pin: p, wins: Vec::new() }).collect();
        let mut extras: Vec<(String, Pin, Vec<HWND>)> = Vec::new();
        for w in &wins {
            if let Some(e) = entries.iter_mut().find(|e| w.belongs_to(&e.pin)) {
                e.wins.push(w.hwnd);
                continue;
            }
            let group = w.group();
            match extras.iter_mut().find(|(g, _, _)| *g == group) {
                Some((_, _, hw)) => hw.push(w.hwnd),
                None => extras.push((group, self.describe(w), vec![w.hwnd])),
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
            if up || now.duration_since(*at).as_secs() > 15 {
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
        tiles.push(TileInfo { key: "trash".into(), kind: Kind::App, name: "Recycle Bin".into(), icon: Some(Icon::Item(tasks::RECYCLE_BIN.into())), running: false });
        self.entries = entries;
        let _ = self.dock.set_tiles(tiles);
        self.ask_icons();
        // The glass's room changed: clicks follow it once things settle.
        if self.wide == Some(false) {
            self.wide = None;
            self.set_region(false);
        }
        self.start_motion();
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        if ms > 8.0 {
            info!("dock: looked at {} windows in {ms:.1} ms", wins.len());
        }
    }

    fn describe(&self, w: &Win) -> Pin {
        tasks::describe(w, &self.items)
    }

    fn ask_icons(&mut self) {
        for (icon, size) in self.dock.icons_needed() {
            if self.asked.insert((icon.clone(), size)) {
                self.worker.icon(icon, size);
            }
        }
    }

    fn start_motion(&mut self) {
        if self.dock.moving() && !self.pump.running() {
            self.last_frame = Instant::now();
            self.frames = 0;
            self.frame_work = 0.0;
            self.pump.run(true);
        }
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let mut dt = now.duration_since(self.last_frame).as_secs_f32().clamp(0.001, 0.05);
        if std::env::args().any(|a| a == "--slow") {
            dt /= 8.0;
        }
        self.last_frame = now;
        let work = Instant::now();
        let moving = self.dock.step(dt).unwrap_or(false);
        self.render_glass();
        self.frame_work = self.frame_work.max(work.elapsed().as_secs_f32() * 1000.0);
        self.frames += 1;
        if !moving {
            self.pump.run(false);
            if !self.dock.inside() {
                self.set_region(false);
            }
            if self.frames > 2 {
                info!("dock motion: settled after {} frames, longest frame's work {:.1} ms", self.frames, self.frame_work);
            }
        }
    }

    fn pointer_moved(&mut self, x: f32, y: f32) {
        if self.dock.over(x, y) || (self.dock.inside() && self.dock.tile_at(x, y).is_some()) {
            self.set_region(true);
            self.dock.pointer(Some(x));
        } else if self.dock.inside() {
            self.dock.pointer(None);
        }
        self.start_motion();
    }

    fn pointer_left(&mut self) {
        self.tracking = false;
        if self.dock.inside() {
            self.dock.pointer(None);
            self.start_motion();
        }
        self.pressed = None;
    }

    /// Click on tile `i`: bring its app forward, or open it.
    fn activate(&mut self, i: usize) {
        let Some(key) = self.dock.key(i).map(String::from) else { return };
        if key == "trash" {
            crate::launch("shell:RecycleBinFolder".into());
            return;
        }
        let Some(e) = self.entries.iter().find(|e| e.key == key) else { return };
        if !e.wins.is_empty() {
            tasks::bring_forward(&e.wins);
            return;
        }
        let Some(target) = e.pin.open_target() else { return };
        info!("dock: opening an app");
        crate::launch(target);
        self.launching.push((key.clone(), Instant::now()));
        // The window's region would cut the jump off: room for it.
        self.set_region(true);
        self.dock.bounce(&key, false);
        self.start_motion();
    }

    /// An app asks for attention (its taskbar button would flash).
    fn attention(&mut self, hwnd: HWND) {
        if let Some(e) = self.entries.iter().find(|e| e.wins.contains(&hwnd)) {
            let key = e.key.clone();
            self.set_region(true);
            self.dock.bounce(&key, true);
            self.start_motion();
        }
    }

    fn activated(&mut self, hwnd: HWND) {
        if let Some(e) = self.entries.iter().find(|e| e.wins.contains(&hwnd)) {
            let key = e.key.clone();
            self.dock.landed(&key);
        }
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
        info!("dock: {}", if hidden { "hidden for something full screen" } else { "back" });
        unsafe {
            ShowWindow(self.hwnd, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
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

    fn test(&mut self, what: usize, n: f32) {
        match what {
            1 => {
                self.set_region(true);
                self.dock.pointer_at_tile(n);
            }
            2 => self.dock.pointer(None),
            3 => {
                self.set_region(true);
                if let Some(k) = self.dock.key(n as usize).map(String::from) {
                    self.dock.bounce(&k, false);
                    self.launching.push((k, Instant::now() - std::time::Duration::from_secs(13)));
                }
            }
            4 => {
                let k = (n >= 0.0).then(|| self.dock.key(n as usize).map(String::from)).flatten();
                self.dock.press(k);
            }
            5 => {
                self.set_region(true);
                if let Some(k) = self.dock.key(n as usize).map(String::from) {
                    self.dock.bounce(&k, true);
                }
            }
            _ => {}
        }
        self.start_motion();
    }
}

unsafe extern "system" fn dock_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let shell = with_dock(|d| d.shell_msg).unwrap_or(u32::MAX);
    let taskbar_made = with_dock(|d| d.taskbar_msg).unwrap_or(u32::MAX);
    if msg == taskbar_made && taskbar_made != 0 {
        // Explorer restarted: its taskbar is back.
        if with_dock(|d| d.stage.is_none()).unwrap_or(false) && crate::taskbar::wanted() {
            crate::taskbar::hide();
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
                with_dock(|d| d.activated(other));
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
            let (x, y) = crate::mouse(lparam);
            with_dock(|d| {
                d.pressed = d.dock.tile_at(x, y);
                let key = d.pressed.and_then(|i| d.dock.key(i).map(String::from));
                d.dock.press(key);
                d.start_motion();
            });
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let _ = ReleaseCapture();
            with_dock(|d| {
                let pressed = d.pressed.take();
                d.dock.press(None);
                if let Some(i) = pressed.filter(|&i| d.dock.tile_at(x, y) == Some(i)) {
                    d.activate(i);
                }
                d.start_motion();
            });
            LRESULT(0)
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
                if !d.hidden && d.lens.as_mut().map(|l| l.take_frame()).unwrap_or(false) {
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
        WM_DOCK_TEST => {
            with_dock(|d| d.test(wparam.0, lparam.0 as f32 / 100.0));
            LRESULT(0)
        }
        WM_DOCK_BAR => {
            match wparam.0 {
                ABN_POSCHANGED => {
                    with_dock(|d| {
                        if d.stage.is_none() {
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
        WM_DOCK_TASKBAR => {
            if with_dock(|d| d.stage.is_none()).unwrap_or(false) {
                if wparam.0 == 1 {
                    crate::taskbar::hide();
                    SetTimer(hwnd, TASKBAR_TIMER, TASKBAR_MS, None);
                } else {
                    let _ = KillTimer(hwnd, TASKBAR_TIMER);
                    crate::taskbar::show();
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TASKBAR_TIMER => {
            crate::taskbar::keep_hidden();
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
