//! From what's typed to grouped results: the calculator's answer, a Top
//! Hit, then Applications, Settings, Documents and Folders (the group with
//! the better match first), then a web search, as in macOS 26's Spotlight.
//! The list is kept to about ten rows, so the panel always fits. The four
//! views (apps, files, actions, clipboard) show all of one thing instead,
//! to look through or narrow down.

use crate::calc;
use crate::clips::Clip;
use crate::commands::{self, Command, Do, State};
use crate::files::FileHit;
use crate::index::{Icon, Item, Kind, Usage, CALCULATOR_APP};
use crate::rank::{fold, Name};
use crate::signs::Sign;
use std::sync::Arc;

/// Rows in all, the Top Hit and the web search included.
const MAX_ROWS: usize = 10;
/// The most rows a group gets, and what every group gets first when there
/// are many (so one busy group can't push the others out).
const CAPS: [usize; 5] = [5, 3, 5, 3, 3];
const FAIR_SHARE: usize = 2;
/// A match on another word an item answers to ranks a little under one on
/// its name.
const ALIAS_PENALTY: u32 = 60;
/// What a quick key of the user's own finds comes before all else.
const QUICK: u32 = 2000;
/// The most a view lists.
const MOST_APPS: usize = 420;
const MOST_ROWS: usize = 60;
/// Apps in one row of the Applications view.
pub const ACROSS: usize = 7;

/// What Search looks through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    All,
    Apps,
    Files,
    Actions,
    Clipboard,
}

impl View {
    /// The ones with a button, in order (Ctrl+1 on).
    pub const BUTTONS: [View; 4] = [View::Apps, View::Files, View::Actions, View::Clipboard];

    pub fn name(self) -> &'static str {
        match self {
            View::All => "Search",
            View::Apps => "Applications",
            View::Files => "Files",
            View::Actions => "Actions",
            View::Clipboard => "Clipboard",
        }
    }

    pub fn sign(self) -> Sign {
        match self {
            View::All => Sign::Search,
            View::Apps => Sign::Apps,
            View::Files => Sign::Files,
            View::Actions => Sign::Actions,
            View::Clipboard => Sign::Clipboard,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Open the indexed item at this position.
    Open(usize),
    /// Open this file or folder.
    File(String),
    /// Put this text on the clipboard.
    Copy(String),
    /// Open this web address.
    Web(String),
    /// Something TIDE does itself.
    Do(Do),
    /// Paste this kept copy.
    Clip(u64),
    /// A row of the actions menu.
    Menu(usize),
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub title: String,
    pub detail: String,
    pub icon: Option<Icon>,
    pub action: Action,
    /// A key shown at the row's end: what to type to have it first.
    pub keys: String,
}

#[derive(Clone, Debug, Default)]
pub struct Section {
    pub title: String,
    pub hits: Vec<Hit>,
    /// Icons side by side instead of rows.
    pub grid: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub sections: Vec<Section>,
    /// Said in the middle when there's nothing to list.
    pub note: String,
}

impl Results {
    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(|s| s.hits.is_empty())
    }

    pub fn len(&self) -> usize {
        self.sections.iter().map(|s| s.hits.len()).sum()
    }

    pub fn hit(&self, mut i: usize) -> Option<&Hit> {
        for s in &self.sections {
            if i < s.hits.len() {
                return s.hits.get(i);
            }
            i -= s.hits.len();
        }
        None
    }

    /// The first hit of each section, as positions in the flat list.
    pub fn section_starts(&self) -> Vec<usize> {
        let mut at = 0;
        self.sections
            .iter()
            .map(|s| {
                let start = at;
                at += s.hits.len();
                start
            })
            .collect()
    }
}

/// The folder a file is in, by name ("Downloads").
fn parent_name(path: &str) -> String {
    let parent = path.rsplit_once('\\').map(|(p, _)| p).unwrap_or("");
    parent.rsplit('\\').next().unwrap_or(parent).to_string()
}

/// How well a file matches: its name like any other name, then newer
/// files a little higher. Content matches rank under name matches. When
/// the files were found for an earlier search (`fresh` false), only those
/// whose names still match stay, until the new ones arrive.
fn file_score(f: &FileHit, q: &[char], fresh: bool, usage: &Usage) -> Option<u32> {
    let stem = match f.name.rsplit_once('.') {
        Some((stem, _)) if !f.folder && !stem.is_empty() => stem,
        _ => f.name.as_str(),
    };
    let named = Name::new(stem).score(q).or_else(|| Name::new(&f.name).score(q));
    let base = match (named, f.by_content, fresh) {
        (Some(s), false, _) => s,
        (None, false, true) => 400,
        (_, true, true) => 200,
        _ => return None,
    };
    let newer = 40u32.saturating_sub(f.recency as u32);
    Some(base.saturating_sub(40) + newer + usage.boost(&format!("file:{}", f.path), q))
}

