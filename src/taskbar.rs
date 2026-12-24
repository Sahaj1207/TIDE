//! Hiding Windows' own taskbar while the Dock runs, so there is one bar at
//! the bottom of the screen, as on a Mac.
//!
//! The taskbar is set to hide itself (so it stops keeping screen room) and
//! its windows are hidden (so it doesn't slide up when the pointer reaches
//! the bottom). What it was set to before is written down first, and put
//! back whenever TIDE quits, and at TIDE's next start if TIDE was stopped
//! without quitting. `tide --taskbar show` puts it back by hand.
//!
//! Off unless the user turns it on (`tide --taskbar hide`).

use crate::info;
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA};

fn file() -> PathBuf {
    crate::index::usage_path().with_file_name("taskbar.tsv")
}

/// What's written down: whether the user wants it hidden, and the
/// taskbar's own setting from before TIDE changed it (None: unchanged).
#[derive(Default, Debug, PartialEq)]
struct State {
    wanted: bool,
    before: Option<u32>,
}

fn parse(text: &str) -> State {
    let mut s = State::default();
    for line in text.lines() {
        let mut parts = line.split('\t');
        match (parts.next(), parts.next()) {
            (Some("hide"), Some(v)) => s.wanted = v == "1",
            (Some("before"), Some(v)) => s.before = v.parse().ok(),
            _ => {}
        }
    }
    s
}

fn read() -> State {
    std::fs::read_to_string(file()).map(|t| parse(&t)).unwrap_or_default()
}

fn write(s: &State) {
    let mut text = String::from("# TIDE: hiding Windows' taskbar\n");
    text.push_str(&format!("hide\t{}\n", if s.wanted { 1 } else { 0 }));
    if let Some(b) = s.before {
        text.push_str(&format!("before\t{b}\n"));
    }
    let _ = std::fs::write(file(), text);
}

/// The taskbar's windows: the main one and one per other display.
fn trays() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        let main = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null());
        if main.0 != 0 {
            out.push(main);
        }
        let mut after = HWND(0);
        loop {
            let next = FindWindowExW(HWND(0), after, w!("Shell_SecondaryTrayWnd"), PCWSTR::null());
            if next.0 == 0 {
                break;
            }
            out.push(next);
            after = next;
        }
    }
    out
}

fn bar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

fn auto_hide_state() -> Option<u32> {
    let main = *trays().first()?;
    let mut abd = bar_data(main);
    Some(unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) } as u32)
}

fn set_auto_hide_state(state: u32) {
    let Some(&main) = trays().first() else { return };
    let mut abd = bar_data(main);
    abd.lParam = LPARAM(state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut abd) };
}

/// Whether the user asked for the taskbar to be hidden.
pub fn wanted() -> bool {
    read().wanted
}

/// At start: put back what a TIDE that was stopped without quitting left
/// hidden, then hide it again if that's what the user wants.
fn start() {
    let s = read();
    if s.before.is_some() && !s.wanted {
        restore();
    }
    if s.wanted {
        hide();
    }
}

/// Hide the taskbar (and remember to keep it hidden).
pub fn hide() {
    let mut s = read();
    s.wanted = true;
    if s.before.is_none() {
        let Some(state) = auto_hide_state() else { return };
        s.before = Some(state);
    }
    write(&s);
    let state = s.before.unwrap_or(0) | ABS_AUTOHIDE;
    set_auto_hide_state(state);
    keep_hidden();
    info!("taskbar: hidden");
}

/// Putting it away at start, on another thread: Explorer takes a third of a
/// second over it.
static GOING: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(None);

/// Put the taskbar away if it's wanted so, while TIDE gets ready. Unless
/// `Going::keep` is called, it comes back when this is dropped: with no Dock
/// there must be a taskbar.
pub fn begin() -> Going {
    *GOING.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::spawn(start));
    Going { keep: false }
}

pub struct Going {
    keep: bool,
}

impl Going {
    /// The Dock is up.
    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        settle();
        if !self.keep && wanted() {
            restore();
        }
    }
}

/// Wait for `begin` to finish.
pub fn settle() {
    if let Some(t) = GOING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = t.join();
    }
}

/// Wait (at most 0.4 s) for Windows to give back the room the taskbar
/// kept, so the Dock is placed once, at the bottom.
pub fn wait_for_room() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SystemParametersInfoW, SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < 400 {
        let mut work = RECT::default();
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            if work.bottom >= GetSystemMetrics(SM_CYSCREEN) - 2 {
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

/// Hide any of the taskbar's windows that came back (Explorer restarted, a
/// display was added). Cheap: a few window lookups.
pub fn keep_hidden() {
    for t in trays() {
        unsafe {
            if IsWindowVisible(t).as_bool() {
                ShowWindow(t, SW_HIDE);
            }
        }
    }
}

/// Show the taskbar again as it was set, keeping the user's wish (TIDE
/// quitting, or stopping for a moment).
pub fn restore() {
    let mut s = read();
    for t in trays() {
        unsafe { ShowWindow(t, SW_SHOWNA) };
    }
    if let Some(before) = s.before.take() {
        set_auto_hide_state(before);
        info!("taskbar: shown again");
    }
    write(&s);
}

/// Record the wish for the next start, touching nothing now (TIDE isn't
/// running, so there's no Dock to stand in for the taskbar).
pub fn want(hide: bool) {
    if hide {
        let mut s = read();
        s.wanted = true;
        write(&s);
    } else {
        show();
    }
}

/// The user turned hiding off.
pub fn show() {
    restore();
    let mut s = read();
    s.wanted = false;
    write(&s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_reads_back() {
        let s = parse("# x\nhide\t1\nbefore\t2\n");
        assert_eq!(s, State { wanted: true, before: Some(2) });
        assert_eq!(parse(""), State::default());
        assert_eq!(parse("hide\t0\n"), State { wanted: false, before: None });
    }
}
