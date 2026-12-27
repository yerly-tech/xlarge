//! A page as typst wrote it, without the words of `Rebuilt`.
//!
//! Text and pictures of the people who print stand in the file as they are: a
//! title as `(Lot 4 0 objects)`, a JPEG byte for byte, and whatever a page of
//! somebody else's PDF brought along. An object that holds such words is written
//! again so that it says the same in other bytes: its strings in hexadecimal
//! digits, the data of its stream in hexadecimal digits with the filter that
//! reads them put in front, and the text of the metadata with the letters as
//! numbers. A page
//! without such words comes back byte for byte.
//!
//! One thing cannot be said in other bytes: a name in somebody else's PDF, such
//! as a drawing that is called `/Info`. It stays, and the check of the page
//! before it goes out for signing says so.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::ops::Range;

use crate::{Rebuilt, is_delimiter, is_space};

/// The same page, where no title, no picture and no other text holds the words
/// of `Rebuilt`. Bytes that typst did not write come back as they are.
pub fn without_words(pdf: Vec<u8>) -> Vec<u8> {
    let Some(layout) = Layout::of(&pdf) else {
        return pdf;
    };
    let noisy = layout.noisy(&pdf);
    if noisy.is_empty() {
        return pdf;
    }
    layout.written(&pdf, &noisy)
}

/// Where the parts of a file of typst are: the objects one after the other, one
/// table and one trailer.
struct Layout {
    places: Vec<usize>,
    xref_at: usize,
    /// Its word.
    trailer_at: usize,
}

const ROW: usize = 20;
/// Lists and dictionaries inside each other. The check reads no deeper.
const DEEPEST: usize = 48;

impl Layout {
    fn of(pdf: &[u8]) -> Option<Self> {
        let end = pdf.strip_suffix(b"\n%%EOF")?;
        let digits = end.iter().rev().take_while(|byte| byte.is_ascii_digit());
        let digits = &end[end.len() - digits.count()..];
        let xref_at = number(digits)?;
        let rest = pdf.get(xref_at..)?.strip_prefix(b"xref\n0 ")?;
        let line = rest.iter().position(|byte| *byte == b'\n')?;
        let count = number(&rest[..line])?;
        let from = pdf.len() - rest.len() + line + 1;
        let trailer_at = from.checked_add(count.checked_mul(ROW)?)?;
        let rows = pdf.get(from..trailer_at)?.as_chunks::<ROW>().0;
        let places = rows.iter().skip(1).map(|row| number(&row[..10]));
        let places: Vec<usize> = places.collect::<Option<_>>()?;
        let is_whole = pdf[trailer_at..].starts_with(b"trailer\n")
            && places.is_sorted()
            && (1..).zip(&places).all(|(number, at)| {
                *at < xref_at && pdf[*at..].starts_with(heading(number).as_bytes())
            });
        is_whole.then_some(Self {
            places,
            xref_at,
            trailer_at,
        })
    }

    fn object(&self, index: usize) -> Range<usize> {
        self.places[index]..self.places.get(index + 1).copied().unwrap_or(self.xref_at)
    }

    /// The objects a viewer would find something in that is not there.
    fn noisy(&self, pdf: &[u8]) -> BTreeSet<usize> {
        let found = Rebuilt::read(pdf, 0..self.xref_at);
        let headings = found.headings.iter();
        let headings = headings.filter(|at| self.places.binary_search(at).is_err());
        headings
            .chain(&found.trailers)
            .chain(found.keys.iter().map(|(at, _)| at))
            .filter_map(|at| {
                self.places
                    .partition_point(|place| place <= at)
                    .checked_sub(1)
            })
            .collect()
    }