fn file_hit(f: &FileHit, top: bool) -> Hit {
    let detail = if top {
        if f.folder { "Folder".to_string() } else { "Document".to_string() }
    } else {
        parent_name(&f.path)
    };
    Hit { title: f.name.clone(), detail, icon: Some(Icon::File(f.path.clone())), action: Action::File(f.path.clone()), keys: String::new() }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::App => "Application",
        Kind::Setting => "Settings",
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The best score of `item` for `q`, if it matches.
fn score(item: &Item, q: &[char]) -> Option<u32> {
    let mut best: Option<u32> = None;
    for (i, name) in item.names.iter().enumerate() {
        if let Some(s) = name.score(q) {
            let s = if i == 0 { s } else { s.saturating_sub(ALIAS_PENALTY) };
            best = best.max(Some(s));
        }
    }
    best
}

fn app_hit(i: usize, item: &Item) -> Hit {
    Hit { title: item.name.clone(), detail: String::new(), icon: Some(item.icon()), action: Action::Open(i), keys: String::new() }
}

fn command_hit(c: Command) -> Hit {
    Hit { title: c.title, detail: c.detail, icon: Some(Icon::Sign(c.sign)), action: Action::Do(c.act), keys: String::new() }
}

/// What TIDE can do that `typed` means, best first.
fn commands_for(typed: &str, usage: &Usage, state: &State) -> Vec<(u32, Command)> {
    let q = fold(typed);
    let mut found = commands::find(typed, state);
    for (s, c) in found.iter_mut() {
        *s += usage.boost(&commands::key(&c.act), &q);
    }
    if let Some(key) = usage.has_quick(typed).filter(|k| k.starts_with("do:")) {
        found.retain(|(s, c)| *s >= 1300 || commands::key(&c.act) != key);
        found.extend(commands::all(state).into_iter().find(|c| commands::key(&c.act) == key).map(|c| (QUICK, c)));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found
}

/// All of one kind of thing, or those that match `query`.
pub fn view(view: View, items: &[Item], usage: &Usage, query: &str, files: &[FileHit], files_fresh: bool, state: &State, clips: &[Arc<Clip>]) -> Results {
    let typed = query.trim();
    let q = fold(typed);
    let mut out = Results::default();
    let mut add = |title: &str, hits: Vec<Hit>, grid: bool| {
        if !hits.is_empty() {
            out.sections.push(Section { title: title.into(), hits, grid });
        }
    };
    let mut note = "No Results";
    match view {
        View::All => {}
        View::Apps => {
            let apps = || items.iter().enumerate().filter(|(_, i)| i.kind == Kind::App);
            if typed.is_empty() {
                let mut used: Vec<(u32, usize, &Item)> = apps().map(|(n, i)| (usage.boost(&i.key(), &[]), n, i)).filter(|u| u.0 > 0).collect();
                used.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.cmp(&b.2.name)));
                if used.len() >= 3 {
                    add("Suggestions", used.iter().take(ACROSS).map(|(_, n, i)| app_hit(*n, i)).collect(), true);
                }
                let mut all: Vec<(String, usize, &Item)> = apps().map(|(n, i)| (i.name.to_lowercase(), n, i)).collect();
                all.sort_by(|a, b| a.0.cmp(&b.0));
                add("All Applications", all.into_iter().take(MOST_APPS).map(|(_, n, i)| app_hit(n, i)).collect(), true);
            } else {
                let mine = usage.has_quick(typed);
                let mut found: Vec<(u32, usize, &Item)> = apps()
                    .filter_map(|(n, i)| if mine.as_deref() == Some(i.key().as_str()) { Some((QUICK, n, i)) } else { score(i, &q).map(|s| (s + usage.boost(&i.key(), &q), n, i)) })
                    .collect();
                found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.cmp(&b.2.name)));
                add("Applications", found.into_iter().take(MOST_ROWS).map(|(_, n, i)| app_hit(n, i)).collect(), true);
            }
        }
        View::Files => {
            if typed.is_empty() {
                if files_fresh {
                    add("Recent", files.iter().filter(|f| !f.folder).take(MOST_ROWS).map(|f| file_hit(f, false)).collect(), false);
                }
                note = if files_fresh { "No recent files" } else { "" };
            } else {
                let mut found: Vec<(u32, &FileHit)> = files.iter().filter_map(|f| file_score(f, &q, files_fresh, usage).map(|s| (s, f))).collect();
                found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
                for (title, folder) in [("Documents", false), ("Folders", true)] {
                    add(title, found.iter().filter(|f| f.1.folder == folder).take(MOST_ROWS / 2).map(|f| file_hit(f.1, false)).collect(), false);
                }
                if !files_fresh {
                    note = "";
                }
            }
        }
        View::Actions => {
            let hit = |c: Command| {
                let keys = usage.quick(&commands::key(&c.act)).unwrap_or(c.quick).to_uppercase();
                Hit { keys, ..command_hit(c) }
            };
            if typed.is_empty() {
                let all = commands::all(state);
                for (g, title) in commands::GROUPS.iter().enumerate() {
                    add(title, all.iter().filter(|c| c.group == g).cloned().map(hit).collect(), false);
                }
            } else {
                add("Actions", commands_for(typed, usage, state).into_iter().take(MOST_ROWS).map(|(_, c)| hit(c)).collect(), false);
            }
        }
        View::Clipboard if !state.clips => {
            let turn_on = Hit { title: "Turn On Clipboard History".into(), detail: String::new(), icon: Some(Icon::Sign(Sign::Clipboard)), action: Action::Do(Do::KeepClips), keys: String::new() };
            add("What you copy is kept for 8 hours, in memory on this PC only", vec![turn_on], false);
        }
        View::Clipboard => {
            let words: Vec<String> = typed.to_lowercase().split_whitespace().map(String::from).collect();
            let hits = clips
                .iter()
                .filter(|c| c.has(&words))
                .take(MOST_ROWS)
                .map(|c| Hit { title: c.title(), detail: crate::preview::ago(c.when), icon: c.icon(), action: Action::Clip(c.id), keys: String::new() })
                .collect();
            add("Copied Lately", hits, false);
            if typed.is_empty() {
                note = "What you copy from now on appears here";
            }
        }
    }
    if out.is_empty() {
        out.note = note.into();
    }
    out
}

