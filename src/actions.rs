//! Ctrl+K: what can be done with the chosen result, with the shortcut that
//! does it straight away, as Spotlight's and Raycast's action menus list.

/// Something to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// What Enter does for the result.
    Open,
    RunAsAdmin(String),
    Reveal(String),
    OpenWith(String),
    /// Put the file itself on the clipboard, to paste in Explorer or a chat.
    CopyFile(String),
    /// Phone Drop, with this in it.
    Phone(String),
    CopyText(String),
    Properties(String),
    Terminal(String),
    /// Installed apps, in Settings.
    Uninstall,
    Calculator,
    /// Paste the kept copy into the app before, without its fonts.
    PastePlain,
    /// Put the kept copy on the clipboard; forget it; forget them all.
    CopyClip,
    RemoveClip,
    ClearClips,
    Link(String),
    /// Choose what to type to have this first, or no longer.
    QuickKey,
    NoQuickKey,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: &'static str,
    pub keys: &'static str,
    pub act: Act,
}

fn a(title: &'static str, keys: &'static str, act: Act) -> Action {
    Action { title, keys, act }
}

/// What the actions are about.
pub enum Subject<'a> {
    File { path: &'a str, folder: bool },
    /// `program`: the desktop app's program, if known; `store`: a Store app.
    App { target: &'a str, program: Option<&'a str>, store: bool },
    Setting,
    Sum { answer: &'a str, typed: &'a str },
    Web { url: &'a str },
    /// One of TIDE's own actions.
    Command,
    /// A kept copy: its web address or its file, if it's one.
    Clip { text: bool, link: Option<&'a str>, file: Option<&'a str> },
}

pub fn for_subject(s: &Subject) -> Vec<Action> {
    match *s {
        Subject::File { path, folder: false } => vec![
            a("Open", "Enter", Act::Open),
            a("Show in Explorer", "Ctrl+Enter", Act::Reveal(path.into())),
            a("Open With\u{2026}", "", Act::OpenWith(path.into())),
            a("Send to Phone", "Ctrl+Shift+P", Act::Phone(path.into())),
            a("Copy", "Ctrl+C", Act::CopyFile(path.into())),
            a("Copy Path", "Ctrl+Shift+C", Act::CopyText(path.into())),
            a("Properties", "Alt+Enter", Act::Properties(path.into())),
        ],
        Subject::File { path, folder: true } => vec![
            a("Open", "Enter", Act::Open),
            a("Show in Explorer", "Ctrl+Enter", Act::Reveal(path.into())),
            a("Open in Terminal", "", Act::Terminal(path.into())),
            a("Send to Phone", "Ctrl+Shift+P", Act::Phone(path.into())),
            a("Copy", "Ctrl+C", Act::CopyFile(path.into())),
            a("Copy Path", "Ctrl+Shift+C", Act::CopyText(path.into())),
            a("Properties", "Alt+Enter", Act::Properties(path.into())),
        ],
        Subject::App { target, program, store } => {
            let mut v = vec![a("Open", "Enter", Act::Open)];
            if !store {
                v.push(a("Run as Administrator", "Ctrl+Shift+Enter", Act::RunAsAdmin(target.into())));
            }
            if let Some(p) = program {
                v.push(a("Show in Explorer", "Ctrl+Enter", Act::Reveal(p.into())));
                v.push(a("Copy Path", "Ctrl+Shift+C", Act::CopyText(p.into())));
            }
            v.push(a("Uninstall\u{2026}", "", Act::Uninstall));
            v
        }
        Subject::Setting => vec![a("Open", "Enter", Act::Open)],
        Subject::Sum { answer, typed } => vec![
            a("Copy Answer", "Enter", Act::CopyText(answer.into())),
            a("Copy Sum", "", Act::CopyText(format!("{typed} = {answer}"))),
            a("Open Calculator", "", Act::Calculator),
        ],
        Subject::Command => vec![a("Do It", "Enter", Act::Open)],
        Subject::Clip { text, link, file } => {
            let mut v = vec![a("Paste", "Enter", Act::Open)];
            if text {
                v.push(a("Paste as Plain Text", "Shift+Enter", Act::PastePlain));
            }
            v.push(a("Copy", "Ctrl+C", Act::CopyClip));
            if let Some(url) = link {
                v.push(a("Open Link", "Ctrl+Enter", Act::Link(url.into())));
            }
            if let Some(path) = file {
                v.push(a("Show in Explorer", "Ctrl+Enter", Act::Reveal(path.into())));
            }
            v.push(a("Delete", "Delete", Act::RemoveClip));
            v.push(a("Clear Clipboard History", "", Act::ClearClips));
            v
        }
        Subject::Web { url } => vec![a("Search the Web", "Enter", Act::Open), a("Copy Link", "Ctrl+Shift+C", Act::CopyText(url.into()))],
    }
}

/// The action a shortcut does for this subject, without opening the menu.
pub fn for_keys(s: &Subject, keys: &str) -> Option<Act> {
    for_subject(s).into_iter().find(|x| x.keys == keys).map(|x| x.act)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_apps_get_their_own_actions() {
        let f = for_subject(&Subject::File { path: "C:\\a.pdf", folder: false });
        assert_eq!(f[0].act, Act::Open);
        assert!(f.iter().any(|x| x.act == Act::Reveal("C:\\a.pdf".into())));
        let store = for_subject(&Subject::App { target: "Pkg!App", program: None, store: true });
        assert!(!store.iter().any(|x| matches!(x.act, Act::RunAsAdmin(_) | Act::Reveal(_))));
        let desk = for_subject(&Subject::App { target: "{x}\\code.exe", program: Some("C:\\VS\\Code.exe"), store: false });
        assert_eq!(for_keys(&Subject::App { target: "{x}\\code.exe", program: Some("C:\\VS\\Code.exe"), store: false }, "Ctrl+Enter"), Some(Act::Reveal("C:\\VS\\Code.exe".into())));
        assert!(desk.iter().any(|x| matches!(x.act, Act::RunAsAdmin(_))));
    }

    #[test]
    fn shortcuts_only_where_they_mean_something() {
        assert_eq!(for_keys(&Subject::Setting, "Ctrl+Enter"), None);
        assert_eq!(for_keys(&Subject::File { path: "C:\\d", folder: true }, "Ctrl+Shift+C"), Some(Act::CopyText("C:\\d".into())));
    }
}
