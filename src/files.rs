//! Files and folders, from the Windows Search index (the one Explorer's
//! search box uses), so nothing is scanned: a query takes tens of ms.
//!
//! Each search runs on its own thread. Typing faster than the index answers
//! skips the stale searches: only the latest one waiting is run. First files
//! whose names match (every typed word starts a word of the name), then, from
//! three letters on, documents whose contents match, as Spotlight does.

use std::sync::{Arc, Condvar, Mutex};
use windows::core::{ComInterface, GUID, HSTRING, IUnknown};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Search::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// How many of each the index is asked for (ranked again by TIDE).
const NAME_ROWS: usize = 40;
const CONTENT_ROWS: usize = 8;
/// The longest path kept, in UTF-16 units (longer paths are rare and skipped).
const PATH_UNITS: usize = 1024;

/// DBGUID_DEFAULT: the provider's own SQL dialect.
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const IID_IDBINITIALIZE: GUID = GUID::from_u128(0x0c733a8b_2a1c_11ce_ade5_00aa0044773d);
const IID_IDBCREATECOMMAND: GUID = GUID::from_u128(0x0c733a1d_2a1c_11ce_ade5_00aa0044773d);
const IID_ICOMMANDTEXT: GUID = GUID::from_u128(0x0c733a27_2a1c_11ce_ade5_00aa0044773d);
const IID_IROWSET: GUID = GUID::from_u128(0x0c733a7c_2a1c_11ce_ade5_00aa0044773d);

#[derive(Clone, Debug, PartialEq)]
pub struct FileHit {
    /// The file's name, with its extension.
    pub name: String,
    pub path: String,
    pub folder: bool,
    /// Found by what's inside, not by its name.
    pub by_content: bool,
    /// Its place in the index's newest-first order (0 = most recently changed).
    pub recency: usize,
}

/// What a search found, sent to the window as a `Box<Found>`.
pub struct Found {
    pub query: String,
    pub hits: Vec<FileHit>,
}

#[derive(Default)]
struct Pending {
    query: Option<String>,
}

pub struct FileSearch {
    pending: Arc<(Mutex<Pending>, Condvar)>,
}

impl FileSearch {
    /// Results arrive at `hwnd` as `message`, lparam = Box<Found>.
    pub fn start(hwnd: HWND, message: u32) -> FileSearch {
        let pending = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let p = pending.clone();
        let h = hwnd.0;
        std::thread::spawn(move || run(HWND(h), message, p));
        FileSearch { pending }
    }

    /// Search for `query` (empty: the files changed last), replacing any
    /// search still waiting.
    pub fn search(&self, query: &str) {
        let (lock, wake) = &*self.pending;
        if let Ok(mut p) = lock.lock() {
            p.query = Some(query.to_string());
            wake.notify_one();
        }
    }
}

fn run(hwnd: HWND, message: u32, pending: Arc<(Mutex<Pending>, Condvar)>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut index: Option<Index> = None;
    loop {
        let query = {
            let (lock, wake) = &*pending;
            let Ok(mut p) = lock.lock() else { return };
            while p.query.is_none() {
                p = match wake.wait(p) {
                    Ok(p) => p,
                    Err(_) => return,
                };
            }
            p.query.take().unwrap()
        };
        let words = words(&query);
        if words.is_empty() && !query.is_empty() {
            continue;
        }
        if index.is_none() {
            index = Index::open().map_err(|e| crate::elog!("search index unavailable: {}", e.message())).ok();
        }
        let Some(ix) = index.as_ref() else { continue };
        let newer = || pending.0.lock().map(|p| p.query.is_some()).unwrap_or(false);

        if query.is_empty() {
            // Nothing typed: what was worked on lately.
            let t = std::time::Instant::now();
            match ix.query(RECENT, false) {
                Ok(hits) => post(hwnd, message, &query, &hits),
                Err(e) => {
                    crate::elog!("recent files failed: {}", e.message());
                    index = None;
                }
            }
            crate::info!("files: recent {:.0} ms", t.elapsed().as_secs_f32() * 1000.0);
            continue;
        }
        let t = std::time::Instant::now();
        let mut hits = match ix.query(&by_name(&words), false) {
            Ok(h) => h,
            Err(e) => {
                crate::elog!("file search failed: {}", e.message());
                index = None;
                continue;
            }
        };
        let name_ms = t.elapsed().as_secs_f32() * 1000.0;
        post(hwnd, message, &query, &hits);
        // Contents too, unless the typing has moved on.
        if query.trim().chars().count() >= 3 && !newer() {
            let t = std::time::Instant::now();
            if let Ok(found) = ix.query(&by_content(&words), true) {
                let new: Vec<FileHit> = found.into_iter().filter(|f| !hits.iter().any(|h| h.path == f.path)).collect();
                if !new.is_empty() {
                    hits.extend(new);
                    post(hwnd, message, &query, &hits);
                }
            }
            crate::info!("files: names {name_ms:.0} ms, contents {:.0} ms", t.elapsed().as_secs_f32() * 1000.0);
        }
    }
}

