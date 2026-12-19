//! From what's typed to grouped results: the calculator's answer, a Top
//! Hit, then Applications and Settings (the group with the better match
//! first), then a web search, as in macOS 26's Spotlight.

use crate::calc;
use crate::index::{Icon, Item, Kind, Usage, CALCULATOR_APP};
use crate::rank::fold;

const MAX_APPS: usize = 6;
const MAX_SETTINGS: usize = 4;
/// A match on another word an item answers to ranks a little under one on
/// its name.
const ALIAS_PENALTY: u32 = 60;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Open the indexed item at this position.
    Open(usize),
    /// Put this text on the clipboard.
    Copy(String),
    /// Open this web address.
    Web(String),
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
    pub title: &'static str,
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

pub fn search(items: &[Item], usage: &Usage, query: &str, browser: Option<&str>) -> Results {
    let typed = query.trim();
    let mut results = Results::default();
    if typed.is_empty() {
        return results;
    }
    let q = fold(typed);

    let mut scored: Vec<(u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| score(item, &q).map(|s| (s + usage.boost(&item.key(), &q), i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| items[a.1].name.cmp(&items[b.1].name)));

    // The kind is said once, on the Top Hit; under a group's title it
    // would only repeat the title.
    let hit = |i: usize, top: bool| {
        let item = &items[i];
        let detail = if top { kind_label(item.kind).to_string() } else { String::new() };
        Hit { title: item.name.clone(), detail, icon: Some(item.icon()), action: Action::Open(i) }
    };

    let mut top = Vec::new();
    if let Some(v) = calc::answer(typed) {
        let shown = calc::format(v);
        top.push(Hit { title: format!("= {shown}"), detail: "Copy".to_string(), icon: Some(Icon::App(CALCULATOR_APP.to_string())), action: Action::Copy(shown.replace(',', "")) });
    } else if let Some(&(_, i)) = scored.first() {
        top.push(hit(i, true));
    }
    let taken = if top.first().map(|h| matches!(h.action, Action::Open(_))).unwrap_or(false) { 1 } else { 0 };

    let mut apps = Vec::new();
    let mut settings = Vec::new();
    let mut first = [None::<u32>; 2];
    for &(s, i) in scored.iter().skip(taken) {
        match items[i].kind {
            Kind::App if apps.len() < MAX_APPS => {
                first[0].get_or_insert(s);
                apps.push(hit(i, false));
            }
            Kind::Setting if settings.len() < MAX_SETTINGS => {
                first[1].get_or_insert(s);
                settings.push(hit(i, false));
            }
            _ => {}
        }
    }

    if !top.is_empty() {
        results.sections.push(Section { title: "Top Hit", hits: top });
    }
    let apps = Section { title: "Applications", hits: apps };
    let settings = Section { title: "Settings", hits: settings };
    let (a, b) = if first[1] > first[0] { (settings, apps) } else { (apps, settings) };
    for s in [a, b] {
        if !s.hits.is_empty() {
            results.sections.push(s);
        }
    }
    results.sections.push(Section {
        title: "Web",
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
        Item { name: name.into(), kind: Kind::App, target: name.into(), names }
    }

    fn items() -> Vec<Item> {
        vec![
            app("Visual Studio Code", &["Code"]),
            app("Visual Studio 2022", &["devenv"]),
            app("Calculator", &["WindowsCalculator"]),
            app("Task Manager", &["taskmgr"]),
            Item { name: "Display".into(), kind: Kind::Setting, target: "ms-settings:display".into(), names: vec![Name::new("Display"), Name::new("screen")] },
        ]
    }

    fn top(r: &Results) -> &str {
        &r.sections[0].hits[0].title
    }

    #[test]
    fn top_hit_and_groups() {
        let r = search(&items(), &Usage::default(), "vis", None);
        assert_eq!(r.sections[0].title, "Top Hit");
        assert_eq!(r.sections[1].title, "Applications");
        assert_eq!(r.sections.last().unwrap().title, "Web");
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn aliases_find_programs() {
        let r = search(&items(), &Usage::default(), "taskmgr", None);
        assert_eq!(top(&r), "Task Manager");
        let r = search(&items(), &Usage::default(), "screen", None);
        assert_eq!(top(&r), "Display");
    }

    #[test]
    fn learns_what_was_picked() {
        let mut usage = Usage::default();
        assert_eq!(top(&search(&items(), &usage, "vis", None)), "Visual Studio 2022");
        usage.record("app:Visual Studio Code", "vis");
        assert_eq!(top(&search(&items(), &usage, "vis", None)), "Visual Studio Code");
        // And for shorter typing of the same.
        assert_eq!(top(&search(&items(), &usage, "v", None)), "Visual Studio Code");
    }

    #[test]
    fn sums_come_first() {
        let r = search(&items(), &Usage::default(), "12*7", None);
        assert_eq!(top(&r), "= 84");
        assert_eq!(r.sections[0].hits[0].action, Action::Copy("84".into()));
    }

    #[test]
    fn web_search_is_encoded() {
        let r = search(&items(), &Usage::default(), "a&b c", None);
        let web = &r.sections.last().unwrap().hits[0];
        assert_eq!(web.action, Action::Web("https://www.google.com/search?q=a%26b+c".into()));
    }
}
