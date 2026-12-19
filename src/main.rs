//! TIDE: a Mac-style launcher for Windows. Phase 1: the bar.
//!
//! One hidden window stays ready; Alt+Space shows it in the same frame,
//! with the text field focused. Esc clears the text, then closes; clicking
//! elsewhere closes. Mac glass comes from FLOAT's renderer (lens.rs).
//!
//! Running tide.exe again talks to the running copy:
//!   tide                 show or hide the bar
//!   tide --show | --hide | --quit
//!   tide --type "text"   type into the bar (for tests: no real keyboard)
//!   tide --key NAME      press a key in the bar: esc, enter, left, right,
//!                        home, end, back, del, selectall, wordleft, undo
//! Starting options:
//!   --stage              draw over a stand-in desktop (glass visible in screenshots)
//!   --bench N            open and close N times, then log the timings
//!   --light              light appearance for the stage

#![windows_subsystem = "windows"]

mod bar;
mod lens;
mod log;
mod stage;
mod text;

use std::cell::RefCell;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, HMONITOR, LOGFONTW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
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
const HOTKEY: i32 = 1;
const BENCH_TIMER: usize = 2;
/// Stops the capture once the bar has been closed for a while.
const COOL_TIMER: usize = 3;
/// Opens anyway if Mac glass is slow to arrive.
const APPEAR_TIMER: usize = 4;
/// How long the capture stays ready after the bar closes, so reopening is
/// instant. While the bar is hidden nothing is read or drawn.
const KEEP_WARM_MS: u32 = 3 * 60 * 1000;
/// The longest a cold open waits for its first Mac glass frame.
const APPEAR_WAIT_MS: u32 = 80;
/// Clipboard text format (CF_UNICODETEXT).
const CF_TEXT_UTF16: u32 = 13;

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

struct App {
    hwnd: HWND,
    bar: bar::Bar,
    lens: Option<lens::Lens>,
    /// The one Direct3D device, shared by the text and the glass.
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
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
            let motion = s.AnimationsEnabled().unwrap_or(true);
            (accent, motion)
        }
        Err(_) => (fallback, true),
    }
}

