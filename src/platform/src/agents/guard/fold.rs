use std::cell::OnceCell;
use std::sync::Mutex;

use super::LEAST;

/// Is this exact known segment one of the run's, and does this match lie
/// entirely inside it?
pub(super) fn inside(allowed: &[(usize, usize)], start: usize, end: usize) -> bool {
    allowed
        .iter()
        .any(|(from, to)| *from <= start && end <= *to)
}

/// The first occurrence of a normalized value outside the known segments.
///
/// A needle of only digits is skipped when, in the original text, a digit
/// sits against the matched value with no space or separator between them.
/// Folding has already removed those, so `10 42.50` would look like `104250`
/// and the price would vanish; the check uses the raw span [`folded`] records.
/// The same digits inside a stamp or an identifier are a different number:
/// the walks' stamp is `Date.now()`, and for sixteen minutes on 2026-11-09
/// every stamp contained `4250`, the digits of the price `42.50` a quote line
/// answers. That refused the next call.
pub(super) fn first_plain(
    plain: &str,
    needle: &str,
    one_word: bool,
    allowed: &[(usize, usize)],
    raw: &str,
    at: &[usize],
) -> Option<usize> {
    if needle.is_empty() || needle.len() > plain.len() {
        return None;
    }
    let digits = needle.chars().all(|ch| ch.is_ascii_digit());
    let short = one_word && needle.len() <= SHORT_WORD;
    let map = OnceCell::new();
    // A match with no raw byte of its own is none to be skipped.
    let skipped = |start: usize, end: usize| {
        let map: &RawMap = map.get_or_init(|| RawMap::new(at, plain.len()));
        let (Some(start), Some(end)) = (map.start(start), map.end(end)) else {
            return false;
        };
        digits && digit_touches(raw, start, end) || short && joins_two_words(raw, start, end)
    };
    matches(plain, needle).find(|start| {
        let end = start + needle.len();
        !inside(allowed, *start, end) && !((digits || short) && skipped(*start, end))
    })
}

/// The longest value of one word that is not looked for across two. A longer
/// one does not come out of two neighbours by chance.
const SHORT_WORD: usize = 5;

/// Whether a value, as it was written, is one word of letters: the only kind
/// [`SHORT_WORD`] is about.
pub(super) fn one_word(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().all(char::is_alphabetic)
}

/// Whether this match is there only because folding took out what stood
/// between two words: `"load","arguments"` holds the first name `Ada`, and
/// every call after a list with an Ada in it was refused. Such a match cuts
/// a word at its start or its end. The same letters in one word are the value
/// wherever they stand in it, and so are whole pieces (`A-da`) and letters
/// written one by one (`A d a`, `A.D.A.`).
fn joins_two_words(raw: &str, start: usize, end: usize) -> bool {
    let letters = |piece: &str| piece.chars().filter(|ch| ch.is_alphanumeric()).count();
    let pieces = || raw[start..end].split(parts_words).map(letters);
    pieces().filter(|letters| *letters > 0).count() > 1
        && pieces().any(|letters| letters > 1)
        && (letter_beyond(before_escape(&raw[..start]).chars().rev())
            || letter_beyond(raw[end..].chars()))
}

/// Whether a reader sees two words where this character stands between
/// letters. What is not listed parts nothing: a combining mark (a lowercased
/// `ELİF` is `eli` and U+0307 and `f`), a soft hyphen, a zero-width space.
fn parts_words(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_ascii_punctuation()
        || matches!(ch, '«' | '»' | '·' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}')
}

/// Whether a letter or a digit is what a reader sees next, walking outward.
/// Any other character a reader sees, an emoji or an arrow too, ends the walk.
fn letter_beyond(mut chars: impl Iterator<Item = char>) -> bool {
    chars
        .find(|ch| !unseen(*ch))
        .is_some_and(char::is_alphanumeric)
}

/// The text up to a match, or nothing when it ends in a JSON escape for a
/// break: the body is read as it is sent, where a new line is a backslash and
/// an `n`, and that `n` is no letter beside the match.
fn before_escape(text: &str) -> &str {
    let Some(rest) = text.strip_suffix(['n', 'r', 't']) else {
        return text;
    };
    let slashes = rest.len() - rest.trim_end_matches('\\').len();
    if slashes % 2 == 1 { "" } else { text }
}

