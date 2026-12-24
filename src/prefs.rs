//! What the user chose in TIDE's Settings, kept in
//! %LOCALAPPDATA%\TIDE\prefs.tsv, a line per setting. The defaults follow
//! the Mac TIDE was measured against: magnification at 1.2x, and the Dock
//! hidden until the pointer comes to the bottom of the screen, so windows
//! get all of it.

use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    /// An icon's square, points.
    pub size: f32,
    pub magnify: bool,
    /// The pointed-at icon's size, times its rest size.
    pub peak: f32,
    pub auto_hide: bool,
    /// How long the pointer rests on the edge before the Dock comes, ms.
    pub wait: f32,
    /// An app wants attention: see `ATTENTION`.
    pub attention: u8,
    /// Icons bounce while their app opens.
    pub bounce: bool,
    /// A dot under open apps.
    pub dots: bool,
    /// Minimized windows go into their app's icon, not beside the divider.
    pub into_icon: bool,
    pub menu_bar: bool,
    pub percent: bool,
    pub date: bool,
    pub seconds: bool,
    /// See `CLOCK`.
    pub clock: u8,
    /// See `GLASS`.
    pub glass: u8,
    /// How frosted the glass is, 0.1 clear to 0.9.
    pub tint: f32,
    /// See `MOTION`.
    pub motion: u8,
    /// See `LOOK`.
    pub look: u8,
    /// See `SHORTCUT`.
    pub shortcut: u8,
    /// Search finds files too.
    pub files: bool,
    /// See `OVERVIEW`.
    pub overview: u8,
    /// See `CORNER`.
    pub corner: u8,
    /// Ctrl+Alt+arrows move windows into place.
    pub snap: bool,
    /// Windows put in place keep a margin around them.
    pub gaps: bool,
    /// How long what's copied is kept: see `CLIPS`.
    pub clips: u8,
}

pub const SIZE: (f32, f32) = (32.0, 112.0);
pub const PEAK: (f32, f32) = (1.05, 2.0);
pub const WAIT: (f32, f32) = (0.0, 800.0);
pub const TINT: (f32, f32) = (0.1, 0.9);

pub const ATTENTION: [&str; 3] = ["Don’t jump", "Jump once", "Jump until opened"];
pub const CLOCK: [&str; 3] = ["As in Windows", "12-hour", "24-hour"];
pub const GLASS: [&str; 2] = ["Liquid", "Frosted"];
pub const MOTION: [&str; 3] = ["Mac speed", "Faster", "Off"];
pub const LOOK: [&str; 3] = ["Auto", "Light", "Dark"];
pub const SHORTCUT: [&str; 4] = ["Alt+Space", "Ctrl+Space", "Win+Alt+Space", "Ctrl+Alt+Space"];

/// The keys that show every window; with the down arrow, one app's.
pub const OVERVIEW: [&str; 3] = ["Ctrl+Win+\u{2191}", "Ctrl+\u{2191}", "None"];
/// The corner that does.
pub const CORNER: [&str; 5] = ["Off", "Top left", "Top right", "Bottom left", "Bottom right"];

/// How long Search's Clipboard view keeps things.
pub const CLIPS: [&str; 4] = ["Off", "30 minutes", "8 hours", "7 days"];

/// Every setting's name, as in the file and `tide --set NAME VALUE`.
pub const NAMES: [&str; 25] = [
    "size", "magnify", "peak", "autohide", "wait", "attention", "bounce", "dots", "intoicon", "menubar", "percent", "date", "seconds", "clock", "glass", "tint", "motion", "look", "shortcut", "files",
    "overview", "corner", "snap", "gaps", "clips",
];

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs {
            size: 64.0,
            magnify: true,
            peak: 1.2,
            auto_hide: true,
            wait: 190.0,
            attention: 1,
            bounce: true,
            dots: true,
            into_icon: false,
            menu_bar: true,
            percent: false,
            date: true,
            seconds: false,
            clock: 0,
            glass: 0,
            tint: 0.45,
            motion: 0,
            look: 0,
            shortcut: 0,
            files: true,
            overview: 0,
            corner: 0,
            snap: true,
            gaps: true,
            clips: 0,
        }
    }
}

impl Prefs {
    /// A setting as a number: switches 0 or 1, choices their place.
    pub fn number(&self, name: &str) -> f32 {
        let b = |v: bool| if v { 1.0 } else { 0.0 };
        match name {
            "size" => self.size,
            "magnify" => b(self.magnify),
            "peak" => self.peak,
            "autohide" => b(self.auto_hide),
            "wait" => self.wait,
            "attention" => self.attention as f32,
            "bounce" => b(self.bounce),
            "dots" => b(self.dots),
            "intoicon" => b(self.into_icon),
            "menubar" => b(self.menu_bar),
            "percent" => b(self.percent),
            "date" => b(self.date),
            "seconds" => b(self.seconds),
            "clock" => self.clock as f32,
            "glass" => self.glass as f32,
            "tint" => self.tint,
            "motion" => self.motion as f32,
            "look" => self.look as f32,
            "shortcut" => self.shortcut as f32,
            "files" => b(self.files),
            "overview" => self.overview as f32,
            "corner" => self.corner as f32,
            "snap" => b(self.snap),
            "gaps" => b(self.gaps),
            "clips" => self.clips as f32,
            _ => 0.0,
        }
    }

