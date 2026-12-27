//! Quick Look: what the preview card shows about the chosen result.
//!
//! For files and folders the facts (kind, size, dates, where) and a text
//! file's first lines are read on a thread of their own, latest request
//! only, so moving through results never waits on the disk. The picture
//! (a thumbnail, or a big icon) comes from the icon worker.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::HSTRING;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_TYPENAME};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// The most of a text file shown.
const TEXT_BYTES: usize = 6 * 1024;
const TEXT_LINES: usize = 40;

/// Facts about a file or folder, sent to the window as a `Box<Preview>`.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    pub path: String,
    pub kind: String,
    /// (label, value), in order: "Size", "Modified", "Where", ...
    pub facts: Vec<(String, String)>,
    /// A text file's first lines.
    pub text: Option<String>,
    /// The app that opens it, if asked for.
    pub app: Option<String>,
}

pub struct Loader {
    pending: Arc<(Mutex<Option<(String, bool)>>, Condvar)>,
}

impl Loader {
    /// `with_app`: for Quick Look, which app opens the file rather than its
    /// first lines.
    pub fn start(hwnd: HWND, message: u32, with_app: bool) -> Loader {
        let pending: Arc<(Mutex<Option<(String, bool)>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
        let p = pending.clone();
        let h = hwnd.0;
        std::thread::spawn(move || loop {
            let (path, folder) = {
                let (lock, wake) = &*p;
                let Ok(mut slot) = lock.lock() else { return };
                while slot.is_none() {
                    slot = match wake.wait(slot) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                }
                slot.take().unwrap()
            };
            let preview = Box::into_raw(Box::new(read(&path, folder, with_app)));
            unsafe {
                if !PostMessageW(HWND(h), message, WPARAM(0), LPARAM(preview as isize)).as_bool() {
                    drop(Box::from_raw(preview));
                }
            }
        });
        Loader { pending }
    }

    /// Read `path`, replacing any request still waiting.
    pub fn request(&self, path: &str, folder: bool) {
        let (lock, wake) = &*self.pending;
        if let Ok(mut slot) = lock.lock() {
            *slot = Some((path.to_string(), folder));
            wake.notify_one();
        }
    }
}

const TEXT_TYPES: [&str; 40] = [
    "txt", "md", "markdown", "log", "csv", "tsv", "json", "jsonc", "toml", "yaml", "yml", "ini", "cfg", "conf", "xml", "html", "htm", "css", "scss", "js", "mjs", "ts", "tsx", "jsx", "rs", "py",
    "c", "h", "cpp", "hpp", "cs", "java", "go", "rb", "php", "sh", "ps1", "bat", "sql", "kt",
];

pub fn is_text(path: &str) -> bool {
    path.rsplit_once('.').map(|(_, e)| TEXT_TYPES.contains(&e.to_lowercase().as_str())).unwrap_or(false)
}

fn read(path: &str, folder: bool, with_app: bool) -> Preview {
    let mut p = Preview { path: path.to_string(), kind: type_name(path).unwrap_or_else(|| if folder { "Folder".into() } else { "Document".into() }), ..Default::default() };
    let meta = std::fs::metadata(path).ok();
    if folder {
        if let Ok(list) = std::fs::read_dir(path) {
            let n = list.take(10_000).count();
            p.facts.push(("Items".into(), if n >= 10_000 { "10,000+".into() } else { group(n as u64) }));
        }
    } else if let Some(m) = &meta {
        p.facts.push(("Size".into(), size_text(m.len())));
    }
    if let Some(m) = &meta {
        if let Ok(t) = m.created() {
            p.facts.push(("Created".into(), when(t)));
        }
        if let Ok(t) = m.modified() {
            p.facts.push(("Modified".into(), when(t)));
        }
    }
    if let Some((parent, _)) = path.rsplit_once('\\') {
        p.facts.push(("Where".into(), parent.to_string()));
    }
    if with_app {
        p.app = if folder { None } else { app_for(path) };
    } else if !folder && is_text(path) && !crate::sight::in_the_cloud(path) {
        p.text = excerpt(path);
    }
    p
}

/// The app that opens files like this one.
fn app_for(path: &str) -> Option<String> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_FRIENDLYAPPNAME};
    let (_, ext) = path.rsplit(['\\', '/']).next()?.rsplit_once('.')?;
    // These open by themselves.
    if matches!(ext.to_lowercase().as_str(), "exe" | "com" | "bat" | "cmd" | "msi" | "lnk" | "url" | "appref-ms") {
        return None;
    }
    let mut buf = [0u16; 260];
    let mut n = buf.len() as u32;
    let r = unsafe { AssocQueryStringW(ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_FRIENDLYAPPNAME, &HSTRING::from(format!(".{ext}")), PCWSTR::null(), PWSTR(buf.as_mut_ptr()), &mut n) };
    let name = String::from_utf16_lossy(&buf[..(n.max(1) as usize - 1).min(buf.len())]);
    (r.is_ok() && !name.trim().is_empty()).then_some(name)
}

