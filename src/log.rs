//! A small log at %LOCALAPPDATA%\TIDE\tide.log (and stderr), kept short.

use std::io::Write;
use std::sync::OnceLock;

static PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();

fn path() -> Option<&'static std::path::PathBuf> {
    PATH.get_or_init(|| {
        let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("TIDE");
        std::fs::create_dir_all(&dir).ok()?;
        let file = dir.join("tide.log");
        // Keep it small: start over past 256 KB.
        if std::fs::metadata(&file).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
            let _ = std::fs::remove_file(&file);
        }
        Some(file)
    })
    .as_ref()
}

pub fn write(level: &str, message: &str) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = format!("{now} {level:5} {message}");
    eprintln!("{line}");
    if let Some(p) = path() {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{line}");
        }
    }
}

#[macro_export]
macro_rules! elog {
    ($($arg:tt)*) => {
        $crate::log::write("ERROR", &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => {
        $crate::log::write("INFO", &format!($($arg)*))
    };
}