    /// Change one by name. False if there's no such setting or value.
    pub fn set(&mut self, name: &str, v: f32) -> bool {
        if !v.is_finite() {
            return false;
        }
        let on = v == 1.0;
        let whole = v.fract() == 0.0 && v >= 0.0;
        let one_of = |list: &[&str]| (whole && (v as usize) < list.len()).then_some(v as u8);
        let within = |r: (f32, f32)| v.clamp(r.0, r.1);
        match name {
            "size" => self.size = within(SIZE),
            "peak" => self.peak = within(PEAK),
            "wait" => self.wait = within(WAIT),
            "tint" => self.tint = within(TINT),
            "attention" | "clock" | "glass" | "motion" | "look" | "shortcut" | "overview" | "corner" | "clips" => {
                let (place, list): (&mut u8, &[&str]) = match name {
                    "attention" => (&mut self.attention, &ATTENTION),
                    "clock" => (&mut self.clock, &CLOCK),
                    "glass" => (&mut self.glass, &GLASS),
                    "motion" => (&mut self.motion, &MOTION),
                    "look" => (&mut self.look, &LOOK),
                    "overview" => (&mut self.overview, &OVERVIEW),
                    "corner" => (&mut self.corner, &CORNER),
                    "clips" => (&mut self.clips, &CLIPS),
                    _ => (&mut self.shortcut, &SHORTCUT),
                };
                match one_of(list) {
                    Some(n) => *place = n,
                    None => return false,
                }
            }
            _ if v != 0.0 && v != 1.0 => return false,
            "magnify" => self.magnify = on,
            "autohide" => self.auto_hide = on,
            "bounce" => self.bounce = on,
            "dots" => self.dots = on,
            "intoicon" => self.into_icon = on,
            "menubar" => self.menu_bar = on,
            "percent" => self.percent = on,
            "date" => self.date = on,
            "seconds" => self.seconds = on,
            "files" => self.files = on,
            "snap" => self.snap = on,
            "gaps" => self.gaps = on,
            _ => return false,
        }
        true
    }

    /// How much faster than a Mac things move.
    pub fn speed(&self) -> f32 {
        if self.motion == 1 { 1.8 } else { 1.0 }
    }

    /// The glass shows the screen behind it as it changes.
    pub fn liquid(&self) -> bool {
        self.glass == 0
    }

    fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        for line in text.lines() {
            if let Some((name, value)) = line.split_once('\t') {
                if let Ok(v) = value.trim().parse() {
                    p.set(name, v);
                }
            }
        }
        p
    }

    fn text(&self) -> String {
        let mut out = String::from("# TIDE's settings\n");
        for name in NAMES {
            out.push_str(&format!("{name}\t{}\n", self.number(name)));
        }
        out
    }
}

struct Now {
    prefs: Prefs,
    /// The test stage: nothing is read or saved.
    pretend: bool,
}

static NOW: Mutex<Option<Now>> = Mutex::new(None);

fn file() -> std::path::PathBuf {
    crate::index::usage_path().with_file_name("prefs.tsv")
}

/// Use these and leave the user's own settings alone.
pub fn pretend(prefs: Prefs) {
    if let Ok(mut now) = NOW.lock() {
        *now = Some(Now { prefs, pretend: true });
    }
}

pub fn get() -> Prefs {
    let Ok(mut now) = NOW.lock() else { return Prefs::default() };
    now.get_or_insert_with(|| Now { prefs: std::fs::read_to_string(file()).map(|t| Prefs::parse(&t)).unwrap_or_default(), pretend: false }).prefs
}

/// Use these from now on; `keep`: next time too.
pub fn put(p: Prefs, keep: bool) {
    let Ok(mut now) = NOW.lock() else { return };
    let pretend = now.as_ref().is_some_and(|n| n.pretend);
    *now = Some(Now { prefs: p, pretend });
    if keep && !pretend {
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
        // Every one changed from its default, so none is forgotten.
        let mut p = Prefs::default();
        for name in NAMES {
            let v = match name {
                "size" => 80.0,
                "peak" => 1.5,
                "wait" => 40.0,
                "tint" => 0.7,
                n if p.number(n) == 1.0 => 0.0,
                _ => 1.0,
            };
            assert!(p.set(name, v), "{name}");
            assert_eq!(p.number(name), v, "{name}");
            assert_ne!(v, Prefs::default().number(name), "{name}");
        }
        assert_eq!(Prefs::parse(&p.text()), p);
        assert_eq!(Prefs::parse(""), Prefs::default());
    }

    #[test]
    fn settings_from_before_still_count() {
        let p = Prefs::parse("# TIDE's Dock and Menu Bar settings\nsize\t48\nmagnify\t0\npeak\t1.2\nautohide\t0\nintoicon\t0\nmenubar\t1\n");
        assert_eq!(p, Prefs { size: 48.0, magnify: false, auto_hide: false, ..Prefs::default() });
    }

    #[test]
    fn silly_values_are_kept_out() {
        let mut p = Prefs::default();
        assert!(p.set("size", 4000.0));
        assert_eq!(p.size, SIZE.1);
        assert!(!p.set("size", f32::NAN));
        assert!(!p.set("autohide", 0.5));
        assert!(!p.set("attention", 3.0));
        assert!(!p.set("attention", -1.0));
        assert!(!p.set("nothing", 1.0));
    }
}
