//! Things TIDE can do, found by typing: put a window in place, set the
//! sound, change the look, start a timer. Each has a name, other words it
//! answers to, and a quick key (its initials). What's typed can carry a
//! value: "volume 40", "timer 10 min tea", "wifi off".

use crate::rank::{fold, Name};
use crate::signs::Sign;
use crate::system::Values;
use crate::{prefs, snap, system};

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// A window place (`snap::SPOTS`) for the window in front.
    Place(u8),
    Overview,
    Controls,
    Dark(bool),
    Volume(u8),
    Louder(i8),
    Mute(bool),
    Brightness(u8),
    Brighter(i8),
    /// None: whichever it isn't now.
    Wifi(Option<bool>),
    Bluetooth(Option<bool>),
    Awake(bool),
    AwakeFor(u32),
    PlayPause,
    Next,
    Previous,
    /// Files between here and a phone.
    Phone,
    Screenshot,
    Cast,
    Notifications,
    Lock,
    Sleep,
    Restart,
    ShutDown,
    LogOut,
    EmptyBin,
    Settings,
    Welcome,
    /// Seconds, and what it's for.
    Timer(u32, String),
    StopTimer,
    Note(String),
    /// Start keeping what's copied; forget all of it.
    KeepClips,
    ClearClips,
    /// Put this in the search field, to finish typing.
    Type(&'static str),
}

/// The Actions view's groups, in order.
pub const GROUPS: [&str; 4] = ["Everyday", "Windows", "Sound and Display", "System"];

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub title: String,
    /// Said at the right of its row, when it stands alone.
    pub detail: String,
    /// Other words it answers to.
    words: &'static [&'static str],
    /// Typing just this finds it first.
    pub quick: &'static str,
    pub sign: Sign,
    pub group: usize,
    pub act: Do,
}

/// How things are now, as far as what to offer depends on it.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub values: Values,
    pub dark: bool,
    pub awake: bool,
    /// Copied things are being kept.
    pub clips: bool,
    /// A timer is running.
    pub timer: bool,
    /// FLOAT is here to take notes.
    pub notes: bool,
}

impl State {
    pub fn now() -> State {
        State { values: system::values(), dark: crate::dark_theme(), awake: system::awake(), clips: prefs::get().clips != 0, timer: crate::timer::running(), notes: crate::float::notes() }
    }
}

/// Its name in what's remembered of use, whatever its title says now.
pub fn key(act: &Do) -> String {
    let s = match act {
        Do::Volume(_) | Do::Louder(_) => "volume".into(),
        Do::Brightness(_) | Do::Brighter(_) => "brightness".into(),
        Do::Timer(..) => "timer".into(),
        Do::Awake(_) | Do::AwakeFor(_) => "awake".into(),
        Do::Note(_) => "note".into(),
        Do::Type(t) => t.trim().to_string(),
        Do::Place(n) => format!("place{n}"),
        other => format!("{other:?}").split('(').next().unwrap_or("").to_lowercase(),
    };
    format!("do:{s}")
}

