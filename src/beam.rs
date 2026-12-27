//! Phone Drop's engine: files between this PC and phones on the same
//! network, straight from one to the other.
//!
//! A small web server that's only there while Phone Drop is open. A phone's
//! own browser is all it needs: the page is `beam.html`. Everything lies
//! under a key that only the code on the screen tells, made anew each time.
//!
//! Fast: a file goes as one long stream in each direction, never in pieces
//! that wait for an answer, and small files go a few at a time. Sure: what
//! has arrived is kept, so after a break it goes on where it stopped.

use crate::zip::{self, What, Zip};
use crate::{elog, info};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// "TIDE" on a phone's keys. The next ones if it's taken.
pub const PORT: u16 = 8433;
pub const PORTS: u16 = 8;
const PAGE: &str = include_str!("beam.html");
/// The most of a request before its body.
const HEAD: usize = 16 * 1024;
const BLOCK: usize = 512 * 1024;
/// A connection with nothing asked goes after this long, one in the middle
/// of a file after that long.
const REST: Duration = Duration::from_secs(60);
const STALL: Duration = Duration::from_secs(20);
/// The page hears from the PC at least this often.
const BEAT: Duration = Duration::from_secs(2);
const MOST_CONNECTIONS: usize = 48;
/// All that's offered, as one.
pub const ALL: &str = "Phone Drop.zip";
/// A folder with more in it isn't sent.
const MOST_FILES: usize = 20_000;
/// Windows' FILE_FLAG_SEQUENTIAL_SCAN.
const IN_ORDER: u32 = 0x0800_0000;

pub struct Setup {
    /// Where to listen: every address, or this PC's own only (the stage).
    pub at: Ipv4Addr,
    pub port: u16,
    /// Where what comes in goes.
    pub inbox: PathBuf,
    /// This PC's name, for the page.
    pub pc: String,
    /// Something changed: look again.
    pub told: Box<dyn Fn() + Send + Sync>,
}

/// Something offered to the phones.
struct Offer {
    id: u32,
    name: String,
    size: u64,
    body: Body,
    /// A small JPEG or PNG of it, once there is one.
    small: Option<Arc<Vec<u8>>>,
}

#[derive(Clone)]
enum Body {
    File(PathBuf),
    /// A folder, or all files, as one.
    Zip(Arc<Zip>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Now {
    Going,
    Done,
    /// Stopped by someone, or for good.
    Off,
}

/// One file on its way.
struct Move {
    id: u32,
    name: String,
    size: u64,
    /// From a phone to here.
    here: bool,
    /// The offer sent, by its number.
    offer: u32,
    phone: String,
    /// The lot it belongs to.
    lot: u32,
    now: Now,
    /// Bytes that are across, and when the last came.
    done: AtomicU64,
    last: AtomicU64,
    /// Which parts of it went to the phone.
    parts: Spans,
    /// Where it lies, once it's all here.
    path: Option<PathBuf>,
    coming: Option<Arc<Mutex<Coming>>>,
}

/// A file being written.
struct Coming {
    key: String,
    file: Option<File>,
    part: PathBuf,
    have: u64,
    /// The connection that may write: a newer one takes over.
    turn: u64,
    when: Option<SystemTime>,
}

/// What a phone sent, or was sent, in one go.
struct Lot {
    id: u32,
    here: bool,
    phone: String,
    /// The page's own name for it.
    run: String,
    /// How many there'll be, and how much, as far as it's known.
    count: usize,
    bytes: u64,
    /// Stopped: no more of it is taken.
    off: bool,
    /// There was no room for some of it.
    full: bool,
}

struct Phone {
    id: String,
    kind: &'static str,
    /// Its open pages.
    pages: usize,
}

#[derive(Default)]
struct State {
    /// Counts the changes the page should hear of.
    round: u64,
    next: u32,
    offers: Vec<Offer>,
    /// All of them as one, made when first asked for.
    all: Option<Arc<Zip>>,
    moves: Vec<Move>,
    lots: Vec<Lot>,
    phones: Vec<Phone>,
    ended: bool,
}

struct Shared {
    key: String,
    pc: String,
    inbox: PathBuf,
    born: Instant,
    told: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
    changed: Condvar,
    closing: AtomicBool,
    connections: AtomicUsize,
    wrong: AtomicUsize,
    open: Mutex<Vec<(u64, TcpStream)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the panel shows.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub phones: Vec<&'static str>,
    pub offers: Vec<Offered>,
    /// The newest last.
    pub lots: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    pub id: u32,
    pub name: String,
    pub size: u64,
}

/// A lot, as the panel shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: u32,
    /// From a phone to here.
    pub here: bool,
    pub phone: &'static str,
    /// Files there are in it, and that are across.
    pub count: usize,
    pub across: usize,
    pub size: u64,
    pub done: u64,
    pub now: Now,
    /// Nothing has moved for a while: the phone sleeps or is out of reach.
    pub waiting: bool,
    pub full: bool,
    /// The one file's name, or the last one's.
    pub name: String,
    /// Those that are here, the newest last.
    pub paths: Vec<PathBuf>,
}

pub struct Beam {
    s: Arc<Shared>,
    pub port: u16,
}

impl Beam {
    pub fn start(setup: Setup) -> io::Result<Beam> {
        let mut last = io::Error::from(ErrorKind::AddrInUse);
        let first = setup.port;
        let listener = (0..if first == 0 { 1 } else { PORTS }).find_map(|i| TcpListener::bind((setup.at, first + i)).map_err(|e| last = e).ok());
        let Some(listener) = listener else { return Err(last) };
        let port = listener.local_addr()?.port();
        let s = Arc::new(Shared {
            key: new_key()?,
            pc: setup.pc,
            inbox: setup.inbox,
            born: Instant::now(),
            told: setup.told,
            state: Mutex::default(),
            changed: Condvar::new(),
            closing: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
            wrong: AtomicUsize::new(0),
            open: Mutex::default(),
        });
        let mine = s.clone();
        thread("beam", move || listen(mine, listener))?;
        Ok(Beam { s, port })
    }

    /// The part of the address that lets a phone in.
    pub fn key(&self) -> &str {
        &self.s.key
    }

    /// Offer files and folders to the phones. Returns the numbers they got.
    pub fn offer(&self, paths: &[PathBuf]) -> Vec<(u32, PathBuf)> {
        let mut out = Vec::new();
        for p in paths {
            let Ok(meta) = std::fs::metadata(p) else { continue };
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            if meta.is_dir() {
                // Its checksums take a moment, so on the side.
                let (s, p) = (self.s.clone(), p.clone());
                let _ = thread("beam folder", move || {
                    let made = zip::inside(&p, MOST_FILES).ok_or_else(|| io::Error::from(ErrorKind::InvalidData)).and_then(|e| zip::plan(&e, &|| s.closing.load(SeqCst)));
                    match made {
                        Ok(z) => {
                            s.add(format!("{name}.zip"), z.size, Body::Zip(Arc::new(z)));
                        }
                        Err(e) => elog!("phone drop: a folder can't be sent ({:?})", e.kind()),
                    }
                });
            } else {
                out.push((self.s.add(name, meta.len(), Body::File(p.clone())), p.clone()));
            }
        }
        out
    }

    /// Offer it no longer.
    pub fn withdraw(&self, id: u32) {
        self.s.change(|st| {
            st.offers.retain(|o| o.id != id);
            st.all = None;
            st.moves.iter_mut().filter(|m| !m.here && m.offer == id && m.now == Now::Going).for_each(|m| m.now = Now::Off);
        });
    }

