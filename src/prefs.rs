//! What the user chose for the Dock and the Menu Bar, kept in
//! %LOCALAPPDATA%\TIDE\prefs.tsv. The defaults follow the Mac TIDE was
//! measured against: magnification at 1.2x, and the Dock hidden until the
//! pointer comes to the bottom of the screen, so windows get all of it.

use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    /// An icon's square, points.
    pub size: f32,
    pub magnify: bool,
    /// The pointed-at icon's size, times its rest size.
    pub peak: f32,
    pub auto_hide: bool,
    /// Minimized windows go into their app's icon, not beside the divider.
    pub into_icon: bool,
    pub menu_bar: bool,
}

pub const SIZE: (f32, f32) = (32.0, 112.0);
pub const PEAK: (f32, f32) = (1.05, 2.0);

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs { size: 64.0, magnify: true, peak: 1.2, auto_hide: true, into_icon: false, menu_bar: true }
    }
}

impl Prefs {
    /// Change one by name. False if there's no such setting or value.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        let on = match value {
            "1" | "on" => Some(true),
            "0" | "off" => Some(false),
            _ => None,
        };
        let number = value.parse::<f32>().ok().filter(|n| n.is_finite());
        match (name, on, number) {
            ("size", _, Some(n)) => self.size = n.clamp(SIZE.0, SIZE.1),
            ("peak", _, Some(n)) => self.peak = n.clamp(PEAK.0, PEAK.1),
            ("magnify", Some(b), _) => self.magnify = b,
            ("autohide", Some(b), _) => self.auto_hide = b,
            ("intoicon", Some(b), _) => self.into_icon = b,
            ("menubar", Some(b), _) => self.menu_bar = b,
            _ => return false,
        }
        true
    }

    fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        for line in text.lines() {
            if let Some((name, value)) = line.split_once('\t') {
                p.set(name, value.trim());
            }
        }
        p
    }

    fn text(&self) -> String {
        let b = |v: bool| if v { "1" } else { "0" };
        format!(
            "# TIDE's Dock and Menu Bar settings\nsize\t{}\nmagnify\t{}\npeak\t{}\nautohide\t{}\nintoicon\t{}\nmenubar\t{}\n",
            self.size,
            b(self.magnify),
            self.peak,
            b(self.auto_hide),
            b(self.into_icon),
            b(self.menu_bar)
        )
    }
}

static NOW: Mutex<Option<Prefs>> = Mutex::new(None);

fn file() -> std::path::PathBuf {
    crate::index::usage_path().with_file_name("prefs.tsv")
}

pub fn get() -> Prefs {
    let Ok(mut now) = NOW.lock() else { return Prefs::default() };
    *now.get_or_insert_with(|| std::fs::read_to_string(file()).map(|t| Prefs::parse(&t)).unwrap_or_default())
}

/// Use these from now on; `keep`: next time too.
pub fn put(p: Prefs, keep: bool) {
    if let Ok(mut now) = NOW.lock() {
        *now = Some(p);
    }
    if keep {
        if let Err(e) = std::fs::write(file(), p.text()) {
            crate::elog!("couldn't save the settings: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_read_back() {
        let p = Prefs { size: 80.0, magnify: false, peak: 1.5, auto_hide: false, into_icon: true, menu_bar: false };
        assert_eq!(Prefs::parse(&p.text()), p);
        assert_eq!(Prefs::parse(""), Prefs::default());
    }

    #[test]
    fn silly_values_are_kept_out() {
        let mut p = Prefs::default();
        assert!(p.set("size", "4000"));
        assert_eq!(p.size, SIZE.1);
        assert!(!p.set("size", "NaN"));
        assert!(!p.set("autohide", "maybe"));
        assert!(!p.set("nothing", "1"));
    }
}
