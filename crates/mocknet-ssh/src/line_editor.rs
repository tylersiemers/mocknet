//! Turns the bytes a client types into command lines and echo.

use mocknet_core::Key;

const MAX_LINE: usize = 1024;

const CTRL_C: u8 = 0x03;
const BELL: u8 = 0x07;
const BACKSPACE: u8 = 0x08;
const CTRL_U: u8 = 0x15;
const ESCAPE: u8 = 0x1b;
const DELETE: u8 = 0x7f;

/// Moves the cursor back over one character and erases it.
const ERASE: &[u8] = b"\x08 \x08";

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The client finished a line.
    Line(String),
    /// The client pressed Ctrl-C; the line so far is discarded.
    Interrupt,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Escape {
    #[default]
    None,
    /// Just after ESC.
    Started,
    /// Inside a sequence such as an arrow key, `ESC [ A`.
    Sequence,
}

#[derive(Debug, Default)]
pub struct LineEditor {
    line: String,
    after_cr: bool,
    escape: Escape,
}

impl LineEditor {
    /// Handles one byte, appending whatever the client should see to `echo`.
    pub fn feed(&mut self, byte: u8, echo: &mut Vec<u8>) -> Option<Event> {
        let after_cr = std::mem::take(&mut self.after_cr);
        if self.skip_escape(byte) {
            return None;
        }
        match byte {
            // CR LF is one line ending, even when split across packets.
            b'\n' if after_cr => {}
            b'\r' | b'\n' => {
                self.after_cr = byte == b'\r';
                echo.extend_from_slice(b"\r\n");
                return Some(Event::Line(std::mem::take(&mut self.line)));
            }
            CTRL_C => {
                self.line.clear();
                echo.extend_from_slice(b"\r\n");
                return Some(Event::Interrupt);
            }
            BACKSPACE | DELETE => {
                if self.line.pop().is_some() {
                    echo.extend_from_slice(ERASE);
                }
            }
            CTRL_U => {
                echo.extend_from_slice(&ERASE.repeat(self.line.len()));
                self.line.clear();
            }
            b' '..=b'~' if self.line.len() < MAX_LINE => {
                self.line.push(char::from(byte));
                echo.push(byte);
            }
            b' '..=b'~' => echo.push(BELL),
            // Tab, other control characters and non-ASCII bytes are ignored.
            _ => {}
        }
        None
    }

    /// Handles one byte typed at the paging prompt, which is not echoed.
    pub fn feed_key(&mut self, byte: u8) -> Option<Key> {
        let after_cr = std::mem::take(&mut self.after_cr);
        if self.skip_escape(byte) {
            return None;
        }
        match byte {
            // The rest of the CR LF that ended the command or the last key.
            b'\n' if after_cr => None,
            b'\r' | b'\n' => {
                self.after_cr = byte == b'\r';
                Some(Key::NextLine)
            }
            b'q' | b'Q' | CTRL_C => Some(Key::Quit),
            _ => Some(Key::NextPage),
        }
    }

    /// Takes the unfinished line, for a client that hangs up without a newline.
    pub fn take_partial(&mut self) -> Option<String> {
        Some(std::mem::take(&mut self.line)).filter(|line| !line.is_empty())
    }

    /// Swallows escape sequences, so arrow keys do not end up in the command.
    fn skip_escape(&mut self, byte: u8) -> bool {
        let (next, skip) = match (self.escape, byte) {
            (_, ESCAPE) => (Escape::Started, true),
            (Escape::Started, b'[' | b'O') => (Escape::Sequence, true),
            (Escape::Sequence, b' '..=b'?') => (Escape::Sequence, true),
            (Escape::Sequence, b'@'..=b'~') => (Escape::None, true),
            // Anything else ends the sequence and is handled normally.
            _ => (Escape::None, false),
        };
        self.escape = next;
        skip
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(input: &[u8]) -> (Vec<Event>, String) {
        let mut editor = LineEditor::default();
        let mut echo = Vec::new();
        let events = input
            .iter()
            .filter_map(|byte| editor.feed(*byte, &mut echo))
            .collect();
        (events, String::from_utf8(echo).unwrap())
    }

    fn lines(input: &[u8]) -> Vec<String> {
        feed(input)
            .0
            .into_iter()
            .map(|event| match event {
                Event::Line(line) => line,
                Event::Interrupt => "^C".into(),
            })
            .collect()
    }

    #[test]
    fn every_line_ending_counts_once() {
        assert_eq!(lines(b"a\rb\nc\r\nd\r"), ["a", "b", "c", "d"]);
        assert_eq!(lines(b"\r\r\n\n"), ["", "", ""]);
    }

    #[test]
    fn input_is_echoed_with_crlf() {
        assert_eq!(feed(b"show\n").1, "show\r\n");
    }

    #[test]
    fn backspace_and_delete_erase_one_character() {
        assert_eq!(lines(b"shox\x08w\x7fw\r"), ["show"]);
        assert_eq!(feed(b"ab\x7f").1, "ab\x08 \x08");
        assert_eq!(feed(b"\x7f").1, "", "nothing to erase, nothing echoed");
    }

    #[test]
    fn ctrl_c_and_ctrl_u_discard_the_line() {
        assert_eq!(lines(b"junk\x03ok\r"), ["^C", "ok"]);
        assert_eq!(lines(b"junk\x15ok\r"), ["ok"]);
    }

    #[test]
    fn arrow_keys_and_control_bytes_are_ignored() {
        assert_eq!(lines(b"a\x1b[Ab\x1bOBc\x1b[1;5Cd\t\x00\xff\r"), ["abcd"]);
    }

    #[test]
    fn long_lines_are_bounded() {
        let mut input = vec![b'x'; MAX_LINE + 10];
        input.push(b'\r');
        let (events, echo) = feed(&input);
        assert_eq!(events, [Event::Line("x".repeat(MAX_LINE))]);
        assert!(echo.contains('\x07'));
    }

    #[test]
    fn paging_keys() {
        let mut editor = LineEditor::default();
        editor.feed(b'\r', &mut Vec::new());
        let keys: Vec<_> = b"\n \r\n\n\x1b[Bqx\x03"
            .iter()
            .filter_map(|byte| editor.feed_key(*byte))
            .collect();
        let (page, line, quit) = (Key::NextPage, Key::NextLine, Key::Quit);
        assert_eq!(keys, [page, line, line, quit, page, quit]);
    }

    #[test]
    fn partial_line_can_be_taken() {
        let mut editor = LineEditor::default();
        editor.feed(b'x', &mut Vec::new());
        assert_eq!(editor.take_partial().as_deref(), Some("x"));
        assert_eq!(editor.take_partial(), None);
    }
}
