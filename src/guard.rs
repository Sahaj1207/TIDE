//! The guard: a second, tiny copy of TIDE (`tide --guard PID`) that only
//! waits for TIDE to end, and sees to it that nothing is left half done.
//!
//! - TIDE quit: nothing to do.
//! - It was ended from Task Manager: Windows' taskbar comes back if TIDE had
//!   it hidden, and TIDE stays away, as that's what was asked for.
//! - It crashed, or asked to start afresh: it starts again, as a Mac's Dock
//!   does. Not if it had run for less than a minute, or a mistake at the
//!   start would have it start and stop for ever; then only the taskbar
//!   comes back.

use crate::{elog, info, taskbar};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess, SetProcessWorkingSetSize, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

/// Windows' CREATE_NO_WINDOW.
const NO_WINDOW: u32 = 0x0800_0000;
/// What TIDE ends with when it wants to be started again.
const AFRESH: u32 = 0x71DE;
/// It must have run this long to be started again.
const LONG_ENOUGH: Duration = Duration::from_secs(60);

/// What TIDE will end with.
static CODE: AtomicU32 = AtomicU32::new(0);

pub fn exit_code() -> u32 {
    CODE.load(Ordering::Relaxed)
}

/// End with this instead: the guard starts TIDE again.
pub fn ask_again() {
    CODE.store(AFRESH, Ordering::Relaxed);
}

fn start_copy(args: &[&str]) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else { return };
    let quiet = Command::new(exe).args(args).creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Err(e) = quiet {
        elog!("guard: couldn't start {}: {e}", args.first().unwrap_or(&"TIDE"));
    }
}

/// Have a guard wait for this TIDE to end, once.
pub fn post() {
    static POSTED: AtomicBool = AtomicBool::new(false);
    if !POSTED.swap(true, Ordering::AcqRel) {
        start_copy(&["--post-guard", &std::process::id().to_string()]);
    }
}

/// `tide --post-guard PID` and `tide --guard PID`. The first only starts the
/// second and leaves, so that it belongs to no one: what ends TIDE and all
/// it started doesn't end the guard.
pub fn run(args: &[String]) {
    let (Some(what), Some(pid)) = (args.first(), args.get(1)) else { return };
    match what.as_str() {
        "--post-guard" => start_copy(&["--guard", pid]),
        "--guard" => {
            let Ok(id) = pid.parse() else { std::process::exit(1) };
            let ended = wait(id);
            let again = ended.is_some_and(|(code, lived)| {
                let again = starts_again(code, lived, long_enough()) && unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } == 0 && !crate::is_running();
                if code != 0 {
                    info!("guard: TIDE ended with {code:#x} after {} s{}", lived.as_secs(), if again { "; it starts again" } else { "" });
                }
                again
            });
            if again {
                // The taskbar stays away meanwhile, unless TIDE doesn't come.
                start_copy(if std::env::var_os("TIDE_ON_STAGE").is_some() { &["--stage"] } else { &[] });
                for _ in 0..40 {
                    std::thread::sleep(Duration::from_millis(200));
                    if crate::is_running() {
                        break;
                    }
                }
            }
            put_back(ended.is_some_and(|(code, _)| code != 0));
        }
        _ => return,
    }
    std::process::exit(0)
}

/// With TIDE gone for good, what it changed on the PC goes back.
fn put_back(by_force: bool) {
    if std::env::var_os("TIDE_ON_STAGE").is_some() || crate::is_running() {
        return;
    }
    taskbar::put_back_if_left();
    if by_force {
        // Quitting does this itself.
        crate::deskicons::quit();
    }
}

/// Until TIDE has ended: what with, and how long it had run.
fn wait(id: u32) -> Option<(u32, Duration)> {
    unsafe {
        let p = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        // It needs next to nothing while it waits.
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        WaitForSingleObject(p, INFINITE);
        let mut code = 0;
        let known = GetExitCodeProcess(p, &mut code).as_bool();
        let lived = lifetime(p);
        CloseHandle(p);
        known.then_some((code, lived))
    }
}

fn lifetime(p: HANDLE) -> Duration {
    let (mut from, mut to, mut a, mut b) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    if !unsafe { GetProcessTimes(p, &mut from, &mut to, &mut a, &mut b) }.as_bool() {
        return Duration::ZERO;
    }
    // Tenths of microseconds.
    let t = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    Duration::from_micros(t(to).saturating_sub(t(from)) / 10)
}

/// The test stage may say it's shorter.
fn long_enough() -> Duration {
    let test = std::env::var("TIDE_GUARD_TEST").ok().filter(|_| std::env::var_os("TIDE_ON_STAGE").is_some());
    test.and_then(|v| v.parse().ok()).map(Duration::from_secs).unwrap_or(LONG_ENOUGH)
}

/// Should a TIDE that ended with `code` be started again? Windows ends a
/// program that crashed with an error of its own (0xC0000005 and such, or
/// 0xC0000409 for Rust's panics); Task Manager ends it with 1.
fn starts_again(code: u32, lived: Duration, long_enough: Duration) -> bool {
    /// Ended by Ctrl+C, or while Windows was shutting down.
    const ON_PURPOSE: [u32; 2] = [0xC000_013A, 0xC000_0142];
    let crashed = code >= 0x8000_0000 && !ON_PURPOSE.contains(&code);
    (crashed || code == AFRESH) && lived >= long_enough
}

/// Write down what a panic was about before it ends TIDE.
pub fn note_panics() {
    std::panic::set_hook(Box::new(|p| {
        let what = p.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let at = p.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        elog!("TIDE has to stop: {what} ({at})");
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_crash_starts_it_again() {
        let (long, short) = (Duration::from_secs(300), Duration::from_secs(20));
        let again = |code, lived| starts_again(code, lived, LONG_ENOUGH);
        // Quit; Task Manager; logged out.
        for code in [0, 1, 0x4001_0004, 0xC000_013A, 0xC000_0142] {
            assert!(!again(code, long), "{code:#x}");
        }
        // Access violation, a Rust panic, an exception nobody caught.
        for code in [0xC000_0005, 0xC000_0409, 0xE06D_7363, AFRESH] {
            assert!(again(code, long), "{code:#x}");
            assert!(!again(code, short), "{code:#x}: not over and over");
        }
    }
}
