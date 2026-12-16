//! The rows of a takeout, written as the export arrives.
//!
//! On 2026-10-27 the nightly takeout of workspace `yerly` was killed at 251 MB.
//! The file was about 40 MB. The export was read into one buffer, and the three
//! passes that drop the database user, drop the tables a takeout does not carry
//! and move each index to the end each built another copy. `code_only` holds the
//! text as a vector of characters, four bytes each, so a 40 MB export peaked
//! near the whole of the 256 MiB the container was allowed. The archive's first
//! line then held the rows once more. The same day the backup container was
//! raised to 512 MiB.
//!
//! This writes that same text straight through. A statement is kept, dropped or
//! set aside from its first words, and only an index statement is held until
//! the end. The bytes out are the bytes `without_users`, `without_rows_of` and
//! `indexes_last` produce, which is what a restore already knows how to read.

use std::io::{self, Write};

/// How far a statement may run before its first words say what it is. A banner
/// is a few lines. Past this it is data, and it is written as it arrives rather
/// than held on the chance that it was an index.
const HEAD_MAX: usize = 256 * 1024;

const INDEX_BANNER: &[u8] = b"\n\n-- Indexes, after the rows they index (surql::indexes_last).\n";

/// What the first words of a statement make it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Not enough of the statement has arrived.
    Reading,
    /// Written as it arrives.
    Keep,
    /// Database settings, users and access methods. The server's own, not the
    /// workspace's to carry.
    Drop,
    /// A `DEFINE INDEX`, written after the rows.
    Index,
}

/// Where the next byte of the export is, for the line filter that drops the
/// rows of the tables a takeout does not carry. Same rules as `without_rows_of`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The next byte begins a line.
    Start,
    /// A line being written through. Its end is a newline.
    Through,
    /// The rest of a line is discarded.
    Discard,
}

/// A `;` the engine would split on: not one inside a string, a comment or a
/// `⟨…⟩` name. The same places `code_only` blanks out.
#[derive(Clone)]
struct Scan {
    quote: Option<char>,
    escape: bool,
    angle: bool,
    line: bool,
    block: bool,
    /// A `-` or `/` that may begin a comment, or a `*` that may end a block.
    pending: Option<char>,
}

impl Scan {
    fn new() -> Self {
        Self {
            quote: None,
            escape: false,
            angle: false,
            line: false,
            block: false,
            pending: None,
        }
    }

    /// Whether `c` is a statement-ending semicolon, now that it has been read.
    /// A character held back last time (it might have begun a comment) is
    /// resolved by `c` and can itself be that semicolon.
    fn ends(&mut self, c: char) -> bool {
        if let Some(pending) = self.pending.take() {
            return self.resolve(pending, c);
        }
        self.one(c)
    }

    fn resolve(&mut self, pending: char, c: char) -> bool {
        match (pending, c) {
            ('-', '-') => {
                self.line = true;
                false
            }
            ('/', '/') => {
                self.line = true;
                false
            }
            ('/', '*') => {
                self.block = true;
                false
            }
            ('*', '/') => {
                self.block = false;
                false
            }
            ('*', '*') => {
                self.pending = Some('*');
                self.block = true;
                false
            }
            ('*', other) => {
                self.block = true;
                self.one(other)
            }
            (_, other) => {
                // `pending` was ordinary code. A `-` or `/` is not a semicolon,
                // so only `other` can end the statement.
                self.one(other)
            }
        }
    }

    fn one(&mut self, c: char) -> bool {
        if let Some(quote) = self.quote {
            if self.escape {
                self.escape = false;
                return false;
            }
            if c == '\\' {
                self.escape = true;
                return false;
            }
            if c == quote {
                self.quote = None;
            }
            return false;
        }
        if self.angle {
            if c == '⟩' {
                self.angle = false;
            }
            return false;
        }
        if self.line {
            if c == '\n' {
                self.line = false;
            }
            return false;
        }
        if self.block {
            if c == '*' {
                self.pending = Some('*');
            }
            return false;
        }
        match c {
            '\'' | '"' | '`' => {
                self.quote = Some(c);
                false
            }
            '⟨' => {
                self.angle = true;
                false
            }
            '#' => {
                self.line = true;
                false
            }
            '-' | '/' => {
                self.pending = Some(c);
                false
            }
            ';' => true,
            _ => false,
        }
    }

    fn arm(text: &str) -> Self {
        let mut scan = Self::new();
        for c in text.chars() {
            scan.ends(c);
        }
        scan
    }
}