/// Everything that can be done now.
pub fn all(s: &State) -> Vec<Command> {
    let mut v: Vec<Command> = Vec::new();
    let mut add = |title: &str, words: &'static [&'static str], quick: &'static str, sign: Sign, group: usize, act: Do| {
        v.push(Command { title: title.into(), detail: String::new(), words, quick, sign, group, act });
    };
    let have = &s.values;

    add("Start a Timer\u{2026}", &["countdown", "alarm", "remind"], "ti", Sign::Timer, 0, Do::Type("timer "));
    if s.timer {
        add("Stop the Timer", &["cancel timer", "end timer"], "st", Sign::Timer, 0, Do::StopTimer);
    }
    if s.notes {
        add("New Note\u{2026}", &["write", "remember", "memo"], "nn", Sign::Note, 0, Do::Type("note "));
    }
    add("Show All Windows", &["mission control", "expose", "task view", "overview"], "aw", Sign::Overview, 0, Do::Overview);
    add("Control Center", &["quick settings", "toggles"], "cc", Sign::Controls, 0, Do::Controls);
    add("Phone Drop", &["airdrop", "send to phone", "iphone", "android", "transfer files", "share", "mobile"], "pd", Sign::Phone, 0, Do::Phone);
    add("Take a Screenshot", &["screen capture", "snip", "screen recording"], "sc", Sign::Camera, 0, Do::Screenshot);
    if s.dark {
        add("Light Mode", &["appearance", "day", "theme"], "lm", Sign::Sun, 0, Do::Dark(false));
    } else {
        add("Dark Mode", &["appearance", "night", "theme"], "dm", Sign::Moon, 0, Do::Dark(true));
    }
    if s.awake {
        add("Let This PC Sleep", &["keep awake off", "caffeine"], "ka", Sign::Cup, 0, Do::Awake(false));
    } else {
        add("Keep Awake", &["caffeine", "amphetamine", "don't sleep", "stay on"], "ka", Sign::Cup, 0, Do::Awake(true));
    }
    if s.clips {
        add("Clear Clipboard History", &["forget copied"], "ch", Sign::Clipboard, 0, Do::ClearClips);
    }

    const QUICK: [&str; 19] = ["lh", "rh", "th", "bh", "tlq", "trq", "blq", "brq", "fs", "cw", "lt", "mt", "rt", "ltt", "rtt", "sbs", "tb", "aq", "rp"];
    const WORDS: [&[&str]; 19] = [
        &["window left", "snap left"],
        &["window right", "snap right"],
        &["window top", "snap top"],
        &["window bottom", "snap bottom"],
        &[],
        &[],
        &[],
        &[],
        &["maximize", "window fill"],
        &["middle"],
        &[],
        &["center third"],
        &[],
        &[],
        &[],
        &["split", "tile windows"],
        &["stack windows"],
        &["grid windows", "tile windows"],
        &["restore window", "undo place"],
    ];
    for (n, spot) in snap::SPOTS.iter().enumerate() {
        add(spot.name, WORDS[n], QUICK[n], Sign::Place(n as u8), 1, Do::Place(n as u8));
    }

    add("Volume\u{2026}", &["sound", "loudness"], "vo", Sign::Speaker, 2, Do::Type("volume "));
    if have.muted {
        add("Unmute", &["sound on"], "mu", Sign::Speaker, 2, Do::Mute(false));
    } else {
        add("Mute", &["sound off", "silence"], "mu", Sign::Muted, 2, Do::Mute(true));
    }
    if !have.known || have.brightness.is_some() {
        add("Brightness\u{2026}", &["display", "dim"], "br", Sign::Display, 2, Do::Type("brightness "));
    }
    if let Some(song) = &have.song {
        add(if song.playing { "Pause" } else { "Play" }, &["play pause", "music", "resume"], "pp", Sign::Play, 2, Do::PlayPause);
        add("Next Track", &["next song", "skip"], "nt", Sign::Next, 2, Do::Next);
        add("Previous Track", &["previous song", "last song"], "pt", Sign::Previous, 2, Do::Previous);
    }
    add("Cast to a Display", &["wireless display", "mirror", "airplay", "project"], "ca", Sign::Cast, 2, Do::Cast);

    if !have.known || have.wifi.is_some() {
        let (title, to) = switch("Wi-Fi", have.wifi);
        add(&title, &["wifi", "wi-fi", "network", "internet"], "wf", Sign::Wifi, 3, Do::Wifi(to));
    }
    if !have.known || have.bluetooth.is_some() {
        let (title, to) = switch("Bluetooth", have.bluetooth);
        add(&title, &["bluetooth"], "bt", Sign::Bluetooth, 3, Do::Bluetooth(to));
    }
    add("Notifications", &["notification center", "calendar"], "nc", Sign::Bell, 3, Do::Notifications);
    add("Empty the Recycle Bin", &["trash", "delete"], "eb", Sign::Bin, 3, Do::EmptyBin);
    add("TIDE Settings", &["preferences", "dock settings", "menu bar settings"], "ts", Sign::Gear, 3, Do::Settings);
    add("Welcome to TIDE", &["help", "getting started", "about tide", "introduction", "tips"], "wt", Sign::Bell, 3, Do::Welcome);
    add("Lock Screen", &["lock pc"], "ls", Sign::Lock, 3, Do::Lock);
    add("Sleep", &["suspend", "stand by"], "sl", Sign::Moon, 3, Do::Sleep);
    add("Restart\u{2026}", &["reboot"], "re", Sign::Restart, 3, Do::Restart);
    add("Shut Down\u{2026}", &["power off", "turn off pc"], "sd", Sign::Power, 3, Do::ShutDown);
    add("Log Out\u{2026}", &["sign out", "log off"], "lo", Sign::Leave, 3, Do::LogOut);
    v
}