    /// A small picture of an offered file, as JPEG or PNG.
    pub fn picture(&self, id: u32, small: Vec<u8>) {
        self.s.change(|st| {
            if let Some(o) = st.offers.iter_mut().find(|o| o.id == id) {
                o.small = Some(Arc::new(small));
            }
        });
    }

    /// Stop a lot on its way, or forget one that's done.
    pub fn stop(&self, id: u32) {
        let left = self.s.change(|st| {
            let going = st.moves.iter().any(|m| m.lot == id && m.now == Now::Going) || st.group(id, 0).is_some_and(|g| g.now == Now::Going);
            if going {
                return st.halt(id);
            }
            st.lots.retain(|l| l.id != id);
            st.moves.retain(|m| m.lot != id);
            Vec::new()
        });
        for c in left {
            discard(&c);
        }
    }

    pub fn look(&self) -> Scene {
        let st = lock(&self.s.state);
        let now = self.s.now();
        Scene {
            phones: st.phones.iter().filter(|p| p.pages > 0).map(|p| p.kind).collect(),
            offers: st.offers.iter().map(|o| Offered { id: o.id, name: o.name.clone(), size: o.size }).collect(),
            lots: st.lots.iter().filter_map(|l| st.group(l.id, now)).collect(),
        }
    }

    /// The last of it: the pages say so, and what isn't all here goes.
    pub fn end(&self) {
        if self.s.closing.swap(true, SeqCst) {
            return;
        }
        let left: Vec<_> = self.s.change(|st| {
            st.ended = true;
            st.moves.iter_mut().filter(|m| m.now == Now::Going).filter_map(|m| {
                m.now = Now::Off;
                m.coming.take()
            }).collect()
        });
        for c in left {
            discard(&c);
        }
        let s = self.s.clone();
        let port = self.port;
        let _ = thread("beam end", move || {
            // Time for the pages to hear it.
            std::thread::sleep(Duration::from_millis(300));
            for (_, c) in lock(&s.open).drain(..) {
                let _ = c.shutdown(Shutdown::Both);
            }
            // Wakes the listener, which then sees it's over.
            let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(300));
        });
    }
}

impl Drop for Beam {
    fn drop(&mut self) {
        self.end();
    }
}

fn thread(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name(name.into()).stack_size(256 * 1024).spawn(f).map(|_| ())
}

/// 80 random bits in letters nobody mixes up.
fn new_key() -> io::Result<String> {
    const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 16];
    unsafe {
        use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
        BCryptGenRandom(BCRYPT_ALG_HANDLE::default(), &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG).map_err(|_| io::Error::from(ErrorKind::Other))?;
    }
    Ok(b.iter().map(|x| LETTERS[(x & 31) as usize] as char).collect())
}

/// Nothing of it stays.
fn discard(c: &Mutex<Coming>) {
    let mut c = lock(c);
    c.turn += 1;
    if c.file.take().is_some() {
        let _ = std::fs::remove_file(&c.part);
    }
}

impl State {
    fn group(&self, id: u32, now: u64) -> Option<Group> {
        let l = self.lots.iter().find(|l| l.id == id)?;
        let mine: Vec<&Move> = self.moves.iter().filter(|m| m.lot == id).collect();
        let kept: Vec<&&Move> = mine.iter().filter(|m| m.now != Now::Off).collect();
        let last = mine.iter().map(|m| m.last.load(SeqCst)).max()?;
        let across = mine.iter().filter(|m| m.now == Now::Done).count();
        // The page tells how many it has; some may not have begun.
        let begun = kept.iter().map(|m| m.size).sum::<u64>();
        let (count, size) = if l.off || l.full { (kept.len(), begun) } else { (l.count.max(kept.len()), l.bytes.max(begun)) };
        let going = mine.iter().any(|m| m.now == Now::Going) || across < count;
        Some(Group {
            id,
            here: l.here,
            phone: self.phones.iter().find(|p| p.id == l.phone).map_or("Phone", |p| p.kind),
            count,
            across,
            size,
            done: kept.iter().map(|m| m.done.load(SeqCst)).sum::<u64>().min(size),
            now: if going { Now::Going } else if across > 0 { Now::Done } else { Now::Off },
            waiting: going && now.saturating_sub(last) > 2500,
            full: l.full,
            name: kept.last().or(mine.last().as_ref()).map(|m| m.name.clone()).unwrap_or_default(),
            paths: mine.iter().filter_map(|m| m.path.clone()).collect(),
        })
    }

    /// Take no more of lot `id`. Returns what was being written.
    fn halt(&mut self, id: u32) -> Vec<Arc<Mutex<Coming>>> {
        if let Some(l) = self.lots.iter_mut().find(|l| l.id == id) {
            l.off = true;
        }
        self.moves
            .iter_mut()
            .filter(|m| m.lot == id && m.now == Now::Going)
            .filter_map(|m| {
                m.now = Now::Off;
                m.coming.take()
            })
            .collect()
    }
}

impl Shared {
    /// ms since it began.
    fn now(&self) -> u64 {
        self.born.elapsed().as_millis() as u64
    }

    /// Change something the page and the panel should hear of.
    fn change<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = {
            let mut st = lock(&self.state);
            st.round += 1;
            f(&mut st)
        };
        self.changed.notify_all();
        (self.told)();
        r
    }

    fn add(&self, name: String, size: u64, body: Body) -> u32 {
        self.change(|st| {
            st.next += 1;
            st.all = None;
            st.offers.push(Offer { id: st.next, name, size, body, small: None });
            st.next
        })
    }

    /// Bytes of move `id` are across.
    fn moved(&self, st: &State, id: u32, done: u64) {
        if let Some(m) = st.moves.iter().find(|m| m.id == id) {
            m.done.store(done, SeqCst);
            m.last.store(self.now(), SeqCst);
        }
    }
}

fn listen(s: Arc<Shared>, listener: TcpListener) {
    let mut n = 0u64;
    for c in listener.incoming() {
        if s.closing.load(SeqCst) {
            break;
        }
        let Ok(c) = c else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let near = c.peer_addr().is_ok_and(|a| is_near(a.ip()));
        if !near || s.connections.load(SeqCst) >= MOST_CONNECTIONS {
            continue;
        }
        n += 1;
        let Ok(mine) = c.try_clone() else { continue };
        lock(&s.open).push((n, mine));
        s.connections.fetch_add(1, SeqCst);
        let (of, id) = (s.clone(), n);
        let gone = move |s: &Shared| {
            lock(&s.open).retain(|(k, _)| *k != id);
            s.connections.fetch_sub(1, SeqCst);
        };
        if thread("beam phone", move || {
            let _ = serve(&of, c);
            gone(&of);
        })
        .is_err()
        {
            lock(&s.open).retain(|(k, _)| *k != n);
            s.connections.fetch_sub(1, SeqCst);
        }
    }
    info!("phone drop: closed");
}

/// Only what's on a local network.
fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local() || (a.octets()[0] == 100 && a.octets()[1] & 0xC0 == 64),
        IpAddr::V6(a) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|a| is_near(IpAddr::V4(a))),
    }
}

/// What a phone asks for.
#[derive(Debug, Default, PartialEq)]
struct Request {
    verb: String,
    /// Between its slashes.
    path: Vec<String>,
    query: Vec<(String, String)>,
    length: u64,
    range: Option<String>,
    agent: String,
    close: bool,
}

impl Request {
    fn say(&self, name: &str) -> &str {
        self.query.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v)
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.say(name).parse().ok()
    }
}