fn post(hwnd: HWND, message: u32, query: &str, hits: &[FileHit]) {
    let p = Box::into_raw(Box::new(Found { query: query.to_string(), hits: hits.to_vec() }));
    unsafe {
        if !PostMessageW(hwnd, message, WPARAM(0), LPARAM(p as isize)).as_bool() {
            drop(Box::from_raw(p));
        }
    }
}

/// The typed words, made safe inside the index's quoted search terms.
fn words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|w| w.chars().filter(|c| !matches!(c, '"' | '\'' | '*' | '(' | ')' | '%' | '[' | ']')).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect()
}

const COLUMNS: &str = "System.ItemPathDisplay, System.FileName, System.ItemType";

/// Documents, pictures, music, films and the like, the newest first.
const RECENT: &str = "SELECT TOP 80 System.ItemPathDisplay, System.FileName, System.ItemType FROM SystemIndex WHERE SCOPE='file:' AND System.Kind = SOME ARRAY['document', 'picture', 'video', 'music', 'note'] ORDER BY System.DateModified DESC";

/// Every word starts a word of the file's name; newest first.
fn by_name(words: &[String]) -> String {
    let terms: Vec<String> = words.iter().map(|w| format!("CONTAINS(System.FileName, '\"{w}*\"')")).collect();
    format!("SELECT TOP {NAME_ROWS} {COLUMNS} FROM SystemIndex WHERE SCOPE='file:' AND {} ORDER BY System.DateModified DESC", terms.join(" AND "))
}

/// Every word is in the document; best matches first.
fn by_content(words: &[String]) -> String {
    let terms: Vec<String> = words.iter().map(|w| format!("\"{w}*\"")).collect();
    format!("SELECT TOP {CONTENT_ROWS} {COLUMNS} FROM SystemIndex WHERE SCOPE='file:' AND CONTAINS('{}') ORDER BY System.Search.Rank DESC", terms.join(" AND "))
}

/// Things in the index that aren't documents to open: shortcuts (the apps
/// are found as apps), Office's lock files, and anything inside app data,
/// caches, code dependencies, build output or hidden folders.
fn skip(name: &str, path: &str) -> bool {
    let n = name.to_lowercase();
    if n.ends_with(".lnk") || n.ends_with(".url") || n == "desktop.ini" || n.starts_with("~$") {
        return true;
    }
    let folders: Vec<&str> = path.split('\\').collect();
    folders[..folders.len().saturating_sub(1)].iter().any(|f| {
        let f = f.to_lowercase();
        const INNARDS: [&str; 12] = ["appdata", "node_modules", "__pycache__", "site-packages", "$recycle.bin", "cache", "caches", "temp", "tmp", "obj", "bin", "target"];
        INNARDS.contains(&f.as_str()) || (f.starts_with('.') && f.len() > 1) || looks_like_a_hash(&f)
    })
}

/// Folder names that programs make up: long runs of hex digits.
fn looks_like_a_hash(name: &str) -> bool {
    name.len() >= 16 && name.chars().filter(|c| c.is_ascii_hexdigit()).count() * 10 >= name.len() * 9
}

/// One row as the index hands it over: three text columns.
#[repr(C)]
struct Row {
    cols: [Col; 3],
}

#[repr(C)]
struct Col {
    status: u32,
    length: usize,
    value: [u16; PATH_UNITS],
}

impl Col {
    fn text(&self) -> Option<String> {
        if self.status != DBSTATUS_S_OK.0 as u32 {
            return None;
        }
        let n = (self.length / 2).min(PATH_UNITS);
        let v = &self.value[..n];
        let end = v.iter().position(|&c| c == 0).unwrap_or(n);
        Some(String::from_utf16_lossy(&v[..end]))
    }
}

/// An open connection to the index.
struct Index {
    commands: IUnknown,
}

impl Index {
    fn open() -> windows::core::Result<Index> {
        unsafe {
            let init: IDataInitialize = CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
            let mut source: Option<IUnknown> = None;
            init.GetDataSource(None, CLSCTX_INPROC_SERVER.0, &HSTRING::from("Provider=Search.CollatorDSO;Extended Properties='Application=Windows';"), &IID_IDBINITIALIZE, &mut source)?;
            let source = source.ok_or_else(windows::core::Error::from_win32)?;
            let source: IDBInitialize = source.cast()?;
            source.Initialize()?;
            let sessions: IDBCreateSession = source.cast()?;
            let commands = sessions.CreateSession(None, &IID_IDBCREATECOMMAND)?;
            Ok(Index { commands })
        }
    }