/// The words a statement has shown so far, read the way `without_users` reads
/// them: the code with strings and comments blanked, split on whitespace, the
/// words upper-cased. `ended` when a semicolon outside a string has arrived.
/// The last word is left out of `words` while it is still being typed, so
/// `INDEX` is not decided from `IND`.
fn inspect(text: &str) -> (Vec<String>, bool) {
    let code = crate::surql::code_only(text);
    let ended = code.contains(';');
    let slice = match code.find(';') {
        Some(at) => &code[..=at],
        None => code.as_str(),
    };
    let mut words: Vec<String> = slice.split_whitespace().map(str::to_uppercase).collect();
    let open = !ended && code.chars().last().is_some_and(|c| !c.is_whitespace());
    if open {
        words.pop();
    }
    (words, ended)
}

fn kind_of(words: &[String], ended: bool) -> Kind {
    match (
        words.first().map(String::as_str),
        words.get(1).map(String::as_str),
        ended,
    ) {
        (Some("DEFINE"), Some("USER" | "ACCESS" | "DATABASE"), _) => Kind::Drop,
        (Some("DEFINE"), Some("INDEX"), _) => Kind::Index,
        (Some("DEFINE"), None, false) => Kind::Reading,
        (None, _, false) => Kind::Reading,
        _ => Kind::Keep,
    }
}

/// A takeout's rows, written to `out` as the export arrives.
///
/// `tables` are the ones whose rows are left out (`door::KEPT_OUT`). Their
/// definitions stay. The bytes written are the rows a takeout carries, not yet
/// JSON: the caller escapes them into the first line.
pub struct TakeoutRows<'a, W> {
    out: W,
    tables: &'a [&'a str],
    kind: Kind,
    /// The statement so far, while its kind is still being read, and the whole
    /// of an index statement.
    buf: String,
    scan: Scan,
    indexes: Vec<String>,
    line: Line,
    /// Set after a kept-out `-- TABLE DATA` line, so the following rule line
    /// is kept and the rows after it are not.
    after_banner: bool,
    skipping: bool,
    pending: Vec<u8>,
    /// An incomplete UTF-8 sequence at a chunk boundary. At most three bytes.
    partial: Vec<u8>,
}