/// `%C3%A9` -> `é`; what isn't text becomes a mark.
fn plain(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16)).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h << 4 | l);
                i += 2;
            }
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse(head: &str) -> Option<Request> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (verb, target, version) = (first.next()?, first.next()?, first.next()?);
    if !version.starts_with("HTTP/1.") || !target.starts_with('/') || first.next().is_some() {
        return None;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut r = Request {
        verb: verb.into(),
        path: path.split('/').filter(|p| !p.is_empty()).map(plain).collect(),
        query: query.split('&').filter(|q| !q.is_empty()).map(|q| q.split_once('=').unwrap_or((q, ""))).map(|(k, v)| (plain(k), plain(v))).collect(),
        close: version == "HTTP/1.0",
        ..Default::default()
    };
    for l in lines {
        let Some((name, value)) = l.split_once(':') else { continue };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => r.length = value.parse().ok()?,
            // Never sent by a phone's browser here, and not understood.
            "transfer-encoding" => return None,
            "range" => r.range = Some(value.into()),
            "user-agent" => r.agent = value.into(),
            "connection" => r.close |= value.eq_ignore_ascii_case("close"),
            _ => {}
        }
    }
    Some(r)
}

/// `bytes=5-` of `size`: from, and how many. `Err`: there's no such part.
fn part(range: Option<&str>, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(r) = range.and_then(|r| r.strip_prefix("bytes=")).filter(|r| !r.contains(',')) else { return Ok(None) };
    let Some((a, b)) = r.split_once('-') else { return Ok(None) };
    let (from, to) = match (a.trim().parse::<u64>(), b.trim().parse::<u64>()) {
        (Ok(a), Ok(b)) if a <= b => (a, b.saturating_add(1).min(size)),
        (Ok(a), Err(_)) if b.trim().is_empty() => (a, size),
        (Err(_), Ok(n)) if a.trim().is_empty() => (size.saturating_sub(n), size),
        _ => return Ok(None),
    };
    if from >= to {
        return Err(());
    }
    Ok(Some((from, to - from)))
}

/// The connection, with what was read of it too early.
struct Line {
    c: TcpStream,
    ahead: Vec<u8>,
}

impl Read for Line {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.ahead.is_empty() {
            return self.c.read(to);
        }
        let n = self.ahead.len().min(to.len());
        to[..n].copy_from_slice(&self.ahead[..n]);
        self.ahead.drain(..n);
        Ok(n)
    }
}

impl Line {
    /// The next request's lines, or None when the phone is done.
    fn head(&mut self) -> io::Result<Option<String>> {
        let mut b = std::mem::take(&mut self.ahead);
        let mut some = [0u8; 4096];
        loop {
            if let Some(end) = b.windows(4).position(|w| w == b"\r\n\r\n") {
                self.ahead = b.split_off(end + 4);
                b.truncate(end);
                return Ok(Some(String::from_utf8_lossy(&b).into_owned()));
            }
            if b.len() > HEAD {
                return Err(ErrorKind::InvalidData.into());
            }
            match self.c.read(&mut some)? {
                0 => return Ok(None),
                n => b.extend_from_slice(&some[..n]),
            }
        }
    }

    fn reply(&mut self, status: &str, kind: &str, more: &str, body: &[u8], r: &Request) -> io::Result<()> {
        let head = head(status, kind, body.len() as u64, more, r.close);
        let mut all = head.into_bytes();
        if r.verb != "HEAD" {
            all.extend_from_slice(body);
        }
        self.c.write_all(&all)
    }
}

fn head(status: &str, kind: &str, length: u64, more: &str, close: bool) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: {}\r\n{more}\r\n",
        if close { "close" } else { "keep-alive" }
    )
}

const TEXT: &str = "text/plain; charset=utf-8";
const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";
/// The page's own words and pictures only, from here only.
const RULES: &str = "Content-Security-Policy: default-src 'none'; img-src 'self' data: blob:; media-src 'self' data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'\r\n";
const OVER: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Phone Drop</title><style>body{font:17px -apple-system,system-ui,sans-serif;margin:0;height:90vh;display:grid;place-content:center;text-align:center;color-scheme:light dark;padding:0 32px}p{opacity:.6;margin:6px 0}</style><b>This code has ended</b><p>Open Phone Drop on the PC and scan the new one.</p>";

fn serve(s: &Arc<Shared>, c: TcpStream) -> io::Result<()> {
    c.set_nodelay(true)?;
    c.set_write_timeout(Some(STALL))?;
    let mut line = Line { c, ahead: Vec::new() };
    loop {
        line.c.set_read_timeout(Some(REST))?;
        let Some(head) = line.head()? else { return Ok(()) };
        let Some(r) = parse(&head) else {
            return line.reply("400 Bad Request", TEXT, "", b"", &Request { close: true, ..Default::default() });
        };
        if s.closing.load(SeqCst) || !r.path.first().is_some_and(|k| same(k, &s.key)) {
            // Guessing gets slower and slower.
            let n = s.wrong.fetch_add(1, SeqCst);
            std::thread::sleep(Duration::from_millis((n as u64 * 5).min(1000)));
            return line.reply("404 Not Found", HTML, RULES, OVER.as_bytes(), &Request { close: true, ..Default::default() });
        }
        line.c.set_read_timeout(Some(STALL))?;
        answer(s, &mut line, &r)?;
        if r.close {
            return Ok(());
        }
    }
}

/// Takes as long whether the first or the last letter is wrong.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |n, (x, y)| n | (x ^ y)) == 0
}

fn answer(s: &Arc<Shared>, line: &mut Line, r: &Request) -> io::Result<()> {
    let path: Vec<&str> = r.path[1..].iter().map(String::as_str).collect();
    let get = r.verb == "GET" || r.verb == "HEAD";
    let id = path.get(1).and_then(|n| n.parse::<u32>().ok());
    match (get, path.first().copied(), id) {
        (true, None, _) => {
            // While it's worked on, as it is on the disk.
            #[cfg(test)]
            if let Some(p) = std::env::var_os("TIDE_BEAM_PAGE") {
                return line.reply("200 OK", HTML, RULES, &std::fs::read(p)?, r);
            }
            line.reply("200 OK", HTML, RULES, PAGE.as_bytes(), r)
        }
        (true, Some("live"), _) => live(s, line, r),
        (true, Some("f"), Some(id)) => send(s, line, r, id),
        (true, Some("all"), _) => send(s, line, r, 0),
        (true, Some("s"), Some(id)) => {
            let small = lock(&s.state).offers.iter().find(|o| o.id == id).and_then(|o| o.small.clone());
            match small {
                Some(b) => line.reply("200 OK", if b.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" }, "", &b, r),
                None => line.reply("404 Not Found", TEXT, "", b"", r),
            }
        }
        (false, Some("up"), None) if r.verb == "POST" => begin(s, line, r),
        (false, Some("up"), Some(id)) => take(s, line, r, id),
        (false, Some("stop"), None) if r.verb == "POST" => {
            skip(line, r.length)?;
            let left = s.change(|st| {
                let id = st.lots.iter().find(|l| l.here && l.phone == r.say("p") && l.run == r.say("b")).map(|l| l.id);
                id.map(|id| st.halt(id)).unwrap_or_default()
            });
            for c in left {
                discard(&c);
            }
            line.reply("200 OK", JSON, "", b"{}", r)
        }
        // With a body nobody reads, this connection can't go on.
        _ => {
            line.reply("404 Not Found", TEXT, "Connection: close\r\n", b"", r)?;
            Err(ErrorKind::NotFound.into())
        }
    }
}

/// What phone the page runs on.
fn kind(agent: &str, touch: bool) -> &'static str {
    let has = |w: &str| agent.contains(w);
    if has("iPhone") {
        "iPhone"
    } else if has("iPad") || (has("Macintosh") && touch) {
        "iPad"
    } else if has("Android") {
        if has("Mobile") { "Android phone" } else { "Android tablet" }
    } else if has("Macintosh") {
        "Mac"
    } else if has("Windows") {
        "PC"
    } else {
        "Phone"
    }
}

