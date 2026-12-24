//! The desktop's app shortcuts in the same style as the Dock's icons, while
//! the user wants it.
//!
//! A shortcut can name a picture of its own; TIDE makes one and names it.
//! The shortcut as it was is kept first, whole, and goes back byte for byte
//! when it's turned off, when TIDE quits and when it's uninstalled. Folders,
//! files, web links and shortcuts for everyone on the PC are left alone.
//!
//! The work is done by a short-lived copy of TIDE (`tide --desktop-icons`),
//! so TIDE itself never waits for it and keeps none of its memory. What's
//! wanted is in a file, so however many of them run, the last wish wins.

use crate::index::{self, Icon};
use crate::style::{self, Style};
use crate::{elog, info};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::core::{ComInterface, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_FILE_NAME};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READWRITE};
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::{GetPrivateProfileStringW, WritePrivateProfileStringW};
use windows::Win32::UI::Shell::*;

/// An icon file's pictures. Explorer shows 48 and 96 points, at any scale.
const SIZES: [u32; 10] = [256, 128, 96, 72, 60, 48, 40, 32, 24, 16];
/// How much of its square an icon fills: the desktop's are close together.
const FILL: f32 = 0.94;
const OFF: &str = "off";

struct Place {
    desktop: PathBuf,
    /// TIDE's folder for this.
    keep: PathBuf,
}

/// Where the desktop is. For tests it's a folder of their own, never the
/// user's.
fn place() -> Option<Place> {
    let test = std::env::var_os("TIDE_STAGE_DESKTOP");
    if crate::on_stage() || std::env::var_os("TIDE_ON_STAGE").is_some() || test.is_some() {
        let desktop = PathBuf::from(test?);
        return Some(Place { keep: desktop.with_file_name("kept-by-tide"), desktop });
    }
    Some(Place { desktop: known(&FOLDERID_Desktop)?, keep: index::usage_path().with_file_name("desktop") })
}

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, HANDLE(0)).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

/// What the user should know before turning it on: does the desktop sync to
/// other PCs, and how many shortcuts are for everyone on this one?
pub fn facts() -> (bool, usize) {
    let synced = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(std::env::var_os).any(|o| !o.is_empty() && known(&FOLDERID_Desktop).is_some_and(|d| d.starts_with(&o)));
    let shared = known(&FOLDERID_PublicDesktop).and_then(|d| fs::read_dir(d).ok()).map_or(0, |l| l.flatten().filter(|e| is_link(&e.path())).count());
    (synced, shared)
}

fn is_link(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
}

fn is_url(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("url"))
}

static LAST: Mutex<String> = Mutex::new(String::new());

/// Do as the settings say: called at the start and whenever they, or the
/// style, change.
pub fn follow() {
    let on = crate::prefs::get().desk_icons && !style::now().plain();
    let want = if on { hex(style::now()) } else { OFF.to_string() };
    let Some(p) = place() else {
        if on {
            crate::only_staged("change the icons on the desktop");
        }
        return;
    };
    let Ok(mut last) = LAST.lock() else { return };
    if *last == want || (!on && !p.keep.exists()) {
        return;
    }
    *last = want.clone();
    if on {
        watch(p.desktop.clone());
    }
    ask(&p, &want);
}

fn ask(p: &Place, want: &str) {
    let _ = fs::create_dir_all(&p.keep);
    if let Err(e) = fs::write(p.keep.join("wanted"), want) {
        return elog!("desktop icons: {e}");
    }
    use std::os::windows::process::CommandExt;
    let run = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--desktop-icons").creation_flags((CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS).0).spawn());
    if let Err(e) = run {
        elog!("desktop icons: {e}");
    }
}

static WATCHING: AtomicBool = AtomicBool::new(false);

/// New shortcuts take the style too.
fn watch(desktop: PathBuf) {
    if WATCHING.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(move || unsafe {
        let Ok(news) = FindFirstChangeNotificationW(&HSTRING::from(desktop.as_os_str()), false, FILE_NOTIFY_CHANGE_FILE_NAME) else {
            WATCHING.store(false, Ordering::Relaxed);
            return;
        };
        while WaitForSingleObject(HANDLE(news.0), INFINITE) == WAIT_OBJECT_0 {
            // An installer may still be at it.
            std::thread::sleep(std::time::Duration::from_secs(2));
            let want = LAST.lock().map(|l| l.clone()).unwrap_or_default();
            if want == OFF || !FindNextChangeNotification(news).as_bool() {
                break;
            }
            if let Some(p) = place() {
                ask(&p, &want);
            }
        }
        WATCHING.store(false, Ordering::Relaxed);
    });
}