/// Windows' own name for the file's type ("PDF Document").
fn type_name(path: &str) -> Option<String> {
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(&HSTRING::from(path), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_TYPENAME);
        if ok == 0 {
            return None;
        }
        let n = info.szTypeName.iter().position(|&c| c == 0).unwrap_or(info.szTypeName.len());
        let s = String::from_utf16_lossy(&info.szTypeName[..n]);
        (!s.is_empty()).then_some(s)
    }
}

/// A text file's first lines (UTF-8, or UTF-16 with its mark).
fn excerpt(path: &str) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![0u8; TEXT_BYTES];
    let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    let text = if buf.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = buf[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        let b = buf.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&buf);
        if b.iter().take(512).filter(|&&c| c == 0).count() > 2 {
            return None; // Not really text.
        }
        String::from_utf8_lossy(b).into_owned()
    };
    let lines: Vec<&str> = text.lines().take(TEXT_LINES).collect();
    Some(lines.join("\n").replace('\t', "    "))
}

/// 1234567 -> "1,234,567".
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Sizes as macOS gives them: decimal units, one decimal place.
pub fn size_text(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut v = bytes as f64 / 1000.0;
    let mut u = 0;
    while v >= 999.95 && u < units.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{:.0} {}", v, units[u])
    } else {
        format!("{:.1} {}", v, units[u])
    }
}

/// Local calendar time: (year, month, day, hour, minute).
type Local = (u16, u16, u16, u16, u16);

fn local(secs: u64) -> Option<Local> {
    let ticks = (secs + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    unsafe {
        let mut utc = SYSTEMTIME::default();
        FileTimeToSystemTime(&ft, &mut utc).ok().ok()?;
        let mut t = SYSTEMTIME::default();
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut t).ok().ok()?;
        Some((t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute))
    }
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "Today, 14:03", "Yesterday, 09:12", "18 December 2026, 14:03".
pub fn when(t: SystemTime) -> String {
    let now = secs(SystemTime::now());
    match (local(secs(t)), local(now), local(now.saturating_sub(86_400))) {
        (Some(then), Some(today), Some(yesterday)) => date_text(then, today, yesterday),
        _ => String::new(),
    }
}

fn date_text(then: Local, today: Local, yesterday: Local) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let time = format!("{:02}:{:02}", then.3, then.4);
    let day = (then.0, then.1, then.2);
    if day == (today.0, today.1, today.2) {
        format!("Today, {time}")
    } else if day == (yesterday.0, yesterday.1, yesterday.2) {
        format!("Yesterday, {time}")
    } else {
        format!("{} {} {}, {time}", then.2, MONTHS[(then.1 as usize).clamp(1, 12) - 1], then.0)
    }
}

/// How long ago, for "Last opened" ("3 days ago").
pub fn ago(secs_then: u64) -> String {
    let d = secs(SystemTime::now()).saturating_sub(secs_then);
    match d {
        0..=59 => "Just now".into(),
        60..=3599 => plural(d / 60, "minute"),
        3600..=86_399 => plural(d / 3600, "hour"),
        86_400..=2_591_999 => plural(d / 86_400, "day"),
        _ => plural(d / 2_592_000, "month"),
    }
}

fn plural(n: u64, unit: &str) -> String {
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_a_mac() {
        assert_eq!(size_text(512), "512 bytes");
        assert_eq!(size_text(1_234), "1.2 KB");
        assert_eq!(size_text(1_234_567), "1.2 MB");
        assert_eq!(size_text(250_000_000), "250 MB");
        assert_eq!(size_text(999_999), "1.0 MB");
        assert_eq!(group(1_234_567), "1,234,567");
    }

    #[test]
    fn dates_read_like_a_mac() {
        let today = (2026, 12, 19, 10, 0);
        let yesterday = (2026, 12, 18, 10, 0);
        assert_eq!(date_text((2026, 12, 19, 14, 3), today, yesterday), "Today, 14:03");
        assert_eq!(date_text((2026, 12, 18, 9, 5), today, yesterday), "Yesterday, 09:05");
        assert_eq!(date_text((2025, 3, 7, 23, 59), today, yesterday), "7 March 2025, 23:59");
    }

    #[test]
    fn text_files_by_extension() {
        assert!(is_text("C:\\a\\notes.MD"));
        assert!(!is_text("C:\\a\\report.pdf"));
        assert!(!is_text("C:\\a\\Makefile"));
    }
}
