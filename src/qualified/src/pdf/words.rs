//! The words that hold a file together, where they do not.
//!
//! A viewer that cannot follow the cross-reference rebuilds the file: it reads
//! the bytes from the first to the last and takes everything that looks like
//! `4 0 obj` for an object and every `trailer` for a trailer. It does not
//! know that such words were inside a string, a comment or a stream. So they
//! may stand only where our own reading found that object, table or end.
//!
//! What the signer signed is read a little more kindly: a reason or a title is
//! written by people, and "waste stream" is not an object. There a word counts
//! when a viewer would take it for one, at the start of a line or behind an
//! object's two numbers. After the signature nobody writes prose, and each of
//! these words counts wherever it stands on its own.

use std::ops::Range;

use super::value::is_space;

/// The words, by their first letter.
const WORDS: &[&[u8]] = &[
    b"obj",
    b"endobj",
    b"endstream",
    b"trailer",
    b"xref",
    b"startxref",
    b"stream",
    b"%%EOF",
];

/// Whether one of the words is in `range` where none was read. `read` holds
/// the places of those that were, in their order.
pub(super) fn has_another(
    bytes: &[u8],
    range: Range<usize>,
    read: &[usize],
    after_signature: bool,
) -> bool {
    let mut read = read.iter().copied().peekable();
    let end = range.end;
    for at in range {
        if !matches!(bytes[at], b'o' | b'e' | b't' | b'x' | b's' | b'%') {
            continue;
        }
        let rest = &bytes[at..end];
        let Some(word) = WORDS.iter().find(|word| rest.starts_with(word)) else {
            continue;
        };
        while read.next_if(|known| *known < at).is_some() {}
        if read.next_if_eq(&at).is_some() {
            continue;
        }
        let place = Place { bytes, at, word };
        let counts = if after_signature {
            place.is_a_word()
        } else {
            place.is_taken_for_one()
        };
        if counts {
            return true;
        }
    }
    false
}

/// A word that was found and not read.
struct Place<'a> {
    bytes: &'a [u8],
    at: usize,
    word: &'a [u8],
}

impl Place<'_> {
    fn next(&self) -> Option<u8> {
        self.bytes.get(self.at + self.word.len()).copied()
    }

    fn follows_a_letter(&self) -> bool {
        self.at > 0 && self.bytes[self.at - 1].is_ascii_alphabetic()
    }

    /// Where the bytes before `at` begin that all pass.
    fn back(&self, at: usize, pass: impl Fn(u8) -> bool) -> usize {
        let before = self.bytes[..at].iter().rposition(|byte| !pass(*byte));
        before.map_or(0, |last| last + 1)
    }

    /// `4 0 obj`, with any spaces.
    fn has_two_numbers(&self) -> bool {
        let second_end = self.back(self.at, is_white);
        let second = self.back(second_end, |byte| byte.is_ascii_digit());
        let first_end = self.back(second, is_white);
        second < second_end
            && first_end < second
            && first_end > 0
            && self.bytes[first_end - 1].is_ascii_digit()
    }

    /// `0 obj` by itself: the first number may stand before a comment.
    fn has_a_number(&self) -> bool {
        let second_end = self.back(self.at, is_white);
        second_end < self.at
            && second_end > 0
            && self.bytes[second_end - 1].is_ascii_digit()
            && !self.next().is_some_and(|byte| byte.is_ascii_alphabetic())
    }

    /// "xrefs" is another word.
    fn goes_on(&self) -> bool {
        self.word == b"xref" && self.next().is_some_and(|byte| byte.is_ascii_alphanumeric())
    }

    fn is_a_word(&self) -> bool {
        match self.word {
            b"obj" => self.has_two_numbers() || self.has_a_number(),
            // No viewer takes the end of "upstream" for a stream.
            b"stream" | b"trailer" | b"xref" => !self.follows_a_letter() && !self.goes_on(),
            _ => true,
        }
    }

    fn is_taken_for_one(&self) -> bool {
        if self.word == b"obj" {
            return self.has_two_numbers();
        }
        let line = self.back(self.at, |byte| matches!(byte, b' ' | b'\t'));
        let begins_a_line = line == 0 || matches!(self.bytes[line - 1], b'\r' | b'\n');
        let rest = &self.bytes[self.at + self.word.len()..];
        let opens = self.word == b"trailer"
            && rest
                .iter()
                .position(|byte| !is_white(*byte))
                .is_some_and(|at| rest[at..].starts_with(b"<<"));
        begins_a_line && !self.goes_on() || opens
    }
}

/// White space for anybody: a viewer in C takes the vertical tab too.
fn is_white(byte: u8) -> bool {
    is_space(byte) || byte == 0x0b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, after_signature: bool) -> bool {
        has_another(text.as_bytes(), 0..text.len(), &[], after_signature)
    }

    #[test]
    fn a_word_counts_where_a_viewer_takes_it_for_one() {
        for text in [
            "(4 0 obj",
            "(4\t0\x0b\0obj)",
            "/4 00objective",
            "\nendobj",
            "\r  trailer",
            "x trailer << /Root 1 0 R",
            "\nstream",
            "\n%%EOF",
            "\nstartxref",
            "\nxref",
        ] {
            assert!(found(text, false), "{text:?} in a signed revision");
            assert!(found(text, true), "{text:?} after the signature");
        }
        for text in [
            "(the waste stream of a trailer)",
            "(x endobj)",
            "% 0 obj ",
            "/xref ",
            "(%%EOF)",
            "(\\nendstream)",
        ] {
            assert!(!found(text, false), "{text:?} in a signed revision");
            assert!(found(text, true), "{text:?} after the signature");
        }
        for text in [
            "(no objection to 5 objects)",
            "(upstream)",
            "/XObject",
            "/ObjStm /XRef",
            "%iText-7.2.5",
            "xrefs",
            "4 0 o\\142j",
        ] {
            assert!(!found(text, false), "{text:?} in a signed revision");
            assert!(!found(text, true), "{text:?} after the signature");
        }
    }

    #[test]
    fn a_word_that_was_read_is_no_other() {
        let text = b"4 0 obj\n<< >>\nendobj\n";
        assert!(!has_another(text, 0..text.len(), &[4, 14], true));
        assert!(has_another(text, 0..text.len(), &[4], true));
        assert!(has_another(text, 0..text.len(), &[14], true));
    }
}
