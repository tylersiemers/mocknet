//! Splitting long output into pages.

/// What a client pressed at the paging prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    NextPage,
    NextLine,
    Quit,
}

/// Output that has not been shown yet.
#[derive(Debug)]
pub struct Pager {
    text: String,
    shown: usize,
    lines: usize,
}

impl Pager {
    pub fn new(text: String, lines: usize) -> Self {
        Self {
            text,
            shown: 0,
            lines: lines.max(1),
        }
    }

    /// Returns the next part of the output.
    pub fn next(&mut self, key: Key) -> &str {
        let lines = match key {
            Key::NextPage => self.lines,
            Key::NextLine => 1,
            Key::Quit => 0,
        };
        let rest = &self.text[self.shown..];
        let length = rest.split_inclusive('\n').take(lines).map(str::len).sum();
        self.shown = match key {
            Key::Quit => self.text.len(),
            _ => self.shown + length,
        };
        &rest[..length]
    }

    pub fn is_done(&self) -> bool {
        self.shown == self.text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_lines_and_quit() {
        let mut pager = Pager::new("1\n2\n3\n4\n5\n6".into(), 2);
        assert_eq!(pager.next(Key::NextPage), "1\n2\n");
        assert_eq!(pager.next(Key::NextLine), "3\n");
        assert_eq!(pager.next(Key::NextPage), "4\n5\n");
        assert!(!pager.is_done());
        assert_eq!(pager.next(Key::NextPage), "6");
        assert!(pager.is_done());

        let mut pager = Pager::new("1\n2\n3\n".into(), 1);
        pager.next(Key::NextPage);
        assert_eq!(pager.next(Key::Quit), "");
        assert!(pager.is_done());
    }

    #[test]
    fn output_that_fits_needs_no_prompt() {
        let mut pager = Pager::new("1\n2\n".into(), 2);
        assert_eq!(pager.next(Key::NextPage), "1\n2\n");
        assert!(pager.is_done());
    }
}
