//! The search field's text and its editing, with no drawing in it.
//!
//! Positions count UTF-16 code units, as DirectWrite and Windows' messages
//! do, and never land inside a surrogate pair. Editing follows the Mac text
//! field: a selection is replaced by what's typed, arrows collapse it, Ctrl
//! (the Mac's Option) moves by word, Home/End go to the ends, and Ctrl+Z
//! undoes typing in runs rather than letter by letter.

#[derive(Clone, Debug, Default, PartialEq)]
struct Snapshot {
    text: Vec<u16>,
    caret: usize,
    anchor: usize,
}

/// What the last edit was, so typing a word undoes as one step.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Run {
    None,
    Typing,
    Deleting,
}

#[derive(Debug)]
pub struct Field {
    text: Vec<u16>,
    /// Where the caret is.
    caret: usize,
    /// The other end of the selection (== caret when nothing is selected).
    anchor: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    run: Run,
}

const UNDO_LIMIT: usize = 100;

fn is_high(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}

fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

/// Word characters, for Ctrl+arrows, Ctrl+Backspace and double-click.
fn is_word(u: u16) -> bool {
    match char::from_u32(u as u32) {
        Some(c) => c.is_alphanumeric() || c == '_' || c == '\'',
        // Half of a surrogate pair: emoji and rarer scripts count as word.
        None => true,
    }
}

impl Default for Field {
    fn default() -> Self {
        Field { text: Vec::new(), caret: 0, anchor: 0, undo: Vec::new(), redo: Vec::new(), run: Run::None }
    }
}

impl Field {
    pub fn text(&self) -> &[u16] {
        &self.text
    }