fn palette(stage_light: Option<bool>) -> bar::Palette {
    let (accent, _) = ui_settings();
    let dark = stage_light.map(|l| !l).unwrap_or_else(dark_theme);
    bar::Palette::new(dark, accent)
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

/// Where the window goes on `monitor`: centred, the bar a little above the
/// upper third, as Spotlight sits.
fn placement(monitor: HMONITOR) -> (RECT, f32) {
    unsafe {
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(monitor, &mut info);
        let work = info.rcWork;
        let (w, h) = bar::Bar::window_size(scale);
        let x = work.left + ((work.right - work.left) - w) / 2;
        let bar_top = work.top + ((work.bottom - work.top) as f32 * 0.24) as i32;
        let y = bar_top - (bar::MARGIN * scale) as i32;
        (RECT { left: x, top: y, right: x + w, bottom: y + h }, scale)
    }
}

impl App {
    fn tone(&self) -> lens::Tone {
        lens::Tone { light: if self.bar.palette().dark { 0.0 } else { 1.0 }, tint: 0.45 }
    }

    fn lens_shape(&self) -> lens::LensShape {
        let (x, y, w, h) = self.bar.rect();
        lens::LensShape { cx: x + w / 2.0, cy: y + h / 2.0, half_width: w / 2.0, half_height: h / 2.0, top_radius: h / 2.0, bottom_radius: h / 2.0, power: 2.0 }
    }

    fn redraw(&mut self) {
        if let Err(e) = self.bar.draw(&self.field) {
            elog!("draw failed: {}", e.message());
        }
        let _ = self.bar.blink();
    }

    fn render_glass(&mut self) {
        let shape = self.lens_shape();
        let (window, scale, tone) = (self.window, self.scale, self.tone());
        let Some(lens) = self.lens.as_mut() else { return };
        lens.render(window, &[shape], 0.0, scale, tone);
        if lens.ready() && !self.bar.using_lens {
            let (x, y, _, _) = self.bar.rect();
            lens.place(x, y);
            if let Ok(brush) = lens.brush() {
                let _ = self.bar.set_glass(Some(&brush));
            }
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
    }

    /// Everything before the window shows. Returns where to put it.
    fn prepare_show(&mut self, started: Instant) -> RECT {
        let mut marks = Marks::new();
        let monitor = active_monitor();
        let (rect, scale) = match &self.stage {
            Some(_) => (self.window, self.scale),
            None => placement(monitor),
        };
        self.window = rect;
        self.scale = scale;
        marks.mark("place");
        let _ = self.bar.layout(scale);
        marks.mark("layout");
        self.previous = unsafe { GetForegroundWindow() };
        // Like Spotlight: the last search comes back, selected.
        self.field.select_all();
        self.redraw();
        marks.mark("draw");
        unsafe {
            let _ = KillTimer(self.hwnd, COOL_TIMER);
        }
        self.state = State::Shown;
        self.generation += 1;
        self.opened_at = Some(started);
        self.opening = Opening::default();
        let (_, motion) = ui_settings();
        self.motion = motion;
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
            set_clipboard(self.hwnd, &self.field.selected());
        }
    }

    /// A key. Returns true when the bar should close.
    fn key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Option<bool> {
        let f = &mut self.field;
        match vk {
            VK_ESCAPE => {
                // Esc clears the search first, then closes, as in Spotlight.
                if f.is_empty() {
                    return Some(true);
                }
                f.clear();
            }
            VK_RETURN => {
                info!("open: {:?} (search comes in phase 2)", f.string());
                return Some(true);
            }
            VK_LEFT => f.left(ctrl, shift),
            VK_RIGHT => f.right(ctrl, shift),
            VK_HOME | VK_UP => f.home(shift),
            VK_END | VK_DOWN => f.end(shift),
            VK_BACK => f.backspace(ctrl),
            VK_DELETE if shift && !ctrl => {
                if let Some(s) = f.cut() {
                    set_clipboard(self.hwnd, &s);
                }
            }
            VK_DELETE => f.delete(ctrl),
            VK_INSERT if ctrl => self.copy(),
            VK_INSERT if shift => {
                if let Some(s) = get_clipboard(self.hwnd) {
                    self.field.paste(&s);
                }
            }
            _ if ctrl => match vk.0 as u8 {
                b'A' => f.select_all(),
                b'C' => self.copy(),
                b'X' => {
                    if let Some(s) = f.cut() {
                        set_clipboard(self.hwnd, &s);
                    }
                }
                b'V' => {
                    if let Some(s) = get_clipboard(self.hwnd) {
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
fn memory_mb() -> f32 {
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

fn set_clipboard(hwnd: HWND, s: &str) {
    let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if !OpenClipboard(hwnd).as_bool() {
            return;
        }
        EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
                GlobalUnlock(mem);
                let _ = SetClipboardData(CF_TEXT_UTF16, HANDLE(mem.0));
            }
        }
        CloseClipboard();
    }
}

fn get_clipboard(hwnd: HWND) -> Option<String> {
    unsafe {
        if !OpenClipboard(hwnd).as_bool() {
            return None;
        }
        let result = (|| {
            let data = GetClipboardData(CF_TEXT_UTF16).ok()?;
            let mem = windows::Win32::Foundation::HGLOBAL(data.0);
            let p = GlobalLock(mem) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            GlobalUnlock(mem);
            Some(s)
        })();
        CloseClipboard();
        result
    }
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

fn close(hwnd: HWND, restore_focus: bool) {
    let Some(previous) = with_app(|app| app.close(restore_focus)) else { return };
    if let Some(p) = previous {
        unsafe {
            SetForegroundWindow(p);
        }
    }
    let _ = hwnd;
}

fn toggle(hwnd: HWND) {
    match with_app(|app| app.state) {
        Some(State::Shown) => close(hwnd, true),
        Some(_) => show(hwnd),
        None => {}
    }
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

fn handle_key(hwnd: HWND, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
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
            close(hwnd, true);
            true
        }
        Some(false) => true,
        None => false,
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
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
        WM_CLOSE_BAR => {
            close(hwnd, wparam.0 == 1);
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
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_CLOSE => {
            // Alt+F4 closes the bar, not TIDE.
            close(hwnd, true);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Clicked elsewhere: close, leaving focus where the click went.
                PostMessageW(hwnd, WM_CLOSE_BAR, WPARAM(0), LPARAM(0));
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
            with_app(|app| {
                if lens::available() && app.stage.is_none() && app.lens.is_none() {
                    if lens::exclude_from_capture(&[app.hwnd], true) {
                        match lens::Lens::new(app.bar.compositor(), app.hwnd, WM_LENS, Some(app.device.clone())) {
                            Ok(l) => {
                                l.prepare(active_monitor());
                                app.lens = Some(l);
                                info!("memory with mac glass {:.1} MB", memory_mb());
                            }
                            Err(e) => elog!("mac glass unavailable: {}", e.message()),
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let (ctrl, shift) = modifiers();
            if handle_key(hwnd, VIRTUAL_KEY(wparam.0 as u16), ctrl, shift) {
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TEST_KEY => {
            handle_key(hwnd, VIRTUAL_KEY(wparam.0 as u16), lparam.0 & 1 != 0, lparam.0 & 2 != 0);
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
                if !app.bar.contains(x, y) {
                    return true;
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
                Some(true) => close(hwnd, true),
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
                if app.dragging {
                    let (bx, by, _, _) = app.bar.rect();
                    let at = app.bar.hit(&app.field, x - bx, y - by);
                    app.field.click(at, true);
                    app.redraw();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_app(|app| app.dragging = false);
            let _ = ReleaseCapture();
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
            // Dark/light or accent colour changed.
            with_app(|app| {
                if app.stage.is_none() {
                    let _ = app.bar.set_palette(palette(None));
                    if app.state == State::Shown {
                        app.redraw();
                    }
                }
            });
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
        WM_TIMER if wparam.0 == COOL_TIMER => {
            with_app(|app| app.cool_down());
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
            close(hwnd, false);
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

/// Commands for a copy that's already running. True if one was sent.
fn send_to_running(args: &[String]) -> bool {
    unsafe {
        let hwnd = FindWindowW(CLASS, None);
        if hwnd.0 == 0 {
            return false;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
        if args.iter().any(|a| a == "--quit") {
            post(hwnd, WM_QUIT_TIDE);
        } else if args.iter().any(|a| a == "--hide") {
            PostMessageW(hwnd, WM_CLOSE_BAR, WPARAM(1), LPARAM(0));
        } else if args.iter().any(|a| a == "--show") {
            post(hwnd, WM_SHOW_BAR);
        } else if let Some(text) = arg("--type") {
            for unit in text.encode_utf16() {
                PostMessageW(hwnd, WM_CHAR, WPARAM(unit as usize), LPARAM(0));
            }
        } else if let Some(name) = arg("--key") {
            let (vk, mods) = match name.as_str() {
                "esc" => (VK_ESCAPE, 0),
                "enter" => (VK_RETURN, 0),
                "left" => (VK_LEFT, 0),
                "right" => (VK_RIGHT, 0),
                "home" => (VK_HOME, 0),
                "end" => (VK_END, 0),
                "back" => (VK_BACK, 0),
                "del" => (VK_DELETE, 0),
                "selectall" => (VIRTUAL_KEY(b'A' as u16), 1),
                "wordleft" => (VK_LEFT, 1),
                "selectwordleft" => (VK_LEFT, 3),
                "undo" => (VIRTUAL_KEY(b'Z' as u16), 1),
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
    if send_to_running(&args) {
        return Ok(());
    }
    let stage_mode = args.iter().any(|a| a == "--stage");
    let light = args.iter().any(|a| a == "--light");
    let bench: Option<u32> = args.iter().position(|a| a == "--bench").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok());

    info!("memory at start {:.1} MB", memory_mb());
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
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("TIDE"), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);
        // No Windows fade on show/hide: the bar animates itself.
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as _, std::mem::size_of::<BOOL>() as u32);

        info!("memory with window {:.1} MB", memory_mb());
        let device = lens::create_device()?;
        info!("memory with direct3d {:.1} MB", memory_mb());
        let mut bar = bar::Bar::new(hwnd, palette(stage_mode.then_some(light)), &device)?;
        info!("memory with bar {:.1} MB", memory_mb());
        let mut lens_renderer = None;
        let mut stage = None;
        let (mut window, mut scale) = (RECT::default(), 1.0);
        if stage_mode {
            // Lay the stand-in desktop out around where the bar opens.
            let (rect, s) = placement(active_monitor());
            window = rect;
            scale = s;
            let pad = (160.0 * s) as i32;
            let area = RECT { left: rect.left - pad * 2, top: rect.top - pad, right: rect.right + pad * 2, bottom: rect.bottom + pad };
            let st = stage::Stage::new(area, s, light)?;
            info!("stage at {} {} {} {}", area.left, area.top, area.right, area.bottom);
            let mut l = lens::Lens::new(bar.compositor(), hwnd, WM_LENS, Some(device.clone()))?;
            l.show_still(&st.pixels, st.width, st.height, st.origin)?;
            lens_renderer = Some(l);
            stage = Some(st);
            bar.layout(scale)?;
        }

        let app = App {
            hwnd,
            bar,
            lens: lens_renderer,
            device,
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
        };
        APP.with(|cell| *cell.borrow_mut() = Some(app));

        // Alt+Space, as Spotlight's Cmd+Space. If another app holds it, say so.
        let hotkey = if RegisterHotKey(hwnd, HOTKEY, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32).as_bool() {
            "Alt+Space"
        } else if RegisterHotKey(hwnd, HOTKEY, MOD_ALT | MOD_WIN | MOD_NOREPEAT, VK_SPACE.0 as u32).as_bool() {
            "Win+Alt+Space (Alt+Space is taken by another app)"
        } else {
            "none (both shortcuts are taken; run tide.exe to open)"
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
        Ok(())
    }
}
