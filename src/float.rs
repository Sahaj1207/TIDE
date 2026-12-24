//! FLOAT, TIDE's companion, when it's running: timers go to its island and
//! notes to its notes. FLOAT takes them on its command line (from 3.3 on);
//! the copy that's running does them.

use crate::tasks;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

/// The first version that listens.
const SINCE: (u16, u16) = (3, 3);
/// Looked at again after this long: it may have been started or updated.
const FRESH: Duration = Duration::from_secs(20);

static SEEN: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);

/// The running FLOAT's program, if it can be told things.
fn program() -> Option<String> {
    // The stage has only what TIDE itself does.
    if crate::on_stage() {
        return None;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, what)) = seen.as_ref().filter(|s| s.0.elapsed() < FRESH) {
        return what.clone();
    }
    let found = (|| {
        let hwnd = unsafe { FindWindowW(PCWSTR::null(), w!("FLOAT")) };
        let exe = tasks::facts_of(hwnd)?.0;
        (tasks::version(&exe)? >= SINCE).then_some(exe)
    })();
    *seen = Some((Instant::now(), found.clone()));
    found
}

pub fn notes() -> bool {
    program().is_some()
}

/// One argument, kept whole on a command line whatever is in it.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat('\\').take(slashes * 2 + 1));
                slashes = 0;
                out.push('"');
                continue;
            }
            _ => {
                out.extend(std::iter::repeat('\\').take(slashes));
                slashes = 0;
            }
        }
        if c != '\\' {
            out.push(if c.is_control() { ' ' } else { c });
        }
    }
    out.extend(std::iter::repeat('\\').take(slashes * 2));
    out.push('"');
    out
}

/// False: it isn't there to take it.
pub fn timer(secs: u32, label: &str) -> bool {
    let Some(exe) = program() else { return false };
    crate::launch_with(exe, format!("--timer {secs} {}", quoted(label)));
    true
}

pub fn note(text: &str) -> bool {
    let Some(exe) = program() else { return false };
    crate::launch_with(exe, format!("--note {}", quoted(text)));
    true
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn arguments_stay_whole() {
        assert_eq!(quoted("a b"), "\"a b\"");
        assert_eq!(quoted("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quoted("C:\\"), "\"C:\\\\\"");
        assert_eq!(quoted("a\\b"), "\"a\\b\"");
        assert_eq!(quoted("a\\\"b"), "\"a\\\\\\\"b\"");
    }

    /// Windows itself reads back what was written.
    #[test]
    fn windows_reads_them_back() {
        use windows::Win32::UI::Shell::CommandLineToArgvW;
        for s in ["", "tea", "a \"b\" c\\", "\\\\server\\x y\\", "50% & more", "\\\"", "é 🌊"] {
            let line = windows::core::HSTRING::from(format!("x.exe --note {}", quoted(s)));
            let mut n = 0;
            let list = unsafe { CommandLineToArgvW(&line, &mut n) };
            assert_eq!(n, 3, "{s}");
            assert_eq!(unsafe { (*list.add(2)).to_string() }.unwrap(), s);
        }
    }
}
