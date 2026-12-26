//! PDF values, read as hostile input.
//!
//! One reader for every value a loaded file adds. Nesting and the number of
//! values are bounded, a key that appears twice is refused, and a value has
//! one form after it is read, so two spellings of one value compare equal.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut, Range};
use std::rc::Rc;

pub(crate) use xlarge_pdf_words::{is_delimiter, is_space};

use crate::work::VALUE;

/// Lists and dictionaries inside each other. Real files stay under ten.
const MAX_DEPTH: usize = 48;
/// Values in one object.
const MAX_VALUES: usize = 1_000_000;
/// The longest string. A signature with the lists it was checked against runs
/// to a few megabytes.
const MAX_TEXT: usize = 8 * 1024 * 1024;

/// The value could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Broken;

/// A part of a value that is not copied when the value is: a revision looks at
/// what the one before had, and what stayed the same is one thing. It copies
/// itself when somebody writes to it, and two of the same thing are equal
/// without a look inside.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Shared<T>(Rc<T>);

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Rc::make_mut(&mut self.0)
    }
}

impl<T> From<T> for Shared<T> {
    fn from(inside: T) -> Self {
        Self(Rc::new(inside))
    }
}

impl<T: Clone + IntoIterator> IntoIterator for Shared<T> {
    type Item = T::Item;
    type IntoIter = T::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        Rc::unwrap_or_clone(self.0).into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Shared<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.0.as_ref().into_iter()
    }
}

pub(crate) type Dict = Shared<BTreeMap<Vec<u8>, Value>>;
pub(crate) type List = Shared<Vec<Value>>;

impl Dict {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

/// Where the value that has to be known by its place, the contents of a
/// signature, sits in the file.
pub(crate) type Places = BTreeMap<Vec<u8>, Range<usize>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(Number),
    Text(Shared<Vec<u8>>),
    Name(Vec<u8>),
    List(List),
    Dict(Dict),
    /// `4 0 R`. A reference with another second number leads nowhere: nothing
    /// here has one.
    Ref(u32),
}

/// A number in one spelling: `1.50` and `+1.5` are both `1.5`.
///
/// `2` and `2.0` are two things. A viewer that wants a whole number, for the
/// width of a picture, the turn of a page or the flags of a note, finds none in
/// `2.0` and goes on without it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Number {
    text: String,
    is_whole: bool,
}

/// The rectangles of pages and notes. Their sides may be fractions, so there
/// every reader takes `200` and `200.0` for the same.
const RECTANGLES: &[&[u8]] = &[
    b"MediaBox",
    b"CropBox",
    b"BleedBox",
    b"TrimBox",
    b"ArtBox",
    b"Rect",
    b"BBox",
];

/// What a thing is. Behind a reference one reader looks it up and another goes
/// on without, so it is written in its place or the file is refused.
const KINDS: &[&[u8]] = &[b"Type", b"Subtype", b"FT", b"SubFilter", b"Ff", b"SigFlags"];

/// Forget how the sides of a rectangle were written.
fn as_sides(name: &[u8], value: &mut Value) {
    if RECTANGLES.contains(&name)
        && let Value::List(sides) = value
    {
        for side in sides.iter_mut() {
            if let Value::Number(number) = side {
                number.is_whole = !number.text.contains('.');
            }
        }
    }
}

impl Value {
    pub(crate) fn name(text: &str) -> Self {
        Self::Name(text.as_bytes().to_vec())
    }

    pub(crate) fn number(value: usize) -> Self {
        Self::Number(Number {
            text: value.to_string(),
            is_whole: true,
        })
    }

