//! A countdown from Search ("timer 10 min tea"). With FLOAT running it goes
//! to FLOAT's island; otherwise the Menu Bar counts it down and a banner
//! says when it's done.

use crate::signs::Sign;
use crate::{banner, float, menubar};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FLAGS, SND_LOOP, SND_NODEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

#[derive(Clone)]
struct Timer {
    ends: Instant,
    /// What it was set to, for doing it again.
    secs: u32,
    label: String,
    /// Windows' timer that says it's over.
    id: usize,
}

static NOW: Mutex<Option<Timer>> = Mutex::new(None);
/// The one that just ended, for Repeat.
static LAST: Mutex<Option<(u32, String)>> = Mutex::new(None);
/// The sound stops by itself after this long.
const RING: Duration = Duration::from_secs(25);

fn now() -> std::sync::MutexGuard<'static, Option<Timer>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn running() -> bool {
    now().is_some()
}

/// How long is left ("9:32"), and what it's for.
pub fn left() -> Option<(String, String)> {
    now().as_ref().map(|t| (clock(t.ends.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u32), t.label.clone()))
}

/// How long until the seconds shown change, ms.
pub fn next_ms() -> Option<u32> {
    now().as_ref().map(|t| t.ends.saturating_duration_since(Instant::now()).subsec_millis() + 1)
}

fn clock(secs: u32) -> String {
    match secs {
        0..=3599 => format!("{}:{:02}", secs / 60, secs % 60),
        _ => format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60),
    }
}

/// Start one, in place of the one there was.
pub fn set(secs: u32, label: &str) {
    if float::timer(secs, label) {
        return;
    }
    start(secs, label);
}

fn start(secs: u32, label: &str) {
    drop_it();
    banner::put_away();
    let id = unsafe { SetTimer(HWND(0), 0, secs * 1000, Some(rang)) };
    *now() = Some(Timer { ends: Instant::now() + Duration::from_secs(secs as u64), secs, label: capital(label), id });
    menubar::ticked();
}

/// "green tea" -> "Green tea".
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// So much more time.
pub fn add(secs: u32) {
    let Some(t) = now().clone() else { return };
    let left = t.ends.saturating_duration_since(Instant::now()).as_secs() as u32 + secs;
    start(left, &t.label);
    // Repeating it is still the time it was set to.
    if let Some(n) = now().as_mut() {
        n.secs = t.secs;
    }
}

pub fn stop() {
    drop_it();
    menubar::ticked();
}

fn drop_it() {
    if let Some(t) = now().take() {
        unsafe {
            let _ = KillTimer(HWND(0), t.id);
        }
    }
}

unsafe extern "system" fn rang(_: HWND, _: u32, id: usize, _: u32) {
    let _ = KillTimer(HWND(0), id);
    let Some(t) = now().take() else { return };
    crate::info!("timer: done");
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((t.secs, t.label.clone()));
    menubar::ticked();
    let said = crate::commands::say(t.secs).to_lowercase();
    let (title, text) = if t.label.is_empty() { ("Timer".to_string(), format!("Your {said} timer is done.")) } else { (t.label, format!("Timer done after {}.", plural(&said))) };
    let staged = banner::show(banner::Banner { sign: Sign::Timer, title, text, button: Some(("Repeat", again)), closed: Some(quiet), stay: None });
    if !staged {
        PlaySoundW(w!("Notification.Looping.Alarm"), None, SND_FLAGS(SND_ALIAS.0 | SND_ASYNC.0 | SND_LOOP.0 | SND_NODEFAULT.0));
        SetTimer(HWND(0), 0, RING.as_millis() as u32, Some(enough));
    }
}

/// "1 hour 30 minutes".
pub fn long(secs: u32) -> String {
    plural(&crate::commands::say(secs).to_lowercase())
}

/// "10 minute" -> "10 minutes".
fn plural(said: &str) -> String {
    let words: Vec<&str> = said.split(' ').collect();
    words.chunks(2).map(|c| if c[0] == "1" { c.join(" ") } else { format!("{}s", c.join(" ")) }).collect::<Vec<_>>().join(" ")
}

unsafe extern "system" fn enough(_: HWND, _: u32, id: usize, _: u32) {
    let _ = KillTimer(HWND(0), id);
    quiet();
}

fn quiet() {
    unsafe { PlaySoundW(windows::core::PCWSTR::null(), None, SND_FLAGS(0)) };
}

fn again() {
    if let Some((secs, label)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).take() {
        start(secs, &label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_like_a_clock() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(572), "9:32");
        assert_eq!(clock(3661), "1:01:01");
        assert_eq!(plural("10 minute"), "10 minutes");
        assert_eq!((capital("tea"), capital("")), ("Tea".into(), String::new()));
        assert_eq!(plural("1 hour 30 minute"), "1 hour 30 minutes");
    }
}