/// `text` as JSON has it.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 32 || matches!(c, '\u{2028}' | '\u{2029}' | '<') => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

fn told(s: &Shared, st: &State) -> String {
    let files: Vec<String> = st.offers.iter().map(|o| format!("{{\"i\":{},\"n\":{},\"s\":{},\"t\":{}}}", o.id, quoted(&o.name), o.size, o.small.is_some())).collect();
    format!("data: {{\"pc\":{},\"ended\":{},\"files\":[{}]}}\n\n", quoted(&s.pc), st.ended, files.join(","))
}

/// The page's open line: it hears at once what's new on the PC.
fn live(s: &Arc<Shared>, line: &mut Line, r: &Request) -> io::Result<()> {
    let id: String = r.say("p").chars().filter(char::is_ascii_alphanumeric).take(32).collect();
    let kind = kind(&r.agent, r.say("t") == "1");
    line.c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nretry: 700\n\n")?;
    s.change(|st| match st.phones.iter_mut().find(|p| p.id == id) {
        Some(p) => p.pages += 1,
        None => {
            info!("phone drop: {kind} is here");
            st.phones.push(Phone { id: id.clone(), kind, pages: 1 });
        }
    });
    let mut seen = u64::MAX;
    let mut wrote = Ok(());
    while wrote.is_ok() {
        let (say, over) = {
            let mut st = lock(&s.state);
            if st.round == seen && !st.ended {
                st = s.changed.wait_timeout(st, BEAT).unwrap_or_else(|e| e.into_inner()).0;
            }
            let new = st.round != seen;
            seen = st.round;
            (if new { told(s, &st) } else { "event: beat\ndata:\n\n".into() }, st.ended)
        };
        wrote = line.c.write_all(say.as_bytes());
        if over {
            break;
        }
    }
    s.change(|st| {
        if let Some(p) = st.phones.iter_mut().find(|p| p.id == id) {
            p.pages -= 1;
        }
    });
    Err(ErrorKind::ConnectionAborted.into())
}

/// What the browser should take it for.
fn sort(name: &str) -> &'static str {
    let e = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match e.as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// How to call it when it's saved, for old and new browsers.
fn called(name: &str) -> String {
    let old: String = name.chars().map(|c| if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '%') || c == ' ' { c } else { '_' }).collect();
    let new: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("attachment; filename=\"{old}\"; filename*=UTF-8''{new}")
}

/// Send offer `id`, or all of them as one (0).
fn send(s: &Arc<Shared>, line: &mut Line, r: &Request, id: u32) -> io::Result<()> {
    let missing = |line: &mut Line| line.reply("404 Not Found", HTML, RULES, "This file isn\u{2019}t offered any more.".as_bytes(), r);
    let (name, body, size) = if id == 0 {
        // Nothing is offered: an empty one helps nobody.
        let some = !lock(&s.state).offers.is_empty();
        let Some(z) = some.then(|| all(s)).flatten() else { return missing(line) };
        (ALL.to_string(), Body::Zip(z.clone()), z.size)
    } else {
        let st = lock(&s.state);
        let Some(o) = st.offers.iter().find(|o| o.id == id) else {
            drop(st);
            return missing(line);
        };
        (o.name.clone(), o.body.clone(), o.size)
    };
    // The file as it is now: it may have been saved again since.
    let (mut file, size) = match &body {
        Body::File(p) => match OpenOptions::new().read(true).custom_flags(IN_ORDER).open(p).and_then(|f| f.metadata().map(|m| (f, m.len()))) {
            Ok((f, n)) => (Some(f), n),
            Err(_) => return missing(line),
        },
        Body::Zip(_) => (None, size),
    };
    let Ok(range) = part(r.range.as_deref(), size) else {
        return line.reply("416 Range Not Satisfiable", TEXT, &format!("Content-Range: bytes */{size}\r\n"), b"", r);
    };
    let (from, len) = range.unwrap_or((0, size));
    // Only looked at, or to be kept?
    let view = r.say("v") == "1";
    let mut more = String::from("Accept-Ranges: bytes\r\n");
    if !view {
        more += &format!("Content-Disposition: {}\r\n", called(&name));
    }
    let status = if range.is_some() {
        more += &format!("Content-Range: bytes {from}-{}/{size}\r\n", from + len - 1);
        "206 Partial Content"
    } else {
        "200 OK"
    };
    line.c.write_all(head(status, sort(&name), len, &more, r.close).as_bytes())?;
    if r.verb == "HEAD" {
        return Ok(());
    }
    let moving = (!view).then(|| s.sending(id, &name, size, r.say("p")));
    let mut done = from;
    let mut went = |s: &Shared, n: u64| {
        let Some(m) = moving else { return true };
        let mut st = lock(&s.state);
        let Some(i) = st.moves.iter().position(|x| x.id == m) else { return false };
        if st.moves[i].now == Now::Off {
            return false;
        }
        st.moves[i].parts.add(done, done + n);
        done += n;
        let across = st.moves[i].parts.total();
        s.moved(&st, m, across);
        true
    };
    let sent = match &body {
        Body::File(_) => {
            let f = file.as_mut().ok_or(ErrorKind::NotFound)?;
            f.seek(SeekFrom::Start(from))?;
            pour(s, f, &mut line.c, len, &mut went)
        }
        Body::Zip(z) => pieces(s, z, from, len, &mut line.c, &mut went),
    };
    if let Some(m) = moving {
        s.change(|st| {
            if let Some(m) = st.moves.iter_mut().find(|x| x.id == m && x.now == Now::Going) {
                if m.parts.total() >= m.size {
                    m.now = Now::Done;
                }
            }
        });
    }
    sent
}

fn pieces(s: &Shared, z: &Zip, from: u64, len: u64, to: &mut TcpStream, went: &mut dyn FnMut(&Shared, u64) -> bool) -> io::Result<()> {
    let end = from + len;
    let first = z.pieces.partition_point(|p| p.at + p.len <= from);
    for p in z.pieces[first..].iter().take_while(|p| p.at < end) {
        let a = from.saturating_sub(p.at);
        let b = (end - p.at).min(p.len);
        match &p.what {
            What::Bytes(bytes) => pour(s, &mut &bytes[a as usize..b as usize], to, b - a, went)?,
            What::File(path) => {
                let mut f = OpenOptions::new().read(true).custom_flags(IN_ORDER).open(path)?;
                if f.metadata()?.len() != p.len {
                    return Err(ErrorKind::InvalidData.into());
                }
                f.seek(SeekFrom::Start(a))?;
                pour(s, &mut f, to, b - a, went)?;
            }
        }
    }
    Ok(())
}

fn pour(s: &Shared, from: &mut dyn Read, to: &mut TcpStream, len: u64, went: &mut dyn FnMut(&Shared, u64) -> bool) -> io::Result<()> {
    let mut buffer = vec![0u8; BLOCK.min(len.max(1) as usize)];
    let mut left = len;
    while left > 0 {
        let want = (buffer.len() as u64).min(left) as usize;
        let n = from.read(&mut buffer[..want])?;
        if n == 0 {
            // Shorter than it was said to be.
            return Err(ErrorKind::UnexpectedEof.into());
        }
        to.write_all(&buffer[..n])?;
        left -= n as u64;
        if !went(s, n as u64) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
    }
    Ok(())
}