/// `files` are what the index found, for this search if `files_fresh`.
pub fn search(items: &[Item], usage: &Usage, query: &str, browser: Option<&str>, files: &[FileHit], files_fresh: bool, state: &State) -> Results {
    let typed = query.trim();
    let mut results = Results::default();
    if typed.is_empty() {
        return results;
    }
    let q = fold(typed);

    // Everything that matches, as (score, hit), best first.
    let mut found: Vec<(u32, usize, Hit)> = Vec::new(); // (score, group, hit)
    let mine = usage.has_quick(typed);
    for (i, item) in items.iter().enumerate() {
        let s = if mine.as_deref() == Some(item.key().as_str()) { Some(QUICK) } else { score(item, &q).map(|s| s + usage.boost(&item.key(), &q)) };
        if let Some(s) = s {
            found.push((s, if item.kind == Kind::App { 0 } else { 1 }, app_hit(i, item)));
        }
    }
    for (s, c) in commands_for(typed, usage, state) {
        found.push((s, 4, command_hit(c)));
    }
    for f in files {
        if let Some(s) = file_score(f, &q, files_fresh, usage) {
            found.push((s, if f.folder { 3 } else { 2 }, file_hit(f, false)));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.title.cmp(&b.2.title)));

    let mut top = Vec::new();
    if let Some(v) = calc::answer(typed) {
        let shown = calc::format(v);
        top.push(Hit { title: format!("= {shown}"), detail: "Copy".to_string(), icon: Some(Icon::App(CALCULATOR_APP.to_string())), action: Action::Copy(shown.replace(',', "")), keys: String::new() });
    } else if !found.is_empty() {
        // The kind is said once, on the Top Hit; under a group's title it
        // would only repeat the title.
        let (_, group, mut hit) = found.remove(0);
        hit.detail = match (&hit.action, group) {
            (Action::Open(i), _) => kind_label(items[*i].kind).to_string(),
            (Action::Do(_), _) if hit.detail.is_empty() => "Action".to_string(),
            (Action::Do(_), _) => hit.detail,
            (Action::File(path), _) => file_hit(&FileHit { name: hit.title.clone(), path: path.clone(), folder: group == 3, by_content: false, recency: 0 }, true).detail,
            _ => String::new(),
        };
        top.push(hit);
    }

    // Groups, the best match first, then rows shared out fairly.
    let titles = ["Applications", "Settings", "Documents", "Folders", "Actions"];
    let mut groups: Vec<(u32, usize, Vec<Hit>)> = (0..titles.len()).map(|g| (0, g, Vec::new())).collect();
    for (s, g, hit) in found {
        if groups[g].2.is_empty() {
            groups[g].0 = s;
        }
        groups[g].2.push(hit);
    }
    groups.retain(|g| !g.2.is_empty());
    groups.sort_by(|a, b| b.0.cmp(&a.0));
    let mut budget = MAX_ROWS - top.len() - 1;
    let mut take = vec![0usize; groups.len()];
    for round in [FAIR_SHARE, usize::MAX] {
        for (k, g) in groups.iter().enumerate() {
            let want = g.2.len().min(CAPS[g.1]).min(round);
            let more = want.saturating_sub(take[k]).min(budget);
            take[k] += more;
            budget -= more;
        }
    }

    if !top.is_empty() {
        results.sections.push(Section { title: "Top Hit".into(), hits: top, grid: false });
    }
    for (k, (_, g, hits)) in groups.into_iter().enumerate() {
        if take[k] > 0 {
            results.sections.push(Section { title: titles[g].into(), hits: hits.into_iter().take(take[k]).collect(), grid: false });
        }
    }
    results.sections.push(Section {
        title: "Web".into(),
        grid: false,
        hits: vec![Hit {
            title: format!("Search the web for \u{201C}{typed}\u{201D}"),
            detail: String::new(),
            icon: browser.map(|b| Icon::File(b.to_string())),
            action: Action::Web(format!("https://www.google.com/search?q={}", url_encode(typed))),
            keys: String::new(),
        }],
    });
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rank::Name;

    fn app(name: &str, aliases: &[&str]) -> Item {
        let mut names = vec![Name::new(name)];
        names.extend(aliases.iter().map(|a| Name::new(a)));
        Item { name: name.into(), kind: Kind::App, target: name.into(), names, program: None }
    }

    fn items() -> Vec<Item> {
        vec![
            app("Visual Studio Code", &["Code"]),
            app("Visual Studio 2022", &["devenv"]),
            app("Calculator", &["WindowsCalculator"]),
            app("Task Manager", &["taskmgr"]),
            Item { name: "Display".into(), kind: Kind::Setting, target: "ms-settings:display".into(), names: vec![Name::new("Display"), Name::new("screen")], program: None },
        ]
    }

    fn top(r: &Results) -> &str {
        &r.sections[0].hits[0].title
    }

    #[test]
    fn top_hit_and_groups() {
        let r = search(&items(), &Usage::default(), "vis", None, &[], true, &State::default());
        assert_eq!(r.sections[0].title, "Top Hit");
        assert_eq!(r.sections[1].title, "Applications");
        assert_eq!(r.sections.last().unwrap().title, "Web");
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn aliases_find_programs() {
        let r = search(&items(), &Usage::default(), "taskmgr", None, &[], true, &State::default());
        assert_eq!(top(&r), "Task Manager");
        let r = search(&items(), &Usage::default(), "screen", None, &[], true, &State::default());
        assert_eq!(top(&r), "Display");
    }

    #[test]
    fn learns_what_was_picked() {
        let mut usage = Usage::default();
        assert_eq!(top(&search(&items(), &usage, "vis", None, &[], true, &State::default())), "Visual Studio 2022");
        usage.record("app:Visual Studio Code", "vis");
        assert_eq!(top(&search(&items(), &usage, "vis", None, &[], true, &State::default())), "Visual Studio Code");
        // And for shorter typing of the same.
        assert_eq!(top(&search(&items(), &usage, "v", None, &[], true, &State::default())), "Visual Studio Code");
    }

    #[test]
    fn sums_come_first() {
        let r = search(&items(), &Usage::default(), "12*7", None, &[], true, &State::default());
        assert_eq!(top(&r), "= 84");
        assert_eq!(r.sections[0].hits[0].action, Action::Copy("84".into()));
    }

    fn file(name: &str, folder: bool, by_content: bool, recency: usize) -> FileHit {
        FileHit { name: name.into(), path: format!("C:\\Users\\me\\Documents\\{name}"), folder, by_content, recency }
    }

    #[test]
    fn files_in_their_groups() {
        let files = vec![file("Tax return 2025.pdf", false, false, 0), file("Taxes", true, false, 1), file("Notes.txt", false, true, 2)];
        let r = search(&items(), &Usage::default(), "tax", None, &files, true, &State::default());
        let titles: Vec<&str> = r.sections.iter().map(|s| s.title.as_str()).collect();
        // The folder's name is the shorter, closer match: it's the Top Hit.
        assert_eq!(titles, ["Top Hit", "Documents", "Web"]);
        assert_eq!(top(&r), "Taxes");
        assert_eq!(r.sections[0].hits[0].detail, "Folder");
        // Under Documents, a file shows the folder it's in; a match by
        // contents comes after the match by name.
        assert_eq!(r.sections[1].hits[0].detail, "Documents");
        assert_eq!(r.sections[1].hits[1].title, "Notes.txt");
    }

    #[test]
    fn stale_files_stay_only_while_they_still_match() {
        let files = vec![file("Tax return.pdf", false, false, 0), file("Notes.txt", false, true, 1)];
        let r = search(&items(), &Usage::default(), "tax r", None, &files, false, &State::default());
        assert_eq!(top(&r), "Tax return.pdf");
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn never_more_than_ten_rows() {
        let files: Vec<FileHit> = (0..30).map(|i| file(&format!("Visual notes {i}.txt"), false, false, i)).collect();
        let r = search(&items(), &Usage::default(), "vis", None, &files, true, &State::default());
        assert!(r.len() <= MAX_ROWS);
        // The busy group doesn't push the apps out.
        assert!(r.sections.iter().any(|s| s.title == "Applications"));
    }

    #[test]
    fn web_search_is_encoded() {
        let r = search(&items(), &Usage::default(), "a&b c", None, &[], true, &State::default());
        let web = &r.sections.last().unwrap().hits[0];
        assert_eq!(web.action, Action::Web("https://www.google.com/search?q=a%26b+c".into()));
    }

    fn seen(v: View, typed: &str, usage: &Usage, state: &State) -> Results {
        view(v, &items(), usage, typed, &[], true, state, &[])
    }

    #[test]
    fn the_apps_view_has_them_all_by_name() {
        let r = seen(View::Apps, "", &Usage::default(), &State::default());
        assert_eq!(r.sections.len(), 1);
        assert!(r.sections[0].grid);
        let names: Vec<String> = r.sections[0].hits.iter().map(|h| h.title.to_lowercase()).collect();
        assert_eq!(names.len(), items().iter().filter(|i| i.kind == Kind::App).count());
        assert!(names.windows(2).all(|w| w[0] <= w[1]));
        // The ones used most come first too, once there are a few.
        let mut u = Usage::default();
        let apps: Vec<Item> = items().into_iter().filter(|i| i.kind == Kind::App).collect();
        for a in apps.iter().take(3) {
            u.record(&a.key(), "");
        }
        assert_eq!(seen(View::Apps, "", &u, &State::default()).sections[0].title, "Suggestions");
        assert_eq!(seen(View::Apps, "zzzz", &u, &State::default()).note, "No Results");
    }

    #[test]
    fn actions_stand_in_their_groups() {
        let r = seen(View::Actions, "", &Usage::default(), &State::default());
        assert_eq!(r.sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), commands::GROUPS);
        assert!(r.sections.iter().flat_map(|s| &s.hits).all(|h| h.keys.len() >= 2));
        // Typed among everything else, an instruction is the Top Hit.
        let r = search(&items(), &Usage::default(), "volume 40", None, &[], true, &State::default());
        assert_eq!(r.hit(0).unwrap().action, Action::Do(Do::Volume(40)));
        assert_eq!(r.hit(0).unwrap().detail, "Sound");
    }

    #[test]
    fn a_quick_key_comes_first() {
        let mut u = Usage::default();
        let app = items().into_iter().find(|i| i.kind == Kind::App).unwrap();
        u.set_quick(&app.key(), "Qz");
        let first = |typed: &str, u: &Usage| search(&items(), u, typed, None, &[], true, &State::default()).hit(0).unwrap().title.clone();
        assert_eq!(first("qz", &u), app.name);
        u.set_quick("do:lock", "qz");
        assert_eq!(first("QZ", &u), "Lock Screen");
        u.set_quick("do:lock", "");
        assert!(u.has_quick("qz").is_none());
    }

    #[test]
    fn the_clipboard_offers_to_start() {
        let r = seen(View::Clipboard, "", &Usage::default(), &State::default());
        assert_eq!(r.hit(0).unwrap().action, Action::Do(Do::KeepClips));
        let r = seen(View::Clipboard, "", &Usage::default(), &State { clips: true, ..Default::default() });
        assert!(r.is_empty() && !r.note.is_empty());
    }
}
