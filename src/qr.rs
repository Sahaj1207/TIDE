//! The square code a phone's camera reads (QR, ISO 18004), as small as the
//! address allows: a camera finds big dots sooner. Up to version 6, with a
//! seventh of it to spare against dirt and glare (level M).

pub struct Qr {
    pub side: usize,
    dark: Vec<bool>,
}

/// By version from 1: all code words, those that mend errors in each block,
/// and the blocks. All blocks of a version are of one length up to 6.
const SIZES: [(usize, usize, usize); 6] = [(26, 10, 1), (44, 16, 1), (70, 26, 1), (100, 18, 2), (134, 24, 2), (172, 16, 4)];
const LETTERS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, v: usize, n: usize) {
        self.0.extend((0..n).rev().map(|i| v >> i & 1 == 1));
    }
}

/// `plain` in full bytes, then `capitals`, which take five and a half bits
/// each and may only be digits, capitals and ` $%*+-./:`.
pub fn make(plain: &str, capitals: &str) -> Option<Qr> {
    let mut b = Bits(Vec::new());
    if !plain.is_empty() {
        b.put(0b0100, 4);
        b.put(plain.len(), 8);
        plain.bytes().for_each(|c| b.put(c as usize, 8));
    }
    let values = capitals.bytes().map(|c| LETTERS.iter().position(|l| *l == c)).collect::<Option<Vec<_>>>()?;
    if !values.is_empty() {
        b.put(0b0010, 4);
        b.put(values.len(), 9);
        for two in values.chunks(2) {
            match two {
                [a, z] => b.put(a * 45 + z, 11),
                _ => b.put(two[0], 6),
            }
        }
    }
    if plain.len() > 255 || values.len() > 511 {
        return None;
    }
    let version = (1..=SIZES.len()).find(|v| b.0.len() <= room(*v) * 8)?;
    let room = room(version);
    // The end, up to a full byte, and the filling.
    b.put(0, (room * 8 - b.0.len()).min(4));
    b.put(0, b.0.len().wrapping_neg() % 8);
    let mut words: Vec<u8> = b.0.chunks(8).map(|c| c.iter().fold(0, |a, x| a << 1 | *x as u8)).collect();
    let mut fill = [0xEC, 0x11].into_iter().cycle();
    while words.len() < room {
        words.extend(fill.next());
    }
    let best = (0..8).map(|mask| lay(version, &spread(version, &words), mask)).min_by_key(|q| q.unrest())?;
    Some(best)
}

fn room(version: usize) -> usize {
    let (all, mend, blocks) = SIZES[version - 1];
    all - mend * blocks
}

fn times(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0;
    while b != 0 {
        if b & 1 == 1 {
            out ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1D } else { 0 };
        b >>= 1;
    }
    out
}

/// Reed and Solomon's words that mend `data`.
fn mending(data: &[u8], n: usize) -> Vec<u8> {
    let mut by = vec![0u8; n];
    by[n - 1] = 1;
    let mut root = 1;
    for _ in 0..n {
        for j in 0..n {
            by[j] = times(by[j], root) ^ by.get(j + 1).copied().unwrap_or(0);
        }
        root = times(root, 2);
    }
    let mut left = vec![0u8; n];
    for d in data {
        let k = d ^ left.remove(0);
        left.push(0);
        for (l, b) in left.iter_mut().zip(&by) {
            *l ^= times(*b, k);
        }
    }
    left
}

/// In blocks, each with its mending words, taken in turns.
fn spread(version: usize, words: &[u8]) -> Vec<u8> {
    let (_, mend, blocks) = SIZES[version - 1];
    let parts: Vec<&[u8]> = words.chunks(words.len() / blocks).collect();
    let fixes: Vec<Vec<u8>> = parts.iter().map(|p| mending(p, mend)).collect();
    let mut out = Vec::new();
    for i in 0..parts[0].len() {
        out.extend(parts.iter().map(|p| p[i]));
    }
    for i in 0..mend {
        out.extend(fixes.iter().map(|f| f[i]));
    }
    out
}