/// TIDE quits: the desktop as it was. Only files are written back, so it's
/// quick.
pub fn quit() {
    let Some(p) = place() else { return };
    if !p.keep.exists() {
        return;
    }
    let _ = fs::write(p.keep.join("wanted"), OFF);
    alone(|| {
        put_back(&p);
    });
}

/// `tide --desktop-icons`: do what's wanted. `tide --desktop-icons off`: put
/// everything back and forget it (the uninstaller).
pub fn run(args: &[String]) {
    if args.first().map_or(true, |a| a != "--desktop-icons") {
        return;
    }
    if let Some(p) = place().filter(|p| p.keep.exists()) {
        if args.get(1).is_some_and(|a| a == OFF) {
            let _ = fs::write(p.keep.join("wanted"), OFF);
        }
        alone(|| {
            let want = fs::read_to_string(p.keep.join("wanted")).unwrap_or_default();
            match parse(&want) {
                Some(s) => dress(&p, s, &want),
                None => {
                    // The folder is TIDE's own and holds nothing else.
                    if put_back(&p) {
                        let _ = fs::remove_dir_all(&p.keep);
                    }
                }
            }
        });
    }
    std::process::exit(0)
}

/// One at a time, whoever does it.
fn alone(f: impl FnOnce()) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let name = HSTRING::from(if std::env::var_os("TIDE_STAGE_DESKTOP").is_some() { "Local\\TIDE.DesktopIcons.Stage" } else { "Local\\TIDE.DesktopIcons" });
        let turn = CreateMutexW(None, false, &name);
        if let Ok(t) = &turn {
            WaitForSingleObject(*t, 30_000);
        }
        f();
        if let Ok(t) = turn {
            ReleaseMutex(t);
            CloseHandle(t);
        }
    }
}

fn hex(s: Style) -> String {
    s.bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn parse(want: &str) -> Option<Style> {
    let b: Vec<u8> = (0..want.len() / 2).filter_map(|i| u8::from_str_radix(want.get(2 * i..2 * i + 2)?, 16).ok()).collect();
    b.try_into().ok().map(Style::from).filter(|s| !s.plain())
}

/// FNV-1a: only to tell files apart.
fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

/// A shortcut TIDE has changed: where it is, what it wrote there, in which
/// style.
#[derive(Clone, Debug, PartialEq)]
struct Kept {
    path: PathBuf,
    wrote: u64,
    style: String,
}

/// By a name of TIDE's own for each, which its files have too.
type List = HashMap<String, Kept>;

fn read_list(p: &Place) -> List {
    let text = fs::read_to_string(p.keep.join("links.tsv")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let mut v = l.split('\t');
            let (id, wrote, style, path) = (v.next()?, v.next()?, v.next()?, v.next()?);
            Some((id.to_string(), Kept { path: path.into(), wrote: u64::from_str_radix(wrote, 16).ok()?, style: style.to_string() }))
        })
        .collect()
}

fn write_list(p: &Place, list: &List) -> std::io::Result<()> {
    let text: String = list.iter().map(|(id, k)| format!("{id}\t{:x}\t{}\t{}\n", k.wrote, k.style, k.path.to_string_lossy())).collect();
    fs::write(p.keep.join("links.tsv"), text)
}

/// The shortcut as it was, and its own picture.
fn original(p: &Place, id: &str, link: &Path) -> PathBuf {
    p.keep.join(format!("{id}.{}", if is_url(link) { "url" } else { "lnk" }))
}

fn portrait(p: &Place, id: &str) -> PathBuf {
    p.keep.join(format!("{id}.png"))
}