    pub fn string(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selection as (start, end), start <= end.
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selected(&self) -> String {
        let (a, b) = self.selection();
        String::from_utf16_lossy(&self.text[a..b])
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { text: self.text.clone(), caret: self.caret, anchor: self.anchor }
    }

    /// Remember the state before an edit, unless it continues the same run.
    fn checkpoint(&mut self, run: Run) {
        if run == Run::None || run != self.run {
            self.undo.push(self.snapshot());
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.run = run;
    }

    /// Ends the current typing run (a caret move or a pause does).
    pub fn break_run(&mut self) {
        self.run = Run::None;
    }

    /// Step to the previous code point boundary.
    fn prev(&self, i: usize) -> usize {
        if i == 0 {
            return 0;
        }
        let j = i - 1;
        if j > 0 && is_low(self.text[j]) && is_high(self.text[j - 1]) {
            j - 1
        } else {
            j
        }
    }

    fn next(&self, i: usize) -> usize {
        let n = self.text.len();
        if i >= n {
            return n;
        }
        if i + 1 < n && is_high(self.text[i]) && is_low(self.text[i + 1]) {
            i + 2
        } else {
            i + 1
        }
    }

    /// Start of the word before `i`: skip spaces, then word characters.
    fn word_left(&self, mut i: usize) -> usize {
        while i > 0 && !is_word(self.text[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word(self.text[i - 1]) {
            i -= 1;
        }
        i
    }

    /// End of the word after `i`.
    fn word_right(&self, mut i: usize) -> usize {
        let n = self.text.len();
        while i < n && !is_word(self.text[i]) {
            i += 1;
        }
        while i < n && is_word(self.text[i]) {
            i += 1;
        }
        i
    }

    /// Never inside a surrogate pair.
    fn clamp(&self, i: usize) -> usize {
        let i = i.min(self.text.len());
        if i > 0 && i < self.text.len() && is_low(self.text[i]) && is_high(self.text[i - 1]) {
            i - 1
        } else {
            i
        }
    }

    fn replace_selection(&mut self, with: &[u16]) {
        let (a, b) = self.selection();
        self.text.splice(a..b, with.iter().copied());
        self.caret = a + with.len();
        self.anchor = self.caret;
    }

    /// Typed characters (one keystroke, or an input method's result).
    pub fn insert(&mut self, s: &str) {
        let units: Vec<u16> = s.encode_utf16().filter(|&u| u >= 0x20 && u != 0x7F).collect();
        if units.is_empty() {
            return;
        }
        let run = if self.has_selection() { Run::None } else { Run::Typing };
        self.checkpoint(run);
        self.replace_selection(&units);
    }

    /// Pasted text: one undo step; line breaks and tabs become spaces.
    pub fn paste(&mut self, s: &str) {
        let flat: String = s.trim_matches(|c| c == '\r' || c == '\n').chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let units: Vec<u16> = flat.encode_utf16().collect();
        self.checkpoint(Run::None);
        self.replace_selection(&units);
        self.run = Run::None;
    }

    /// Backspace; with `word`, the word before the caret (Ctrl+Backspace).
    pub fn backspace(&mut self, word: bool) {
        if !self.has_selection() {
            if self.caret == 0 {
                return;
            }
            self.anchor = if word { self.word_left(self.caret) } else { self.prev(self.caret) };
        }
        self.checkpoint(Run::Deleting);
        self.replace_selection(&[]);
    }

    /// Delete; with `word`, the word after the caret (Ctrl+Delete).
    pub fn delete(&mut self, word: bool) {
        if !self.has_selection() {
            if self.caret >= self.text.len() {
                return;
            }
            self.anchor = if word { self.word_right(self.caret) } else { self.next(self.caret) };
        }
        self.checkpoint(Run::Deleting);
        self.replace_selection(&[]);
    }

    /// Cut: removes the selection and returns it.
    pub fn cut(&mut self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        let s = self.selected();
        self.checkpoint(Run::None);
        self.replace_selection(&[]);
        self.run = Run::None;
        Some(s)
    }

    pub fn clear(&mut self) {
        if self.text.is_empty() {
            return;
        }
        self.checkpoint(Run::None);
        self.text.clear();
        self.caret = 0;
        self.anchor = 0;
        self.run = Run::None;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
        self.break_run();
    }

    fn place(&mut self, to: usize, extend: bool) {
        self.caret = self.clamp(to);
        if !extend {
            self.anchor = self.caret;
        }
        self.break_run();
    }

    /// Left arrow. Without Shift, a selection collapses to its start.
    pub fn left(&mut self, word: bool, extend: bool) {
        if self.has_selection() && !extend {
            let (a, _) = self.selection();
            return self.place(a, false);
        }
        let to = if word { self.word_left(self.caret) } else { self.prev(self.caret) };
        self.place(to, extend);
    }

    pub fn right(&mut self, word: bool, extend: bool) {
        if self.has_selection() && !extend {
            let (_, b) = self.selection();
            return self.place(b, false);
        }
        let to = if word { self.word_right(self.caret) } else { self.next(self.caret) };
        self.place(to, extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.place(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        let n = self.text.len();
        self.place(n, extend);
    }

    /// A click (or drag, with `extend`) at text position `i`.
    pub fn click(&mut self, i: usize, extend: bool) {
        self.place(i, extend);
    }

    /// Double-click: the word at `i`, or the run of spaces there.
    pub fn select_word(&mut self, i: usize) {
        let i = self.clamp(i);
        let n = self.text.len();
        let inside = |j: usize| j < n && is_word(self.text[j]);
        let (mut a, mut b) = (i, i);
        if inside(i) || (i > 0 && is_word(self.text[i - 1])) {
            while a > 0 && is_word(self.text[a - 1]) {
                a -= 1;
            }
            while b < n && is_word(self.text[b]) {
                b += 1;
            }
        } else {
            while a > 0 && !is_word(self.text[a - 1]) {
                a -= 1;
            }
            while b < n && !is_word(self.text[b]) {
                b += 1;
            }
        }
        self.anchor = a;
        self.caret = b;
        self.break_run();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(self.snapshot());
        self.restore(prev);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(self.snapshot());
        self.restore(next);
        true
    }

    fn restore(&mut self, s: Snapshot) {
        self.text = s.text;
        self.caret = s.caret;
        self.anchor = s.anchor;
        self.run = Run::None;
    }
}

#[cfg(test)]
mod tests {
    use super::Field;

    fn field(s: &str) -> Field {
        let mut f = Field::default();
        f.insert(s);
        f.break_run();
        f
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut f = field("hello world");
        f.select_word(2);
        assert_eq!(f.selected(), "hello");
        f.insert("J");
        assert_eq!(f.string(), "J world");
        assert_eq!(f.caret(), 1);
    }

    #[test]
    fn word_moves_and_deletes_like_a_mac() {
        let mut f = field("open visual studio");
        f.left(true, false);
        assert_eq!(f.caret(), 12);
        f.left(true, false);
        assert_eq!(f.caret(), 5);
        f.end(false);
        f.backspace(true);
        assert_eq!(f.string(), "open visual ");
        f.home(false);
        f.delete(true);
        assert_eq!(f.string(), " visual ");
    }

    #[test]
    fn arrows_collapse_a_selection_to_its_end() {
        let mut f = field("abc");
        f.select_all();
        f.left(false, false);
        assert_eq!((f.caret(), f.has_selection()), (0, false));
        f.select_all();
        f.right(false, false);
        assert_eq!((f.caret(), f.has_selection()), (3, false));
    }

    #[test]
    fn never_splits_an_emoji() {
        let mut f = field("a😀b");
        assert_eq!(f.text().len(), 4);
        f.left(false, false);
        f.left(false, false);
        assert_eq!(f.caret(), 1);
        f.right(false, false);
        assert_eq!(f.caret(), 3);
        f.backspace(false);
        assert_eq!(f.string(), "ab");
        f.insert("😀");
        assert_eq!(f.string(), "a😀b");
        // A click between the emoji's two halves lands before it.
        f.click(2, false);
        assert_eq!(f.caret(), 1);
    }

    #[test]
    fn undo_takes_back_a_typed_run_at_once() {
        let mut f = Field::default();
        for c in ["n", "o", "t", "e"] {
            f.insert(c);
        }
        f.break_run();
        f.insert("s");
        assert_eq!(f.string(), "notes");
        assert!(f.undo());
        assert_eq!(f.string(), "note");
        assert!(f.undo());
        assert_eq!(f.string(), "");
        assert!(f.redo());
        assert_eq!(f.string(), "note");
    }

    #[test]
    fn paste_flattens_lines() {
        let mut f = Field::default();
        f.paste("first\r\nsecond\tthird\n");
        assert_eq!(f.string(), "first  second third");
    }

    #[test]
    fn control_characters_are_never_typed() {
        let mut f = Field::default();
        f.insert("\u{8}\u{7f}\u{1b}");
        assert!(f.is_empty());
    }

    #[test]
    fn shift_extends_and_cut_takes_it() {
        let mut f = field("calc 2+2");
        f.home(false);
        f.right(true, true);
        assert_eq!(f.selected(), "calc");
        assert_eq!(f.cut().as_deref(), Some("calc"));
        assert_eq!(f.string(), " 2+2");
    }
}
