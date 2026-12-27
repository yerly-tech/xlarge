//! The words in a PDF that a viewer takes for the file itself.
//!
//! A viewer that cannot follow the cross-reference goes through the bytes from
//! the first to the last. It takes every `4 0 obj` for an object, opens every
//! stream that calls itself an object stream, and takes the last `/Root 1 0 R`
//! for the place where the document begins. It cannot tell that such words were
//! in a string, a comment or a stream. `Rebuilt` finds what any of three
//! viewers would find: Poppler 26.12.0 (`XRef::constructXRef`), pdf.js 4.10.38
//! (`XRef.indexObjects`) and MuPDF 1.28.2 (`pdf_repair_xref`).
//!
//! Two sides use it, and so it is a crate of its own that needs no other. The
//! check of a signed file (`xlarge-qualified`) refuses a page where these words
//! stand in a title or a picture. The printer (`xlarge_platform::report`)
//! writes no such page: `without_words` says the same title and the same
//! picture in other bytes.

mod write;

use std::ops::Range;

pub use write::without_words;

/// What a dictionary has that says where a document begins or how it opens.
/// MuPDF takes one that has it for a trailer without the word.
pub const TRAILER_KEYS: [&str; 3] = ["Root", "Encrypt", "Info"];

/// The places of what a viewer would take, in the order of the file.
#[derive(Debug, Default)]
pub struct Rebuilt {
    /// The first digit of each `4 0 obj`.
    pub headings: Vec<usize>,
    /// Each `trailer` with a dictionary behind it.
    pub trailers: Vec<usize>,
    /// Each trailer key with a value that a trailer may have.
    pub keys: Vec<(usize, &'static str)>,
}

/// What comes next at some place, behind any spaces and comments.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ahead {
    Other,
    /// `obj`, also as the beginning of a longer word.
    Obj,
    /// `0 obj`
    HalfHeading,
    /// `4 0 obj`
    Heading,
    /// `R`
    R,
    /// `0 R`
    HalfReference,
    /// `4 0 R`
    Reference,
    /// `<<`
    Dictionary,
}

impl Ahead {
    fn behind_a_number(self) -> Self {
        match self {
            Self::Obj => Self::HalfHeading,
            Self::HalfHeading => Self::Heading,
            Self::R => Self::HalfReference,
            Self::HalfReference => Self::Reference,
            _ => Self::Other,
        }
    }
}

impl Rebuilt {
    /// One pass from the end to the beginning, so that what follows a comment
    /// is known when the comment is met.
    pub fn read(bytes: &[u8], range: Range<usize>) -> Self {
        let bytes = &bytes[..range.end];
        let mut found = Self::default();
        let mut ahead = Ahead::Other;
        // The same behind the next line end, and behind the word we are in.
        let mut next_line = Ahead::Other;
        let mut behind = Ahead::Other;
        let mut word_end = range.end;
        for at in range.clone().rev() {
            let byte = bytes[at];
            if is_white(byte) {
                if matches!(byte, b'\r' | b'\n') {
                    next_line = ahead;
                }
                continue;
            }
            let next = bytes.get(at + 1).copied().unwrap_or(b' ');
            if !is_delimiter(byte) && !is_in_a_word(next) {
                behind = ahead;
                word_end = at + 1;
            }
            ahead = match byte {
                b'0'..=b'9' => {
                    if !next.is_ascii_digit() {
                        ahead = ahead.behind_a_number();
                    }
                    let begins = at == range.start || !bytes[at - 1].is_ascii_digit();
                    if ahead == Ahead::Heading && begins {
                        found.headings.push(at);
                    }
                    ahead
                }
                b'%' => next_line,
                b'<' if next == b'<' => Ahead::Dictionary,
                b'R' => Ahead::R,
                b'o' if bytes[at..].starts_with(b"obj") => Ahead::Obj,
                b't' if behind == Ahead::Dictionary && bytes[at..].starts_with(b"trailer") => {
                    found.trailers.push(at);
                    Ahead::Other
                }
                b'/' if is_in_a_word(next) => {
                    found.name(at, &bytes[at + 1..word_end], behind);
                    Ahead::Other
                }
                _ => Ahead::Other,
            };
        }
        found.headings.reverse();
        found.trailers.reverse();
        found.keys.reverse();
        found
    }

