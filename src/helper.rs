//! Icons and the list of apps, read by a second copy of TIDE.
//!
//! Windows keeps every icon it ever made big inside the program that asked
//! (32 MB after a look at all apps), and loads other companies' icon and
//! thumbnail plug-ins into it. So another process asks: `tide --icons`,
//! started when there's something to ask, spoken to over its own pipes, and
//! ended a few seconds after the last answer. Its memory goes with it, and a
//! plug-in that crashes takes only the helper along.
//!
//! What's asked:  id u32, kind u8, size u32, style 6 bytes, and two texts,
//!                each its length u32 and UTF-8: the icon's place, and the
//!                picture chosen for it, or nothing.
//! What's answered: id u32, length u32, bytes (pixels, or the list of apps).

use crate::index::{self, Icon, Pixels, Raw};
use crate::style::{self, Style};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// How long it stays with nothing to do.
const IDLE: Duration = Duration::from_secs(4);
/// Windows' CREATE_NO_WINDOW.
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone)]
pub enum What {
    /// Everything in Start.
    Apps,
    /// An icon at a size, in a style, or a chosen picture in its place.
    Icon(Icon, u32, Style, Option<String>),
    /// What's in a file, in `room` px (sight.rs).
    Look { path: String, page: u32, room: (u32, u32) },
}

/// Sent as a `Box<Seen>`: what was asked for, and what there is to see.
pub struct Seen {
    pub path: String,
    pub page: u32,
    pub sight: crate::sight::Sight,
}

/// Something asked for, and where its answer goes: a window and a message,
/// with a `Box<Vec<Item>>` or a `Box<Pixels>` in lparam.
#[derive(Clone)]
struct Asked {
    what: What,
    hwnd: isize,
    msg: u32,
    /// Asked before, of a helper that went away.
    again: bool,
}

enum Note {
    Ask(Asked),
    /// Search is open (or not): stay (or not), even with nothing to do.
    Hold(bool),
    /// The helper with this number has gone.
    Gone(u32),
}

static NOTES: OnceLock<Mutex<Sender<Note>>> = OnceLock::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn tell(note: Note) {
    let to = NOTES.get_or_init(|| {
        let (to, from) = channel();
        let back = to.clone();
        std::thread::spawn(move || keep(from, back));
        Mutex::new(to)
    });
    let _ = lock(to).send(note);
}

pub fn ask(what: What, hwnd: HWND, msg: u32) {
    tell(Note::Ask(Asked { what, hwnd: hwnd.0, msg, again: false }));
}

/// Who has the helper stay: one letting go doesn't send it away from the
/// other.
#[derive(Clone, Copy)]
pub enum Holder {
    Search = 1,
    Look = 2,
}

pub fn hold(who: Holder, on: bool) {
    static HOLDERS: AtomicU8 = AtomicU8::new(0);
    tell(Note::Hold(held_by(&HOLDERS, who, on)));
}

/// `who` holds or lets go: is it held by anyone now?
fn held_by(all: &AtomicU8, who: Holder, on: bool) -> bool {
    let who = who as u8;
    let was = if on { all.fetch_or(who, SeqCst) } else { all.fetch_and(!who, SeqCst) };
    if on { true } else { was & !who != 0 }
}

type Waiting = Arc<Mutex<HashMap<u32, Asked>>>;

struct Helper {
    child: Child,
    to: Option<ChildStdin>,
    number: u32,
    waiting: Waiting,
}

impl Helper {
    fn start(number: u32, back: Sender<Note>) -> std::io::Result<Helper> {
        let mut child = Command::new(std::env::current_exe()?).arg("--icons").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(NO_WINDOW).spawn()?;
        let to = child.stdin.take();
        let waiting: Waiting = Default::default();
        if let Some(mut from) = child.stdout.take() {
            let waiting = waiting.clone();
            std::thread::spawn(move || {
                while let Ok((id, bytes)) = answer(&mut from) {
                    if let Some(a) = lock(&waiting).remove(&id) {
                        give(a, bytes);
                    }
                }
                let _ = back.send(Note::Gone(number));
            });
        }
        Ok(Helper { child, to, number, waiting })
    }