/// Give every app shortcut a picture in this style.
fn dress(p: &Place, s: Style, name: &str) {
    let Ok(all) = fs::read_dir(&p.desktop) else { return elog!("desktop icons: no desktop") };
    let mut list = read_list(p);
    let (mut done, mut failed) = (0, 0);
    for link in all.flatten().map(|e| e.path()).filter(|l| is_link(l)) {
        match dress_one(p, s, name, &link, &mut list) {
            Ok(true) => done += 1,
            Ok(false) => {}
            Err(e) => {
                failed += 1;
                info!("desktop icons: one stays as it is ({e})");
            }
        }
    }
    // Pictures no shortcut names now.
    let used: Vec<String> = list.iter().map(|(id, k)| format!("{id}-{}.ico", k.style)).collect();
    for f in fs::read_dir(&p.keep).into_iter().flatten().flatten() {
        let f = f.file_name().to_string_lossy().into_owned();
        if f.ends_with(".ico") && !used.contains(&f) {
            let _ = fs::remove_file(p.keep.join(f));
        }
    }
    info!("desktop icons: {done} changed, {failed} not");
}

type Res<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn dress_one(p: &Place, s: Style, name: &str, link: &Path, list: &mut List) -> Res<bool> {
    let id = format!("{:016x}", sum(link.to_string_lossy().to_lowercase().as_bytes()));
    let now = fs::read(link)?;
    let kept = list.get(&id).cloned();
    let ours = kept.as_ref().is_some_and(|k| k.wrote == sum(&now));
    if ours && kept.as_ref().is_some_and(|k| k.style == name) {
        return Ok(false);
    }
    let first = original(p, &id, link);
    if !ours {
        // New, or changed by its app or the user since. If it still names a
        // picture of TIDE's, its own goes back in first.
        let mut plain = now.clone();
        if names_ours(p, link) {
            let own = if first.exists() { icon_of(&first).unwrap_or_default() } else { Default::default() };
            plain = with_icon(p, link, &now, &own.0, own.1)?;
        }
        if !is_app(link) {
            return Ok(false);
        }
        fs::write(&first, &plain)?;
        if let Ok(t) = fs::metadata(link).and_then(|m| m.modified()) {
            let _ = fs::File::options().write(true).open(&first).and_then(|f| f.set_modified(t));
        }
        let px = index::load_icon(&Icon::Item(first.to_string_lossy().into_owned()), 256).ok_or("no icon")?;
        if px.chunks_exact(4).all(|c| c[3] == 0) {
            return Err("an empty icon".into());
        }
        fs::write(portrait(p, &id), png(&px, 256)?)?;
    }
    let ico = p.keep.join(format!("{id}-{name}.ico"));
    if !ico.exists() {
        let px = index::picture(&portrait(p, &id).to_string_lossy(), 256).ok_or("no picture")?;
        fs::write(&ico, icon_file(&px, 256, s)?)?;
    }
    let new = with_icon(p, link, &fs::read(&first)?, &ico.to_string_lossy(), 0)?;
    // Known before it's changed, so it can always go back.
    list.insert(id, Kept { path: link.to_path_buf(), wrote: sum(&new), style: name.to_string() });
    write_list(p, list)?;
    fs::write(link, &new)?;
    tell(link);
    Ok(true)
}

/// Every shortcut as it was. True if nothing's left to do.
fn put_back(p: &Place) -> bool {
    let mut list = read_list(p);
    let ids: Vec<String> = list.keys().cloned().collect();
    let mut back = 0;
    for id in ids {
        let k = list[&id].clone();
        let first = original(p, &id, &k.path);
        let done = || -> Res<()> {
            let now = match fs::read(&k.path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                r => r?,
            };
            if sum(&now) == k.wrote {
                fs::write(&k.path, fs::read(&first)?)?;
                if let Ok(t) = fs::metadata(&first).and_then(|m| m.modified()) {
                    let _ = fs::File::options().write(true).open(&k.path).and_then(|f| f.set_modified(t));
                }
            } else if names_ours(p, &k.path) {
                // Changed since: only its picture goes back.
                let own = icon_of(&first).unwrap_or_default();
                fs::write(&k.path, with_icon(p, &k.path, &now, &own.0, own.1)?)?;
            }
            tell(&k.path);
            Ok(())
        };
        match done() {
            Ok(()) => {
                list.remove(&id);
                back += 1;
            }
            Err(e) => elog!("desktop icons: one couldn't go back ({e})"),
        }
    }
    let _ = write_list(p, &list);
    if back > 0 || !list.is_empty() {
        info!("desktop icons: {back} as they were, {} left", list.len());
    }
    list.is_empty()
}

/// Explorer draws it again.
fn tell(link: &Path) {
    let path = HSTRING::from(link.as_os_str());
    unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(PCWSTR(path.as_ptr()).0 as *const _), None) };
}