impl<'a, W: Write> TakeoutRows<'a, W> {
    pub fn new(out: W, tables: &'a [&'a str]) -> Self {
        Self {
            out,
            tables,
            kind: Kind::Reading,
            buf: String::new(),
            scan: Scan::new(),
            indexes: Vec::new(),
            line: Line::Start,
            after_banner: false,
            skipping: false,
            pending: Vec::new(),
            partial: Vec::new(),
        }
    }

    /// The next bytes of the export, in whatever sizes the driver hands them over.
    pub fn push(&mut self, chunk: &[u8]) -> io::Result<()> {
        for &b in chunk {
            self.byte(b)?;
        }
        Ok(())
    }

    /// The export has ended. An index held back is written after the rows.
    pub fn finish(&mut self) -> io::Result<()> {
        self.finish_line()?;
        if !self.partial.is_empty() {
            return Err(not_text());
        }
        match self.kind {
            Kind::Reading => self.classify(true)?,
            Kind::Index => self.save_index(),
            Kind::Drop => self.buf.clear(),
            Kind::Keep => {}
        }
        if !self.indexes.is_empty() {
            self.out.write_all(INDEX_BANNER)?;
            for statement in &self.indexes {
                self.out.write_all(statement.as_bytes())?;
                self.out.write_all(b"\n")?;
            }
        }
        Ok(())
    }

    fn byte(&mut self, b: u8) -> io::Result<()> {
        match self.line {
            Line::Through => {
                self.feed_kept(&[b])?;
                if b == b'\n' {
                    self.line = Line::Start;
                }
                Ok(())
            }
            Line::Discard => {
                if b == b'\n' {
                    self.line = Line::Start;
                }
                Ok(())
            }
            Line::Start => {
                self.pending.push(b);
                self.decide(false)
            }
        }
    }

    fn finish_line(&mut self) -> io::Result<()> {
        if self.line == Line::Discard {
            self.line = Line::Start;
            self.pending.clear();
            return Ok(());
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        self.decide(true)
    }

    /// `complete` when the line will not grow any further (it ended, or the
    /// export did).
    fn decide(&mut self, complete: bool) -> io::Result<()> {
        let line = self.pending.clone();
        let ended = complete || line.last() == Some(&b'\n');
        if self.skipping {
            if line.len() >= 3 || ended {
                if line.starts_with(b"-- ") {
                    self.skipping = false;
                } else {
                    return self.discard_line(ended);
                }
            } else {
                return Ok(());
            }
        }
        if self.after_banner {
            if line.len() >= 3 || ended {
                self.after_banner = false;
                if line.starts_with(b"-- ") {
                    self.emit()?;
                    self.skipping = true;
                    return Ok(());
                }
                self.skipping = true;
                return self.discard_line(ended);
            }
            return Ok(());
        }
        if ended {
            if let Some(name) = table_data_name(&line)
                && self.tables.contains(&name)
            {
                self.emit()?;
                self.after_banner = true;
                return Ok(());
            }
            self.emit()?;
            return Ok(());
        }
        // Not finished, and not a short marker. A data line does not start with
        // `-- `, and a banner longer than this is not one of the tables named
        // above: either way it can be written as it arrives.
        if line.len() >= 3 && !line.starts_with(b"-- ") || line.len() > 512 {
            self.emit()?;
            self.line = Line::Through;
        }
        Ok(())
    }

    fn discard_line(&mut self, ended: bool) -> io::Result<()> {
        self.pending.clear();
        self.line = if ended { Line::Start } else { Line::Discard };
        Ok(())
    }

    fn emit(&mut self) -> io::Result<()> {
        let pending = std::mem::take(&mut self.pending);
        self.feed_kept(&pending)?;
        self.line = if pending.last() == Some(&b'\n') {
            Line::Start
        } else {
            Line::Through
        };
        Ok(())
    }

    fn feed_kept(&mut self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if self.partial.is_empty() {
            return self.feed_slice(data);
        }
        let mut buf = [0u8; 8];
        let n = self.partial.len();
        buf[..n].copy_from_slice(&self.partial);
        let take = (buf.len() - n).min(data.len());
        buf[n..n + take].copy_from_slice(&data[..take]);
        self.partial.clear();
        self.feed_slice(&buf[..n + take])?;
        self.feed_slice(&data[take..])
    }

    fn feed_slice(&mut self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        match std::str::from_utf8(data) {
            Ok(text) => self.feed_str(text),
            Err(err) if err.error_len().is_none() => {
                let valid = err.valid_up_to();
                if valid > 0 {
                    let text = std::str::from_utf8(&data[..valid]).map_err(|_| not_text())?;
                    self.feed_str(text)?;
                }
                self.partial.extend_from_slice(&data[valid..]);
                if self.partial.len() > 3 {
                    return Err(not_text());
                }
                Ok(())
            }
            Err(_) => Err(not_text()),
        }
    }

    fn feed_str(&mut self, text: &str) -> io::Result<()> {
        // A row statement is kept whole, and an export hands one over in one
        // piece. Writing it a character at a time made a large takeout spend
        // itself on the calls. The scan still sees every character, so a `;`
        // inside a string does not end it.
        let mut rest = text;
        while !rest.is_empty() {
            if self.kind != Kind::Keep {
                let c = rest.chars().next().expect("the slice is not empty");
                self.on_char(c)?;
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let mut ended_at = None;
            for (off, c) in rest.char_indices() {
                if self.scan.ends(c) {
                    ended_at = Some(off + c.len_utf8());
                    break;
                }
            }
            if let Some(end) = ended_at {
                self.out.write_all(&rest.as_bytes()[..end])?;
                self.kind = Kind::Reading;
                self.scan = Scan::new();
                rest = &rest[end..];
            } else {
                self.out.write_all(rest.as_bytes())?;
                break;
            }
        }
        Ok(())
    }

    fn on_char(&mut self, c: char) -> io::Result<()> {
        match self.kind {
            Kind::Reading => {
                self.buf.push(c);
                if self.buf.len() > HEAD_MAX {
                    return self.apply(Kind::Keep);
                }
                self.classify(false)
            }
            Kind::Keep => {
                self.write_char(c)?;
                if self.scan.ends(c) {
                    self.kind = Kind::Reading;
                    self.scan = Scan::new();
                }
                Ok(())
            }
            Kind::Drop => {
                if self.scan.ends(c) {
                    self.kind = Kind::Reading;
                    self.scan = Scan::new();
                }
                Ok(())
            }
            Kind::Index => {
                self.buf.push(c);
                if self.scan.ends(c) {
                    self.save_index();
                    self.kind = Kind::Reading;
                    self.scan = Scan::new();
                }
                Ok(())
            }
        }
    }

    fn classify(&mut self, force_end: bool) -> io::Result<()> {
        let (mut words, ended) = inspect(&self.buf);
        if force_end && !ended {
            // The export stopped mid-statement. The last word, if one was
            // still open, is all of it there will be — `indexes_last` reads
            // the tail the same way.
            let code = crate::surql::code_only(&self.buf);
            if code.chars().last().is_some_and(|c| !c.is_whitespace())
                && let Some(last) = code.split_whitespace().last()
            {
                words.push(last.to_uppercase());
            }
        }
        match kind_of(&words, ended || force_end) {
            Kind::Reading => Ok(()),
            // The export stopped on an index. There is no semicolon to wait
            // for; `indexes_last` moves the tail as it stands.
            Kind::Index if force_end || ended => {
                self.save_index();
                self.kind = Kind::Reading;
                self.scan = Scan::new();
                Ok(())
            }
            other => self.apply(other),
        }
    }

    fn apply(&mut self, kind: Kind) -> io::Result<()> {
        let ended = crate::surql::code_only(&self.buf).contains(';');
        self.scan = Scan::arm(&self.buf);
        match kind {
            Kind::Keep => {
                self.out.write_all(self.buf.as_bytes())?;
                self.buf.clear();
                self.kind = if ended { Kind::Reading } else { Kind::Keep };
                if ended {
                    self.scan = Scan::new();
                }
            }
            Kind::Drop => {
                self.buf.clear();
                self.kind = if ended { Kind::Reading } else { Kind::Drop };
                if ended {
                    self.scan = Scan::new();
                }
            }
            Kind::Index => {
                if ended {
                    self.save_index();
                    self.kind = Kind::Reading;
                    self.scan = Scan::new();
                } else {
                    self.kind = Kind::Index;
                }
            }
            Kind::Reading => {}
        }
        Ok(())
    }

    fn save_index(&mut self) {
        self.indexes.push(self.buf.trim().to_string());
        self.buf.clear();
    }

    fn write_char(&mut self, c: char) -> io::Result<()> {
        let mut buf = [0u8; 4];
        self.out.write_all(c.encode_utf8(&mut buf).as_bytes())
    }
}

fn table_data_name(line: &[u8]) -> Option<&str> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let line = trim_ascii_end(line);
    let rest = line.strip_prefix(b"-- TABLE DATA: ")?;
    let rest = trim_ascii(rest);
    std::str::from_utf8(rest).ok()
}

