//! Hiding Windows' own taskbar while the Dock runs, so there is one bar at
//! the bottom of the screen, as on a Mac.
//!
//! The taskbar is set to hide itself (so it stops keeping screen room) and
//! its windows are hidden (so it doesn't slide up when the pointer reaches
//! the bottom). What it was set to before is written down first, and put
//! back whenever TIDE quits, and at TIDE's next start if TIDE was stopped
//! without quitting. `tide --taskbar show` puts it back by hand.
//!
//! A guard makes sure of it: a second, tiny copy (`tide --guard`) that only
//! waits for TIDE to end. If TIDE was stopped by force (Task Manager) or
//! crashed, it puts the taskbar back; the PC never stays without one.
//!
//! Off unless the user turns it on (`tide --taskbar hide`).

use crate::info;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, IsWindowVisible, MsgWaitForMultipleObjects, PeekMessageW, ShowWindow, ShowWindowAsync, MSG, PM_NOREMOVE, PM_QS_SENDMESSAGE, QS_SENDMESSAGE, SW_HIDE, SW_SHOWNA};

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

/// Change what's written down.
fn note(f: impl FnOnce(&mut State)) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = read();
    f(&mut s);
    write(&s);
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

/// Put the taskbar out of sight, then set it to hide itself.
///
/// In that order: the setting keeps Explorer busy for half a second, and
/// it can't take its windows away meanwhile.
fn hide() {
    let t = Instant::now();
    let before = match read().before {
        Some(b) => b,
        None => {
            let Some(state) = auto_hide_state() else { return };
            note(|s| s.before = Some(state));
            state
        }
    };
    post_guard();
    for w in trays() {
        unsafe { ShowWindow(w, SW_HIDE) };
    }
    AWAY.store(true, Ordering::Release);
    let away = t.elapsed().as_millis();
    // Explorer's needed to make room for the Dock and the Menu Bar first.
    while SETTING.load(Ordering::Acquire) == WAIT {
        std::thread::sleep(Duration::from_millis(3));
    }
    if SETTING.load(Ordering::Acquire) == STOP {
        return;
    }
    let from = Instant::now();
    set_auto_hide_state(before | ABS_AUTOHIDE);
    watch();
    info!("taskbar: out of sight in {away} ms, set to hide in {} ms more", from.elapsed().as_millis());
}

/// Which watch is on. Held while one looks and hides, so that none can hide
/// a taskbar that's just been shown again.
static WATCH: Mutex<u32> = Mutex::new(0);

