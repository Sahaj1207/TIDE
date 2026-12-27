//! What Quick Look (look.rs) shows of a file: a picture, a PDF's page, a
//! text's or a document's words.
//!
//! It's read by the helper (helper.rs), since files come from anywhere, and
//! pictures and documents are opened by code of other companies' too. If a
//! broken one brings that down, only the helper goes with it.

use std::os::windows::fs::MetadataExt;
use windows::core::{ComInterface, Interface, Result, HSTRING};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// The most read of a text file, and of a document's words.
const TEXT: usize = 256 * 1024;
const WORDS: usize = 96 * 1024;
/// The most pages of a PDF there are to scroll through.
const PAGES: u32 = 400;

const PICTURES: [&str; 26] = [
    "jpg", "jpeg", "jfif", "jpe", "png", "gif", "bmp", "dib", "tif", "tiff", "ico", "webp", "heic", "heif", "avif", "jxr", "wdp", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf", "jxl",
];
const DOCUMENTS: [&str; 14] = ["docx", "docm", "doc", "dotx", "xlsx", "xlsm", "xls", "pptx", "pptm", "ppt", "ppsx", "odt", "odp", "rtf"];
const FILMS: [&str; 12] = ["mp4", "m4v", "mov", "mkv", "avi", "wmv", "webm", "mpg", "mpeg", "3gp", "ts", "m2ts"];
const SOUNDS: [&str; 10] = ["mp3", "m4a", "wav", "flac", "wma", "aac", "ogg", "opus", "aif", "aiff"];

#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// Nothing but its icon: folders, programs, and what can't be read.
    Plain,
    /// It's kept in the cloud only: reading it would fetch it all.
    Cloud,
    /// `w` x `h` px, premultiplied BGRA.
    Picture { w: u32, h: u32, bgra: Vec<u8> },
    /// Page `n` of a PDF, and with the first one, every page's height for a
    /// width of 1.
    Page { n: u32, w: u32, h: u32, bgra: Vec<u8>, pages: Vec<f32> },
    /// `code`: in letters of one width.
    Words { text: String, code: bool },
}

fn extension(path: &str) -> String {
    path.rsplit(['\\', '/']).next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// A film or a sound: those are played, not read.
pub fn plays(path: &str) -> bool {
    let e = extension(path);
    FILMS.contains(&e.as_str()) || SOUNDS.contains(&e.as_str())
}

/// Reading it would bring it down from the cloud.
pub fn in_the_cloud(path: &str) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_READ: u32 = 0x40_0000;
    std::fs::metadata(path).is_ok_and(|m| !m.is_dir() && m.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_READ) != 0)
}

/// What there is to see of `path` in `room` px; `page` of a PDF.
pub fn see(path: &str, page: u32, room: (u32, u32)) -> Sight {
    let Ok(meta) = std::fs::metadata(path) else { return Sight::Plain };
    if meta.is_dir() {
        return Sight::Plain;
    }
    if in_the_cloud(path) {
        return Sight::Cloud;
    }
    let e = extension(path);
    let e = e.as_str();
    let seen = if e == "pdf" {
        pdf(path, page, room).ok()
    } else if PICTURES.contains(&e) {
        picture(path, room).ok()
    } else if DOCUMENTS.contains(&e) {
        words(path).map(|text| Sight::Words { text, code: false })
    } else if plays(path) {
        None
    } else {
        text(path, crate::preview::is_text(path)).map(|text| Sight::Words { text, code: !matches!(e, "txt" | "md" | "markdown" | "") })
    };
    seen.unwrap_or(Sight::Plain)
}

