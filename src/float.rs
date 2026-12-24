//! FLOAT, TIDE's companion, when it's running: timers go to its island and
//! notes to its notes. FLOAT takes them on its command line (from 3.3 on);
//! the copy that's running does them.

use crate::tasks;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

/// The first version that listens.
const SINCE: (u16, u16) = (3, 3);
/// Looked at again after this long: it may have been started or updated.
const FRESH: Duration = Duration::from_secs(20);

/// Its program, and its app id where it's a Store-style package.
type Found = (String, Option<String>);

static SEEN: Mutex<Option<(Instant, Option<Found>)>> = Mutex::new(None);

/// The running FLOAT's program, if it can be told things.
fn program() -> Option<Found> {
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
        let (exe, id) = tasks::facts_of(hwnd)?;
        (tasks::version(&exe)? >= SINCE).then_some((exe, id))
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
fn tell(params: String) -> bool {
    if crate::only_staged("tell FLOAT") {
        return true;
    }
    match program() {
        // A package's program can't just be started: Windows is asked to.
        Some((_, Some(id))) => {
            std::thread::spawn(move || unsafe {
                use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
                use windows::Win32::UI::Shell::{ApplicationActivationManager, IApplicationActivationManager, AO_NONE};
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let done = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_ALL).and_then(|m: IApplicationActivationManager| m.ActivateApplication(&HSTRING::from(id), &HSTRING::from(params), AO_NONE));
                if let Err(e) = done {
                    crate::elog!("float: {}", e.message());
                }
            });
            true
        }
        Some((exe, None)) => {
            crate::launch_with(exe, params);
            true
        }
        None => false,
    }
}

pub fn timer(secs: u32, label: &str) -> bool {
    tell(format!("--timer {secs} {}", quoted(label)))
}

pub fn note(text: &str) -> bool {
    tell(format!("--note {}", quoted(text)))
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
