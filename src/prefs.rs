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
    /// Background apps' icons are in it.
    pub extras: bool,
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
    /// Alt+Tab shows one icon for each app (switcher.rs).
    pub switcher: bool,
    /// Space shows a file in File Explorer (look.rs).
    pub quick_look: bool,
    /// How long what's copied is kept: see `CLIPS`.
    pub clips: u8,
    /// How app icons look: see `ICONS`.
    pub icons: u8,
    /// What's switched on or chosen, and tinted icons: see `COLORS`.
    pub color: u8,
    /// The icons on the desktop look the same way.
    pub desk_icons: bool,
    /// Widgets on the desktop, and which.
    pub widgets: bool,
    pub widget: [bool; WIDGETS.len()],
}

/// The widgets, by their settings' names.
pub const WIDGETS: [&str; 5] = ["wclock", "wcalendar", "wbattery", "wmusic", "wpc"];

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

/// How app icons look. All but the first are on a Mac's tile (style.rs).
pub const ICONS: [&str; 5] = ["Windows\u{2019}", "Default", "Dark", "Clear", "Tinted"];

/// macOS' accent colours; the first is Windows' own accent.
pub const COLORS: [&str; 10] = ["Auto", "Blue", "Purple", "Pink", "Red", "Orange", "Yellow", "Green", "Graphite", "Wallpaper"];
/// The choice that follows the wallpaper (shade.rs), whatever that is.
pub const FROM_WALLPAPER: u8 = 9;
pub const COLOR_VALUES: [[u8; 3]; 10] = [[0, 122, 255], [0, 122, 255], [175, 82, 222], [255, 45, 100], [255, 66, 58], [255, 149, 0], [255, 200, 0], [48, 200, 80], [142, 142, 147], [0, 122, 255]];

/// What a theme sets, all at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub look: u8,
    pub icons: u8,
    pub color: u8,
    pub tint: f32,
}

/// The themes' names, the last one the user's own: whatever they last chose
/// that's none of the others.
pub const THEMES: [&str; 7] = ["Mac", "Midnight", "Crystal", "Sunset", "Rose", "Windows", "Yours"];
pub const YOURS: usize = 6;
const PRESETS: [Theme; YOURS] = [
    Theme { look: 0, icons: 1, color: 0, tint: 0.45 },
    Theme { look: 2, icons: 2, color: 1, tint: 0.65 },
    Theme { look: 0, icons: 3, color: 0, tint: 0.2 },
    Theme { look: 2, icons: 4, color: 5, tint: 0.45 },
    Theme { look: 1, icons: 4, color: 3, tint: 0.45 },
    Theme { look: 0, icons: 0, color: 0, tint: 0.45 },
];