/// The characters a reader does not see beside a letter: combining marks,
/// format characters and variation selectors.
fn unseen(ch: char) -> bool {
    matches!(
        ch,
        '\u{ad}'
            | '\u{300}'..='\u{36f}'
            | '\u{61c}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{fe20}'..='\u{fe2f}'
            | '\u{feff}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

/// Whether a digit in the original text sits against this folded span.
///
/// [`folded`] maps each raw byte to its place in the folded text. The span
/// runs from the first of those bytes to the last, so a separator a person
/// wrote inside the value (`42.50`) stays inside and the characters just
/// outside are judged on the original. Letters do not end an identifier:
/// a digit with only letters between it and the value still sits against it
/// (`01M70TQ4250AA`). A space or any other separator does end it (`10 42.50`,
/// `42.50/kg`), and the price is still found.
fn digit_touches(raw: &str, start: usize, end: usize) -> bool {
    digit_beyond(raw[..start].chars().rev()) || digit_beyond(raw[end..].chars())
}

/// Every place a folded value stands at, also one that begins inside the one
/// before: `ad Ada` holds `ad A` and, from its last letter on, the name. Both
/// texts are folded, so ASCII.
pub(crate) fn matches<'a>(plain: &'a str, needle: &'a str) -> impl Iterator<Item = usize> + 'a {
    let mut from = 0;
    std::iter::from_fn(move || {
        if needle.is_empty() {
            return None;
        }
        let found = from + plain.get(from..)?.find(needle)?;
        from = found + 1;
        Some(found)
    })
}

/// The raw span of each folded byte, so a match in the folded text can become
/// the person's original spelling. Bytes that folding dropped inside a match stay
/// inside its span.
pub(crate) struct RawMap {
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl RawMap {
    pub(crate) fn new(at: &[usize], len: usize) -> Self {
        let mut starts = vec![usize::MAX; len];
        let mut ends = vec![0; len];
        for (raw, folded) in at.iter().enumerate() {
            if *folded == usize::MAX || *folded >= len {
                continue;
            }
            starts[*folded] = starts[*folded].min(raw);
            ends[*folded] = ends[*folded].max(raw + 1);
        }
        Self { starts, ends }
    }

    pub(crate) fn start(&self, folded: usize) -> Option<usize> {
        self.starts
            .get(folded)
            .copied()
            .filter(|at| *at != usize::MAX)
    }

    pub(crate) fn end(&self, folded_end: usize) -> Option<usize> {
        folded_end
            .checked_sub(1)
            .and_then(|last| self.ends.get(last))
            .copied()
            .filter(|at| *at != 0)
    }
}

/// A digit reached by walking outward through letters only. A space, a
/// separator or the end of the text means this side does not touch.
fn digit_beyond(chars: impl Iterator<Item = char>) -> bool {
    for ch in chars {
        if ch.is_ascii_digit() {
            return true;
        }
        if !ch.is_alphabetic() {
            return false;
        }
    }
    false
}

/// Whether a raw pattern found at `start..end` lies inside known text, mapped
/// through the normalization.
pub(super) fn allowed_by_raw(
    at: &[usize],
    start: usize,
    end: usize,
    allowed: &[(usize, usize)],
) -> bool {
    if at.is_empty() {
        return false;
    }
    let first = at.get(start).copied().unwrap_or(usize::MAX);
    let last = at.get(end.saturating_sub(1)).copied().unwrap_or(usize::MAX);
    if first == usize::MAX || last == usize::MAX {
        return false;
    }
    inside(allowed, first, last + 1)
}

/// The byte ranges of the words in a text: runs of letters and digits.
pub(super) fn words(text: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, ch) in text.char_indices() {
        if ch.is_alphanumeric() {
            start.get_or_insert(at);
        } else if let Some(from) = start.take() {
            found.push((from, &text[from..at]));
        }
    }
    if let Some(from) = start {
        found.push((from, &text[from..]));
    }
    found
}

/// A provider's tool-call id: letters, digits, `_` and `-`, at most 64 of
/// them. A provider generates one; anything else is not an id this product
/// exempts, whatever a model put there.
pub(super) fn provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// A text and its JSON-escaped shape, folded for matching.
pub(super) fn variants(text: &str) -> Vec<String> {
    let escaped = text
        .replace('\n', "n")
        .replace('\r', "r")
        .replace('\t', "t");
    let mut out = Vec::new();
    for one in [text, escaped.as_str()] {
        let one = normalized(one);
        if !one.is_empty() && !out.iter().any(|had| had == &one) {
            out.push(one);
        }
    }
    out
}

/// Add a text and its JSON-escaped shape to one of a run's exact lists.
pub(super) fn add_variants(list: &Mutex<Vec<String>>, text: &str) {
    let found = variants(text);
    if found.is_empty() {
        return;
    }
    if let Ok(mut known) = list.lock() {
        for one in found {
            if !known.iter().any(|had| had == &one) {
                known.push(one);
            }
        }
    }
}

/// Fold text the way this guard matches: Turkish case first, Turkish letters
/// to ASCII, then only ASCII letters and digits kept.
pub fn normalized(text: &str) -> String {
    folded(text).0
}

/// The same, with the raw byte of each contributing character mapped to its
/// place in the folded text. Used to know where a pattern found in the raw
/// payload sits after folding.
pub(crate) fn folded(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut at = vec![usize::MAX; text.len()];
    for (index, ch) in text.char_indices() {
        // turkish-on-purpose: the letter whose fold the mapping is about.
        // The raw character's width, not the folded one: `ı` is two bytes and
        // folds to one `i`, and every raw byte it occupies must point at that
        // one folded position (a name's end was a byte inside the letter).
        let width = ch.len_utf8();
        let keep = |ch: char, out: &mut String, at: &mut [usize]| {
            let first = out.len();
            out.push(ch);
            for slot in at.iter_mut().skip(index).take(width) {
                *slot = first;
            }
        };
        // turkish-on-purpose: these are the letters the Turkish fold is about.
        match ch {
            'İ' | 'I' | 'i' | 'ı' => keep('i', &mut out, &mut at),
            'Ç' | 'ç' => keep('c', &mut out, &mut at),
            'Ğ' | 'ğ' => keep('g', &mut out, &mut at),
            'Ö' | 'ö' => keep('o', &mut out, &mut at),
            'Ş' | 'ş' => keep('s', &mut out, &mut at),
            'Ü' | 'ü' => keep('u', &mut out, &mut at),
            _ => {
                for low in ch.to_lowercase() {
                    if low.is_ascii_alphanumeric() {
                        keep(low, &mut out, &mut at);
                    }
                }
            }
        }
    }
    (out, at)
}

/// The normalized form of a value, or nothing when it is too short to matter.
pub fn value_of(text: &str) -> Option<String> {
    let text = normalized(text);
    (text.len() >= LEAST).then_some(text)
}