    pub(crate) fn as_dict(&self) -> Option<&Dict> {
        match self {
            Self::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    /// What looking at this value alone costs, and not into what it holds.
    pub(crate) fn width(&self) -> usize {
        match self {
            Self::List(list) => 1 + list.len(),
            Self::Dict(dict) => 1 + dict.len(),
            _ => 1,
        }
    }

    pub(crate) fn as_list(&self) -> Option<&[Value]> {
        match self {
            Self::List(list) => Some(list),
            _ => None,
        }
    }

    pub(crate) fn as_ref(&self) -> Option<u32> {
        match self {
            Self::Ref(number) => Some(*number),
            _ => None,
        }
    }

    pub(crate) fn as_usize(&self) -> Option<usize> {
        match self {
            Self::Number(number) if number.is_whole => number.text.parse().ok(),
            _ => None,
        }
    }

    /// The digits before and behind the point of a number that is not below
    /// nought, without the noughts that say nothing: `1`, `1.0` and `01.` are
    /// the same.
    pub(crate) fn as_digits(&self) -> Option<(&str, &str)> {
        let Self::Number(number) = self else {
            return None;
        };
        let text = number.text.strip_prefix('+').unwrap_or(&number.text);
        let (whole, part) = text.split_once('.').unwrap_or((text, ""));
        let mut digits = whole.bytes().chain(part.bytes()).peekable();
        let is_one = digits.peek().is_some() && digits.all(|byte| byte.is_ascii_digit());
        is_one.then(|| (whole.trim_start_matches('0'), part.trim_end_matches('0')))
    }

    pub(crate) fn is_name(&self, text: &str) -> bool {
        matches!(self, Self::Name(name) if name == text.as_bytes())
    }

    /// How much there is to look at, in values. A string costs its bytes.
    pub(crate) fn size(&self) -> usize {
        match self {
            Self::List(list) => 1 + list.iter().map(Self::size).sum::<usize>(),
            Self::Dict(dict) => 1 + dict.values().map(Self::size).sum::<usize>(),
            Self::Text(bytes) => 1 + bytes.len() / VALUE as usize,
            Self::Name(name) => 1 + name.len() / VALUE as usize,
            _ => 1,
        }
    }

    /// The number of every object this value refers to, however deep.
    pub(crate) fn refs(&self, out: &mut Vec<u32>) {
        match self {
            Self::Ref(number) => out.push(*number),
            Self::List(list) => list.iter().for_each(|item| item.refs(out)),
            Self::Dict(dict) => dict.values().for_each(|item| item.refs(out)),
            _ => {}
        }
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Null => out.extend(b"null"),
            Self::Bool(true) => out.extend(b"true"),
            Self::Bool(false) => out.extend(b"false"),
            Self::Number(number) => {
                out.extend(number.text.as_bytes());
                if !number.is_whole && !number.text.contains('.') {
                    out.extend(b".0");
                }
            }
            Self::Text(bytes) => {
                out.push(b'<');
                out.extend(hex::encode(bytes.as_slice()).into_bytes());
                out.push(b'>');
            }
            Self::Name(name) => write_name(name, out),
            Self::List(list) => {
                out.push(b'[');
                for (index, item) in list.iter().enumerate() {
                    if index > 0 {
                        out.push(b' ');
                    }
                    item.write(out);
                }
                out.push(b']');
            }
            Self::Dict(dict) => {
                out.extend(b"<<");
                for (name, item) in dict {
                    out.push(b' ');
                    write_name(name, out);
                    out.push(b' ');
                    item.write(out);
                }
                out.extend(b" >>");
            }
            Self::Ref(number) => out.extend(format!("{number} 0 R").into_bytes()),
        }
    }
}

/// A dictionary as this crate writes it.
#[cfg(test)]
pub(crate) fn write_dict(dict: &Dict, out: &mut Vec<u8>) {
    Value::Dict(dict.clone()).write(out);
}

fn write_name(name: &[u8], out: &mut Vec<u8>) {
    out.push(b'/');
    for byte in name {
        if byte.is_ascii_graphic() && !is_delimiter(*byte) && *byte != b'#' {
            out.push(*byte);
        } else {
            out.extend(format!("#{byte:02X}").into_bytes());
        }
    }
}

pub(crate) fn get<'a>(dict: &'a Dict, name: &str) -> Option<&'a Value> {
    dict.get(name.as_bytes())
}