/// As big as fits in `room`, never bigger than it is.
fn fit(w: u32, h: u32, room: (u32, u32)) -> (u32, u32) {
    let k = (room.0 as f32 / w.max(1) as f32).min(room.1 as f32 / h.max(1) as f32).min(1.0);
    (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
}

fn picture(path: &str, room: (u32, u32)) -> Result<Sight> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let file = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        // An ico has one of each size: the biggest.
        let mut best: Option<(IWICBitmapFrameDecode, u32, u32)> = None;
        let icons = extension(path) == "ico";
        for i in 0..if icons { file.GetFrameCount()?.min(24) } else { 1 } {
            let f = file.GetFrame(i)?;
            let (mut w, mut h) = (0u32, 0u32);
            f.GetSize(&mut w, &mut h)?;
            if best.as_ref().map_or(true, |b| w > b.1) {
                best = Some((f, w, h));
            }
        }
        let Some((frame, w, h)) = best.filter(|b| b.1 > 0 && b.2 > 0) else { return Err(E_FAIL.into()) };
        let turned = turn(&frame);
        // Lying on its side it's as wide as it's to be high.
        let on_side = matches!(turned & 3, 1 | 3);
        let (sw, sh) = if on_side { let (a, b) = fit(h, w, room); (b, a) } else { fit(w, h, room) };
        let small = |from: &IWICBitmapSource| -> Result<IWICBitmapSource> {
            if (sw, sh) == (w, h) {
                return Ok(from.clone());
            }
            let s = wic.CreateBitmapScaler()?;
            s.Initialize(from, sw, sh, WICBitmapInterpolationModeFant)?;
            s.cast()
        };
        let plain = |from: &IWICBitmapSource| -> Result<IWICBitmapSource> {
            let c = wic.CreateFormatConverter()?;
            c.Initialize(from, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            c.cast()
        };
        let frame: IWICBitmapSource = frame.cast()?;
        // A photo is read at the size it's shown, which is a lot quicker.
        // Where there may be see-through parts they count first, or edges
        // go dark.
        let photo = matches!(extension(path).as_str(), "jpg" | "jpeg" | "jpe" | "jfif" | "heic" | "heif");
        let mut out = if photo { plain(&small(&frame)?)? } else { small(&plain(&frame)?)? };
        if turned != 0 {
            // Turning goes over the picture out of order: read it first.
            let whole = wic.CreateBitmapFromSource(&out, WICBitmapCacheOnLoad)?;
            let t = wic.CreateBitmapFlipRotator()?;
            t.Initialize(&whole, WICBitmapTransformOptions(turned))?;
            out = t.cast()?;
        }
        let (w, h) = if on_side { (sh, sw) } else { (sw, sh) };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        out.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Sight::Picture { w, h, bgra })
    }
}

/// How the camera was held: what to turn the picture by
/// (`WICBitmapTransformOptions`).
fn turn(frame: &IWICBitmapFrameDecode) -> i32 {
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
    let held = unsafe {
        frame.GetMetadataQueryReader().and_then(|q| {
            let mut v = PROPVARIANT::default();
            q.GetMetadataByName(windows::core::w!("System.Photo.Orientation"), &mut v)?;
            let n = v.Anonymous.Anonymous.Anonymous.uiVal;
            let _ = PropVariantClear(&mut v);
            Ok(n)
        })
    };
    turn_for(held.unwrap_or(1))
}

fn turn_for(orientation: u16) -> i32 {
    let (r90, r180, r270) = (WICBitmapTransformRotate90.0, WICBitmapTransformRotate180.0, WICBitmapTransformRotate270.0);
    let (across, down) = (WICBitmapTransformFlipHorizontal.0, WICBitmapTransformFlipVertical.0);
    match orientation {
        2 => across,
        3 => r180,
        4 => down,
        5 => r270 | across,
        6 => r90,
        7 => r90 | across,
        8 => r270,
        _ => 0,
    }
}

/// How wide a PDF's page of this height (for a width of 1) is shown: a
/// letter's page to be read, a slide whole.
pub fn page_width(tall: f32, room: (u32, u32)) -> u32 {
    let (w, h) = (room.0 as f32, room.1 as f32);
    (if tall > 1.0 { w.min(h * 0.86) } else { w.min(h / tall.max(0.1)) }).round().max(1.0) as u32
}