unsafe fn load(path: &Path) -> windows::core::Result<(IShellLinkW, IPersistFile)> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    let file: IPersistFile = link.cast()?;
    file.Load(&HSTRING::from(path.as_os_str()), STGM_READWRITE)?;
    Ok((link, file))
}

/// A line of a web or game shortcut.
fn entry(path: &Path, key: &str) -> String {
    let mut b = [0u16; 2048];
    let n = unsafe { GetPrivateProfileStringW(&HSTRING::from("InternetShortcut"), &HSTRING::from(key), None, Some(&mut b), &HSTRING::from(path.as_os_str())) };
    String::from_utf16_lossy(&b[..n as usize])
}

/// The picture a shortcut names, and which of the file's.
fn icon_of(path: &Path) -> Option<(String, i32)> {
    if is_url(path) {
        return Some((entry(path, "IconFile"), entry(path, "IconIndex").trim().parse().unwrap_or(0)));
    }
    unsafe {
        let (link, _) = load(path).ok()?;
        let (mut b, mut n) = ([0u16; 1024], 0);
        link.GetIconLocation(&mut b, &mut n).ok()?;
        let len = b.iter().position(|c| *c == 0).unwrap_or(0);
        Some((String::from_utf16_lossy(&b[..len]), n))
    }
}

fn names_ours(p: &Place, link: &Path) -> bool {
    icon_of(link).is_some_and(|(f, _)| Path::new(&f.to_lowercase()).starts_with(p.keep.to_string_lossy().to_lowercase()))
}

/// Does it open an app, or a game?
fn is_app(path: &Path) -> bool {
    if is_url(path) {
        let url = entry(path, "URL").to_lowercase();
        let web = ["http:", "https:", "file:", "ftp:", "mailto:"].iter().any(|s| url.starts_with(s));
        return url.contains("://") && !web && !entry(path, "IconFile").is_empty();
    }
    unsafe {
        let Ok((link, _)) = load(path) else { return false };
        let mut b = [0u16; 1024];
        let _ = link.GetPath(&mut b, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32);
        let len = b.iter().position(|c| *c == 0).unwrap_or(0);
        let to = String::from_utf16_lossy(&b[..len]).to_lowercase();
        if !to.is_empty() {
            return to.ends_with(".exe") || to.contains("\\installer\\{");
        }
        // A Store app: its place in the Apps folder.
        let Ok(id) = link.GetIDList() else { return false };
        let name = SHGetNameFromIDList(id, SIGDN_DESKTOPABSOLUTEPARSING).ok().and_then(|n| {
            let s = n.to_string().ok();
            CoTaskMemFree(Some(n.0 as _));
            s
        });
        CoTaskMemFree(Some(id as _));
        name.is_some_and(|n| n.contains('!') && !n.contains(":\\"))
    }
}

/// This shortcut, naming another picture. Worked out beside it, so the real
/// one is only ever written whole.
fn with_icon(p: &Place, link: &Path, bytes: &[u8], icon: &str, index: i32) -> Res<Vec<u8>> {
    let draft = p.keep.join(if is_url(link) { "draft.url" } else { "draft.lnk" });
    fs::write(&draft, bytes)?;
    let made = (|| -> Res<Vec<u8>> {
        unsafe {
            if is_url(link) {
                // These files are in the PC's old alphabet.
                if !icon.is_ascii() {
                    return Err("its place can't be written in this kind of shortcut".into());
                }
                let (file, section) = (HSTRING::from(draft.as_os_str()), HSTRING::from("InternetShortcut"));
                let set = |key: &str, value: Option<String>| match value {
                    Some(v) => WritePrivateProfileStringW(&section, &HSTRING::from(key), &HSTRING::from(v), &file),
                    None => WritePrivateProfileStringW(&section, &HSTRING::from(key), None, &file),
                };
                let some = !icon.is_empty();
                set("IconFile", some.then(|| icon.to_string())).ok()?;
                set("IconIndex", some.then(|| index.to_string())).ok()?;
                WritePrivateProfileStringW(None, None, None, &file);
            } else {
                let (l, f) = load(&draft)?;
                l.SetIconLocation(&HSTRING::from(icon), index)?;
                f.Save(&HSTRING::from(draft.as_os_str()), true)?;
            }
        }
        Ok(fs::read(&draft)?)
    })();
    let _ = fs::remove_file(&draft);
    made
}