/// Explorer shows its taskbar again up to half a second after a change to
/// its setting: hide it as it comes, for a second and a half.
fn watch() {
    let mine = end_watch();
    std::thread::spawn(move || {
        for _ in 0..75 {
            {
                let on = WATCH.lock().unwrap_or_else(|e| e.into_inner());
                if *on != mine {
                    return;
                }
                keep_hidden();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

fn end_watch() -> u32 {
    let mut on = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    *on = on.wrapping_add(1);
    *on
}

/// What goes on with the taskbar, one thing after the other, on a thread of
/// its own: Explorer takes up to a second over each.
static GOING: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
/// The taskbar's windows are gone.
static AWAY: AtomicBool = AtomicBool::new(false);
/// May its setting change yet?
static SETTING: AtomicU8 = AtomicU8::new(GO);
const WAIT: u8 = 0;
const GO: u8 = 1;
const STOP: u8 = 2;

fn next(job: fn()) {
    let mut going = GOING.lock().unwrap_or_else(|e| e.into_inner());
    let last = going.take();
    *going = Some(std::thread::spawn(move || {
        if let Some(l) = last {
            let _ = l.join();
        }
        job();
    }));
}

/// The user turned hiding on or off. Returns at once.
pub fn set(hidden: bool) {
    note(|s| s.wanted = hidden);
    next(if hidden { hide } else { restore });
}

/// Explorer started again: its taskbar is back.
pub fn again() {
    if wanted() {
        next(hide);
    }
}

/// Put the taskbar away if it's wanted so, while TIDE gets ready. Unless
/// `Going::keep` is called, it comes back when this is dropped: with no Dock
/// there must be a taskbar.
pub fn begin() -> Going {
    SETTING.store(WAIT, Ordering::Release);
    next(start);
    Going { keep: false }
}

pub struct Going {
    keep: bool,
}

impl Going {
    /// The Dock is up.
    pub fn keep(&mut self) {
        self.keep = true;
        SETTING.store(GO, Ordering::Release);
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        SETTING.store(STOP, Ordering::Release);
        settle();
        if wanted() {
            restore();
        }
    }
}

/// Wait until the taskbar is out of sight, if it's going at all.
pub fn wait_until_away() {
    wait(|| AWAY.load(Ordering::Acquire));
}

/// Wait until nothing more happens to the taskbar.
pub fn settle() {
    let _ = SETTING.compare_exchange(WAIT, GO, Ordering::AcqRel, Ordering::Acquire);
    wait(|| false);
    if let Some(t) = GOING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = t.join();
    }
}

/// Wait for `done`, or for the taskbar's thread to finish, answering other
/// programs meanwhile: Explorer tells every window that the screen's room
/// changed, and waits for each to say it heard.
fn wait(done: impl Fn() -> bool) {
    while !done() && GOING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|t| !t.is_finished()) {
        answer(5);
    }
}

fn answer(ms: u32) {
    let mut m = MSG::default();
    unsafe {
        MsgWaitForMultipleObjects(None, false, ms, QS_SENDMESSAGE);
        // Looking for a message runs what others sent; none is taken out.
        let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
    }
}

/// Wait (at most 0.4 s) for Windows to give back the room the taskbar
/// kept, so the Dock is placed once, at the bottom.
pub fn wait_for_room() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SystemParametersInfoW, SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let start = Instant::now();
    while start.elapsed().as_millis() < 400 {
        let mut work = RECT::default();
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            if work.bottom >= GetSystemMetrics(SM_CYSCREEN) - 2 {
                return;
            }
        }
        answer(15);
    }
}

/// Hide any of the taskbar's windows that came back (Explorer restarted, a
/// display was added). Cheap: a few window lookups, and no waiting for
/// Explorer.
pub fn keep_hidden() {
    for t in trays() {
        unsafe {
            if IsWindowVisible(t).as_bool() {
                ShowWindowAsync(t, SW_HIDE);
            }
        }
    }
}

/// Show the taskbar again as it was set, keeping the user's wish (TIDE
/// quitting, or stopping for a moment).
pub fn restore() {
    let t = Instant::now();
    end_watch();
    AWAY.store(false, Ordering::Release);
    for w in trays() {
        unsafe { ShowWindowAsync(w, SW_SHOWNA) };
    }
    if let Some(before) = read().before {
        set_auto_hide_state(before);
        // Only once it's done: stopped before, the next start does it.
        note(|s| s.before = None);
        info!("taskbar: shown again in {} ms", t.elapsed().as_millis());
    }
}

/// Windows' CREATE_NO_WINDOW.
const NO_WINDOW: u32 = 0x0800_0000;

fn start_copy(what: &str, pid: &str) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else { return };
    let quiet = Command::new(exe).args([what, pid]).creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Err(e) = quiet {
        crate::elog!("taskbar: no guard: {e}");
    }
}

/// Have the guard wait for this TIDE to end, once.
fn post_guard() {
    static POSTED: AtomicBool = AtomicBool::new(false);
    if !POSTED.swap(true, Ordering::AcqRel) {
        start_copy("--post-guard", &std::process::id().to_string());
    }
}

/// `tide --post-guard PID` and `tide --guard PID`. The first only starts the
/// second and leaves, so that it belongs to no one: what ends TIDE and all
/// it started doesn't end the guard.
pub fn guard(args: &[String]) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, SetProcessWorkingSetSize, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
    let (Some(what), Some(pid)) = (args.first(), args.get(1)) else { return };
    match what.as_str() {
        "--post-guard" => start_copy("--guard", pid),
        "--guard" => {
            let Ok(id) = pid.parse() else { std::process::exit(1) };
            unsafe {
                if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) {
                    // It needs next to nothing while it waits.
                    let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
                    WaitForSingleObject(p, INFINITE);
                    CloseHandle(p);
                }
            }
            put_back_if_left();
        }
        _ => return,
    }
    std::process::exit(0)
}

/// TIDE ended: if it left the taskbar hidden, and no other TIDE has taken
/// over, show it.
fn put_back_if_left() {
    if read().before.is_some() && !crate::is_running() {
        info!("taskbar: TIDE ended without quitting");
        restore();
    }
}

/// Windows is ending the session: what's set now is there at the next one.
pub fn session_ends() {
    if read().before.is_some() {
        restore();
    }
}

/// `tide --taskbar`, when TIDE isn't running: for the next start. Hiding
/// touches nothing now, as there's no Dock to stand in for the taskbar.
pub fn want(hidden: bool) {
    note(|s| s.wanted = hidden);
    if !hidden {
        restore();
    }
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