fn switch(name: &str, now: Option<bool>) -> (String, Option<bool>) {
    match now {
        Some(on) => (format!("Turn {name} {}", if on { "Off" } else { "On" }), Some(!on)),
        None => (format!("Turn {name} On or Off"), None),
    }
}

/// How a command found by its name stands against apps and files: a little
/// under an app of the same name, well under with only two letters typed
/// (those are nearly always an app's), first of all by its quick key.
fn score(c: &Command, typed: &[char]) -> Option<u32> {
    if typed.len() < 2 {
        return None;
    }
    let other = |s: u32| s.saturating_sub(70);
    // "Volume…" is called "Volume".
    let named = Name::new(c.title.trim_end_matches('\u{2026}')).score(typed).map(|s| s - 20);
    let by = c.words.iter().filter_map(|w| Name::new(w).score(typed)).map(other).max();
    let best = named.max(by).map(|s| if typed.len() == 2 { s.saturating_sub(160) } else { s });
    let quick = (fold(c.quick) == typed).then_some(985);
    best.max(quick)
}

/// What to do for `typed`, best first: what it says outright, then what it
/// may be the start of.
pub fn find(typed: &str, s: &State) -> Vec<(u32, Command)> {
    let q = fold(typed.trim());
    let mut out: Vec<(u32, Command)> = Vec::new();
    let said = said(typed, s);
    if let Some(c) = &said {
        out.push((1300, c.clone()));
    }
    for c in all(s) {
        if said.as_ref().is_some_and(|x| key(&x.act) == key(&c.act)) {
            continue;
        }
        if let Some(n) = score(&c, &q) {
            out.push((n, c));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

fn one(title: String, detail: &str, sign: Sign, act: Do) -> Option<Command> {
    Some(Command { title, detail: detail.into(), words: &[], quick: "", sign, group: 0, act })
}

/// A whole instruction: "volume 40", "wifi off", "timer 10 min tea".
fn said(typed: &str, s: &State) -> Option<Command> {
    let typed = typed.trim();
    let lower = typed.to_lowercase();
    // Little words that change nothing.
    let words: Vec<String> = lower
        .replace('%', " ")
        .split_whitespace()
        .filter(|w| !matches!(*w, "set" | "to" | "turn" | "the" | "my" | "please" | "a" | "an" | "switch" | "for" | "percent"))
        .map(|w| w.trim_matches(|c: char| ",.!".contains(c)).to_string())
        .collect();
    let w: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
    let level = |n: &str| n.parse::<u32>().ok().map(|n| n.min(100) as u8);
    let have = &s.values;

    // "note " and then anything at all, as it was typed.
    if s.notes {
        let rest = ["note ", "note: ", "remember "].iter().find_map(|p| lower.starts_with(p).then(|| typed[p.len()..].trim()));
        if let Some(text) = rest.filter(|t| !t.is_empty()) {
            return one(format!("Note \u{201C}{text}\u{201D}"), "FLOAT", Sign::Note, Do::Note(text.into()));
        }
    }
    match w.as_slice() {
        ["volume" | "vol" | "sound", n] => match (*n, level(n)) {
            (_, Some(v)) => one(format!("Set Volume to {v}%"), "Sound", Sign::Speaker, Do::Volume(v)),
            ("up" | "+", _) => one("Turn the Volume Up".into(), "Sound", Sign::Speaker, Do::Louder(10)),
            ("down" | "-", _) => one("Turn the Volume Down".into(), "Sound", Sign::Speaker, Do::Louder(-10)),
            ("off", _) => one("Mute".into(), "Sound", Sign::Muted, Do::Mute(true)),
            ("on", _) => one("Unmute".into(), "Sound", Sign::Speaker, Do::Mute(false)),
            ("max" | "full", _) => one("Set Volume to 100%".into(), "Sound", Sign::Speaker, Do::Volume(100)),
            _ => None,
        },
        ["louder"] => one("Turn the Volume Up".into(), "Sound", Sign::Speaker, Do::Louder(10)),
        ["quieter"] => one("Turn the Volume Down".into(), "Sound", Sign::Speaker, Do::Louder(-10)),
        ["brightness" | "bright", n] if !have.known || have.brightness.is_some() => match (*n, level(n)) {
            (_, Some(v)) => one(format!("Set Brightness to {v}%"), "Display", Sign::Display, Do::Brightness(v)),
            ("up" | "+", _) => one("Turn the Brightness Up".into(), "Display", Sign::Display, Do::Brighter(10)),
            ("down" | "-", _) => one("Turn the Brightness Down".into(), "Display", Sign::Display, Do::Brighter(-10)),
            ("max" | "full", _) => one("Set Brightness to 100%".into(), "Display", Sign::Display, Do::Brightness(100)),
            _ => None,
        },
        ["wifi" | "wi-fi", to @ ("on" | "off")] | [to @ ("on" | "off"), "wifi" | "wi-fi"] if !have.known || have.wifi.is_some() => {
            let on = *to == "on";
            one(switch("Wi-Fi", Some(!on)).0, "Network", Sign::Wifi, Do::Wifi(Some(on)))
        }
        ["bluetooth", to @ ("on" | "off")] | [to @ ("on" | "off"), "bluetooth"] if !have.known || have.bluetooth.is_some() => {
            let on = *to == "on";
            one(switch("Bluetooth", Some(!on)).0, "Devices", Sign::Bluetooth, Do::Bluetooth(Some(on)))
        }
        ["keep" | "stay", "awake", rest @ ..] | ["awake" | "caffeine" | "caffeinate", rest @ ..] if !rest.is_empty() => {
            if rest == ["off"] {
                return one("Let This PC Sleep".into(), "Power", Sign::Cup, Do::Awake(false));
            }
            let (secs, used) = span(rest)?;
            (used == rest.len()).then_some(())?;
            one(format!("Keep Awake for {}", crate::timer::long(secs)), "Power", Sign::Cup, Do::AwakeFor(secs))
        }
        ["timer" | "countdown", rest @ ..] => timer(rest, typed),
        [front @ .., "timer"] => timer(front, typed),
        _ => None,
    }
}

fn timer(words: &[&str], typed: &str) -> Option<Command> {
    let (secs, used) = span(words)?;
    // What it's for, as it was typed.
    let label = words[used..].join(" ");
    let label = match typed.to_lowercase().rfind(&label) {
        Some(at) if !label.is_empty() && typed.is_char_boundary(at) && typed.is_char_boundary(at + label.len()) => typed[at..at + label.len()].to_string(),
        _ => label,
    };
    let title = if label.is_empty() { format!("Start a {} Timer", say(secs)) } else { format!("Start a {} Timer for \u{201C}{label}\u{201D}", say(secs)) };
    one(title, "Timer", Sign::Timer, Do::Timer(secs, label))
}

/// "10", "10 min", "1h 30m", "90s", "2:30" at the start of `words`: how many
/// seconds, and how many words that took. A bare number is minutes.
fn span(words: &[&str]) -> Option<(u32, usize)> {
    let unit = |u: &str| match u {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1u32),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3600),
        _ => None,
    };
    let (mut total, mut i) = (0f64, 0);
    while i < words.len() {
        let w = words[i];
        if let Some((m, s)) = w.split_once(':') {
            match (m.parse::<u32>(), s.parse::<u32>()) {
                (Ok(m), Ok(s)) if s < 60 && total == 0.0 => {
                    total = m as f64 * 60.0 + s as f64;
                    i += 1;
                }
                _ => {}
            }
            break;
        }
        let digits = w.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(w.len());
        let Ok(n) = w[..digits].parse::<f64>() else {
            if w == "and" && total > 0.0 && words.get(i + 1).is_some_and(|x| x.starts_with(|c: char| c.is_ascii_digit())) {
                i += 1;
                continue;
            }
            break;
        };
        // "1h30": what follows a unit in the same word.
        let after = &w[digits..];
        if after.is_empty() {
            match words.get(i + 1).and_then(|u| unit(u)) {
                Some(k) => {
                    total += n * k as f64;
                    i += 2;
                }
                // "timer 10 eggs": minutes, once.
                None if total == 0.0 => {
                    total = n * 60.0;
                    i += 1;
                    break;
                }
                None => break,
            }
        } else if let Some(k) = unit(after) {
            total += n * k as f64;
            i += 1;
        } else if let Some((k, rest)) = after.find(|c: char| c.is_ascii_digit()).and_then(|at| Some((unit(&after[..at])?, &after[at..]))) {
            let last = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let tail = if rest[last..].is_empty() { Some(k / 60) } else { unit(&rest[last..]) };
            total += n * k as f64 + rest[..last].parse::<f64>().ok()? * tail? as f64;
            i += 1;
        } else {
            break;
        }
    }
    let secs = total.round() as u32;
    // Up to a day.
    (i > 0 && (1..=86400).contains(&secs)).then_some((secs, i))
}

/// 5400 -> "1 Hour 30 Minute".
pub fn say(secs: u32) -> String {
    let mut parts = Vec::new();
    for (n, name) in [(secs / 3600, "Hour"), (secs / 60 % 60, "Minute"), (secs % 60, "Second")] {
        if n > 0 {
            parts.push(format!("{n} {name}"));
        }
    }
    parts.join(" ")
}

/// The keyboard shortcut that does the same from anywhere.
pub fn shortcut(act: &Do) -> Option<String> {
    let p = prefs::get();
    match act {
        Do::Place(n) if p.snap => Some(
            match *n as usize {
                snap::LEFT => "Ctrl+Alt+\u{2190}",
                snap::RIGHT => "Ctrl+Alt+\u{2192}",
                snap::TOP => "Ctrl+Alt+\u{2191}",
                snap::BOTTOM => "Ctrl+Alt+\u{2193}",
                snap::FILL => "Ctrl+Alt+Enter",
                snap::BACK => "Ctrl+Alt+Backspace",
                _ => return None,
            }
            .into(),
        ),
        Do::Overview if p.overview < 2 => Some(prefs::OVERVIEW[p.overview as usize].into()),
        Do::Notifications => Some("Win+N".into()),
        Do::Screenshot => Some("Win+Shift+S".into()),
        Do::Cast => Some("Win+K".into()),
        Do::Lock => Some("Win+L".into()),
        _ => None,
    }
}

/// Do it. `front`: the window in use before Search opened. `staged`: a test,
/// where nothing real may change.
pub fn run(act: Do, front: windows::Win32::Foundation::HWND, staged: bool) {
    use system::Ask;
    let now = system::values();
    crate::info!("action: {}", key(&act));
    match act {
        Do::Place(n) => {
            if front.0 != 0 && !staged {
                snap::put(front, n as usize);
            } else {
                snap::to(n as usize);
            }
        }
        Do::Overview => crate::overview::open(None),
        Do::Controls => crate::control::open(),
        Do::Phone => crate::phonedrop::open(),
        Do::Settings => crate::settings::open(crate::settings::GENERAL),
        Do::Welcome => crate::welcome::open(false),
        Do::Dark(on) => system::ask(Ask::Dark(on)),
        Do::Volume(v) => system::ask(Ask::Volume(v as f32 / 100.0)),
        Do::Louder(by) => system::ask(Ask::Volume((now.volume.unwrap_or(0.5) + by as f32 / 100.0).clamp(0.0, 1.0))),
        Do::Mute(on) => system::ask(Ask::Muted(on)),
        Do::Brightness(v) => system::ask(Ask::Brightness(v as f32 / 100.0)),
        Do::Brighter(by) => system::ask(Ask::Brightness((now.brightness.unwrap_or(0.5) + by as f32 / 100.0).clamp(0.0, 1.0))),
        Do::Wifi(to) => system::ask(Ask::Wifi(to.unwrap_or(now.wifi != Some(true)))),
        Do::Bluetooth(to) => system::ask(Ask::Bluetooth(to.unwrap_or(now.bluetooth != Some(true)))),
        Do::Awake(on) => {
            system::keep_awake(on);
            crate::control::look_again();
        }
        Do::AwakeFor(secs) => {
            system::awake_for(secs);
            crate::control::look_again();
        }
        Do::PlayPause => system::ask(Ask::PlayPause),
        Do::Next => system::ask(Ask::Next),
        Do::Previous => system::ask(Ask::Previous),
        Do::Timer(secs, label) => crate::timer::set(secs, &label),
        Do::StopTimer => crate::timer::stop(),
        Do::ClearClips => crate::clips::clear(),
        Do::KeepClips => crate::settings::set("clips", 2.0, false),
        Do::Type(_) => {}
        // The rest reach the PC itself.
        _ if staged => {}
        Do::Note(text) => {
            crate::float::note(&text);
        }
        // Once Search is off the screen.
        Do::Screenshot => {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(220));
                crate::launch("ms-screenclip:".into());
            });
        }
        Do::Cast => crate::menubar::win_plus(windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(b'K' as u16)),
        Do::Notifications => crate::menubar::win_plus(windows::Win32::UI::Input::KeyboardAndMouse::VK_N),
        Do::Lock => crate::power::lock(),
        Do::Sleep => crate::power::sleep(),
        Do::Restart => crate::menubar::ask_first(crate::power::End::Restart),
        Do::ShutDown => crate::menubar::ask_first(crate::power::End::ShutDown),
        Do::LogOut => crate::menubar::ask_first(crate::power::End::LogOut),
        Do::EmptyBin => crate::dockwin::empty_bin(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        let values = Values { volume: Some(0.5), brightness: Some(0.5), wifi: Some(true), bluetooth: Some(false), known: true, ..Default::default() };
        State { values, notes: true, ..Default::default() }
    }

    fn first(typed: &str) -> Do {
        find(typed, &state()).remove(0).1.act
    }

    #[test]
    fn says_and_does() {
        assert_eq!(first("volume 40"), Do::Volume(40));
        assert_eq!(first("set volume to 40%"), Do::Volume(40));
        assert_eq!(first("Vol 250"), Do::Volume(100));
        assert_eq!(first("volume up"), Do::Louder(10));
        assert_eq!(first("brightness 70"), Do::Brightness(70));
        assert_eq!(first("wifi off"), Do::Wifi(Some(false)));
        assert_eq!(first("turn off Wi-Fi"), Do::Wifi(Some(false)));
        assert_eq!(first("bluetooth on"), Do::Bluetooth(Some(true)));
        assert_eq!(first("left half"), Do::Place(snap::LEFT as u8));
        assert_eq!(first("dark mode"), Do::Dark(true));
        assert_eq!(first("mission control"), Do::Overview);
        assert_eq!(first("left two thirds"), Do::Place(snap::LEFT_TWO_THIRDS as u8));
        assert_eq!(first("lh"), Do::Place(snap::LEFT as u8));
        assert_eq!(first("keep awake 2 hours"), Do::AwakeFor(7200));
        assert_eq!(first("stay awake for 90 min"), Do::AwakeFor(5400));
        assert_eq!(first("keep awake"), Do::Awake(true));
        assert_eq!(first("awake off"), Do::Awake(false));
        assert_eq!(first("note call the bank"), Do::Note("call the bank".into()));
        assert_eq!(find("keep awake 2 hours", &state())[0].1.title, "Keep Awake for 2 hours");
    }

    #[test]
    fn timers_in_many_words() {
        let t = |s: &str| match first(s) {
            Do::Timer(secs, label) => (secs, label),
            other => panic!("{s}: {other:?}"),
        };
        assert_eq!(t("timer 10"), (600, String::new()));
        assert_eq!(t("timer 10 min"), (600, String::new()));
        assert_eq!(t("10 min timer"), (600, String::new()));
        assert_eq!(t("timer 1h 30m"), (5400, String::new()));
        assert_eq!(t("timer 1h30"), (5400, String::new()));
        assert_eq!(t("timer 1 hour and 5 minutes"), (3900, String::new()));
        assert_eq!(t("timer 90s"), (90, String::new()));
        assert_eq!(t("timer 2:30 Tea"), (150, "Tea".into()));
        assert_eq!(t("set a timer for 10 min Green Tea"), (600, "Green Tea".into()));
        assert_eq!(t("timer 1.5 hours"), (5400, String::new()));
        // Not a time yet: only what it's the start of.
        assert_eq!(first("timer"), Do::Type("timer "));
        assert_eq!(find("timer 0", &state()).len(), 0);
        assert_eq!(say(5400), "1 Hour 30 Minute");
    }

    #[test]
    fn notes_keep_their_words() {
        assert_eq!(first("note Buy Milk, please"), Do::Note("Buy Milk, please".into()));
        assert!(find("note Buy Milk", &State { notes: false, ..state() }).iter().all(|c| !matches!(c.1.act, Do::Note(_))));
    }

    #[test]
    fn quick_keys_are_each_ones_own() {
        for dark in [false, true] {
            let all = all(&State { dark, timer: true, clips: true, awake: dark, ..state() });
            for (i, a) in all.iter().enumerate() {
                assert!(a.quick.len() >= 2, "{}", a.title);
                assert!(all[..i].iter().all(|b| b.quick != a.quick), "{} is taken: {}", a.quick, a.title);
                assert_eq!(find(a.quick, &State { dark, timer: true, clips: true, awake: dark, ..state() })[0].1.act, a.act, "{}", a.quick);
            }
        }
    }

    #[test]
    fn follows_how_things_are() {
        let titles = |s: &State| all(s).into_iter().map(|c| c.title).collect::<Vec<_>>();
        let t = titles(&state());
        assert!(t.contains(&"Turn Wi-Fi Off".to_string()) && t.contains(&"Turn Bluetooth On".to_string()));
        // A PC with no Bluetooth or brightness isn't offered them; before
        // that's known, both are.
        let none = titles(&State { values: Values { known: true, ..Default::default() }, ..Default::default() });
        assert!(!none.iter().any(|t| t.contains("Bluetooth") || t.contains("Brightness")));
        assert!(titles(&State::default()).iter().any(|t| t.contains("Bluetooth On or Off")));
    }

    #[test]
    fn a_letter_is_an_apps() {
        assert!(find("s", &state()).is_empty());
        assert!(find("le", &state()).iter().all(|c| c.0 < 900));
    }
}