/// Straight colours from premultiplied ones.
fn straight(px: &[u8]) -> Vec<u8> {
    let mut out = px.to_vec();
    for c in out.chunks_exact_mut(4) {
        let a = c[3] as u32;
        if a > 0 {
            c[..3].iter_mut().for_each(|v| *v = ((*v as u32 * 255 + a / 2) / a).min(255) as u8);
        }
    }
    out
}

fn png(px: &[u8], n: u32) -> windows::core::Result<Vec<u8>> {
    use windows::Win32::Graphics::Imaging::*;
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let b = wic.CreateBitmapFromMemory(n, n, &GUID_WICPixelFormat32bppBGRA, n * 4, &straight(px))?;
        crate::clips::to_png(&wic, &b.cast()?, GUID_WICPixelFormat32bppBGRA)
    }
}

/// An .ico with the icon in this style at every size.
fn icon_file(px: &[u8], n: u32, s: Style) -> windows::core::Result<Vec<u8>> {
    let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
    for size in SIZES {
        let inner = ((size as f32 * FILL / 2.0).round() as u32 * 2).min(size);
        let small = style::apply(px, n, inner, s);
        let mut all = vec![0u8; (size * size * 4) as usize];
        let edge = ((size - inner) / 2) as usize;
        for (y, row) in small.chunks_exact(inner as usize * 4).enumerate() {
            let at = ((y + edge) * size as usize + edge) * 4;
            all[at..at + row.len()].copy_from_slice(row);
        }
        parts.push((size, if size == 256 { png(&all, size)? } else { bitmap(&all, size) }));
    }
    let mut out = vec![0, 0, 1, 0];
    out.extend((parts.len() as u16).to_le_bytes());
    let mut at = 6 + 16 * parts.len() as u32;
    for (size, data) in &parts {
        out.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        at += data.len() as u32;
    }
    parts.iter().for_each(|(_, d)| out.extend(d));
    Ok(out)
}

