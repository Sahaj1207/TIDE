//! "Open at Login" for the Dock's apps, and for TIDE itself: a shortcut in
//! the user's Startup folder, named so it's clear where it's from. Only shortcuts made here
//! are ever removed.

use windows::core::{ComInterface, Result, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

fn folder() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("APPDATA")?).join("Microsoft\\Windows\\Start Menu\\Programs\\Startup"))
}

fn file(name: &str) -> Option<std::path::PathBuf> {
    let clean: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c }).collect();
    Some(folder()?.join(format!("{} (TIDE Dock).lnk", clean.trim())))
}

pub fn is_on(name: &str) -> bool {
    file(name).is_some_and(|f| f.exists())
}

/// What the shortcut runs for `target`: apps by id go through Explorer.
fn command(target: &str) -> (String, String) {
    if target.starts_with("shell:") {
        ("explorer.exe".into(), target.into())
    } else {
        (target.into(), String::new())
    }
}

pub fn set(name: &str, target: &str, on: bool) {
    if let Some(file) = file(name) {
        put(file, target, on);
    }
}

fn own() -> Option<std::path::PathBuf> {
    Some(folder()?.join("TIDE.lnk"))
}

/// TIDE itself opens at login.
pub fn tide_is_on() -> bool {
    own().is_some_and(|f| f.exists())
}

pub fn set_tide(on: bool) {
    if let (Some(file), Ok(me)) = (own(), std::env::current_exe()) {
        put(file, &me.to_string_lossy(), on);
    }
}

fn put(file: std::path::PathBuf, target: &str, on: bool) {
    if crate::only_staged("change what opens at login") {
        return;
    }
    if !on {
        if let Err(e) = std::fs::remove_file(&file) {
            crate::elog!("couldn't remove the login shortcut: {e}");
        }
        return;
    }
    let (program, args) = command(target);
    let made = (|| -> Result<()> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(program))?;
            link.SetArguments(&HSTRING::from(args))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_os_str()), true)
        }
    })();
    if let Err(e) = made {
        crate::elog!("couldn't make the login shortcut: {}", e.message());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_comes_and_goes() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let file = std::env::temp_dir().join(format!("tide-test-{}.lnk", std::process::id()));
        let me = std::env::current_exe().unwrap().to_string_lossy().to_string();
        put(file.clone(), &me, true);
        assert!(file.exists());
        // It points at the program: its path is in there, as UTF-16.
        let bytes = std::fs::read(&file).unwrap();
        let name: Vec<u8> = me.rsplit('\\').next().unwrap().encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(bytes.windows(name.len()).any(|w| w == name));
        put(file.clone(), &me, false);
        assert!(!file.exists());
    }

    #[test]
    fn names_make_safe_files() {
        let f = file("A/B: \"C\"").unwrap();
        assert_eq!(f.file_name().unwrap().to_string_lossy(), "A B   C (TIDE Dock).lnk");
    }

    #[test]
    fn app_ids_open_through_explorer() {
        assert_eq!(command("shell:AppsFolder\\X!App"), ("explorer.exe".into(), "shell:AppsFolder\\X!App".into()));
        assert_eq!(command("C:\\a.lnk"), ("C:\\a.lnk".into(), String::new()));
    }
}
