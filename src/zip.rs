//! Many files as one: a zip made while it's sent, never written anywhere.
//! Nothing is squeezed (photos and films don't get smaller), so where every
//! byte lies is known beforehand, and a phone can go on in the middle.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Entry {
    /// With `/` between folders.
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub when: SystemTime,
}

pub enum What {
    Bytes(Vec<u8>),
    File(PathBuf),
}

pub struct Piece {
    pub at: u64,
    pub len: u64,
    pub what: What,
}

pub struct Zip {
    pub pieces: Vec<Piece>,
    pub size: u64,
}

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut n = 1;
    while n < 8 {
        let mut i = 0;
        while i < 256 {
            t[n][i] = (t[n - 1][i] >> 8) ^ t[0][(t[n - 1][i] & 0xFF) as usize];
            i += 1;
        }
        n += 1;
    }
    t
}

static TABLES: [[u32; 256]; 8] = tables();

/// The zip's checksum, going on from `crc` (0 to begin).
pub fn crc(crc: u32, bytes: &[u8]) -> u32 {
    let t = &TABLES;
    let mut c = !crc;
    let mut eights = bytes.chunks_exact(8);
    for b in &mut eights {
        let a = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        c = t[7][(a & 0xFF) as usize]
            ^ t[6][(a >> 8 & 0xFF) as usize]
            ^ t[5][(a >> 16 & 0xFF) as usize]
            ^ t[4][(a >> 24) as usize]
            ^ t[3][b[4] as usize]
            ^ t[2][b[5] as usize]
            ^ t[1][b[6] as usize]
            ^ t[0][b[7] as usize];
    }
    for b in eights.remainder() {
        c = t[0][((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// Day and time as DOS wrote them, which zips still do.
fn dos(when: SystemTime) -> (u16, u16) {
    let secs = when.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86400) as i64, secs % 86400);
    // Days to a date (Howard Hinnant's way).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    if !(1980..2108).contains(&y) {
        return (0x21, 0);
    }
    (((y - 1980) << 9 | m << 5 | d) as u16, ((rest / 3600) << 11 | (rest / 60 % 60) << 5 | (rest % 60) / 2) as u16)
}

/// Reads every file once for its checksum: `stop` is asked now and then.
pub fn plan(entries: &[Entry], stop: &dyn Fn() -> bool) -> io::Result<Zip> {
    let mut buffer = vec![0u8; 1 << 20];
    let mut sums = Vec::with_capacity(entries.len());
    for e in entries {
        let mut f = File::open(&e.path)?;
        let (mut c, mut n) = (0, 0u64);
        loop {
            if stop() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let got = f.read(&mut buffer)?;
            if got == 0 {
                break;
            }
            c = crc(c, &buffer[..got]);
            n += got as u64;
        }
        if n != e.size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it changed meanwhile"));
        }
        sums.push(c);
    }
    Ok(lay(entries, &sums))
}

fn lay(entries: &[Entry], sums: &[u32]) -> Zip {
    const BIG: u64 = 0xFFFF_FFFF;
    let mut pieces: Vec<Piece> = Vec::new();
    let mut at = 0u64;
    let mut list = Vec::new();
    let mut put = |what: What, len: u64, at: &mut u64| {
        if len > 0 {
            pieces.push(Piece { at: *at, len, what });
            *at += len;
        }
    };
    let common = |out: &mut Vec<u8>, e: &Entry, sum: u32, big: bool, extra: usize| {
        let (day, time) = dos(e.when);
        // 4.5 where sizes don't fit in 32 bits; names are UTF-8; stored.
        out.extend(if big { 45u16 } else { 20 }.to_le_bytes());
        out.extend(0x0800u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(time.to_le_bytes());
        out.extend(day.to_le_bytes());
        out.extend(sum.to_le_bytes());
        let size = if big { BIG as u32 } else { e.size as u32 };
        out.extend(size.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend((e.name.len() as u16).to_le_bytes());
        out.extend((extra as u16).to_le_bytes());
    };
    for (e, sum) in entries.iter().zip(sums) {
        let start = at;
        let big = e.size >= BIG;
        let far = start >= BIG;
        let mut head = b"PK\x03\x04".to_vec();
        common(&mut head, e, *sum, big, if big { 20 } else { 0 });
        head.extend(e.name.as_bytes());
        if big {
            head.extend([1, 0, 16, 0]);
            head.extend(e.size.to_le_bytes());
            head.extend(e.size.to_le_bytes());
        }
        let n = head.len() as u64;
        put(What::Bytes(head), n, &mut at);
        put(What::File(e.path.clone()), e.size, &mut at);

        list.extend(b"PK\x01\x02");
        list.extend(if big || far { 45u16 } else { 20 }.to_le_bytes());
        let extra = big as usize * 16 + far as usize * 8;
        common(&mut list, e, *sum, big, if extra > 0 { extra + 4 } else { 0 });
        // No comment, first disk, no attributes.
        list.extend([0u8; 10]);
        list.extend(if far { BIG as u32 } else { start as u32 }.to_le_bytes());
        list.extend(e.name.as_bytes());
        if extra > 0 {
            list.extend(1u16.to_le_bytes());
            list.extend((extra as u16).to_le_bytes());
            if big {
                list.extend(e.size.to_le_bytes());
                list.extend(e.size.to_le_bytes());
            }
            if far {
                list.extend(start.to_le_bytes());
            }
        }
    }
    let (from, len, count) = (at, list.len() as u64, entries.len() as u64);
    if from >= BIG || len >= BIG || count >= 0xFFFF {
        let end = from + len;
        list.extend(b"PK\x06\x06");
        list.extend(44u64.to_le_bytes());
        list.extend(45u16.to_le_bytes());
        list.extend(45u16.to_le_bytes());
        list.extend([0u8; 8]);
        for v in [count, count, len, from] {
            list.extend(v.to_le_bytes());
        }
        list.extend(b"PK\x06\x07");
        list.extend(0u32.to_le_bytes());
        list.extend(end.to_le_bytes());
        list.extend(1u32.to_le_bytes());
    }
    list.extend(b"PK\x05\x06");
    list.extend([0u8; 4]);
    for v in [count, count] {
        list.extend((v.min(0xFFFF) as u16).to_le_bytes());
    }
    for v in [len, from] {
        list.extend((v.min(BIG) as u32).to_le_bytes());
    }
    list.extend([0u8; 2]);
    let n = list.len() as u64;
    put(What::Bytes(list), n, &mut at);
    Zip { pieces, size: at }
}

/// Every file in `folder` and under it, named from it on, and no more than
/// `most`. Links to elsewhere aren't followed.
pub fn inside(folder: &Path, most: usize) -> Option<Vec<Entry>> {
    let top = folder.file_name()?.to_string_lossy().into_owned();
    let mut found = Vec::new();
    let mut todo = vec![(folder.to_path_buf(), top)];
    while let Some((dir, name)) = todo.pop() {
        for e in std::fs::read_dir(&dir).ok()?.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let said = format!("{name}/{}", e.file_name().to_string_lossy());
            if kind.is_dir() {
                todo.push((e.path(), said));
            } else if let (true, Ok(m)) = (kind.is_file(), e.metadata()) {
                found.push(Entry { name: said, path: e.path(), size: m.len(), when: m.modified().unwrap_or(UNIX_EPOCH) });
                if found.len() > most {
                    return None;
                }
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_the_usual_one() {
        assert_eq!(crc(0, b"123456789"), 0xCBF4_3926);
        // In parts, of any length.
        let all: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        let whole = crc(0, &all);
        assert_eq!(crc(crc(0, &all[..333]), &all[333..]), whole);
        assert_eq!(all.iter().fold(0, |c, b| crc(c, &[*b])), whole);
    }

    #[test]
    fn dates_as_dos_wrote_them() {
        let at = |secs| dos(UNIX_EPOCH + std::time::Duration::from_secs(secs));
        // 27 December 2026, 18:30:10.
        let (day, time) = at(1_798_396_210);
        assert_eq!((day >> 9, day >> 5 & 15, day & 31), (46, 12, 27));
        assert_eq!((time >> 11, time >> 5 & 63, time & 31), (18, 30, 5));
        assert_eq!(at(0), (0x21, 0));
    }

    #[test]
    fn pieces_lie_end_to_end() {
        let e = |name: &str, size| Entry { name: name.into(), path: name.into(), size, when: UNIX_EPOCH };
        for list in [vec![], vec![e("a", 0)], vec![e("a", 10), e("b/c", 0xFFFF_FFFF), e("d", 5)]] {
            let sums = vec![1; list.len()];
            let z = lay(&list, &sums);
            let mut at = 0;
            for p in &z.pieces {
                assert_eq!(p.at, at);
                if let What::Bytes(b) = &p.what {
                    assert_eq!(b.len() as u64, p.len);
                }
                at += p.len;
            }
            assert_eq!(at, z.size);
        }
    }
}
