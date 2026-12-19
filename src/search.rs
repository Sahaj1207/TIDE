//! From what's typed to grouped results: the calculator's answer, a Top
//! Hit, then Applications, Settings, Documents and Folders (the group with
//! the better match first), then a web search, as in macOS 26's Spotlight.
//! The list is kept to about ten rows, so the panel always fits.

use crate::calc;
use crate::files::FileHit;
use crate::index::{Icon, Item, Kind, Usage, CALCULATOR_APP};
use crate::rank::{fold, Name};

/// Rows in all, the Top Hit and the web search included.
const MAX_ROWS: usize = 10;
/// The most rows a group gets, and what every group gets first when there
/// are many (so one busy group can't push the others out).
const CAPS: [usize; 4] = [5, 3, 5, 3];
const FAIR_SHARE: usize = 2;
/// A match on another word an item answers to ranks a little under one on
/// its name.
const ALIAS_PENALTY: u32 = 60;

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
    /// A row of the actions menu.
    Menu(usize),
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub title: String,
    pub detail: String,
    pub icon: Option<Icon>,
    pub action: Action,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub title: String,
    pub hits: Vec<Hit>,
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub sections: Vec<Section>,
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
    Hit { title: f.name.clone(), detail, icon: Some(Icon::File(f.path.clone())), action: Action::File(f.path.clone()) }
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

/// `files` are what the index found, for this search if `files_fresh`.
pub fn search(items: &[Item], usage: &Usage, query: &str, browser: Option<&str>, files: &[FileHit], files_fresh: bool) -> Results {
    let typed = query.trim();
    let mut results = Results::default();
    if typed.is_empty() {
        return results;
    }
    let q = fold(typed);

    // Everything that matches, as (score, hit), best first.
    let mut found: Vec<(u32, usize, Hit)> = Vec::new(); // (score, group, hit)
    for (i, item) in items.iter().enumerate() {
        if let Some(s) = score(item, &q) {
            let group = if item.kind == Kind::App { 0 } else { 1 };
            found.push((s + usage.boost(&item.key(), &q), group, Hit { title: item.name.clone(), detail: String::new(), icon: Some(item.icon()), action: Action::Open(i) }));
        }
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
        top.push(Hit { title: format!("= {shown}"), detail: "Copy".to_string(), icon: Some(Icon::App(CALCULATOR_APP.to_string())), action: Action::Copy(shown.replace(',', "")) });
    } else if !found.is_empty() {
        // The kind is said once, on the Top Hit; under a group's title it
        // would only repeat the title.
        let (_, group, mut hit) = found.remove(0);
        hit.detail = match (&hit.action, group) {
            (Action::Open(i), _) => kind_label(items[*i].kind).to_string(),
            (Action::File(path), _) => file_hit(&FileHit { name: hit.title.clone(), path: path.clone(), folder: group == 3, by_content: false, recency: 0 }, true).detail,
            _ => String::new(),
        };
        top.push(hit);
    }

    // Groups, the best match first, then rows shared out fairly.
    let titles = ["Applications", "Settings", "Documents", "Folders"];
    let mut groups: Vec<(u32, usize, Vec<Hit>)> = (0..4).map(|g| (0, g, Vec::new())).collect();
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
        results.sections.push(Section { title: "Top Hit".into(), hits: top });
    }
    for (k, (_, g, hits)) in groups.into_iter().enumerate() {
        if take[k] > 0 {
            results.sections.push(Section { title: titles[g].into(), hits: hits.into_iter().take(take[k]).collect() });
        }
    }
    results.sections.push(Section {
        title: "Web".into(),
        hits: vec![Hit {
            title: format!("Search the web for \u{201C}{typed}\u{201D}"),
            detail: String::new(),
            icon: browser.map(|b| Icon::File(b.to_string())),
            action: Action::Web(format!("https://www.google.com/search?q={}", url_encode(typed))),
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
        let r = search(&items(), &Usage::default(), "vis", None, &[], true);
        assert_eq!(r.sections[0].title, "Top Hit");
        assert_eq!(r.sections[1].title, "Applications");
        assert_eq!(r.sections.last().unwrap().title, "Web");
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn aliases_find_programs() {
        let r = search(&items(), &Usage::default(), "taskmgr", None, &[], true);
        assert_eq!(top(&r), "Task Manager");
        let r = search(&items(), &Usage::default(), "screen", None, &[], true);
        assert_eq!(top(&r), "Display");
    }

    #[test]
    fn learns_what_was_picked() {
        let mut usage = Usage::default();
        assert_eq!(top(&search(&items(), &usage, "vis", None, &[], true)), "Visual Studio 2022");
        usage.record("app:Visual Studio Code", "vis");
        assert_eq!(top(&search(&items(), &usage, "vis", None, &[], true)), "Visual Studio Code");
        // And for shorter typing of the same.
        assert_eq!(top(&search(&items(), &usage, "v", None, &[], true)), "Visual Studio Code");
    }

    #[test]
    fn sums_come_first() {
        let r = search(&items(), &Usage::default(), "12*7", None, &[], true);
        assert_eq!(top(&r), "= 84");
        assert_eq!(r.sections[0].hits[0].action, Action::Copy("84".into()));
    }

    fn file(name: &str, folder: bool, by_content: bool, recency: usize) -> FileHit {
        FileHit { name: name.into(), path: format!("C:\\Users\\me\\Documents\\{name}"), folder, by_content, recency }
    }

    #[test]
    fn files_in_their_groups() {
        let files = vec![file("Tax return 2025.pdf", false, false, 0), file("Taxes", true, false, 1), file("Notes.txt", false, true, 2)];
        let r = search(&items(), &Usage::default(), "tax", None, &files, true);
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
        let r = search(&items(), &Usage::default(), "tax r", None, &files, false);
        assert_eq!(top(&r), "Tax return.pdf");
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn never_more_than_ten_rows() {
        let files: Vec<FileHit> = (0..30).map(|i| file(&format!("Visual notes {i}.txt"), false, false, i)).collect();
        let r = search(&items(), &Usage::default(), "vis", None, &files, true);
        assert!(r.len() <= MAX_ROWS);
        // The busy group doesn't push the apps out.
        assert!(r.sections.iter().any(|s| s.title == "Applications"));
    }

    #[test]
    fn web_search_is_encoded() {
        let r = search(&items(), &Usage::default(), "a&b c", None, &[], true);
        let web = &r.sections.last().unwrap().hits[0];
        assert_eq!(web.action, Action::Web("https://www.google.com/search?q=a%26b+c".into()));
    }
}