    fn written(&self, pdf: &[u8], noisy: &BTreeSet<usize>) -> Vec<u8> {
        let mut out = pdf[..self.places.first().copied().unwrap_or(self.xref_at)].to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f\r\n", self.places.len() + 1);
        for index in 0..self.places.len() {
            // Writing to a string does not fail.
            let _ = write!(table, "{:010} 00000 n\r\n", out.len());
            let object = &pdf[self.object(index)];
            match noisy.contains(&index).then(|| quiet(object)).flatten() {
                Some(quiet) => {
                    out.extend(heading(index + 1).into_bytes());
                    out.extend(quiet);
                }
                None => out.extend(object),
            }
        }
        let xref_at = out.len();
        out.extend(table.into_bytes());
        let trailer = &pdf[self.trailer_at..];
        let end = format!("startxref\n{}\n%%EOF", self.xref_at);
        out.extend(&trailer[..trailer.len() - end.len()]);
        out.extend(format!("startxref\n{xref_at}\n%%EOF").into_bytes());
        out
    }
}

fn heading(number: usize) -> String {
    format!("{number} 0 obj\n")
}

fn number(digits: &[u8]) -> Option<usize> {
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// An object behind its heading that says the same without the words, or
/// nothing where it is not written as typst writes one.
fn quiet(object: &[u8]) -> Option<Vec<u8>> {
    let heading = object.iter().position(|byte| *byte == b'\n')? + 1;
    let body = &object[heading..];
    let end = value_end(body, 0, DEEPEST)?;
    let mut value = with_plain_strings(&body[..end])?;
    let Some(data) = body[end..].strip_prefix(b"\nstream\n") else {
        value.extend(&body[end..]);
        return Some(value);
    };
    let mut entries = entries(&value)?;
    let length = number(get(&entries, b"Length")?)?;
    let (data, rest) = data.split_at_checked(length)?;
    let data = if !Rebuilt::finds_any(data) {
        data.to_vec()
    } else if get(&entries, b"Type") == Some(b"/Metadata") && get(&entries, b"Filter").is_none() {
        in_numbers(data)
    } else {
        entries = read_by_digits(entries)?;
        let mut digits = hex(data);
        digits.push(b'>');
        digits
    };
    set(&mut entries, b"Length", data.len().to_string().into_bytes());
    let mut out = b"<<".to_vec();
    for (name, value) in entries {
        out.extend([b"\n  /", &name[..], b" ", &value].concat());
    }
    out.extend(b"\n>>\nstream\n");
    out.extend(data);
    out.extend(rest);
    Some(out)
}

type Entries = Vec<(Vec<u8>, Vec<u8>)>;

fn get<'e>(entries: &'e Entries, name: &[u8]) -> Option<&'e [u8]> {
    let found = entries.iter().find(|(key, _)| key == name)?;
    (found.1 != b"null").then_some(&found.1)
}

fn set(entries: &mut Entries, name: &[u8], value: Vec<u8>) {
    entries.retain(|(key, _)| key != name);
    entries.push((name.to_vec(), value));
}

/// The names and values of a dictionary, each value as it is written.
fn entries(dict: &[u8]) -> Option<Entries> {
    let inside = dict.strip_prefix(b"<<")?.strip_suffix(b">>")?;
    let mut entries = Entries::new();
    let mut at = spaces(inside, 0);
    while at < inside.len() {
        let end = value_end(inside, at, DEEPEST).filter(|_| inside[at] == b'/')?;
        let name = inside[at + 1..end].to_vec();
        let from = spaces(inside, end);
        let end = value_end(inside, from, DEEPEST)?;
        entries.push((name, inside[from..end].to_vec()));
        at = spaces(inside, end);
    }
    Some(entries)
}

fn spaces(bytes: &[u8], at: usize) -> usize {
    let spaces = bytes[at..].iter().take_while(|byte| is_space(**byte));
    at + spaces.count()
}