    fn ask(&mut self, id: u32, a: Asked) -> std::io::Result<()> {
        let bytes = question(id, &a.what);
        lock(&self.waiting).insert(id, a);
        match self.to.as_mut() {
            Some(to) => to.write_all(&bytes).and_then(|_| to.flush()),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// With nothing more to come it ends by itself.
    fn end(mut self) {
        self.to = None;
        std::thread::spawn(move || {
            let _ = self.child.wait();
        });
    }
}

/// The thread that starts the helper, asks it, and lets it go.
fn keep(notes: Receiver<Note>, back: Sender<Note>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let (mut helper, mut held, mut ids, mut numbers): (Option<Helper>, bool, u32, u32) = (None, false, 0, 0);
    loop {
        let quiet = helper.is_some() && !held;
        let note = if quiet { notes.recv_timeout(IDLE) } else { notes.recv().map_err(|_| RecvTimeoutError::Disconnected) };
        let mut asked: Vec<Asked> = Vec::new();
        match note {
            Ok(Note::Ask(a)) => asked.push(a),
            Ok(Note::Hold(on)) => held = on,
            Ok(Note::Gone(n)) => {
                if helper.as_ref().is_some_and(|h| h.number == n) {
                    if let Some(h) = helper.take() {
                        let left: Vec<Asked> = lock(&h.waiting).drain().map(|(_, a)| a).collect();
                        h.end();
                        crate::info!("helper went away with {} to answer", left.len());
                        for a in left {
                            // Once more, of a new one; then without.
                            if a.again {
                                give(a, Vec::new());
                            } else {
                                asked.push(Asked { again: true, ..a });
                            }
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if helper.as_ref().is_some_and(|h| lock(&h.waiting).is_empty()) {
                    if let Some(h) = helper.take() {
                        h.end();
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if helper.is_none() && (held || !asked.is_empty()) {
            numbers += 1;
            match Helper::start(numbers, back.clone()) {
                Ok(h) => helper = Some(h),
                Err(e) => crate::elog!("helper: {e}"),
            }
        }
        for a in asked {
            // What was copied is in this copy's memory only.
            let own = matches!(a.what, What::Icon(Icon::Clip(_) | Icon::Own | Icon::Sign(_), ..));
            match helper.as_mut() {
                Some(h) if !own => {
                    ids = ids.wrapping_add(1);
                    // If it's gone, its reader says so and this is asked again.
                    let _ = h.ask(ids, a);
                }
                _ => {
                    let bytes = work(&a.what);
                    give(a, bytes);
                }
            }
        }
    }
}

/// Hand an answer to the window that asked.
fn give(a: Asked, bytes: Vec<u8>) {
    unsafe fn post<T>(hwnd: isize, msg: u32, what: T) {
        let p = Box::into_raw(Box::new(what));
        if !PostMessageW(HWND(hwnd), msg, WPARAM(0), LPARAM(p as isize)).as_bool() {
            drop(Box::from_raw(p));
        }
    }
    unsafe {
        match a.what {
            What::Apps => post(a.hwnd, a.msg, index::items(unpack(&bytes))),
            What::Icon(icon, size, look, own) => {
                // It's to look another way by now: that's been asked for.
                if look != style::of(&icon) || own != style::own_picture(&icon) {
                    return;
                }
                let whole = bytes.len() == (size * size * 4) as usize;
                post(a.hwnd, a.msg, Pixels { icon, size, bgra: if whole { bytes } else { Vec::new() } });
            }
            What::Look { path, page, .. } => post(a.hwnd, a.msg, Seen { path, page, sight: crate::sight::Sight::from(bytes) }),
        }
    }
}

fn work(what: &What) -> Vec<u8> {
    match what {
        What::Apps => pack(&index::apps()),
        What::Icon(icon, size, look, own) => index::load_styled(icon, *size, *look, own.as_deref()).unwrap_or_default(),
        What::Look { path, page, room } => crate::sight::see(path, *page, *room).bytes(),
    }
}

/// `tide --icons`: answer until there's no more to come.
pub fn serve() -> ! {
    let (to, from) = channel::<(u32, What)>();
    let from = Arc::new(Mutex::new(from));
    // Some icons take a while (a Store app's, most of all): the others
    // needn't wait for them.
    for _ in 0..3 {
        let from = from.clone();
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let next = || lock(&from).recv();
            while let Ok((id, what)) = next() {
                let bytes = work(&what);
                let mut head = Vec::with_capacity(8 + bytes.len());
                head.extend(id.to_le_bytes());
                head.extend((bytes.len() as u32).to_le_bytes());
                head.extend(bytes);
                let mut out = std::io::stdout().lock();
                if out.write_all(&head).and_then(|_| out.flush()).is_err() {
                    std::process::exit(0);
                }
            }
        });
    }
    let mut stdin = std::io::stdin().lock();
    while let Ok(q) = asked(&mut stdin) {
        let _ = to.send(q);
    }
    std::process::exit(0)
}

fn question(id: u32, what: &What) -> Vec<u8> {
    let sizes: String;
    let (kind, size, look, text, own) = match what {
        What::Apps => (0u8, 0, Style::default(), "", None),
        What::Look { path, page, room } => {
            sizes = format!("{} {}", room.0, room.1);
            (5, *page, Style::default(), path.as_str(), Some(sizes.as_str()))
        }
        What::Icon(icon, size, look, own) => {
            let (kind, text) = match icon {
                Icon::App(t) => (1, t.as_str()),
                Icon::File(t) => (2, t.as_str()),
                Icon::Item(t) => (3, t.as_str()),
                _ => (4, ""),
            };
            (kind, *size, *look, text, own.as_deref())
        }
    };
    let mut out = Vec::with_capacity(22 + text.len());
    out.extend(id.to_le_bytes());
    out.push(kind);
    out.extend(size.to_le_bytes());
    out.extend(look.bytes());
    for t in [text, own.unwrap_or("")] {
        out.extend((t.len() as u32).to_le_bytes());
        out.extend(t.as_bytes());
    }
    out
}

fn number(from: &mut impl Read) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    from.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn asked(from: &mut impl Read) -> std::io::Result<(u32, What)> {
    let id = number(from)?;
    let mut kind = [0u8; 1];
    from.read_exact(&mut kind)?;
    let size = number(from)?;
    let mut look = [0u8; 6];
    from.read_exact(&mut look)?;
    let mut words = || -> std::io::Result<String> {
        let mut text = vec![0u8; number(from)? as usize];
        from.read_exact(&mut text)?;
        Ok(String::from_utf8_lossy(&text).into_owned())
    };
    let (text, own) = (words()?, Some(words()?).filter(|t| !t.is_empty()));
    let icon = match kind[0] {
        0 => return Ok((id, What::Apps)),
        1 => Icon::App(text),
        2 => Icon::File(text),
        3 => Icon::Item(text),
        5 => {
            let sizes = own.unwrap_or_default();
            let mut n = sizes.split(' ').filter_map(|n| n.parse().ok());
            let room = (n.next().unwrap_or(1), n.next().unwrap_or(1));
            return Ok((id, What::Look { path: text, page: size, room }));
        }
        _ => Icon::Own,
    };
    let what = What::Icon(icon, size, Style::from(look), own);
    Ok((id, what))
}

fn answer(from: &mut impl Read) -> std::io::Result<(u32, Vec<u8>)> {
    let id = number(from)?;
    let mut bytes = vec![0u8; number(from)? as usize];
    from.read_exact(&mut bytes)?;
    Ok((id, bytes))
}

/// The list of apps as bytes: three texts each, a zero after every one.
fn pack(apps: &[Raw]) -> Vec<u8> {
    let mut out = Vec::new();
    for a in apps {
        for t in [&a.name, &a.target, &a.program] {
            out.extend(t.bytes().filter(|b| *b != 0));
            out.push(0);
        }
    }
    out
}

fn unpack(bytes: &[u8]) -> Vec<Raw> {
    let text = String::from_utf8_lossy(bytes);
    let mut all = text.split('\0').map(String::from);
    let mut out = Vec::new();
    while let (Some(name), Some(target), Some(program)) = (all.next(), all.next(), all.next()) {
        out.push(Raw { name, target, program });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_letting_go_leaves_it_to_the_other() {
        let all = AtomicU8::new(0);
        assert!(held_by(&all, Holder::Look, true));
        assert!(held_by(&all, Holder::Search, true));
        assert!(held_by(&all, Holder::Look, false));
        assert!(!held_by(&all, Holder::Search, false));
        assert!(!held_by(&all, Holder::Look, false));
    }

    #[test]
    fn a_question_arrives_whole() {
        let icon = Icon::File("C:\\Bücher\\一.pdf".into());
        let look = Style { tile: true, look: 2, light: false, tint: [9, 8, 7] };
        let mut bytes = question(7, &What::Icon(icon.clone(), 70, look, Some("C:\\ü.png".into())));
        bytes.extend(question(8, &What::Apps));
        bytes.extend(question(9, &What::Look { path: "C:\\ü.pdf".into(), page: 3, room: (1382, 900) }));
        let mut from = &bytes[..];
        let (id, what) = asked(&mut from).unwrap();
        assert!(id == 7 && matches!(what, What::Icon(i, 70, l, o) if i == icon && l == look && o.as_deref() == Some("C:\\ü.png")));
        assert!(matches!(asked(&mut from).unwrap(), (8, What::Apps)));
        assert!(matches!(asked(&mut from).unwrap(), (9, What::Look { path, page: 3, room: (1382, 900) }) if path == "C:\\ü.pdf"));
        assert!(asked(&mut from).is_err());
    }

    #[test]
    fn a_list_comes_back_the_same() {
        let raw = |a: &str, b: &str, c: &str| Raw { name: a.into(), target: b.into(), program: c.into() };
        let all = vec![raw("Café", "x!App", ""), raw("Code", "Microsoft.VisualStudioCode", "C:\\code.exe")];
        assert_eq!(unpack(&pack(&all)), all);
        assert!(unpack(&[]).is_empty());
    }
}