fn lay(version: usize, words: &[u8], mask: usize) -> Qr {
    let side = 17 + 4 * version;
    let mut dark = vec![false; side * side];
    let mut taken = vec![false; side * side];
    let mut set = |x: usize, y: usize, on: bool| {
        dark[y * side + x] = on;
        taken[y * side + x] = true;
    };
    // The lines that count the dots.
    for i in 0..side {
        set(i, 6, i % 2 == 0);
        set(6, i, i % 2 == 0);
    }
    // The three eyes with the white around them, and the small one.
    for (cx, cy) in [(3i32, 3i32), (side as i32 - 4, 3), (3, side as i32 - 4)] {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let (x, y) = (cx + dx, cy + dy);
                if (0..side as i32).contains(&x) && (0..side as i32).contains(&y) {
                    let ring = dx.abs().max(dy.abs());
                    set(x as usize, y as usize, ring != 2 && ring != 4);
                }
            }
        }
    }
    if version > 1 {
        let c = side - 7;
        for y in 0..5 {
            for x in 0..5 {
                set(c - 2 + x, c - 2 + y, x == 0 || x == 4 || y == 0 || y == 4 || (x, y) == (2, 2));
            }
        }
    }
    // How to read it: level M and the mask, with its own mending, twice.
    let say = mask;
    let mut rest = say;
    for _ in 0..10 {
        rest = rest << 1 ^ (rest >> 9) * 0x537;
    }
    let bits = (say << 10 | rest) ^ 0x5412;
    let bit = |i: usize| bits >> i & 1 == 1;
    for i in 0..=5 {
        set(8, i, bit(i));
    }
    set(8, 7, bit(6));
    set(8, 8, bit(7));
    set(7, 8, bit(8));
    for i in 9..15 {
        set(14 - i, 8, bit(i));
    }
    for i in 0..8 {
        set(side - 1 - i, 8, bit(i));
    }
    for i in 8..15 {
        set(8, side - 15 + i, bit(i));
    }
    set(8, side - 8, true);
    // The words, up and down in columns of two, from the bottom right.
    let mut bits = words.iter().flat_map(|w| (0..8).rev().map(move |i| w >> i & 1 == 1));
    let mut right = side as i32 - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        for v in 0..side {
            for j in 0..2 {
                let x = (right - j) as usize;
                let up = (right + 1) & 2 == 0;
                let y = if up { side - 1 - v } else { v };
                if !taken[y * side + x] {
                    let flip = match mask {
                        0 => (x + y) % 2 == 0,
                        1 => y % 2 == 0,
                        2 => x % 3 == 0,
                        3 => (x + y) % 3 == 0,
                        4 => (x / 3 + y / 2) % 2 == 0,
                        5 => x * y % 2 + x * y % 3 == 0,
                        6 => (x * y % 2 + x * y % 3) % 2 == 0,
                        _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                    };
                    dark[y * side + x] = bits.next().unwrap_or(false) ^ flip;
                }
            }
        }
        right -= 2;
    }
    Qr { side, dark }
}

impl Qr {
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.side && y < self.side && self.dark[y * self.side + x]
    }

    /// Is this dot part of one of the three eyes?
    pub fn eye(&self, x: usize, y: usize) -> bool {
        let far = self.side - 7;
        (x < 7 && y < 7) || (x >= far && y < 7) || (x < 7 && y >= far)
    }

    /// How hard it is to read, by the standard's four rules.
    fn unrest(&self) -> usize {
        let n = self.side;
        let mut sum = 0;
        for turned in [false, true] {
            let at = |a: usize, b: usize| if turned { self.dark(a, b) } else { self.dark(b, a) };
            for a in 0..n {
                let mut run = 1;
                for b in 1..=n {
                    if b < n && at(a, b) == at(a, b - 1) {
                        run += 1;
                    } else {
                        if run >= 5 {
                            sum += run - 2;
                        }
                        run = 1;
                    }
                }
                const EYE: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
                for b in 0..=n - 11 {
                    if (0..11).all(|i| at(a, b + i) == EYE[i]) || (0..11).all(|i| at(a, b + i) == EYE[10 - i]) {
                        sum += 40;
                    }
                }
            }
        }
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let c = self.dark(x, y);
                if c == self.dark(x + 1, y) && c == self.dark(x, y + 1) && c == self.dark(x + 1, y + 1) {
                    sum += 3;
                }
            }
        }
        let dark = self.dark.iter().filter(|d| **d).count();
        sum + (dark * 20).abs_diff(n * n * 10) / (n * n) * 10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_makes_a_small_code() {
        let q = make("http://", "192.168.100.200:8433/ABCDEFGHJKMNPQRS").unwrap();
        assert_eq!(q.side, 29);
        assert!(q.dark(0, 0) && !q.dark(1, 1) && q.dark(3, 3) && !q.dark(7, 7));
        assert!(make("", "lower case").is_none());
        assert!(make(&"x".repeat(200), "").is_none());
    }

    /// The standard's own example: "01234567" has other words, so the
    /// generator is checked with a known one: 16 words of version 1-M.
    #[test]
    fn mending_words_are_the_standards() {
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        assert_eq!(mending(&data, 10), [0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    /// Codes as pictures, for a real reader to check (`TIDE_QR` = a folder).
    #[test]
    #[ignore]
    fn codes_to_read() {
        let to = std::path::PathBuf::from(std::env::var("TIDE_QR").unwrap());
        let mut list = String::new();
        for i in 0..60usize {
            let mut n = i * 7919 + 13;
            let mut next = |m: usize| {
                n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7FFF_FFFF;
                (n >> 8) % m
            };
            let key: String = (0..16 + i % 30).map(|_| LETTERS[next(1000) % 36] as char).collect();
            let (plain, rest) = ("http://", format!("{}.{}.{}.{}:8433/{key}", next(1000) % 256, next(1000) % 256, i, next(1000) % 256));
            let q = make(plain, &rest).unwrap();
            let px = 6;
            let w = (q.side + 8) * px;
            let mut out = format!("P5\n{w} {w}\n255\n").into_bytes();
            for y in 0..w {
                for x in 0..w {
                    let (a, b) = ((x / px).wrapping_sub(4), (y / px).wrapping_sub(4));
                    out.push(if q.dark(a, b) { 0 } else { 255 });
                }
            }
            std::fs::write(to.join(format!("{i}.pgm")), out).unwrap();
            list += &format!("{plain}{rest}\n");
        }
        std::fs::write(to.join("list.txt"), list).unwrap();
    }
}