/// Every setting's name, as in the file and `tide --set NAME VALUE`.
pub const NAMES: [&str; 37] = [
    "size", "magnify", "peak", "autohide", "wait", "attention", "bounce", "dots", "intoicon", "menubar", "extras", "percent", "date", "seconds", "clock", "glass", "tint", "motion", "look", "shortcut", "files",
    "overview", "corner", "snap", "gaps", "switcher", "quicklook", "clips", "icons", "color", "deskicons", "widgets", "wclock", "wcalendar", "wbattery", "wmusic", "wpc",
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
            extras: true,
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
            switcher: true,
            quick_look: true,
            clips: 0,
            icons: 1,
            color: 0,
            desk_icons: false,
            widgets: false,
            widget: [true, true, true, true, false],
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
            "extras" => b(self.extras),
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
            "switcher" => b(self.switcher),
            "quicklook" => b(self.quick_look),
            "clips" => self.clips as f32,
            "icons" => self.icons as f32,
            "color" => self.color as f32,
            "deskicons" => b(self.desk_icons),
            "widgets" => b(self.widgets),
            _ => WIDGETS.iter().position(|w| *w == name).map_or(0.0, |i| b(self.widget[i])),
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
            "attention" | "clock" | "glass" | "motion" | "look" | "shortcut" | "overview" | "corner" | "clips" | "icons" | "color" => {
                let (place, list): (&mut u8, &[&str]) = match name {
                    "attention" => (&mut self.attention, &ATTENTION),
                    "clock" => (&mut self.clock, &CLOCK),
                    "glass" => (&mut self.glass, &GLASS),
                    "motion" => (&mut self.motion, &MOTION),
                    "look" => (&mut self.look, &LOOK),
                    "overview" => (&mut self.overview, &OVERVIEW),
                    "corner" => (&mut self.corner, &CORNER),
                    "clips" => (&mut self.clips, &CLIPS),
                    "icons" => (&mut self.icons, &ICONS),
                    "color" => (&mut self.color, &COLORS),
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
            "extras" => self.extras = on,
            "percent" => self.percent = on,
            "date" => self.date = on,
            "seconds" => self.seconds = on,
            "files" => self.files = on,
            "snap" => self.snap = on,
            "gaps" => self.gaps = on,
            "switcher" => self.switcher = on,
            "quicklook" => self.quick_look = on,
            "deskicons" => self.desk_icons = on,
            "widgets" => self.widgets = on,
            _ => match WIDGETS.iter().position(|w| *w == name) {
                Some(i) => self.widget[i] = on,
                None => return false,
            },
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

    pub fn theme(&self) -> Theme {
        Theme { look: self.look, icons: self.icons, color: self.color, tint: self.tint }
    }

    pub fn dressed(&self, t: Theme) -> Prefs {
        Prefs { look: t.look, icons: t.icons, color: t.color, tint: t.tint, ..*self }
    }

    /// Which of `THEMES` this is.
    pub fn theme_now(&self) -> usize {
        let now = self.theme();
        PRESETS.iter().position(|t| *t == now).unwrap_or(YOURS)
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
    /// The user's own theme, once read.
    yours: Option<Option<Theme>>,
}

static NOW: Mutex<Option<Now>> = Mutex::new(None);

fn file() -> std::path::PathBuf {
    crate::index::usage_path().with_file_name("prefs.tsv")
}

fn own_theme() -> std::path::PathBuf {
    file().with_file_name("theme.tsv")
}

fn parse_theme(text: &str) -> Option<Theme> {
    let v: Vec<f32> = text.trim().split('\t').filter_map(|v| v.parse().ok()).collect();
    let mut p = Prefs::default();
    let all = v.len() == 4 && ["look", "icons", "color", "tint"].iter().zip(&v).all(|(n, v)| p.set(n, *v));
    all.then(|| p.theme())
}

/// A theme by its place in `THEMES`; the user's own, once there is one.
pub fn theme(i: usize) -> Option<Theme> {
    if let Some(t) = PRESETS.get(i) {
        return Some(*t);
    }
    get();
    let mut now = NOW.lock().ok()?;
    *now.as_mut()?.yours.get_or_insert_with(|| parse_theme(&std::fs::read_to_string(own_theme()).ok()?))
}

/// Use these and leave the user's own settings alone.
pub fn pretend(prefs: Prefs) {
    if let Ok(mut now) = NOW.lock() {
        *now = Some(Now { prefs, pretend: true, yours: Some(None) });
    }
}

pub fn get() -> Prefs {
    let Ok(mut now) = NOW.lock() else { return Prefs::default() };
    now.get_or_insert_with(|| Now { prefs: std::fs::read_to_string(file()).map(|t| Prefs::parse(&t)).unwrap_or_default(), pretend: false, yours: None }).prefs
}

/// Use these from now on; `keep`: next time too.
pub fn put(p: Prefs, keep: bool) {
    let Ok(mut now) = NOW.lock() else { return };
    let (pretend, mut yours) = now.as_ref().map_or((false, None), |n| (n.pretend, n.yours));
    if keep && p.theme_now() == YOURS {
        yours = Some(Some(p.theme()));
        if !pretend {
            let t = p.theme();
            let _ = std::fs::write(own_theme(), format!("{}\t{}\t{}\t{}\n", t.look, t.icons, t.color, t.tint));
        }
    }
    *now = Some(Now { prefs: p, pretend, yours });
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
    fn a_theme_sets_its_part_and_is_known_again() {
        let mine = Prefs { size: 48.0, glass: 1, dots: false, ..Prefs::default() };
        assert_eq!(Prefs::default().theme_now(), 0, "it comes as a Mac");
        for i in 0..YOURS {
            let t = theme(i).unwrap();
            let p = mine.dressed(t);
            assert_eq!(p.theme_now(), i, "{}", THEMES[i]);
            assert!(p.size == 48.0 && p.glass == 1 && !p.dots, "the rest stays");
            assert!(t.look < 3 && (t.icons as usize) < ICONS.len() && (t.color as usize) < COLORS.len());
            assert_eq!(Prefs::parse(&p.text()).theme_now(), i, "after saving, too");
        }
        assert_eq!(Prefs { icons: 2, ..mine }.theme_now(), YOURS);
        assert_eq!(parse_theme("2\t4\t7\t0.3\n"), Some(Theme { look: 2, icons: 4, color: 7, tint: 0.3 }));
        assert_eq!(parse_theme("2\t9\t7\t0.3"), None);
        assert_eq!(parse_theme(""), None);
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