/// A cursor over the bytes of a file.
pub(crate) struct Reader<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) at: usize,
    /// Values that may be read, and how many of them are left.
    given: usize,
    left: usize,
    /// The most spaces in one place. A reader that has it takes no comment.
    most: Option<usize>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8], at: usize) -> Self {
        Self {
            bytes,
            // An offset past the end reads as the end.
            at: at.min(bytes.len()),
            given: MAX_VALUES,
            left: MAX_VALUES,
            most: None,
        }
    }

    /// Between two values take at most so many spaces, and nothing else.
    pub(crate) fn with_spaces(self, most: usize) -> Self {
        Self {
            most: Some(most),
            ..self
        }
    }

    /// A reader of at most so many values, which are counted in `left`.
    pub(crate) fn limited(bytes: &'a [u8], at: usize, left: &Cell<usize>) -> Self {
        let given = left.get().min(MAX_VALUES);
        Self {
            given,
            left: given,
            ..Self::new(bytes, at)
        }
    }

    /// How many values were read.
    pub(crate) fn spent(&self) -> usize {
        self.given - self.left
    }

    /// Count what `limited` read.
    pub(crate) fn settle(&self, left: &Cell<usize>) {
        left.set(left.get().saturating_sub(self.spent()));
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    pub(crate) fn starts_with(&self, word: &[u8]) -> bool {
        self.bytes
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(word))
    }

    /// Skip spaces only.
    pub(crate) fn spaces(&mut self) {
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
    }

    /// Skip spaces and comments, or only as many spaces as this reader takes.
    pub(crate) fn gap(&mut self) {
        if let Some(most) = self.most {
            let end = self.at.saturating_add(most);
            while self.at < end && self.peek().is_some_and(is_space) {
                self.at += 1;
            }
            return;
        }
        loop {
            self.spaces();
            if self.peek() != Some(b'%') {
                return;
            }
            self.comment();
        }
    }

    pub(crate) fn comment(&mut self) {
        while self
            .peek()
            .is_some_and(|byte| byte != b'\n' && byte != b'\r')
        {
            self.at += 1;
        }
    }

    /// Read `word`, which must end where a word ends.
    pub(crate) fn word(&mut self, word: &[u8]) -> Result<(), Broken> {
        if !self.starts_with(word) {
            return Err(Broken);
        }
        let end = self.at + word.len();
        if self
            .bytes
            .get(end)
            .is_some_and(|byte| !is_space(*byte) && !is_delimiter(*byte))
        {
            return Err(Broken);
        }
        self.at = end;
        Ok(())
    }

    /// A plain unsigned number of at most ten digits.
    pub(crate) fn digits(&mut self) -> Result<usize, Broken> {
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        let text = &self.bytes[start..self.at];
        if text.is_empty() || text.len() > 10 {
            return Err(Broken);
        }
        std::str::from_utf8(text)
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or(Broken)
    }

    pub(crate) fn value(&mut self) -> Result<Value, Broken> {
        self.nested(0, &mut None)
    }

    /// A dictionary, and where the contents of a signature sit in the file.
    pub(crate) fn placed_dict(&mut self) -> Result<(Value, Places), Broken> {
        let mut places = Some(BTreeMap::new());
        let value = self.nested(0, &mut places)?;
        Ok((value, places.unwrap_or_default()))
    }

    fn nested(&mut self, depth: usize, places: &mut Option<Places>) -> Result<Value, Broken> {
        self.left = self.left.checked_sub(1).ok_or(Broken)?;
        if depth > MAX_DEPTH {
            return Err(Broken);
        }
        self.gap();
        match self.peek().ok_or(Broken)? {
            b'<' if self.starts_with(b"<<") => {
                self.at += 2;
                let mut dict = BTreeMap::new();
                loop {
                    self.gap();
                    if self.starts_with(b">>") {
                        self.at += 2;
                        // A null entry is the same as no entry.
                        dict.retain(|_, value| *value != Value::Null);
                        return Ok(Value::Dict(dict.into()));
                    }
                    let name = self.name()?;
                    self.gap();
                    let start = self.at;
                    let mut value = self.nested(depth + 1, &mut None)?;
                    as_sides(&name, &mut value);
                    if let Some(places) = places
                        && name == b"Contents"
                    {
                        places.insert(name.clone(), start..self.at);
                    }
                    let is_led = matches!(value, Value::Ref(_)) && KINDS.contains(&&name[..]);
                    if is_led || dict.insert(name, value).is_some() {
                        return Err(Broken);
                    }
                }
            }
            b'<' => self.hex_text(),
            b'(' => self.text(),
            b'/' => self.name().map(Value::Name),
            b'[' => {
                self.at += 1;
                let mut list = Vec::new();
                loop {
                    self.gap();
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        return Ok(Value::List(list.into()));
                    }
                    list.push(self.nested(depth + 1, &mut None)?);
                }
            }
            b't' => self.word(b"true").map(|()| Value::Bool(true)),
            b'f' => self.word(b"false").map(|()| Value::Bool(false)),
            b'n' => self.word(b"null").map(|()| Value::Null),
            _ => self.number(),
        }
    }

    pub(super) fn name(&mut self) -> Result<Vec<u8>, Broken> {
        if self.peek() != Some(b'/') {
            return Err(Broken);
        }
        self.at += 1;
        let mut name = Vec::new();
        while let Some(byte) = self.peek() {
            if is_space(byte) || is_delimiter(byte) {
                break;
            }
            self.at += 1;
            if byte == b'#' {
                let high = self.hex_digit()?;
                let low = self.hex_digit()?;
                name.push(high << 4 | low);
            } else {
                name.push(byte);
            }
        }
        Ok(name)
    }

    fn hex_digit(&mut self) -> Result<u8, Broken> {
        let byte = self.peek().ok_or(Broken)?;
        self.at += 1;
        hex_value(byte).ok_or(Broken)
    }

    /// How far the next `end` is. A long string gets its room at once: one
    /// that grows leaves as much memory again behind it.
    fn length_to(&self, end: u8) -> usize {
        let rest = self.bytes.get(self.at..).unwrap_or_default();
        let rest = &rest[..rest.len().min(MAX_TEXT)];
        rest.iter().position(|byte| *byte == end).unwrap_or(0)
    }

    fn hex_text(&mut self) -> Result<Value, Broken> {
        self.at += 1;
        let mut out = Vec::with_capacity(self.length_to(b'>').div_ceil(2));
        let mut half = None;
        loop {
            let byte = self.peek().ok_or(Broken)?;
            self.at += 1;
            if out.len() > MAX_TEXT {
                return Err(Broken);
            }
            if byte == b'>' {
                if let Some(high) = half {
                    out.push(high << 4);
                }
                return Ok(Value::Text(out.into()));
            }
            if is_space(byte) {
                continue;
            }
            let digit = hex_value(byte).ok_or(Broken)?;
            match half.take() {
                Some(high) => out.push(high << 4 | digit),
                None => half = Some(digit),
            }
        }
    }

    fn text(&mut self) -> Result<Value, Broken> {
        self.at += 1;
        let mut out = Vec::with_capacity(self.length_to(b')'));
        let mut depth = 1usize;
        loop {
            let byte = self.peek().ok_or(Broken)?;
            self.at += 1;
            if out.len() > MAX_TEXT {
                return Err(Broken);
            }
            match byte {
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(Value::Text(out.into()));
                    }
                    out.push(byte);
                }
                b'\\' => self.escape(&mut out)?,
                b'\r' => {
                    if self.peek() == Some(b'\n') {
                        self.at += 1;
                    }
                    out.push(b'\n');
                }
                // All that stand for themselves at once: a string is long
                // when somebody wants it to be slow.
                _ => {
                    let from = self.at - 1;
                    let rest = &self.bytes[from..];
                    let plain = rest
                        .iter()
                        .position(|byte| matches!(byte, b'(' | b')' | b'\\' | b'\r'))
                        .ok_or(Broken)?;
                    if out.len() + plain > MAX_TEXT + 1 {
                        return Err(Broken);
                    }
                    out.extend(&rest[..plain]);
                    self.at = from + plain;
                }
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Result<(), Broken> {
        let byte = self.peek().ok_or(Broken)?;
        self.at += 1;
        match byte {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'\n' => {}
            b'\r' => {
                if self.peek() == Some(b'\n') {
                    self.at += 1;
                }
            }
            b'0'..=b'7' => {
                let mut code = u32::from(byte - b'0');
                for _ in 0..2 {
                    match self.peek() {
                        Some(next @ b'0'..=b'7') => {
                            code = code * 8 + u32::from(next - b'0');
                            self.at += 1;
                        }
                        _ => break,
                    }
                }
                out.push((code & 0xff) as u8);
            }
            other => out.push(other),
        }
        Ok(())
    }

    /// A number, or the reference it begins.
    fn number(&mut self) -> Result<Value, Broken> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.'))
        {
            self.at += 1;
        }
        let raw = &self.bytes[start..self.at];
        if self
            .peek()
            .is_some_and(|byte| !is_space(byte) && !is_delimiter(byte))
        {
            return Err(Broken);
        }
        if raw.iter().all(u8::is_ascii_digit) && !raw.is_empty() {
            let after = self.at;
            if let Some(generation) = self.rest_of_reference() {
                let number = std::str::from_utf8(raw).ok();
                let number = number.and_then(|number| number.parse().ok());
                return match (number, generation) {
                    (Some(number), 0) => Ok(Value::Ref(number)),
                    _ => Err(Broken),
                };
            }
            self.at = after;
        }
        let text = canonical(raw).ok_or(Broken)?;
        Ok(Value::Number(Number {
            text,
            is_whole: !raw.contains(&b'.'),
        }))
    }

    fn rest_of_reference(&mut self) -> Option<usize> {
        self.gap();
        let generation = self.digits().ok()?;
        self.gap();
        self.word(b"R").ok()?;
        Some(generation)
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn canonical(raw: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(raw).ok()?;
    if text.len() > 64 {
        return None;
    }
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() && fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let sign = if negative && (whole != "0" || !fraction.is_empty()) {
        "-"
    } else {
        ""
    };
    Some(if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8]) -> Result<Value, Broken> {
        Reader::new(bytes, 0).value()
    }

    #[test]
    fn two_spellings_of_one_value_are_equal() {
        for (one, other) in [
            (
                &b"<< /A 1.50 /B (x\\051) >>"[..],
                &b"<</B<7829>/#41 +1.5>>"[..],
            ),
            (b"[ 3 0 R null ]", b"[3  0 % a comment\n R null]"),
            (b"(a\\\nb)", b"(ab)"),
            (b"-0.0", b"0."),
            (b"<< /Rect [-0.0 7] >>", b"<< /Rect [0 7.00] >>"),
        ] {
            assert_eq!(read(one).expect("reads"), read(other).expect("reads"));
        }
        assert_ne!(read(b"(1)"), read(b"1"));
        // No viewer takes the second for a width or for flags.
        assert_ne!(read(b"64"), read(b"64.0"));
        assert_ne!(read(b"<< /W [1 2] >>"), read(b"<< /W [1 2.] >>"));
        assert_eq!(read(b"64.0").expect("reads").as_usize(), None);
    }

    #[test]
    fn a_value_is_written_the_way_it_reads() {
        let value = read(b"<< /A [1 1.0 -2.5 (x) /N#20x true] /B 4 0 R /C << /D null >> >>")
            .expect("reads");
        let mut out = Vec::new();
        value.write(&mut out);
        assert_eq!(read(&out).expect("reads again"), value);
    }

    #[test]
    fn broken_and_deep_values_are_refused() {
        for bytes in [
            &b""[..],
            b"<<",
            b"<< /A 1 /A 2 >>",
            b"<< A 1 >>",
            b"(never ends",
            b"<zz>",
            b"/#4",
            b"--5",
            b"1x",
            b"truely",
            b"[1 2",
            b"3 1 R",
            b"<< /Subtype 9 0 R >>",
            b"[<< /FT 9 0 R >>]",
        ] {
            assert_eq!(
                read(bytes),
                Err(Broken),
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
        assert_eq!(read(&vec![b'['; 100_000]), Err(Broken));
        assert_eq!(read(&b"<</A".repeat(50_000)), Err(Broken));
        let wide = [b"[".to_vec(), b"0 ".repeat(MAX_VALUES + 1), b"]".to_vec()].concat();
        assert_eq!(read(&wide), Err(Broken));
    }
}