/// Where the value that begins at a place ends.
fn value_end(bytes: &[u8], at: usize, deep: usize) -> Option<usize> {
    let deep = deep.checked_sub(1)?;
    let rest = bytes.get(at..)?;
    let word = |from: usize| {
        let inside = rest[from..].iter();
        let inside = inside.take_while(|byte| !is_space(**byte) && !is_delimiter(**byte));
        from + inside.count()
    };
    let length = match rest {
        [b'/', ..] => word(1),
        [b'(', ..] => return literal(bytes, at).map(|(_, end)| end),
        [b'<', b'<', ..] | [b'[', ..] => {
            let close: &[u8] = if rest[0] == b'[' { b"]" } else { b">>" };
            // The brackets of a list are one sign and those of a dictionary two.
            let mut at = spaces(bytes, at + close.len());
            while !bytes[at..].starts_with(close) {
                at = spaces(bytes, value_end(bytes, at, deep)?);
            }
            return Some(at + close.len());
        }
        [b'<', ..] => rest.iter().position(|byte| *byte == b'>')? + 1,
        _ => {
            let length = word(0);
            if length == 0 {
                return None;
            }
            // `5 0 R` is one value and three words.
            reference(rest).unwrap_or(length)
        }
    };
    Some(at + length)
}

fn reference(rest: &[u8]) -> Option<usize> {
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit());
    let digits = digits.count();
    let is_one = digits > 0 && rest[digits..].starts_with(b" 0 R");
    let end = digits + b" 0 R".len();
    let ends = rest
        .get(end)
        .is_none_or(|byte| is_space(*byte) || is_delimiter(*byte));
    (is_one && ends).then_some(end)
}

/// The bytes of a string in brackets, and where it ends.
fn literal(bytes: &[u8], at: usize) -> Option<(Vec<u8>, usize)> {
    let mut said = Vec::new();
    let mut depth = 0;
    let mut at = at;
    loop {
        let byte = *bytes.get(at)?;
        at += 1;
        match byte {
            b'(' => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((said, at));
                }
            }
            b'\\' => {
                let sign = *bytes.get(at)?;
                at += 1;
                said.push(match sign {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'(' | b')' | b'\\' => sign,
                    // typst writes all three digits.
                    b'0'..=b'7' => {
                        let code = bytes.get(at - 1..at + 2)?;
                        at += 2;
                        u8::from_str_radix(std::str::from_utf8(code).ok()?, 8).ok()?
                    }
                    _ => return None,
                });
                continue;
            }
            _ => {}
        }
        said.push(byte);
    }
}