/// All offered files as one zip, made once.
fn all(s: &Arc<Shared>) -> Option<Arc<Zip>> {
    let (round, files) = {
        let st = lock(&s.state);
        if let Some(z) = &st.all {
            return Some(z.clone());
        }
        (st.offers.iter().map(|o| o.id).collect::<Vec<_>>(), st.offers.iter().filter_map(|o| match &o.body { Body::File(p) => Some((o.name.clone(), p.clone())), _ => None }).collect::<Vec<_>>())
    };
    let mut names: Vec<String> = Vec::new();
    let mut entries = Vec::new();
    for (name, path) in files {
        let m = std::fs::metadata(&path).ok()?;
        let name = free(&name, |n| names.iter().any(|x| x.eq_ignore_ascii_case(n)));
        names.push(name.clone());
        entries.push(zip::Entry { name, path, size: m.len(), when: m.modified().unwrap_or(UNIX_EPOCH) });
    }
    let z = Arc::new(zip::plan(&entries, &|| s.closing.load(SeqCst)).ok()?);
    let mut st = lock(&s.state);
    if st.offers.iter().map(|o| o.id).eq(round) {
        st.all = Some(z.clone());
    }
    Some(z)
}

impl Shared {
    /// The move for offer `offer` to `phone`: the one there is, if the phone
    /// goes on with it, or a new one.
    fn sending(&self, offer: u32, name: &str, size: u64, phone: &str) -> u32 {
        self.change(|st| {
            if let Some(m) = st.moves.iter_mut().find(|m| !m.here && m.offer == offer && m.phone == phone && m.now == Now::Going && m.size == size) {
                return m.id;
            }
            // With what else goes to it now, or went a moment ago.
            let now = self.now();
            let lot = st.moves.iter().rev().find(|m| !m.here && m.phone == phone && (m.now == Now::Going || now.saturating_sub(m.last.load(SeqCst)) < 4000)).map(|m| m.lot);
            let lot = lot.filter(|l| st.lots.iter().any(|x| x.id == *l && !x.off)).unwrap_or_else(|| {
                st.next += 1;
                st.lots.push(Lot { id: st.next, here: false, phone: phone.into(), run: String::new(), count: 0, bytes: 0, off: false, full: false });
                st.next
            });
            st.next += 1;
            let id = st.next;
            st.moves.push(Move { id, name: name.into(), size, here: false, offer, phone: phone.into(), lot, now: Now::Going, done: AtomicU64::new(0), last: AtomicU64::new(self.now()), parts: Spans::default(), path: None, coming: None });
            id
        })
    }
}

/// A name Windows takes, and nothing but a name.
pub fn clean(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = last.chars().map(|c| if (c as u32) < 32 || "<>:\"|?*".contains(c) || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}') { '_' } else { c }).collect();
    out = out.trim_end_matches([' ', '.']).trim_start().to_string();
    // As long as fits, its ending kept.
    if out.chars().count() > 180 {
        let (stem, end) = ending(&out);
        let end: String = end.chars().take(20).collect();
        out = stem.chars().take(180 - end.chars().count()).collect::<String>() + &end;
    }
    let stem = out.split('.').next().unwrap_or("").trim().to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    match out.as_str() {
        "" => "File".into(),
        _ if device => format!("_{out}"),
        _ => out,
    }
}

/// "a.tar" and ".gz".
fn ending(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// `name`, or "name (2)" and so on while it's `taken`.
fn free(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, end) = ending(name);
    std::iter::once(name.to_string()).chain((2..).map(|n| format!("{stem} ({n}){end}"))).find(|n| !taken(n)).unwrap_or_default()
}

/// The free room on the disk `folder` is on.
fn room(folder: &Path) -> Option<u64> {
    let mut n = 0u64;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&windows::core::HSTRING::from(folder.as_os_str()), Some(&mut n), None, None).as_bool().then_some(n) }
}