fn pdf(path: &str, n: u32, room: (u32, u32)) -> Result<Sight> {
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::InMemoryRandomAccessStream;
    use windows::Win32::System::Com::IStream;
    use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.get()?;
    let doc = PdfDocument::LoadFromFileAsync(&file)?.get()?;
    let count = doc.PageCount()?;
    if n >= count {
        return Err(E_FAIL.into());
    }
    let tall = |i: u32| -> Result<f32> {
        let s = doc.GetPage(i)?.Size()?;
        Ok(if s.Width > 0.0 && s.Height > 0.0 { s.Height / s.Width } else { 1.4 })
    };
    let first = tall(0)?;
    let pages = if n == 0 { (0..count.min(PAGES)).map(|i| tall(i).unwrap_or(first)).collect() } else { Vec::new() };
    let page = doc.GetPage(n)?;
    let how = PdfPageRenderOptions::new()?;
    how.SetDestinationWidth(page_width(first, room))?;
    how.SetBitmapEncoderId(CLSID_WICBmpEncoder)?;
    let into = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&into, &how)?.get()?;
    unsafe {
        let stream: IStream = CreateStreamOverRandomAccessStream(&into)?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let frame = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let c = wic.CreateFormatConverter()?;
        c.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut w, mut h) = (0u32, 0u32);
        c.GetSize(&mut w, &mut h)?;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        c.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Sight::Page { n, w, h, bgra, pages })
    }
}

/// A text file's words, UTF-8 or UTF-16. `sure`: its name says it's text;
/// otherwise only if it reads like one.
fn text(path: &str, sure: bool) -> Option<String> {
    use std::io::Read;
    let mut b = Vec::new();
    std::fs::File::open(path).ok()?.take(TEXT as u64).read_to_end(&mut b).ok()?;
    read_text(&b, sure)
}

fn read_text(b: &[u8], sure: bool) -> Option<String> {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<u16>>());
    let t = if b.starts_with(&[0xFF, 0xFE]) {
        wide(u16::from_le_bytes)
    } else if b.starts_with(&[0xFE, 0xFF]) {
        wide(u16::from_be_bytes)
    } else {
        let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
        if b.iter().take(4096).any(|c| *c == 0) {
            return None;
        }
        match std::str::from_utf8(b) {
            Ok(t) => t.to_string(),
            // Cut in the middle of a letter at the very end.
            Err(e) if e.valid_up_to() + 4 > b.len() => String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(),
            Err(_) if sure => String::from_utf8_lossy(b).into_owned(),
            Err(_) => return None,
        }
    };
    if !sure && (t.trim().is_empty() || t.chars().take(4096).any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c'))) {
        return None;
    }
    Some(t.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "    "))
}

/// A document's words, by the reader Windows' search uses for its kind.
fn words(path: &str) -> Option<String> {
    use windows::Win32::Storage::IndexServer::*;
    unsafe {
        let mut p = std::ptr::null_mut();
        LoadIFilter(&HSTRING::from(path), None, &mut p).ok()?;
        let filter = IFilter::from_raw(p);
        let mut flags = 0;
        let how = IFILTER_INIT_CANON_PARAGRAPHS.0 | IFILTER_INIT_HARD_LINE_BREAKS.0 | IFILTER_INIT_CANON_SPACES.0 | IFILTER_INIT_DISABLE_EMBEDDED.0;
        if filter.Init(how as u32, &[], &mut flags) < 0 {
            return None;
        }
        let mut out = String::new();
        let mut bad = 0;
        while out.len() < WORDS && bad < 50 {
            let mut chunk = STAT_CHUNK::default();
            let r = filter.GetChunk(&mut chunk);
            if r == FILTER_E_END_OF_CHUNKS.0 {
                break;
            }
            if r < 0 {
                bad += 1;
                continue;
            }
            if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
                continue;
            }
            if !out.is_empty() && !out.ends_with('\n') {
                match chunk.breakType {
                    CHUNK_EOP | CHUNK_EOC => out.push('\n'),
                    CHUNK_EOW | CHUNK_EOS if !out.ends_with(' ') => out.push(' '),
                    _ => {}
                }
            }
            loop {
                let mut buf = [0u16; 2048];
                let mut n = buf.len() as u32;
                let r = filter.GetText(&mut n, windows::core::PWSTR(buf.as_mut_ptr()));
                if r < 0 {
                    break;
                }
                out.push_str(String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]).trim_end_matches('\0'));
                if r == FILTER_S_LAST_TEXT.0 || out.len() >= WORDS {
                    break;
                }
            }
        }
        let t = tidy(&out);
        (!t.is_empty()).then_some(t)
    }
}

