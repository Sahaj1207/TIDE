//! "Open at Login" for the Dock's apps: a shortcut in the user's Startup
//! folder, named so it's clear where it's from. Only shortcuts made here
//! are ever removed.

use windows::core::{ComInterface, Result, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

fn file(name: &str) -> Option<std::path::PathBuf> {
    let clean: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let folder = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join("Microsoft\\Windows\\Start Menu\\Programs\\Startup");
    Some(folder.join(format!("{} (TIDE Dock).lnk", clean.trim())))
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
    let Some(file) = file(name) else { return };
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