/// A phone wants to send a file, or go on with one: says how much of it is
/// here already.
fn begin(s: &Arc<Shared>, line: &mut Line, r: &Request) -> io::Result<()> {
    skip(line, r.length)?;
    let (Some(size), key, phone) = (r.number("s"), r.say("k"), r.say("p")) else {
        return line.reply("400 Bad Request", TEXT, "", b"", r);
    };
    let known = lock(&s.state).moves.iter().find(|m| m.here && m.phone == phone && m.now == Now::Going && m.size == size).is_some();
    if known {
        let found = lock(&s.state).moves.iter().filter(|m| m.here && m.phone == phone && m.now == Now::Going && m.size == size).find_map(|m| m.coming.clone().filter(|c| lock(c).key == key).map(|c| (m.id, c)));
        if let Some((id, c)) = found {
            let mut c = lock(&c);
            c.turn += 1;
            return line.reply("200 OK", JSON, "", format!("{{\"id\":{id},\"have\":{}}}", c.have).as_bytes(), r);
        }
    }
    // Which lot it's part of: the page tells how much there'll be.
    let run = r.say("b");
    let (count, bytes) = (r.number("c").unwrap_or(1).min(100_000) as usize, r.number("z").unwrap_or(size));
    let lot = s.change(|st| {
        if let Some(l) = st.lots.iter_mut().find(|l| l.here && l.phone == phone && l.run == run) {
            (l.count, l.bytes) = (count, bytes);
            return (!l.off).then_some(l.id);
        }
        st.next += 1;
        st.lots.push(Lot { id: st.next, here: true, phone: phone.into(), run: run.into(), count, bytes, off: false, full: false });
        Some(st.next)
    });
    let Some(lot) = lot else { return line.reply("410 Gone", JSON, "", b"{\"why\":\"gone\"}", r) };
    let full = |s: &Shared| {
        s.change(|st| {
            if let Some(l) = st.lots.iter_mut().find(|l| l.id == lot) {
                l.full = true;
            }
        })
    };
    if room(&s.inbox).is_some_and(|n| n < size.saturating_add(200 << 20)) {
        full(s);
        return line.reply("507 Insufficient Storage", JSON, "", b"{\"why\":\"room\"}", r);
    }
    let name = clean(r.say("n"));
    let made = (|| {
        std::fs::create_dir_all(&s.inbox)?;
        for i in 0..100 {
            let part = s.inbox.join(format!("{name}.{}{i}.part", &s.key[..4]));
            match OpenOptions::new().write(true).create_new(true).open(&part) {
                Ok(f) => return Ok((f, part)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    })();
    let (file, part) = match made {
        Ok(m) => m,
        Err(e) => {
            elog!("phone drop: nowhere to put it ({:?})", e.kind());
            full(s);
            return line.reply("500 Internal Server Error", JSON, "", b"{\"why\":\"write\"}", r);
        }
    };
    let when = r.number("m").filter(|m| (1..=4_102_444_800_000).contains(m)).map(|m| UNIX_EPOCH + Duration::from_millis(m));
    let coming = Arc::new(Mutex::new(Coming { key: key.into(), file: Some(file), part, have: 0, turn: 1, when }));
    let id = s.change(|st| {
        st.next += 1;
        st.moves.push(Move { id: st.next, name, size, here: true, offer: 0, phone: phone.into(), lot, now: Now::Going, done: AtomicU64::new(0), last: AtomicU64::new(s.now()), parts: Spans::default(), path: None, coming: Some(coming) });
        st.next
    });
    if size == 0 {
        finish(s, id)?;
    }
    line.reply("200 OK", JSON, "", format!("{{\"id\":{id},\"have\":0}}").as_bytes(), r)
}

fn skip(line: &mut Line, n: u64) -> io::Result<()> {
    if n > 64 * 1024 {
        return Err(ErrorKind::InvalidData.into());
    }
    io::copy(&mut line.take(n), &mut io::sink()).map(|_| ())
}

/// The bytes of file `id` from `at` on, written as they come.
fn take(s: &Arc<Shared>, line: &mut Line, r: &Request, id: u32) -> io::Result<()> {
    let found = lock(&s.state).moves.iter().find(|m| m.id == id && m.here && m.now == Now::Going).and_then(|m| m.coming.clone().map(|c| (c, m.size)));
    let refuse = |line: &mut Line, status: &str, why: String| -> io::Result<()> {
        line.reply(status, JSON, "", why.as_bytes(), &Request { close: true, ..Default::default() })?;
        // The rest of the body is still coming: read a little, so the answer
        // isn't lost, and end.
        let _ = line.c.set_read_timeout(Some(Duration::from_millis(300)));
        let _ = io::copy(&mut line.take(1 << 20), &mut io::sink());
        Err(ErrorKind::ConnectionAborted.into())
    };
    let Some((coming, size)) = found else { return refuse(line, "410 Gone", "{\"why\":\"gone\"}".into()) };
    let turn = {
        let mut c = lock(&coming);
        if r.number("at") != Some(c.have) || c.have + r.length > size || c.file.is_none() {
            let have = c.have;
            drop(c);
            return refuse(line, "409 Conflict", format!("{{\"have\":{have}}}"));
        }
        c.turn += 1;
        c.turn
    };
    let mut buffer = vec![0u8; BLOCK.min(r.length.max(1) as usize)];
    let mut left = r.length;
    while left > 0 {
        // As much as is there, up to a block: fewer, bigger writes.
        let want = (buffer.len() as u64).min(left) as usize;
        let mut n = line.read(&mut buffer[..want])?;
        if n == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        while n < want && n < BLOCK / 2 {
            match line.read(&mut buffer[n..want]) {
                Ok(0) | Err(_) => break,
                Ok(more) => n += more,
            }
        }
        left -= n as u64;
        let have = {
            let mut c = lock(&coming);
            if c.turn != turn {
                return Err(ErrorKind::ConnectionAborted.into());
            }
            let Some(f) = c.file.as_mut() else { return Err(ErrorKind::ConnectionAborted.into()) };
            if let Err(e) = f.write_all(&buffer[..n]) {
                elog!("phone drop: couldn't write ({:?})", e.kind());
                let have = c.have;
                let _ = c.file.as_mut().map(|f| f.set_len(have).and_then(|_| f.seek(SeekFrom::Start(have))));
                drop(c);
                return refuse(line, "507 Insufficient Storage", "{\"why\":\"room\"}".into());
            }
            c.have += n as u64;
            c.have
        };
        s.moved(&lock(&s.state), id, have);
    }
    let have = lock(&coming).have;
    if have == size {
        finish(s, id)?;
    }
    line.reply("200 OK", JSON, "", format!("{{\"have\":{have},\"done\":{}}}", have == size).as_bytes(), r)
}

/// It's all here: give it its name.
fn finish(s: &Shared, id: u32) -> io::Result<()> {
    let Some((coming, name)) = s.change(|st| st.moves.iter_mut().find(|m| m.id == id).and_then(|m| m.coming.take().map(|c| (c, m.name.clone())))) else { return Ok(()) };
    let mut c = lock(&coming);
    if let (Some(f), Some(t)) = (c.file.as_ref(), c.when) {
        let _ = f.set_modified(t);
    }
    c.file = None;
    let mut kept = None;
    let mut taken: Vec<String> = Vec::new();
    for _ in 0..50 {
        let to = s.inbox.join(free(&name, |n| taken.iter().any(|t| t == n) || s.inbox.join(n).exists()));
        // Never over another file, even one that came this moment.
        match std::fs::hard_link(&c.part, &to) {
            Ok(()) => {
                let _ = std::fs::remove_file(&c.part);
                kept = Some(to);
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => taken.extend(to.file_name().map(|n| n.to_string_lossy().into_owned())),
            // Disks without links (exFAT).
            Err(_) => {
                if std::fs::rename(&c.part, &to).is_ok() {
                    kept = Some(to);
                }
                break;
            }
        }
    }
    drop(c);
    if let Some(p) = &kept {
        mark(p);
    }
    s.change(|st| {
        if let Some(m) = st.moves.iter_mut().find(|m| m.id == id) {
            m.now = if kept.is_some() { Now::Done } else { Now::Off };
            m.done.store(m.size, SeqCst);
            if let Some(n) = kept.as_ref().and_then(|p| p.file_name()) {
                m.name = n.to_string_lossy().into_owned();
            }
            m.path = kept;
        }
    });
    Ok(())
}

/// Programs and the like are marked as from elsewhere, as a browser does, so
/// Windows checks them before they run.
fn mark(path: &Path) {
    const RUNS: [&str; 38] = [
        "exe", "msi", "msix", "appx", "msixbundle", "appxbundle", "appinstaller", "bat", "cmd", "com", "scr", "pif", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "jar", "lnk", "url", "reg", "cpl", "dll", "iso", "img", "vhd", "vhdx", "zip", "7z", "rar",
        "docm", "xlsm", "pptm", "chm",
    ];
    if path.extension().is_some_and(|e| RUNS.contains(&e.to_string_lossy().to_lowercase().as_str())) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}

/// Which parts of something have gone, as spans that don't touch.
#[derive(Default, Debug)]
struct Spans(Vec<(u64, u64)>);

impl Spans {
    fn add(&mut self, a: u64, b: u64) {
        if a >= b {
            return;
        }
        let i = self.0.partition_point(|s| s.1 < a);
        let j = self.0.partition_point(|s| s.0 <= b);
        let new = self.0[i..j].iter().fold((a, b), |n, s| (n.0.min(s.0), n.1.max(s.1)));
        self.0.splice(i..j, [new]);
    }

    fn total(&self) -> u64 {
        self.0.iter().map(|s| s.1 - s.0).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Room(PathBuf);

    impl Room {
        fn new(name: &str) -> Room {
            let p = std::env::temp_dir().join(format!("tide-beam-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("in")).unwrap();
            Room(p)
        }

        fn beam(&self) -> Beam {
            Beam::start(Setup { at: Ipv4Addr::LOCALHOST, port: 0, inbox: self.0.join("in"), pc: "This \"PC\"".into(), told: Box::new(|| {}) }).unwrap()
        }

        fn came(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(self.0.join("in")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            v.sort();
            v
        }
    }

    impl Drop for Room {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn connect(b: &Beam) -> TcpStream {
        let c = TcpStream::connect((Ipv4Addr::LOCALHOST, b.port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c
    }

    /// One answer: its head and its body.
    fn answer(c: &mut TcpStream) -> (String, Vec<u8>) {
        let mut head = Vec::new();
        let mut one = [0u8];
        while !head.ends_with(b"\r\n\r\n") {
            if c.read(&mut one).unwrap_or(0) == 0 {
                break;
            }
            head.push(one[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let n = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
        let mut body = vec![0; n];
        c.read_exact(&mut body).unwrap();
        (head, body)
    }

    fn ask(b: &Beam, verb: &str, path: &str, more: &str, body: &[u8]) -> (String, Vec<u8>) {
        let mut c = connect(b);
        c.write_all(format!("{verb} /{}{path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n{more}\r\n", b.key(), body.len()).as_bytes()).unwrap();
        c.write_all(body).unwrap();
        answer(&mut c)
    }

    fn number(text: &[u8], name: &str) -> u64 {
        let t = String::from_utf8_lossy(text).into_owned();
        let at = t.find(&format!("\"{name}\":")).unwrap_or_else(|| panic!("{name} in {t}")) + name.len() + 3;
        t[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap()
    }

    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x1234_5678u32;
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 }).collect()
    }

    fn wait(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "waited for: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn requests_are_read() {
        let r = parse("PUT /KEY/up/7?at=12&n=a%20b%C3%A9+c HTTP/1.1\r\nContent-Length: 5\r\nRange: bytes=1-\r\nConnection: close").unwrap();
        assert_eq!((r.verb.as_str(), r.path.join("|").as_str(), r.length, r.close), ("PUT", "KEY|up|7", 5, true));
        assert_eq!((r.say("n"), r.number("at"), r.range.as_deref()), ("a b\u{e9}+c", Some(12), Some("bytes=1-")));
        for bad in ["", "GET", "GET / HTTP/2", "GET x HTTP/1.1", "GET / x HTTP/1.1", "POST / HTTP/1.1\r\nTransfer-Encoding: chunked", "POST / HTTP/1.1\r\nContent-Length: -1"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert_eq!(plain("%zz%4"), "%zz%4");
    }

    #[test]
    fn parts_of_files() {
        assert_eq!(part(None, 10), Ok(None));
        assert_eq!(part(Some("bytes=0-1"), 10), Ok(Some((0, 2))));
        assert_eq!(part(Some("bytes=4-"), 10), Ok(Some((4, 6))));
        assert_eq!(part(Some("bytes=4-99"), 10), Ok(Some((4, 6))));
        assert_eq!(part(Some("bytes=-3"), 10), Ok(Some((7, 3))));
        assert_eq!(part(Some("bytes=10-"), 10), Err(()));
        assert_eq!(part(Some("bytes=0-1,4-5"), 10), Ok(None));
        assert_eq!(part(Some("bytes=5-4"), 10), Ok(None));
    }

    #[test]
    fn names_are_only_names() {
        for (from, to) in [
            ("IMG_1.HEIC", "IMG_1.HEIC"),
            ("../../a.txt", "a.txt"),
            ("C:\\Windows\\x.dll", "x.dll"),
            ("a:b?.txt", "a_b_.txt"),
            ("..", "File"),
            ("", "File"),
            ("dots...", "dots"),
            ("nul.txt", "_nul.txt"),
            ("COM1", "_COM1"),
            ("common.txt", "common.txt"),
            ("photo\u{202E}gpj.exe", "photo_gpj.exe"),
        ] {
            assert_eq!(clean(from), to, "{from}");
        }
        let long = clean(&("x".repeat(400) + ".jpeg"));
        assert!(long.chars().count() == 180 && long.ends_with(".jpeg"));
        assert_eq!(free("a.txt", |n| n == "a.txt" || n == "a (2).txt"), "a (3).txt");
        assert_eq!(free(".env", |n| n == ".env"), ".env (2)");
    }

    #[test]
    fn spans_join() {
        let mut s = Spans::default();
        for (a, b) in [(10, 20), (30, 40), (20, 25), (24, 31), (0, 5), (3, 3)] {
            s.add(a, b);
        }
        assert_eq!(s.0, [(0, 5), (10, 40)]);
        assert_eq!(s.total(), 35);
    }

    #[test]
    fn phones_are_told_apart() {
        assert_eq!(kind("Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X)", true), "iPhone");
        assert_eq!(kind("Mozilla/5.0 (Macintosh; Intel Mac OS X)", true), "iPad");
        assert_eq!(kind("Mozilla/5.0 (Linux; Android 16; K) Mobile", true), "Android phone");
        assert_eq!(kind("Mozilla/5.0 (Windows NT 10.0)", false), "PC");
    }

    #[test]
    fn only_near_ones() {
        for (ip, near) in [("192.168.1.2", true), ("10.0.0.9", true), ("172.20.10.2", true), ("100.80.1.1", true), ("8.8.8.8", false), ("::1", true), ("::ffff:10.1.1.1", true), ("2001:db8::1", false)] {
            assert_eq!(is_near(ip.parse().unwrap()), near, "{ip}");
        }
    }

    #[test]
    fn without_the_key_nothing() {
        let r = Room::new("key");
        let b = r.beam();
        assert_eq!(b.key().len(), 16);
        for path in ["/", "/ABCDEFGHJKLMNPQR", "/x/f/1"] {
            let mut c = connect(&b);
            c.write_all(format!("GET {path} HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
            let (head, body) = answer(&mut c);
            assert!(head.starts_with("HTTP/1.1 404"));
            assert!(String::from_utf8_lossy(&body).contains("ended"));
        }
        assert!(ask(&b, "GET", "", "", b"").0.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn a_file_comes_in() {
        let r = Room::new("in");
        let b = r.beam();
        let data = noise(3_000_000);
        for n in 0..2 {
            let (_, body) = ask(&b, "POST", &format!("/up?p=A&k=k{n}&n=..%2Fphoto.jpg&s={}&m=1700000000000", data.len()), "", b"");
            let id = number(&body, "id");
            let (head, body) = ask(&b, "PUT", &format!("/up/{id}?at=0"), "", &data);
            assert!(head.starts_with("HTTP/1.1 200") && number(&body, "have") == data.len() as u64);
        }
        assert_eq!(r.came(), ["photo (2).jpg", "photo.jpg"]);
        let p = r.0.join("in").join("photo.jpg");
        assert_eq!(std::fs::read(&p).unwrap(), data);
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let s = b.look();
        assert_eq!(s.lots.len(), 1);
        let l = &s.lots[0];
        assert!(l.now == Now::Done && l.here && l.done == l.size && l.across == 2 && l.paths.len() == 2, "{l:?}");
        // Nothing in it at all is a file too.
        ask(&b, "POST", "/up?p=A&k=e&n=empty.txt&s=0", "", b"");
        assert!(r.came().contains(&"empty.txt".to_string()));
    }

    #[test]
    fn it_goes_on_where_it_stopped() {
        let r = Room::new("resume");
        let b = r.beam();
        let data = noise(4_000_000);
        let begin = format!("/up?p=A&k=film&n=film.mov&s={}", data.len());
        let id = number(&ask(&b, "POST", &begin, "", b"").1, "id");
        // The phone goes away in the middle...
        let mut c = connect(&b);
        c.write_all(format!("PUT /{}/up/{id}?at=0 HTTP/1.1\r\nContent-Length: {}\r\n\r\n", b.key(), data.len()).as_bytes()).unwrap();
        c.write_all(&data[..1_500_000]).unwrap();
        wait("the first part", || b.look().lots[0].done >= 1_000_000);
        drop(c);
        // ...and asks again: the same file, and what's here is kept.
        let (_, body) = ask(&b, "POST", &begin, "", b"");
        assert_eq!(number(&body, "id"), id);
        let have = number(&body, "have") as usize;
        assert!((1_000_000..=1_500_000).contains(&have), "{have}");
        // From a wrong place it's told the right one.
        let (head, body) = ask(&b, "PUT", &format!("/up/{id}?at=5"), "", &data[5..100]);
        assert!(head.starts_with("HTTP/1.1 409") && number(&body, "have") == have as u64);
        let (head, _) = ask(&b, "PUT", &format!("/up/{id}?at={have}"), "", &data[have..]);
        assert!(head.starts_with("HTTP/1.1 200"));
        assert_eq!(std::fs::read(r.0.join("in").join("film.mov")).unwrap(), data);
        assert_eq!(r.came(), ["film.mov"]);
    }

    #[test]
    fn a_new_connection_takes_over() {
        let r = Room::new("turn");
        let b = r.beam();
        let data = noise(2_000_000);
        let begin = format!("/up?p=A&k=a&n=a.bin&s={}", data.len());
        let id = number(&ask(&b, "POST", &begin, "", b"").1, "id");
        // This one never closes: a phone that went to sleep.
        let mut asleep = connect(&b);
        asleep.write_all(format!("PUT /{}/up/{id}?at=0 HTTP/1.1\r\nContent-Length: {}\r\n\r\n", b.key(), data.len()).as_bytes()).unwrap();
        asleep.write_all(&data[..600_000]).unwrap();
        wait("the first part", || b.look().lots[0].done > 0);
        std::thread::sleep(Duration::from_millis(100));
        let have = number(&ask(&b, "POST", &begin, "", b"").1, "have") as usize;
        // What it still sends is no longer taken.
        let _ = asleep.write_all(&[0u8; 300_000]);
        assert!(ask(&b, "PUT", &format!("/up/{id}?at={have}"), "", &data[have..]).0.starts_with("HTTP/1.1 200"));
        assert_eq!(std::fs::read(r.0.join("in").join("a.bin")).unwrap(), data);
    }

    #[test]
    fn stopping_leaves_nothing() {
        let r = Room::new("stop");
        let b = r.beam();
        for (n, by_phone) in [(0, true), (1, false)] {
            // Two of five have begun.
            let begin = |k: usize| ask(&b, "POST", &format!("/up?p=A&b=run{n}&c=5&z=5000&k=x{n}{k}&n=x.bin&s=1000"), "", b"");
            let id = number(&begin(0).1, "id");
            begin(1);
            assert_eq!(r.came().len(), 2);
            let l = b.look().lots.last().unwrap().clone();
            assert_eq!((l.count, l.size, l.across, l.now), (5, 5000, 0, Now::Going));
            // Not another phone's to stop.
            ask(&b, "POST", &format!("/stop?p=B&b=run{n}"), "", b"");
            assert_eq!(r.came().len(), 2);
            if by_phone {
                ask(&b, "POST", &format!("/stop?p=A&b=run{n}"), "", b"");
            } else {
                b.stop(l.id);
            }
            assert_eq!(r.came().len(), 0);
            assert_eq!(b.look().lots.last().unwrap().now, Now::Off);
            assert!(ask(&b, "PUT", &format!("/up/{id}?at=0"), "", &[0; 1000]).0.starts_with("HTTP/1.1 410"));
            assert!(begin(2).0.starts_with("HTTP/1.1 410"));
        }
        // One that's over is forgotten.
        let id = b.look().lots[0].id;
        b.stop(id);
        assert_eq!(b.look().lots.len(), 1);
        ask(&b, "POST", "/up?p=A&k=y&n=y.bin&s=1000", "", b"");
        b.end();
        assert_eq!(r.came().len(), 0);
        wait("the end", || TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, b.port)), Duration::from_millis(200)).is_err());
    }

    #[test]
    fn files_go_out_whole_and_in_parts() {
        let r = Room::new("out");
        let b = r.beam();
        let data = noise(2_500_000);
        let p = r.0.join("caf\u{e9} \"x\".bin".replace('"', "'"));
        std::fs::write(&p, &data).unwrap();
        let id = b.offer(&[p])[0].0;
        let (head, body) = ask(&b, "GET", &format!("/f/{id}/x?p=A"), "", b"");
        assert!(head.contains("filename*=UTF-8''caf%C3%A9%20%27x%27.bin"), "{head}");
        assert!(body == data);
        wait("done", || b.look().lots[0].now == Now::Done);
        // In two goes, as after a break.
        let (head, one) = ask(&b, "GET", &format!("/f/{id}?p=B"), "Range: bytes=0-999999\r\n", b"");
        assert!(head.starts_with("HTTP/1.1 206") && head.contains("Content-Range: bytes 0-999999/2500000"));
        assert_eq!(b.look().lots[1].now, Now::Going);
        let (_, two) = ask(&b, "GET", &format!("/f/{id}?p=B"), "Range: bytes=1000000-\r\n", b"");
        assert!([one, two].concat() == data);
        wait("both parts", || b.look().lots[1].now == Now::Done);
        assert_eq!(b.look().lots.len(), 2);
        // Only looked at: nothing was moved.
        assert!(!ask(&b, "GET", &format!("/f/{id}?v=1"), "Range: bytes=0-1\r\n", b"").0.contains("attachment"));
        assert_eq!(b.look().lots.len(), 2);
        b.withdraw(id);
        assert!(ask(&b, "GET", &format!("/f/{id}"), "", b"").0.starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn many_as_one() {
        let r = Room::new("zip");
        let b = r.beam();
        let mut paths = Vec::new();
        for (dir, n) in [("a", 700_000), ("b", 5)] {
            std::fs::create_dir_all(r.0.join(dir)).unwrap();
            let p = r.0.join(dir).join("same.txt");
            std::fs::write(&p, noise(n)).unwrap();
            paths.push(p);
        }
        b.offer(&paths);
        let (head, whole) = ask(&b, "GET", "/all", "", b"");
        assert!(head.contains("Phone Drop.zip"));
        assert!(whole.starts_with(b"PK\x03\x04") && whole.windows(12).any(|w| w == b"same (2).txt"));
        for (a, z) in [(0, 10), (30, 700_100), (699_990, whole.len() - 1)] {
            let (_, some) = ask(&b, "GET", "/all", &format!("Range: bytes={a}-{z}\r\n"), b"");
            assert!(some == whole[a..=z], "{a}-{z}");
        }
        // A folder is one too.
        b.offer(&[r.0.join("a")]);
        wait("the folder", || b.look().offers.len() == 3);
        assert_eq!(b.look().offers[2].name, "a.zip");
    }

    #[test]
    fn the_page_hears_at_once() {
        let r = Room::new("live");
        let b = r.beam();
        let mut c = connect(&b);
        c.write_all(format!("GET /{}/live?p=A&t=1 HTTP/1.1\r\nUser-Agent: (iPhone; x)\r\n\r\n", b.key()).as_bytes()).unwrap();
        let mut seen = String::new();
        let mut until = |c: &mut TcpStream, what: &str| {
            let mut some = [0u8; 2048];
            while !seen.contains(what) {
                let n = c.read(&mut some).unwrap();
                assert!(n > 0, "{what} not in {seen}");
                seen += &String::from_utf8_lossy(&some[..n]);
            }
        };
        until(&mut c, "\"pc\":\"This \\\"PC\\\"\"");
        assert_eq!(b.look().phones, ["iPhone"]);
        let p = r.0.join("new.txt");
        std::fs::write(&p, "hello").unwrap();
        let t = Instant::now();
        b.offer(&[p]);
        until(&mut c, "\"n\":\"new.txt\"");
        assert!(t.elapsed() < Duration::from_millis(200), "{:?}", t.elapsed());
        b.end();
        until(&mut c, "\"ended\":true");
        wait("it to go", || b.look().phones.is_empty());
    }

    /// Kept open to try it with real browsers and big files, on this PC
    /// only: `TIDE_BEAM` is a folder with `out` and `in`, and it's over when
    /// the `address` it writes there is gone.
    #[test]
    #[ignore]
    fn open_to_try() {
        let at = PathBuf::from(std::env::var("TIDE_BEAM").unwrap());
        let b = Beam::start(Setup { at: Ipv4Addr::LOCALHOST, port: 0, inbox: at.join("in"), pc: "This PC".into(), told: Box::new(|| {}) }).unwrap();
        let mut files: Vec<PathBuf> = std::fs::read_dir(at.join("out")).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for (id, p) in b.offer(&files) {
            if let Ok(small) = std::fs::read(at.join("small").join(p.file_name().unwrap()).with_extension("jpg")) {
                b.picture(id, small);
            }
        }
        let note = at.join("address");
        std::fs::write(&note, format!("http://127.0.0.1:{}/{}", b.port, b.key())).unwrap();
        while note.exists() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
