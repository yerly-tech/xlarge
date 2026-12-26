//! The file as a viewer reads it that cannot follow the cross-reference.
//!
//! Such a viewer goes through the bytes from the first to the last. It takes
//! every `4 0 obj` for an object, opens every stream that calls itself an
//! object stream for the objects inside, whoever refers to it, and takes the
//! last `/Root 1 0 R` for the place where the document begins. It cannot tell
//! that such words were in a string, a comment or a stream. This finds what
//! any of three viewers would find: Poppler 26.12.0 (`XRef::constructXRef`),
//! pdf.js 4.10.38 (`XRef.indexObjects`) and MuPDF 1.28.2 (`pdf_repair_xref`).
//! `file` then holds it against its own reading.

use std::ops::Range;

use super::file::Object;
use super::value::{Value, get, is_delimiter, is_space};

/// What a dictionary has that says where a document begins or how it opens.
/// MuPDF takes one that has it for a trailer without the word.
pub(super) const TRAILER_KEYS: [&str; 3] = ["Root", "Encrypt", "Info"];
const PACKED: &str = "ObjStm";

/// The places of what a viewer would take, in the order of the file.
#[derive(Default)]
pub(super) struct Rebuilt {
    /// The first digit of each `4 0 obj`.
    pub(super) headings: Vec<usize>,
    /// Each `trailer` with a dictionary behind it.
    pub(super) trailers: Vec<usize>,
    /// Each trailer key with a value that a trailer may have.
    pub(super) keys: Vec<(usize, &'static str)>,
    /// Each name of an object stream.
    pub(super) packed: Vec<usize>,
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
    pub(super) fn read(bytes: &[u8], range: Range<usize>) -> Self {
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
        found.packed.reverse();
        found
    }

    fn name(&mut self, at: usize, name: &[u8], behind: Ahead) {
        if spells(name, PACKED) {
            self.packed.push(at);
        }
        if matches!(behind, Ahead::Reference | Ahead::Dictionary)
            && let Some(key) = TRAILER_KEYS.iter().find(|key| spells(name, key))
        {
            self.keys.push((at, key));
        }
    }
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

/// Whether some viewer takes this object for what holds the file together,
/// though our reading does not. pdf.js asks a cross-reference for no type,
/// and MuPDF asks one for no stream.
pub(super) fn poses(object: &Object, is_root: bool) -> bool {
    let Some(dict) = object.value.as_dict() else {
        return false;
    };
    let has = |name| get(dict, name).is_some();
    let is = |name| get(dict, "Type").is_some_and(|kind: &Value| kind.is_name(name));
    let is_stream = object.data.is_some();
    is("XRef")
        || is(PACKED)
        || is("Catalog") && !is_root
        || has("Root")
        || is_stream && (has("W") || has("N") && has("First"))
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
        let packed = |text: &str| Rebuilt::read(text.as_bytes(), 0..text.len()).packed;
        assert_eq!(packed("<< /Type/Obj#53tm /ObjStms 1"), vec![8]);
    }
}