    /// Whether there is anything to find in them, a picture or a text for
    /// instance.
    pub fn finds_any(bytes: &[u8]) -> bool {
        let found = Self::read(bytes, 0..bytes.len());
        !(found.headings.is_empty() && found.trailers.is_empty() && found.keys.is_empty())
    }

    fn name(&mut self, at: usize, name: &[u8], behind: Ahead) {
        if matches!(behind, Ahead::Reference | Ahead::Dictionary)
            && let Some(key) = TRAILER_KEYS.iter().find(|key| spells(name, key))
        {
            self.keys.push((at, key));
        }
    }
}

/// White space in a PDF.
pub fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

pub fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// White space for anybody: a viewer in C takes the vertical tab too.
fn is_white(byte: u8) -> bool {
    is_space(byte) || byte == 0x0b
}

fn is_in_a_word(byte: u8) -> bool {
    !is_white(byte) && !is_delimiter(byte)
}

/// Whether a name as it is written, `/R#6fot`, is this one.
fn spells(name: &[u8], word: &str) -> bool {
    let mut rest = name;
    for letter in word.bytes() {
        rest = match rest {
            [b'#', high, low, rest @ ..] => {
                let code = [*high, *low];
                let code = std::str::from_utf8(&code).unwrap_or_default();
                if u8::from_str_radix(code, 16) != Ok(letter) {
                    return false;
                }
                rest
            }
            [first, rest @ ..] if *first == letter => rest,
            _ => return false,
        };
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headings(text: &str) -> Vec<usize> {
        Rebuilt::read(text.as_bytes(), 0..text.len()).headings
    }

    #[test]
    fn an_object_is_found_wherever_a_viewer_finds_one() {
        for (text, places) in [
            ("4 0 obj", vec![0]),
            ("(4 0 obj", vec![1]),
            ("(4\t0\x0b\0obj)", vec![1]),
            ("/4 00objective", vec![1]),
            ("x14 0 obj", vec![1]),
            ("4 0%c\nobj", vec![0]),
            ("4%c\r%0 5\n0 %\n\n obj", vec![0, 7]),
            ("5 0 %0\nobj", vec![0]),
            ("7 % 4\n0 obj", vec![0, 4]),
            ("1 2 3 obj 4 5 obj", vec![2, 10]),
            ("123\n%%EOF\n5 0 obj", vec![10]),
        ] {
            assert_eq!(headings(text), places, "{text:?}");
        }
        for text in [
            "(no objection to 5 objects)",
            "(50 objects)",
            "4 0 o\\142j",
            "4 0 endobj",
            "4 0. obj",
            "4 (0) obj",
            "% 4 0\nobjx 0",
        ] {
            let expected: Vec<usize> = if text.starts_with('%') {
                vec![2]
            } else {
                vec![]
            };
            assert_eq!(headings(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_trailer_is_found_with_its_word_and_without() {
        let found = |text: &str| {
            let found = Rebuilt::read(text.as_bytes(), 0..text.len());
            (found.trailers, found.keys)
        };
        assert_eq!(
            found("x trailer%c\n<< /Root 1 0 R /Size 5 /Info%\n2 0 R >>"),
            (vec![2], vec![(15, "Root"), (35, "Info")])
        );
        assert_eq!(found("<</R#6Fot<<>>"), (vec![], vec![(2, "Root")]));
        assert_eq!(found("/Encrypt 5 0 R"), (vec![], vec![(0, "Encrypt")]));
        for text in [
            "a trailer of waste",
            "http://ca.example/Root/list.crl",
            "http://ca.example/Root 2 CA",
            "/Roots 1 0 R",
            "/Root/Info",
            "/Root (1 0 R)",
        ] {
            assert_eq!(found(text), (vec![], vec![]), "{text:?}");
        }
    }
}