/// Paragraphs with at most one empty line between them.
fn tidy(t: &str) -> String {
    let t = t.replace("\r\n", "\n").replace(['\r', '\x0b', '\x0c', '\u{2028}', '\u{2029}'], "\n").replace('\t', "    ");
    let mut out = String::with_capacity(t.len());
    let mut empty = 0;
    for l in t.lines() {
        let l = l.trim_end();
        empty = if l.is_empty() { empty + 1 } else { 0 };
        if empty < 2 && !(l.is_empty() && out.is_empty()) {
            out.push_str(l);
            out.push('\n');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

impl Sight {
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let n = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
        match self {
            Sight::Plain => out.push(0),
            Sight::Cloud => out.push(1),
            Sight::Picture { w, h, bgra } => {
                out.reserve(9 + bgra.len());
                out.push(2);
                n(&mut out, *w);
                n(&mut out, *h);
                out.extend(bgra);
            }
            Sight::Page { n: at, w, h, bgra, pages } => {
                out.reserve(17 + bgra.len() + pages.len() * 4);
                out.push(3);
                for v in [*at, *w, *h, pages.len() as u32] {
                    n(&mut out, v);
                }
                for p in pages {
                    out.extend(p.to_le_bytes());
                }
                out.extend(bgra);
            }
            Sight::Words { text, code } => {
                out.push(4 + *code as u8);
                out.extend(text.as_bytes());
            }
        }
        out
    }

    /// Nothing, if it isn't whole.
    pub fn from(b: Vec<u8>) -> Sight {
        let n = |at: usize| b.get(at..at + 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
        let whole = |w: u32, h: u32, from: usize| ((1..=65535).contains(&w) && (1..=65535).contains(&h) && b.len() as u64 == from as u64 + w as u64 * h as u64 * 4).then(|| b[from..].to_vec());
        let read = || {
            Some(match b.first()? {
                1 => Sight::Cloud,
                2 => {
                    let (w, h) = (n(1)?, n(5)?);
                    Sight::Picture { w, h, bgra: whole(w, h, 9)? }
                }
                3 => {
                    let (at, w, h, count) = (n(1)?, n(5)?, n(9)?, n(13)?.min(PAGES) as usize);
                    let pages = (0..count).map(|i| n(17 + i * 4).map(f32::from_bits)).collect::<Option<Vec<f32>>>()?;
                    Sight::Page { n: at, w, h, bgra: whole(w, h, 17 + count * 4)?, pages }
                }
                k @ 4..=5 => Sight::Words { text: String::from_utf8_lossy(&b[1..]).into_owned(), code: *k == 5 },
                _ => Sight::Plain,
            })
        };
        read().unwrap_or(Sight::Plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_seen_arrives_whole() {
        for s in [
            Sight::Plain,
            Sight::Cloud,
            Sight::Picture { w: 2, h: 3, bgra: (0..24).collect() },
            Sight::Page { n: 7, w: 1, h: 2, bgra: (0..8).collect(), pages: vec![1.414, 0.75] },
            Sight::Page { n: 1, w: 1, h: 1, bgra: vec![9; 4], pages: vec![] },
            Sight::Words { text: "Häl\nlo".into(), code: true },
            Sight::Words { text: String::new(), code: false },
        ] {
            let b = s.bytes();
            assert_eq!(Sight::from(b.clone()), s);
            // Cut short anywhere, it's nothing or shorter words, never worse.
            for n in 0..b.len() {
                let cut = Sight::from(b[..n].to_vec());
                assert!(matches!(cut, Sight::Plain | Sight::Words { .. }), "{n}: {cut:?}");
            }
        }
        // Sizes no one has.
        let mut b = vec![2u8];
        b.extend([255u8; 8]);
        assert_eq!(Sight::from(b), Sight::Plain);
    }

    #[test]
    fn pictures_fit_and_never_grow() {
        assert_eq!(fit(4000, 3000, (1000, 1000)), (1000, 750));
        assert_eq!(fit(3000, 4000, (1000, 1000)), (750, 1000));
        assert_eq!(fit(200, 100, (1000, 1000)), (200, 100));
        assert_eq!(fit(100_000, 1, (1000, 1000)), (1000, 1));
        // A letter's page is wide enough to read; a slide is seen whole.
        assert_eq!(page_width(1.414, (1400, 900)), 774);
        assert_eq!(page_width(0.5625, (1400, 900)), 1400);
        assert_eq!(page_width(0.75, (1400, 900)), 1200);
    }

    #[test]
    fn text_is_told_from_other_files() {
        assert_eq!(read_text(b"a\r\nb\tc", true).as_deref(), Some("a\nb    c"));
        assert_eq!(read_text(b"\xEF\xBB\xBFhello", false).as_deref(), Some("hello"));
        assert_eq!(read_text(&[0xFF, 0xFE, b'h', 0, b'i', 0], false).as_deref(), Some("hi"));
        assert_eq!(read_text(&[0xFE, 0xFF, 0, b'h', 0, b'i'], false).as_deref(), Some("hi"));
        assert_eq!(read_text(b"MZ\x90\0\x03\0", false), None);
        assert_eq!(read_text(b"ab\x01cd", false), None);
        assert_eq!(read_text(b"caf\xE9 au lait et des croissants", false), None);
        assert!(read_text(b"caf\xE9 au lait et des croissants", true).unwrap().starts_with("caf"));
        assert_eq!(read_text(b"", false), None);
        // Cut in the middle of a letter.
        assert_eq!(read_text(&"abcü".as_bytes()[..4], false).as_deref(), Some("abc"));
    }

    #[test]
    fn a_documents_words_are_tidy() {
        assert_eq!(tidy("\r\n\r\nOne \r\n\r\n\r\n\r\nTwo\x0bThree\n\n"), "One\n\nTwo\nThree");
        assert_eq!(tidy(""), "");
    }

    #[test]
    fn photos_are_turned_upright() {
        assert_eq!(turn_for(1), 0);
        assert_eq!(turn_for(6), WICBitmapTransformRotate90.0);
        assert_eq!(turn_for(8), WICBitmapTransformRotate270.0);
        assert_eq!(turn_for(3), WICBitmapTransformRotate180.0);
        assert_eq!(turn_for(77), 0);
        assert!(plays("C:\\a.b\\song.MP3") && plays("x.mov") && !plays("C:\\a.mp3\\x") && !plays("mp3"));
    }

    /// `cargo test -- --ignored sees`: my own files of each kind, made by
    /// the script beside this one, in TIDE_STAGE_LOOK.
    #[test]
    #[ignore]
    fn sees_every_kind() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let dir = std::env::var("TIDE_STAGE_LOOK").expect("TIDE_STAGE_LOOK");
        let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        all.sort();
        for p in all {
            let t = std::time::Instant::now();
            let s = see(&p.to_string_lossy(), 0, (1382, 900));
            let what = match &s {
                Sight::Picture { w, h, bgra } => format!("picture {w}x{h} first {:?} last {:?}", &bgra[..4], &bgra[bgra.len() - 4..]),
                Sight::Page { w, h, pages, bgra, .. } => format!("page {w}x{h} of {} first {:?}", pages.len(), &bgra[..4]),
                Sight::Words { text, code } => format!("words {} code {code}: {:?}", text.len(), text.chars().take(70).collect::<String>()),
                other => format!("{other:?}"),
            };
            println!("SEEN {} {what} in {:.0} ms", p.file_name().unwrap().to_string_lossy(), t.elapsed().as_secs_f32() * 1000.0);
        }
    }
}