fn trim_ascii_end(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map(|i| i + 1)
        .unwrap_or(0);
    &bytes[..end]
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    trim_ascii_end(&bytes[start..])
}

fn not_text() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a takeout's rows are not text")
}

/// A writer that puts a JSON string's inside on the inner writer, the way
/// `serde_json` would. The rows of a takeout are that inside.
pub struct JsonStringWriter<W> {
    inner: W,
}

impl<W> JsonStringWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }
}

impl<W: Write> Write for JsonStringWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write_json_string(&mut self.inner, buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Escape `bytes` as the inside of a JSON string, the way `serde_json` writes
/// one. The rows are that inside: the first line of a takeout is one JSON
/// object, and the rows are its string.
pub fn write_json_string<W: Write>(out: &mut W, bytes: &[u8]) -> io::Result<()> {
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let escaped: &[u8] = match b {
            b'"' => br#"\""#,
            b'\\' => br#"\\"#,
            0x08 => br#"\b"#,
            0x0c => br#"\f"#,
            b'\n' => br#"\n"#,
            b'\r' => br#"\r"#,
            b'\t' => br#"\t"#,
            c if c < 0x20 => {
                out.write_all(&bytes[start..i])?;
                let hex = b"0123456789abcdef";
                out.write_all(&[
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    hex[(c >> 4) as usize],
                    hex[(c & 0x0f) as usize],
                ])?;
                start = i + 1;
                continue;
            }
            _ => continue,
        };
        out.write_all(&bytes[start..i])?;
        out.write_all(escaped)?;
        start = i + 1;
    }
    out.write_all(&bytes[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old(text: &str, tables: &[&str]) -> String {
        crate::surql::indexes_last(&crate::surql::without_rows_of(
            &crate::surql::without_users(text),
            tables,
        ))
    }

    /// The rows `without_users`, `without_rows_of` and `indexes_last` would
    /// produce, fed in pieces so a split inside a character or a statement
    /// has to come out the same.
    fn rewrite_in(text: &str, tables: &[&str], size: usize) -> io::Result<String> {
        let mut out = Vec::new();
        let mut rows = TakeoutRows::new(&mut out, tables);
        for chunk in text.as_bytes().chunks(size) {
            rows.push(chunk)?;
        }
        rows.finish()?;
        String::from_utf8(out).map_err(|_| not_text())
    }

    fn agree(text: &str, tables: &[&str]) {
        let want = old(text, tables);
        for size in [1, 7, 4096] {
            let got = rewrite_in(text, tables, size).expect("rewritten");
            assert_eq!(got, want, "chunks of {size}, input:\n{text}");
        }
    }

    #[test]
    fn the_destination_owns_its_database_settings() {
        let dump = "DEFINE DATABASE OVERWRITE $session.db COMPATIBILITY 3;\nDEFINE TABLE note;";
        assert!(crate::surql::safe_to_replay(dump).is_err());
        agree(dump, &[]);
        let rows = rewrite_in(dump, &[], 1).expect("rewritten");
        assert_eq!(rows.trim(), "DEFINE TABLE note;");
        crate::surql::safe_to_replay(&rows).expect("only the table remains");
    }

    #[test]
    fn the_stream_matches_the_three_passes() {
        let dump = "\
-- ------------------------------
-- OPTION
-- ------------------------------

OPTION IMPORT;

-- ------------------------------
-- USERS
-- ------------------------------

DEFINE USER request ON DATABASE PASSWORD 'se;cret' ROLES EDITOR;
DEFINE ACCESS alert ON DATABASE TYPE RECORD SIGNIN ( SELECT * FROM alert_reader WHERE pass = $pass ) DURATION FOR SESSION 12h;

-- ------------------------------
-- TABLE: note
-- ------------------------------

DEFINE TABLE note SCHEMALESS;
DEFINE FIELD text ON note TYPE string;
DEFINE INDEX note_text ON note FIELDS text UNIQUE;
DEFINE INDEX note_when ON note FIELDS text, at;

-- ------------------------------
-- TABLE DATA: note
-- ------------------------------

INSERT [{ id: note:a, text: 'a; DEFINE INDEX not_a_statement ON x; DEFINE USER no ON DATABASE' }];

-- ------------------------------
-- TABLE DATA: door_count
-- ------------------------------

INSERT [{ id: door_count:1, n: 1 }];
INSERT [{ id: door_count:2, text: 'kept out' }];

-- ------------------------------
-- TABLE DATA: note
-- ------------------------------

INSERT [{ id: note:b, text: 'café — b' }];
";
        agree(dump, &["door_count"]);
        agree("SELECT 1;", &[]);
        agree("", &["door_count"]);
        agree("DEFINE INDEX only ON t FIELDS x;", &[]);
        agree(
            "DEFINE EVENT e ON note WHEN true THEN { LET $a = 'x; DEFINE INDEX no ON y'; };\nDEFINE INDEX real ON note FIELDS text;\n",
            &[],
        );
        // The tail has no semicolon, and an index is all there is.
        agree("DEFINE INDEX tail ON t FIELDS x", &[]);
        agree("-- a comment with no statement\n", &[]);
    }

    #[test]
    fn a_json_string_matches_serde() {
        let raw = "a \"quote\" and a \\ and a line\n\tand café \u{0001}";
        let mut got = Vec::new();
        write_json_string(&mut got, raw.as_bytes()).unwrap();
        let want = serde_json::to_string(raw).unwrap();
        let want = &want[1..want.len() - 1];
        assert_eq!(std::str::from_utf8(&got).unwrap(), want);
    }

    #[test]
    fn a_semicolon_in_a_string_or_a_comment_does_not_end_the_statement() {
        let samples = [
            "INSERT [{ text: 'a;b' }];",
            "INSERT [{ text: \"a;b\" }];",
            "DEFINE FIELD x ON t TYPE string; -- a; comment\nDEFINE FIELD y ON t TYPE string;",
            "/* a; comment */ DEFINE TABLE t;",
            "DEFINE FIELD x ON t TYPE string ASSERT $value != ⟨weird;name⟩;",
            "DEFINE USER u ON DATABASE PASSWORD 'a\\';b' ROLES EDITOR;",
        ];
        for sample in samples {
            let mut scan = Scan::new();
            let mut splits = Vec::new();
            for (i, c) in sample.chars().enumerate() {
                if scan.ends(c) {
                    splits.push(i);
                }
            }
            let code = crate::surql::code_only(sample);
            let want: Vec<usize> = code
                .chars()
                .enumerate()
                .filter(|(_, c)| *c == ';')
                .map(|(i, _)| i)
                .collect();
            assert_eq!(splits, want, "{sample}\ncode:\n{code}");
        }
    }
}
