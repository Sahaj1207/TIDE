//! How well a name matches what's typed, the way Spotlight ranks: the whole
//! name, then its start, then the start of a word, then initials ("vsc" for
//! Visual Studio Code), then anywhere inside, then the letters in order.
//! Pure and fast: a few hundred names are scored on every keystroke.

/// Lower-case, for matching (Unicode-aware, accents kept).
pub fn fold(s: &str) -> Vec<char> {
    s.chars().flat_map(|c| c.to_lowercase()).collect()
}

/// Where words start in `name`: after a space or punctuation, and at an
/// upper-case letter after a lower-case one ("PowerShell" has two).
fn word_starts(original: &[char]) -> Vec<usize> {
    let mut starts = Vec::new();
    for i in 0..original.len() {
        let c = original[i];
        if !c.is_alphanumeric() {
            continue;
        }
        let start = i == 0 || {
            let p = original[i - 1];
            !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic())
        };
        if start {
            starts.push(i);
        }
    }
    starts
}

/// A name prepared once for matching many times.
#[derive(Clone, Debug)]
pub struct Name {
    pub lower: Vec<char>,
    starts: Vec<usize>,
}

impl Name {
    pub fn new(s: &str) -> Name {
        let original: Vec<char> = s.chars().collect();
        // to_lowercase can change the length for a few letters; keep the
        // positions lined up by folding letter by letter.
        let lower: Vec<char> = original.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
        Name { starts: word_starts(&original), lower }
    }

    fn starts_at(&self, i: usize, q: &[char]) -> bool {
        self.lower.len() >= i + q.len() && self.lower[i..i + q.len()] == *q
    }

    /// The score for query `q` (already folded), or None if it doesn't match.
    /// Higher is better; the bands don't overlap.
    pub fn score(&self, q: &[char]) -> Option<u32> {
        if q.is_empty() || q.len() > self.lower.len() + 8 {
            return None;
        }
        // Shorter names first within a band: "Code" before "Code Insiders".
        let short = 60u32.saturating_sub(self.lower.len() as u32);
        if self.lower == q {
            return Some(1000 + short);
        }
        if self.starts_at(0, q) {
            return Some(900 + short);
        }
        // Several words typed: each must start a word, in order.
        if q.contains(&' ') {
            return self.words(q).map(|_| 820 + short);
        }
        if self.starts.iter().any(|&i| self.starts_at(i, q)) {
            return Some(800 + short);
        }
        if q.len() >= 2 && self.initials(q) {
            return Some(700 + short);
        }
        if q.len() >= 2 && self.lower.windows(q.len()).any(|w| w == q) {
            return Some(500 + short);
        }
        if q.len() >= 3 {
            return self.subsequence(q).map(|bonus| 300 + bonus.min(150) + short / 2);
        }
        None
    }

    /// Every typed word starts a word of the name, in order.
    fn words(&self, q: &[char]) -> Option<()> {
        let mut from = 0usize;
        for word in q.split(|c| *c == ' ').filter(|w| !w.is_empty()) {
            let at = self.starts.iter().position(|&i| i >= from && self.starts_at(i, word))?;
            from = self.starts[at] + word.len();
        }
        Some(())
    }

    /// `q` is the initials of consecutive... or spread-out words, in order,
    /// each letter possibly followed by more of the same word:
    /// "vsc" = Visual Studio Code, "vscode" = Visual Studio CODE.
    fn initials(&self, q: &[char]) -> bool {
        fn go(name: &Name, q: &[char], word: usize) -> bool {
            if q.is_empty() {
                return true;
            }
            for (wi, &start) in name.starts.iter().enumerate().skip(word) {
                // Take 1..n letters from this word's start.
                let mut n = 0;
                while n < q.len() && start + n < name.lower.len() && name.lower[start + n] == q[n] {
                    n += 1;
                    if go(name, &q[n..], wi + 1) {
                        return true;
                    }
                }
            }
            false
        }
        go(self, q, 0)
    }

    /// All letters in order, starting at a word and not spread too thin
    /// ("clc" finds Calculator; "code" doesn't find Recovery Drive); a
    /// bonus for letters at word starts and runs.
    fn subsequence(&self, q: &[char]) -> Option<u32> {
        let mut bonus = 0u32;
        let mut last: Option<usize> = None;
        let first = *self.starts.iter().find(|&&i| self.lower[i] == q[0])?;
        let mut at = first;
        for &c in q {
            let found = (at..self.lower.len()).find(|&i| self.lower[i] == c)?;
            if found + 1 - first > q.len() * 2 + 1 {
                return None;
            }
            if self.starts.contains(&found) {
                bonus += 12;
            }
            if last == Some(found.wrapping_sub(1)) {
                bonus += 8;
            }
            last = Some(found);
            at = found + 1;
        }
        Some(bonus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str, q: &str) -> Option<u32> {
        Name::new(name).score(&fold(q))
    }

    #[test]
    fn bands_in_order() {
        let exact = s("Code", "code").unwrap();
        let prefix = s("Code Insiders", "code").unwrap();
        let word = s("Visual Studio Code", "code").unwrap();
        let initials = s("Visual Studio Code", "vsc").unwrap();
        let inside = s("Notepad", "pad").unwrap();
        assert!(exact > prefix && prefix > word && word > initials && initials > inside);
    }

    #[test]
    fn camel_case_and_initials() {
        assert!(s("PowerShell", "shell").unwrap() >= 800);
        assert!(s("Visual Studio Code", "vscode").unwrap() >= 700);
        assert!(s("Microsoft Edge", "me").unwrap() >= 700);
        assert!(s("Google Chrome", "chr").unwrap() >= 800);
    }

    #[test]
    fn several_words() {
        assert!(s("Visual Studio Code", "vis code").is_some());
        assert!(s("Visual Studio Code", "code vis").is_none());
    }

    #[test]
    fn letters_in_order_only_from_three() {
        assert!(s("Calculator", "clc").is_some());
        assert!(s("Calculator", "cl").is_none());
        assert!(s("Calculator", "xyz").is_none());
    }

    #[test]
    fn loose_letters_dont_match() {
        assert!(s("Recovery Drive", "code").is_none());
        assert!(s("Sound Recorder", "code").is_none());
        assert!(s("Command Palette", "code").is_none());
    }

    #[test]
    fn shorter_names_first() {
        assert!(s("Paint", "pa").unwrap() > s("Paint 3D Studio", "pa").unwrap());
    }
}