/// One of an .ico's pictures: a bitmap from the bottom up, then a mask of
/// what's see-through.
fn bitmap(px: &[u8], n: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [40, n, n * 2] {
        out.extend(v.to_le_bytes());
    }
    out.extend([1, 0, 32, 0]);
    out.extend([0u8; 24]);
    let px = straight(px);
    px.chunks_exact(n as usize * 4).rev().for_each(|row| out.extend(row));
    let line = (n as usize + 31) / 32 * 4;
    for row in px.chunks_exact(n as usize * 4).rev() {
        let mut mask = vec![0u8; line];
        for (x, c) in row.chunks_exact(4).enumerate() {
            if c[3] == 0 {
                mask[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend(mask);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop of the test's own, with shortcuts to Windows' own apps.
    fn stand_in(name: &str) -> Place {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let root = std::env::temp_dir().join(format!("tide-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let p = Place { desktop: root.join("desktop"), keep: root.join("kept") };
        fs::create_dir_all(&p.desktop).unwrap();
        fs::create_dir_all(&p.keep).unwrap();
        p
    }

    fn shortcut(at: &Path, to: &str, icon: Option<(&str, i32)>) {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(to)).unwrap();
            if let Some((f, n)) = icon {
                link.SetIconLocation(&HSTRING::from(f), n).unwrap();
            }
            link.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(at.as_os_str()), true).unwrap();
        }
    }

    const DARK: Style = Style { tile: true, look: style::DARK, light: false, tint: [0; 3] };

    #[test]
    fn shortcuts_change_and_go_back_byte_for_byte() {
        let p = stand_in("back");
        let of = |n: &str| p.desktop.join(n);
        shortcut(&of("Notepad.lnk"), "C:\\Windows\\notepad.exe", None);
        shortcut(&of("Schöner Name 一.lnk"), "C:\\Windows\\explorer.exe", Some(("C:\\Windows\\System32\\shell32.dll", 14)));
        shortcut(&of("Folder.lnk"), "C:\\Windows", None);
        fs::write(of("Game.url"), "[InternetShortcut]\r\nURL=steam://rungameid/1\r\nIconIndex=0\r\nIconFile=C:\\Windows\\explorer.exe\r\n").unwrap();
        fs::write(of("Site.url"), "[InternetShortcut]\r\nURL=https://example.com/\r\n").unwrap();
        fs::write(of("letter.txt"), "hello").unwrap();
        let names = ["Notepad.lnk", "Schöner Name 一.lnk", "Folder.lnk", "Game.url", "Site.url", "letter.txt"];
        let read = || names.map(|n| fs::read(of(n)).unwrap());
        let times = || names.map(|n| fs::metadata(of(n)).unwrap().modified().unwrap());
        let (before, when) = (read(), times());

        dress(&p, DARK, &hex(DARK));
        let after = read();
        for i in [0, 1, 3] {
            assert_ne!(before[i], after[i], "{} is changed", names[i]);
            let (icon, _) = icon_of(&of(names[i])).unwrap();
            assert!(icon.ends_with(&format!("-{}.ico", hex(DARK))) && Path::new(&icon).exists(), "{icon}");
            assert!(is_app(&of(names[i])), "it still opens what it did");
        }
        for i in [2, 4, 5] {
            assert_eq!(before[i], after[i], "{} isn't an app", names[i]);
        }
        // The same again changes nothing; another look only the pictures.
        dress(&p, DARK, &hex(DARK));
        assert_eq!(read(), after);
        let clear = Style { look: style::CLEAR, ..DARK };
        dress(&p, clear, &hex(clear));
        assert!(icon_of(&of("Notepad.lnk")).unwrap().0.contains(&hex(clear)));
        let icos = fs::read_dir(&p.keep).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "ico")).count();
        assert_eq!(icos, 3, "old pictures are gone");

        assert!(put_back(&p));
        assert_eq!(read(), before, "every one as it was");
        assert_eq!(times(), when, "and as old as it was");
        assert!(read_list(&p).is_empty());
        let _ = fs::remove_dir_all(p.desktop.parent().unwrap());
    }

    #[test]
    fn a_shortcut_changed_since_keeps_its_change() {
        let p = stand_in("since");
        let link = p.desktop.join("App.lnk");
        shortcut(&link, "C:\\Windows\\notepad.exe", Some(("C:\\Windows\\System32\\shell32.dll", 20)));
        dress(&p, DARK, &hex(DARK));
        // Its app gives it other arguments and leaves the picture.
        unsafe {
            let (l, f) = load(&link).unwrap();
            l.SetArguments(&HSTRING::from("--new")).unwrap();
            f.Save(&HSTRING::from(link.as_os_str()), true).unwrap();
        }
        let arguments = || unsafe {
            let mut b = [0u16; 64];
            load(&link).unwrap().0.GetArguments(&mut b).unwrap();
            String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap()])
        };
        let clear = Style { look: style::CLEAR, ..DARK };
        dress(&p, clear, &hex(clear));
        assert_eq!(arguments(), "--new");
        assert!(names_ours(&p, &link));
        assert!(put_back(&p));
        assert_eq!(arguments(), "--new", "that stays");
        assert_eq!(icon_of(&link).unwrap(), ("C:\\Windows\\System32\\shell32.dll".to_string(), 20), "and its own picture is back");
        // One that's gone is no trouble.
        dress(&p, DARK, &hex(DARK));
        fs::remove_file(&link).unwrap();
        assert!(put_back(&p));
        let _ = fs::remove_dir_all(p.desktop.parent().unwrap());
    }

    #[test]
    fn what_is_wanted_reads_back() {
        let s = Style { tile: true, look: 3, light: true, tint: [255, 0, 17] };
        assert_eq!(parse(&hex(s)), Some(s));
        assert_eq!(parse(OFF), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse(&hex(Style::default())), None, "Windows' own look");
    }

    #[test]
    fn an_icon_file_has_every_size() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let px: Vec<u8> = (0..256 * 256).flat_map(|i| if (i % 256) / 64 % 2 == 0 { [200, 60, 20, 255] } else { [0, 0, 0, 0] }).collect();
        let ico = icon_file(&px, 256, DARK).unwrap();
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]) as usize, SIZES.len());
        let file = std::env::temp_dir().join(format!("tide-test-{}.ico", std::process::id()));
        fs::write(&file, &ico).unwrap();
        for size in [16, 48, 96, 256] {
            let back = index::picture(&file.to_string_lossy(), size).unwrap();
            let middle = ((size / 2 * size + size / 2) * 4 + 3) as usize;
            assert!(back[middle] == 255 && back[3] == 0, "{size}: solid in the middle, clear in the corner");
        }
        let _ = fs::remove_file(file);
    }
}