/// A value whose strings are all written in digits.
fn with_plain_strings(value: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(value.len());
    let mut at = 0;
    while let Some(byte) = value.get(at) {
        if *byte == b'(' {
            let (said, end) = literal(value, at)?;
            out.push(b'<');
            out.extend(hex(&said));
            out.push(b'>');
            at = end;
        } else {
            out.push(*byte);
            at += 1;
        }
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let pairs = bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    pairs.map(|digit| DIGITS[usize::from(digit)]).collect()
}

/// The entries of a stream whose data is now in digits. Nothing where a filter
/// is somewhere else in the file.
fn read_by_digits(mut entries: Entries) -> Option<Entries> {
    let first = |value: Option<&[u8]>, new: &str| match value {
        None => Some(new.as_bytes().to_vec()),
        Some([b'[', rest @ ..]) => Some([b"[", new.as_bytes(), b" ", rest].concat()),
        Some(one @ [b'/' | b'<', ..]) => Some([b"[", new.as_bytes(), b" ", one, b"]"].concat()),
        Some(_) => None,
    };
    let filter = first(get(&entries, b"Filter"), "/ASCIIHexDecode")?;
    if let parameters @ Some(_) = get(&entries, b"DecodeParms") {
        let parameters = first(parameters, "null")?;
        set(&mut entries, b"DecodeParms", parameters);
    }
    set(&mut entries, b"Filter", filter);
    Some(entries)
}

/// XML where each word that is found begins with its letters as numbers. A
/// reader of the metadata reads the same: a sign that is an entity is one
/// letter, and a tag stays as it is. Words that begin inside a tag go on behind
/// it only over a line end, as behind a comment, and are broken there.
fn in_numbers(xml: &[u8]) -> Vec<u8> {
    let found = Rebuilt::read(xml, 0..xml.len());
    let keys = found.keys.iter().map(|(at, _)| *at);
    let places: BTreeSet<usize> = found
        .headings
        .into_iter()
        .chain(found.trailers)
        .chain(keys)
        .collect();
    let mut out = Vec::with_capacity(xml.len());
    let mut in_a_word = false;
    let mut broken = Broken::Not;
    let mut at = 0;
    while at < xml.len() {
        let (piece, length) = Piece::at(&xml[at..]);
        let end = at + length;
        let letter = match piece {
            Piece::Letter(letter) => letter,
            Piece::Tag => {
                in_a_word = false;
                if places.range(at..end).next().is_some() {
                    broken = Broken::BehindTheLine;
                } else if broken == Broken::Here {
                    broken = Broken::Not;
                }
                out.extend(&xml[at..end]);
                at = end;
                continue;
            }
        };
        let is_graphic = letter.is_ascii_graphic();
        let begins = places.contains(&at) || broken == Broken::Here;
        in_a_word = (in_a_word || begins) && is_graphic;
        broken = match broken {
            Broken::BehindTheLine if matches!(letter, b'\r' | b'\n') => Broken::Here,
            Broken::Here if is_graphic => Broken::Not,
            other => other,
        };
        if in_a_word {
            out.extend(format!("&#{letter};").into_bytes());
        } else {
            out.extend(&xml[at..end]);
        }
        at = end;
    }
    out
}

/// Where words that began inside a tag are broken.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Broken {
    Not,
    BehindTheLine,
    /// At the next letter.
    Here,
}

/// What XML is made of.
enum Piece {
    /// One byte of a text, or the sign an entity stands for.
    Letter(u8),
    /// A tag, a comment or anything else in angle brackets.
    Tag,
}

impl Piece {
    /// The piece `rest` begins with, and how long it is.
    fn at(rest: &[u8]) -> (Self, usize) {
        const ENTITIES: [(&[u8], u8); 5] = [
            (b"&lt;", b'<'),
            (b"&gt;", b'>'),
            (b"&amp;", b'&'),
            (b"&apos;", b'\''),
            (b"&quot;", b'"'),
        ];
        let entity = ENTITIES.iter().find(|(name, _)| rest.starts_with(name));
        if let Some((name, sign)) = entity {
            return (Self::Letter(*sign), name.len());
        }
        match rest {
            // A number is written as one already.
            [b'&', b'#', ..] => {
                let end = rest.iter().position(|byte| *byte == b';');
                (Self::Tag, end.map_or(rest.len(), |end| end + 1))
            }
            [b'<', next, ..] if next.is_ascii_alphabetic() || b"/?!_:".contains(next) => {
                (Self::Tag, tag_end(rest))
            }
            _ => (Self::Letter(rest[0]), 1),
        }
    }
}

/// How long the tag is. One that does not end goes on to the last byte.
fn tag_end(tag: &[u8]) -> usize {
    let ends: [(&[u8], &[u8]); 3] = [(b"<!--", b"-->"), (b"<![CDATA[", b"]]>"), (b"<?", b"?>")];
    if let Some((_, end)) = ends.iter().find(|(word, _)| tag.starts_with(word)) {
        let at = tag.windows(end.len()).position(|bytes| bytes == *end);
        return at.map_or(tag.len(), |at| at + end.len());
    }
    let mut quote = None;
    for (at, byte) in tag.iter().enumerate() {
        match (quote, byte) {
            (None, b'>') => return at + 1,
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            _ => {}
        }
    }
    tag.len()
}

#[cfg(test)]
mod tests;