    fn query(&self, sql: &str, by_content: bool) -> windows::core::Result<Vec<FileHit>> {
        let mut hits = Vec::new();
        unsafe {
            let commands: IDBCreateCommand = self.commands.cast()?;
            let text: ICommandText = commands.CreateCommand(None, &IID_ICOMMANDTEXT)?.cast()?;
            text.SetCommandText(&DBGUID_DEFAULT, &HSTRING::from(sql))?;
            let mut rows_unknown: Option<IUnknown> = None;
            text.Execute(None, &IID_IROWSET, None, None, Some(&mut rows_unknown))?;
            let Some(rows_unknown) = rows_unknown else { return Ok(hits) };
            let rowset: IRowset = rows_unknown.cast()?;
            let accessor: IAccessor = rowset.cast()?;

            let col = std::mem::size_of::<Col>();
            let bindings: Vec<DBBINDING> = (0..3)
                .map(|i| DBBINDING {
                    iOrdinal: i + 1,
                    obStatus: i * col,
                    obLength: i * col + std::mem::size_of::<usize>(),
                    obValue: i * col + 2 * std::mem::size_of::<usize>(),
                    dwPart: (DBPART_VALUE.0 | DBPART_LENGTH.0 | DBPART_STATUS.0) as u32,
                    dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
                    eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
                    cbMaxLen: PATH_UNITS * 2,
                    wType: DBTYPE_WSTR.0 as u16,
                    ..Default::default()
                })
                .collect();
            let mut handle = HACCESSOR::default();
            accessor.CreateAccessor(DBACCESSOR_ROWDATA.0 as u32, bindings.len(), bindings.as_ptr(), std::mem::size_of::<Row>(), &mut handle, None)?;

            let mut row: Box<Row> = Box::new(std::mem::zeroed());
            loop {
                let mut got = 0usize;
                let mut handles: *mut usize = std::ptr::null_mut();
                if rowset.GetNextRows(DB_NULL_HCHAPTER as usize, 0, 20, &mut got, &mut handles).is_err() || got == 0 {
                    if !handles.is_null() {
                        CoTaskMemFree(Some(handles as *const _));
                    }
                    break;
                }
                let list = std::slice::from_raw_parts(handles, got);
                for &h in list {
                    *row = std::mem::zeroed();
                    if rowset.GetData(h, handle, &mut *row as *mut Row as *mut _).is_err() {
                        continue;
                    }
                    let (Some(path), Some(name)) = (row.cols[0].text(), row.cols[1].text()) else { continue };
                    // The index can still list a file that was deleted or moved.
                    if skip(&name, &path) || !std::path::Path::new(&path).exists() {
                        continue;
                    }
                    let folder = row.cols[2].text().map(|t| t.eq_ignore_ascii_case("directory")).unwrap_or(false);
                    hits.push(FileHit { name, path, folder, by_content, recency: hits.len() });
                }
                let _ = rowset.ReleaseRows(got, handles, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
                CoTaskMemFree(Some(handles as *const _));
            }
            let _ = accessor.ReleaseAccessor(handle, None);
        }
        Ok(hits)
    }
}

/// For the test stage, whose pictures get shared: files of no one's, that
/// only have these names.
pub fn pretend(query: &str) -> Vec<FileHit> {
    let dir = std::env::temp_dir().join("TIDE stage");
    let _ = std::fs::create_dir_all(&dir);
    let names = ["Tide tables.txt", "Beach house.bmp", "Harbour map.png", "Sailing course.html", "Waves.wav", "Packing list.txt", "Coast walk.jpg", "Boat repairs.rtf", "Sunrise.gif", "Letters.zip", "Lighthouse.svg", "Weather log.csv"];
    let words = words(query).iter().map(|w| w.to_lowercase()).collect::<Vec<_>>();
    names
        .iter()
        .filter(|n| words.iter().all(|w| n.to_lowercase().split([' ', '.']).any(|p| p.starts_with(w.as_str()))))
        .enumerate()
        .map(|(i, n)| {
            let path = dir.join(n);
            if !path.exists() {
                let _ = std::fs::write(&path, b"");
            }
            FileHit { name: n.to_string(), path: path.to_string_lossy().into(), folder: false, by_content: false, recency: i }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_what_people_dont_look_for() {
        assert!(skip("reports", "C:\\Users\\me\\Data\\76ebf74ae77d8b956a1c\\reports"));
        assert!(skip("a.js", "C:\\Code\\app\\node_modules\\x\\a.js"));
        assert!(skip("cfg", "C:\\Users\\me\\.vscode\\cfg"));
        assert!(skip("Word.lnk", "C:\\Users\\me\\Desktop\\Word.lnk"));
        assert!(!skip("Report.pdf", "C:\\Users\\me\\Downloads\\Report.pdf"));
        assert!(!skip("Café notes.docx", "C:\\Users\\me\\Documents\\Café notes.docx"));
    }

    #[test]
    fn typed_words_cant_break_the_query() {
        assert_eq!(words("o'brien \"notes\" 50%"), vec!["obrien", "notes", "50"]);
        assert!(by_name(&words("tax 2025")).contains("CONTAINS(System.FileName, '\"tax*\"') AND CONTAINS(System.FileName, '\"2025*\"')"));
    }
}
