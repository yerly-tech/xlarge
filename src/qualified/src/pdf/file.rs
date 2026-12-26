//! A signed PDF: the file we handed out and what was added up to its signature.
//!
//! **What stands behind the signature is not read.** A loaded file is our
//! bytes, then the revision that holds the signature, and the signature's byte
//! range ends where that revision ends. Everything after that is cut off before
//! anything is judged: it is not parsed, not explained, not kept and not an
//! error. The signature stays valid, because it never covered the rest. What we
//! put there ourselves is `tail`'s.
//!
//! The cut is found by reading forward from our last byte. What that says is
//! not believed: the bytes in front of the cut are then read again alone, as a
//! file that ends there, and only that reading counts.
//!
//! `ours` reads what we handed out. What was added is read here, from its
//! first byte on: each byte belongs to an object, a cross-reference, a trailer
//! or a gap, and the cross-reference names exactly the objects that are there.
//! All of it is then read a second time as `rebuilt` says, without the
//! cross-reference. Both readings have to give one document: the same root,
//! and under each number the same object. Whatever makes a viewer stumble and
//! rebuild the file, it finds nothing that was not looked at.
//!
//! Every object of a file is `4 0 obj`. Another second number is for numbers
//! that were freed, and no revision that is taken frees one.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use super::changes::pages;
use super::ours::Original;
use super::rebuilt::{Rebuilt, TRAILER_KEYS, poses};
use super::value::{Broken, Dict, Places, Reader, Value, get, is_space};
use crate::check::Refusal;
use crate::messages;
use crate::work::Work;

/// The whole file.
pub(crate) const MAX_FILE: usize = 96 * 1024 * 1024;
/// Objects in one file, and one more than their highest number: a viewer keeps
/// room for each number there could be.
const MAX_OBJECTS: usize = 2_000_000;
/// Revisions from our last byte to the end of the signature: the signed one,
/// and before it the one in which iText 8 saves an empty field.
const MAX_REVISIONS: usize = 2;
/// Every cross-reference and object stream of the added revisions, opened.
const MAX_OPENED: u64 = 64 * 1024 * 1024;
/// Every value and every row of a cross-reference in the added revisions. A
/// signature adds a few hundred, and a long tagged report some thousands.
const MAX_ADDED: usize = 250_000;
/// How far one reference may lead to another before a value.
const MAX_HOPS: usize = 8;
/// White space between two parts of an update. Programs write a line end or
/// two.
const MAX_GAP: usize = 8;
/// Line ends after `%%EOF`. Some programs write one more.
const MAX_LINE_ENDS: usize = 2;
/// White space between two values. Programs leave room for the byte range of a
/// signature and fill what is left with spaces: iText takes 80 for it.
pub(super) const MAX_PADDING: usize = 256;
/// The widths of a compressed cross-reference in an update. iText 5 and 7 and
/// OpenPDF write 1, up to 5 and 2 (`PdfCrossReferenceTable`, `PdfXrefTable`),
/// PDFBox as few as its numbers need (`PDFXRefStream`), Acrobat 1, 2 to 4 and
/// 1 or 2, and this crate 1, 5 and 2.
const WIDTHS: [usize; 3] = [1, 5, 2];
/// Lines before `startxref` in which a program names itself. iText writes one
/// for each of its parts, such as `%iText-7.2.5`.
const MAX_NOTES: usize = 8;
const MAX_NOTE: usize = 128;

/// One indirect object.
#[derive(Debug, Clone)]
pub(crate) struct Object {
    pub(crate) value: Value,
    /// The stream's bytes in the file, still packed.
    pub(crate) data: Option<Range<usize>>,
    /// Where the values of the object's own dictionary sit in the file.
    pub(crate) places: Places,
}

impl Object {
    fn packed(value: Value) -> Self {
        Self {
            value,
            data: None,
            places: Places::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Free,
    At(usize),
    Packed { container: u32, index: usize },
}

type Section = BTreeMap<u32, Place>;

/// What may still be opened and read.
struct Budget {
    opened: Cell<u64>,
    values: Cell<usize>,
}

impl Budget {
    fn new() -> Self {
        Self {
            opened: Cell::new(MAX_OPENED),
            values: Cell::new(MAX_ADDED),
        }
    }

    fn row(&self) -> Result<(), Refusal> {
        let left = self.values.get().checked_sub(1);
        self.values
            .set(left.ok_or_else(|| Refusal::new(messages::TOO_LARGE))?);
        Ok(())
    }
}

/// One update somebody appended.
pub(crate) struct Revision {
    pub(crate) start: usize,
    pub(crate) objects: BTreeMap<u32, Rc<Object>>,
    /// Objects that only hold the file together.
    pub(crate) scaffolding: BTreeSet<u32>,
    pub(crate) trailer: Dict,
    pub(crate) xref_at: usize,
    pub(crate) xref_is_stream: bool,
    /// Just after `%%EOF`.
    eof_at: usize,
    /// After the spaces that follow it.
    pub(crate) end: usize,
}

pub(super) fn unreadable() -> Refusal {
    Refusal::new(messages::UNREADABLE)
}

impl From<Broken> for Refusal {
    fn from(_: Broken) -> Self {
        unreadable()
    }
}

/// The original and the revisions after it.
pub(crate) struct File<'a> {
    /// The file to the end of its signature, and behind it at most what we
    /// wrote there.
    pub(crate) bytes: &'a [u8],
    pub(crate) original: Original,
    pub(crate) revisions: Vec<Revision>,
    budget: Budget,
    pages: OnceCell<BTreeSet<u32>>,
    /// What the whole check of this file may still cost.
    pub(crate) work: Work,
}

/// The file as it stood after some of its revisions.
#[derive(Clone, Copy)]
pub(crate) struct View<'f, 'a> {
    pub(crate) file: &'f File<'a>,
    pub(crate) revisions: usize,
}

impl<'a> File<'a> {
    /// Read `loaded` as `original` and what was added up to the signature. The
    /// rest of it is cut off.
    pub(crate) fn read(original: &[u8], loaded: &'a [u8]) -> Result<Self, Refusal> {
        let work = Work::new();
        let ours = Original::read(original, &work)?;
        if !loaded.starts_with(original) {
            return Err(Refusal::new(messages::NOT_OUR_FILE));
        }
        let mut file = Self {
            bytes: &loaded[..loaded.len().min(MAX_FILE)],
            original: ours,
            revisions: Vec::new(),
            budget: Budget::new(),
            work,
            pages: OnceCell::new(),
        };
        let Some(end) = file.read_on(original.len())? else {
            return Ok(file);
        };
        file.bytes = &loaded[..end];
        file.revisions.clear();
        file.budget = Budget::new();
        file.read_on(original.len())?;
        Ok(file)
    }

    /// Read forward to the signature. Returns where its byte range ends, or
    /// nothing when no revision that may hold one does.
    fn read_on(&mut self, start: usize) -> Result<Option<usize>, Refusal> {
        let mut at = start;
        while self.revisions.len() < MAX_REVISIONS {
            let mut ahead = Reader::new(self.bytes, at);
            ahead.spaces();
            if ahead.at == self.bytes.len() {
                break;
            }
            let revision = self.revision(at)?;
            at = revision.end;
            let signed_to = revision.signed_to()?;
            self.revisions.push(revision);
            if signed_to.is_some() {
                return Ok(signed_to);
            }
        }
        Ok(None)
    }

    pub(crate) fn view(&self, revisions: usize) -> View<'_, 'a> {
        View {
            file: self,
            revisions,
        }
    }

    /// The pages of the original. No revision that is taken changes which they
    /// are, so they are looked up once, and a revision only looks at those it
    /// touches.
    pub(crate) fn pages(&self) -> Result<&BTreeSet<u32>, Refusal> {
        if let Some(known) = self.pages.get() {
            return Ok(known);
        }
        let original = self.view(0);
        let read = pages(original, &original.catalog()?)?.into_iter().collect();
        Ok(self.pages.get_or_init(|| read))
    }

    /// A stream's bytes, opened.
    pub(crate) fn stream(&self, object: &Object) -> Result<Cow<'a, [u8]>, Refusal> {
        open(self.bytes, object, &self.budget)
    }

    /// A value to look through. What it holds is shared and not copied, so the
    /// price is that of the look.
    pub(crate) fn copied(&self, value: &Value) -> Result<Value, Refusal> {
        self.work.values(value.width())?;
        Ok(value.clone())
    }

    /// Where the last revision that was read ends.
    pub(super) fn end(&self) -> usize {
        let last = self.revisions.last();
        last.map_or(self.original.length, |revision| revision.end)
    }

    pub(crate) fn last(&self) -> View<'_, 'a> {
        self.view(self.revisions.len())
    }

    pub(super) fn revision(&self, start: usize) -> Result<Revision, Refusal> {
        let before = self.last();
        let mut scan = Scan::default();
        let mut reader =
            Reader::limited(self.bytes, start, &self.budget.values).with_spaces(MAX_PADDING);
        // pyHanko writes its first object right behind our last word. A viewer
        // that rebuilds the file may take that object for a part of the word.
        // It then shows the page as it was before.
        let mut is_behind = start == self.original.length
            && !matches!(self.bytes[start - 1], b'\r' | b'\n')
            && self.bytes[start].is_ascii_digit();
        let (section, trailer, xref_at, span) = loop {
            if !std::mem::take(&mut is_behind) {
                next_line(&mut reader)?;
            }
            if reader.starts_with(b"xref") {
                let xref_at = reader.at;
                // ISO 32000-1, 7.5.8.4: a table leads to a stream only by
                // its own entry for one. A reader that takes the stream for a
                // table sees another file.
                if before.xref_is_stream() {
                    return Err(unreadable());
                }
                let section = table(&mut reader, &self.budget)?;
                next_line(&mut reader)?;
                let from = reader.at;
                reader.word(b"trailer")?;
                let trailer = dict(reader.value()?)?;
                break (section, trailer, xref_at, from..reader.at);
            }
            let xref_at = reader.at;
            if let Some((section, trailer)) = scan.object(&mut reader, &self.budget)? {
                break (section, trailer, xref_at, xref_at..reader.at);
            }
        };
        let xref_is_stream = span.start == xref_at;
        reader.settle(&self.budget.values);
        notes(&mut reader)?;
        reader.word(b"startxref")?;
        line_end(&mut reader)?;
        if reader.digits()? != xref_at {
            return Err(unreadable());
        }
        line_end(&mut reader)?;
        // What is glued to the mark is not this revision's. When it holds the
        // signature, that is cut off.
        if !reader.starts_with(b"%%EOF") {
            return Err(unreadable());
        }
        reader.at += b"%%EOF".len();
        let eof_at = reader.at;
        for _ in 0..MAX_LINE_ENDS {
            if matches!(reader.peek(), Some(b'\r' | b'\n')) {
                line_end(&mut reader)?;
            }
        }
        let end = reader.at;
        // Both readings of it.
        self.work.bytes(2 * (end - start))?;
        let mut headings: Vec<usize> = scan.found.values().map(|(at, _)| *at).collect();
        headings.extend(xref_is_stream.then_some(xref_at));
        headings.sort_unstable();
        let rebuilt = Rebuilt::read(self.bytes, start..end);
        let keys = TRAILER_KEYS
            .iter()
            .filter(|key| get(&trailer, key).is_some());
        if rebuilt.headings != headings
            || rebuilt.trailers.iter().any(|at| *at != span.start)
            || rebuilt.keys.iter().any(|(at, _)| !span.contains(at))
            || rebuilt.keys.len() > keys.count()
        {
            return Err(unreadable());
        }

        // A second cross-reference beside this one, of either kind, is one that
        // some readers follow and others do not.
        if get(&trailer, "Encrypt").is_some()
            || get(&trailer, "XRefStm").is_some()
            || get(&trailer, "Prev").and_then(Value::as_usize) != Some(before.xref_at())
        {
            return Err(unreadable());
        }
        scan.settle_lengths(self.bytes, before)?;
        let objects = scan.settle(self.bytes, &section, before)?;
        let root = get(&trailer, "Root").and_then(Value::as_ref);
        if objects
            .iter()
            .any(|(number, object)| poses(object, root == Some(*number)))
        {
            return Err(unreadable());
        }
        // One more than the highest number there is. A viewer that cannot make
        // room for more gives up the cross-reference and rebuilds the file.
        let highest = objects.keys().chain(&scan.scaffolding).max();
        let size = highest.map_or(0, |number| *number as usize + 1);
        let size = size.max(before.size());
        if size > MAX_OBJECTS {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        let last_row = section.keys().last();
        if get(&trailer, "Size").and_then(Value::as_usize) != Some(size)
            || last_row.is_some_and(|number| *number as usize >= size)
        {
            return Err(unreadable());
        }
        Ok(Revision {
            start,
            objects,
            scaffolding: scan.scaffolding,
            trailer,
            xref_at,
            xref_is_stream,
            eof_at,
            end,
        })
    }
}

impl Revision {
    /// Where the byte range of its signature ends, when it holds one. That is
    /// the end of the revision, with or without the line ends behind it.
    fn signed_to(&self) -> Result<Option<usize>, Refusal> {
        let mut objects = self.objects.values();
        let range = objects.find_map(|object| get(object.value.as_dict()?, "ByteRange").cloned());
        let Some(range) = range else {
            return Ok(None);
        };
        let end = match range.as_list() {
            Some([_, _, second, length]) => second
                .as_usize()
                .zip(length.as_usize())
                .and_then(|(second, length)| second.checked_add(length)),
            _ => None,
        };
        end.filter(|end| (self.eof_at..=self.end).contains(end))
            .map(Some)
            .ok_or_else(|| Refusal::new(messages::NOT_COVERED))
    }
}

/// Each part of an update begins a line, a few spaces after the last part.
/// There is nothing else between them.
fn next_line(reader: &mut Reader<'_>) -> Result<(), Refusal> {
    let start = reader.at;
    reader.spaces();
    let begins = reader.at > 0 && matches!(reader.bytes[reader.at - 1], b'\r' | b'\n');
    if !begins || reader.at - start > MAX_GAP {
        return Err(unreadable());
    }
    Ok(())
}

/// One line end, in one of its three forms.
fn line_end(reader: &mut Reader<'_>) -> Result<(), Refusal> {
    reader.at += match (reader.peek(), reader.starts_with(b"\r\n")) {
        (_, true) => 2,
        (Some(b'\r' | b'\n'), _) => 1,
        _ => return Err(unreadable()),
    };
    Ok(())
}

/// The few lines in which a program names itself before `startxref`.
fn notes(reader: &mut Reader<'_>) -> Result<(), Refusal> {
    for _ in 0..=MAX_NOTES {
        next_line(reader)?;
        if reader.peek() != Some(b'%') {
            return Ok(());
        }
        let start = reader.at;
        reader.comment();
        let note = &reader.bytes[start..reader.at];
        if note.len() > MAX_NOTE
            || note.starts_with(b"%PDF-")
            || note.starts_with(b"%%EOF")
            || !note.iter().all(|byte| matches!(byte, b' '..=b'~'))
        {
            break;
        }
    }
    Err(unreadable())
}

/// The objects of one revision, in the order they were written.
#[derive(Default)]
struct Scan {
    found: BTreeMap<u32, (usize, Rc<Object>)>,
    /// Streams whose length is itself an object: both numbers.
    lengths: Vec<(u32, u32)>,
    scaffolding: BTreeSet<u32>,
}

impl Scan {
    /// Read one object. A cross-reference stream ends the revision.
    fn object(
        &mut self,
        reader: &mut Reader<'_>,
        budget: &Budget,
    ) -> Result<Option<(Section, Dict)>, Refusal> {
        if self.found.len() >= MAX_OBJECTS {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        let at = reader.at;
        let (number, object, length) = object(reader)?;
        self.lengths.extend(length.map(|length| (number, length)));
        let entries = object.value.as_dict().filter(|_| object.data.is_some());
        if let Some(entries) = entries
            && get(entries, "Type").is_some_and(|kind| kind.is_name("XRef"))
        {
            let mut section = stream_section(reader.bytes, &object, budget)?;
            // It may name itself or not; both are common.
            let itself = section.remove(&number);
            if length.is_some()
                || itself.is_some_and(|place| place != Place::At(at))
                || self.found.contains_key(&number)
            {
                return Err(unreadable());
            }
            self.scaffolding.insert(number);
            return Ok(Some((section, entries.clone())));
        }
        if self.found.insert(number, (at, Rc::new(object))).is_some() {
            return Err(unreadable());
        }
        Ok(None)
    }

    /// A length that is an object of its own has to be the length we measured.
    fn settle_lengths(&mut self, bytes: &[u8], before: View<'_, '_>) -> Result<(), Refusal> {
        for (number, to) in std::mem::take(&mut self.lengths) {
            let length = match self.found.get(&to) {
                Some((_, object)) => object.value.as_usize(),
                None => before.object(to).and_then(|object| object.value.as_usize()),
            }
            .ok_or_else(unreadable)?;
            let Some((_, object)) = self.found.get_mut(&number) else {
                continue;
            };
            let measured = object.data.clone().ok_or_else(unreadable)?;
            let end = measured.start.checked_add(length).ok_or_else(unreadable)?;
            // The measured end includes the line end before the keyword.
            let rest = bytes.get(end..measured.end).ok_or_else(unreadable)?;
            if rest.len() > 2 || !rest.iter().copied().all(is_space) {
                return Err(unreadable());
            }
            Rc::make_mut(object).data = Some(measured.start..end);
        }
        Ok(())
    }

    /// Match the cross-reference with what was read, both ways.
    fn settle(
        &mut self,
        bytes: &[u8],
        section: &Section,
        before: View<'_, '_>,
    ) -> Result<BTreeMap<u32, Rc<Object>>, Refusal> {
        let mut objects = BTreeMap::new();
        let mut opened: BTreeMap<u32, Vec<(u32, Value)>> = BTreeMap::new();
        for (number, place) in section {
            match *place {
                Place::Free => {
                    if before.object(*number).is_some() {
                        return Err(Refusal::new(messages::CONTENT_CHANGED));
                    }
                }
                Place::At(offset) => match self.found.get(number) {
                    Some((at, object)) if *at == offset => {
                        objects.insert(*number, object.clone());
                    }
                    Some(_) => return Err(unreadable()),
                    // Some programs list an untouched object again.
                    None if before.place(*number) == Some(offset) => {}
                    None => return Err(unreadable()),
                },
                Place::Packed { container, index } => {
                    if self.found.contains_key(number) {
                        return Err(unreadable());
                    }
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        opened.entry(container)
                    {
                        let (_, object) = self.found.get(&container).ok_or_else(unreadable)?;
                        slot.insert(open_container(bytes, object, &before.file.budget)?);
                        self.scaffolding.insert(container);
                    }
                    let (named, value) = opened
                        .get(&container)
                        .and_then(|held| held.get(index))
                        .ok_or_else(unreadable)?;
                    if named != number {
                        return Err(unreadable());
                    }
                    objects.insert(*number, Rc::new(Object::packed(value.clone())));
                }
            }
        }
        for number in self.found.keys() {
            if !objects.contains_key(number) {
                return Err(unreadable());
            }
        }
        for (container, held) in &opened {
            for (index, (number, _)) in held.iter().enumerate() {
                let here = Place::Packed {
                    container: *container,
                    index,
                };
                if section.get(number) != Some(&here) {
                    return Err(unreadable());
                }
            }
            objects.remove(container);
        }
        // What holds the file together may not take an old object's number.
        for number in &self.scaffolding {
            if before.object(*number).is_some() {
                return Err(Refusal::new(messages::CONTENT_CHANGED));
            }
        }
        Ok(objects)
    }
}

/// The end of a stream whose length we cannot read yet.
fn measure(bytes: &[u8], start: usize) -> Option<Range<usize>> {
    let word = b"endstream";
    let found = bytes
        .get(start..)?
        .windows(word.len())
        .position(|window| window == word)?;
    Some(start..start + found)
}

/// One object from its heading to `endobj`, and the object that says how long
/// its stream is, when that is not written in it. The data then reaches to the
/// keyword.
pub(super) fn object(reader: &mut Reader<'_>) -> Result<(u32, Object, Option<u32>), Refusal> {
    let number = u32::try_from(reader.digits()?).map_err(|_| unreadable())?;
    if number == 0 || !reader.starts_with(b" 0 obj") {
        return Err(unreadable());
    }
    reader.at += b" 0 obj".len();
    let (value, places) = reader.placed_dict()?;
    reader.gap();
    let (mut data, mut length) = (None, None);
    if reader.starts_with(b"stream") {
        let entries = value.as_dict().ok_or_else(unreadable)?;
        let start = stream_start(reader)?;
        let range = match get(entries, "Length") {
            Some(Value::Ref(to)) => {
                length = Some(*to);
                measure(reader.bytes, start).ok_or_else(unreadable)?
            }
            written => {
                let written = written.and_then(Value::as_usize).ok_or_else(unreadable)?;
                start..start.checked_add(written).ok_or_else(unreadable)?
            }
        };
        reader.at = range.end;
        reader.spaces();
        if reader.at - range.end > 2 {
            return Err(unreadable());
        }
        reader.word(b"endstream")?;
        reader.gap();
        data = Some(range);
    }
    reader.word(b"endobj")?;
    let object = Object {
        value,
        data,
        places,
    };
    Ok((number, object, length))
}

fn stream_start(reader: &mut Reader<'_>) -> Result<usize, Refusal> {
    reader.at += b"stream".len();
    if reader.starts_with(b"\r\n") {
        reader.at += 2;
    } else if reader.peek() == Some(b'\n') {
        reader.at += 1;
    } else {
        return Err(unreadable());
    }
    Ok(reader.at)
}

pub(super) fn dict(value: Value) -> Result<Dict, Refusal> {
    match value {
        Value::Dict(dict) => Ok(dict),
        _ => Err(unreadable()),
    }
}

/// A classic cross-reference table. The reader stops before `trailer`.
///
/// A row is twenty bytes, and a reader may go to one by counting. There is no
/// other space either.
fn table(reader: &mut Reader<'_>, budget: &Budget) -> Result<Section, Refusal> {
    let line = |reader: &mut Reader<'_>| {
        if reader.peek() == Some(b' ') {
            reader.at += 1;
        }
        line_end(reader)
    };
    reader.word(b"xref")?;
    line(reader)?;
    let mut section = Section::new();
    loop {
        if !reader.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            return Ok(section);
        }
        let first = reader.digits()?;
        if reader.peek() != Some(b' ') {
            return Err(unreadable());
        }
        reader.at += 1;
        let count = reader.digits()?;
        line(reader)?;
        for step in 0..count {
            let row = reader
                .bytes
                .get(reader.at..reader.at.saturating_add(20))
                .ok_or_else(unreadable)?;
            let offset = number_in(&row[..10])?;
            let generation = number_in(&row[11..16])?;
            if row[10] != b' '
                || row[16] != b' '
                || !matches!(&row[18..], b" \n" | b" \r" | b"\r\n")
            {
                return Err(unreadable());
            }
            let place = match (row[17], generation) {
                (b'n', 0) => Place::At(offset),
                (b'f', _) => Place::Free,
                _ => return Err(unreadable()),
            };
            reader.at += 20;
            budget.row()?;
            add(&mut section, first.checked_add(step), place)?;
        }
    }
}

fn number_in(digits: &[u8]) -> Result<usize, Refusal> {
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err(unreadable());
    }
    std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or_else(unreadable)
}

fn add(section: &mut Section, number: Option<usize>, place: Place) -> Result<(), Refusal> {
    let number = number
        .and_then(|number| u32::try_from(number).ok())
        .ok_or_else(unreadable)?;
    if section.len() >= MAX_OBJECTS {
        return Err(Refusal::new(messages::TOO_LARGE));
    }
    if section.insert(number, place).is_some() {
        return Err(unreadable());
    }
    Ok(())
}

/// The cross-reference a stream holds.
///
/// Its numbers have the room real programs give them and no row has one a
/// viewer cannot hold, also where the row says that its number is free.
fn stream_section(bytes: &[u8], object: &Object, budget: &Budget) -> Result<Section, Refusal> {
    let entries = object.value.as_dict().ok_or_else(unreadable)?;
    let widths: Vec<usize> = get(entries, "W")
        .and_then(Value::as_list)
        .ok_or_else(unreadable)?
        .iter()
        .map(|width| width.as_usize().ok_or_else(unreadable))
        .collect::<Result<_, _>>()?;
    let [kind_width, one_width, two_width] = widths[..] else {
        return Err(unreadable());
    };
    if one_width == 0 || widths.iter().zip(WIDTHS).any(|(width, most)| *width > most) {
        return Err(unreadable());
    }
    let parameters = get(entries, "DecodeParms").and_then(Value::as_list);
    if parameters.is_some_and(|list| list.contains(&Value::Null)) {
        return Err(unreadable());
    }
    let size = get(entries, "Size")
        .and_then(Value::as_usize)
        .ok_or_else(unreadable)?;
    let index: Vec<usize> = match get(entries, "Index") {
        Some(index) => index
            .as_list()
            .ok_or_else(unreadable)?
            .iter()
            .map(|value| value.as_usize().ok_or_else(unreadable))
            .collect::<Result<_, _>>()?,
        None => vec![0, size],
    };
    let data = open(bytes, object, budget)?;
    let mut rows = data.chunks_exact(kind_width + one_width + two_width);
    let mut section = Section::new();
    for pair in index.chunks(2) {
        let [first, count] = *pair else {
            return Err(unreadable());
        };
        for step in 0..count {
            let row = rows.next().ok_or_else(unreadable)?;
            let field = |from: usize, width: usize| {
                row[from..from + width]
                    .iter()
                    .fold(0u64, |sum, byte| sum << 8 | u64::from(*byte))
            };
            let kind = if kind_width == 0 { 1 } else { field(0, 1) };
            let one = field(kind_width, one_width);
            let two = field(kind_width + one_width, two_width);
            // The first number of a free row is the next free object.
            if kind == 0 && one > size as u64 {
                return Err(unreadable());
            }
            let place = match (kind, two) {
                (0, _) => Place::Free,
                (1, 0) => Place::At(usize::try_from(one).map_err(|_| unreadable())?),
                (2, _) => Place::Packed {
                    container: u32::try_from(one).map_err(|_| unreadable())?,
                    index: usize::try_from(two).map_err(|_| unreadable())?,
                },
                _ => return Err(unreadable()),
            };
            budget.row()?;
            add(&mut section, first.checked_add(step), place)?;
        }
    }
    if rows.next().is_some() {
        return Err(unreadable());
    }
    Ok(section)
}

/// The objects an object stream holds, in order.
fn open_container(
    bytes: &[u8],
    object: &Object,
    budget: &Budget,
) -> Result<Vec<(u32, Value)>, Refusal> {
    let entries = object.value.as_dict().ok_or_else(unreadable)?;
    if !get(entries, "Type").is_some_and(|kind| kind.is_name("ObjStm")) {
        return Err(unreadable());
    }
    let wanted = |name| {
        get(entries, name)
            .and_then(Value::as_usize)
            .ok_or_else(unreadable)
    };
    let (count, first) = (wanted("N")?, wanted("First")?);
    let data = open(bytes, object, budget)?;
    if count > data.len() || first > data.len() {
        return Err(unreadable());
    }
    let mut header = Reader::new(&data[..first], 0);
    let left = &budget.values;
    let mut held = Vec::new();
    let mut after = first;
    for _ in 0..count {
        header.spaces();
        let number = u32::try_from(header.digits()?).map_err(|_| unreadable())?;
        header.spaces();
        let at = first
            .checked_add(header.digits()?)
            // In order and apart, so one value is not read a million times.
            .filter(|at| *at >= after && *at < data.len())
            .ok_or_else(unreadable)?;
        only_a_gap(&data, after, at)?;
        let mut reader = Reader::limited(&data, at, left);
        held.push((number, reader.value()?));
        reader.settle(left);
        after = reader.at;
    }
    only_a_gap(&data, header.at, first)?;
    only_a_gap(&data, after, data.len())?;
    Ok(held)
}

/// Between two values there may be spaces and comments.
fn only_a_gap(data: &[u8], from: usize, to: usize) -> Result<(), Refusal> {
    let mut reader = Reader::new(data, from);
    reader.gap();
    if reader.at < to {
        return Err(unreadable());
    }
    Ok(())
}

/// A stream's bytes, opened. Only what cross-references use: no filter, or
/// Flate with or without a PNG predictor.
///
/// Whatever says how to open it is written in the stream's own dictionary. A
/// reference there, or anything else we would have to skip, is a refusal: a
/// reader that follows it sees another stream than one that does not.
fn open<'a>(bytes: &'a [u8], object: &Object, budget: &Budget) -> Result<Cow<'a, [u8]>, Refusal> {
    let raw = object
        .data
        .clone()
        .and_then(|range| bytes.get(range))
        .ok_or_else(unreadable)?;
    let entries = object.value.as_dict().ok_or_else(unreadable)?;
    // The bytes of these streams are in another file.
    if ["F", "FFilter", "FDecodeParms"]
        .iter()
        .any(|name| get(entries, name).is_some())
    {
        return Err(unreadable());
    }
    let single = |name| match get(entries, name) {
        Some(Value::List(list)) => match &list[..] {
            [only] => Ok(Some(only)),
            _ => Err(unreadable()),
        },
        other => Ok(other),
    };
    let none = Dict::new();
    let parameters = match single("DecodeParms")? {
        Some(Value::Dict(parameters)) => parameters,
        None | Some(Value::Null) => &none,
        Some(_) => return Err(unreadable()),
    };
    // A list with a null, or with nothing, is no filter to one reader and an
    // error to another.
    match single("Filter")? {
        Some(filter) if filter.is_name("FlateDecode") => {}
        None if parameters.is_empty() => return Ok(Cow::Borrowed(raw)),
        _ => return Err(unreadable()),
    }
    let mut settings = [1, 1, 8, 1];
    for (name, value) in parameters {
        let place = match name.as_slice() {
            b"Predictor" => 0,
            b"Colors" => 1,
            b"BitsPerComponent" => 2,
            b"Columns" => 3,
            _ => return Err(unreadable()),
        };
        settings[place] = value.as_usize().ok_or_else(unreadable)?;
    }
    let opened = inflate(raw, budget.opened.get())?;
    budget
        .opened
        .set(budget.opened.get().saturating_sub(opened.len() as u64));
    match settings {
        [1, ..] => Ok(opened.into()),
        [10..=15, 1, 8, columns] => unpredict(&opened, columns).map(Cow::Owned),
        _ => Err(unreadable()),
    }
}

/// Open Flate to its own end. Bytes that stop early, or go on after it, are
/// not a stream every reader opens the same way.
fn inflate(raw: &[u8], limit: u64) -> Result<Vec<u8>, Refusal> {
    let mut machine = flate2::Decompress::new(true);
    let mut out = Vec::new();
    loop {
        if out.len() == out.capacity() {
            out.reserve_exact((out.len() / 2).max(4096));
        }
        let (from, held) = (read_by(&machine), out.len());
        let status = machine
            .decompress_vec(&raw[from..], &mut out, flate2::FlushDecompress::None)
            .map_err(|_| unreadable())?;
        if out.len() as u64 > limit {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        if status == flate2::Status::StreamEnd {
            break;
        }
        if read_by(&machine) == from && out.len() == held {
            return Err(unreadable());
        }
    }
    if raw[read_by(&machine)..].iter().all(|byte| is_space(*byte)) {
        Ok(out)
    } else {
        Err(unreadable())
    }
}

fn read_by(machine: &flate2::Decompress) -> usize {
    usize::try_from(machine.total_in()).unwrap_or(usize::MAX)
}

/// Undo the PNG row filters (one byte per pixel).
fn unpredict(data: &[u8], columns: usize) -> Result<Vec<u8>, Refusal> {
    if columns == 0 || columns > 4096 || !data.len().is_multiple_of(columns + 1) {
        return Err(unreadable());
    }
    let mut out = Vec::with_capacity(data.len());
    let mut above = vec![0u8; columns];
    for row in data.chunks_exact(columns + 1) {
        let mut line = row[1..].to_vec();
        for index in 0..columns {
            let up = above[index];
            let (left, corner) = match index.checked_sub(1) {
                Some(before) => (line[before], above[before]),
                None => (0, 0),
            };
            let guess = match row[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return Err(unreadable()),
            };
            line[index] = line[index].wrapping_add(guess);
        }
        out.extend_from_slice(&line);
        above = line;
    }
    Ok(out)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
    let guess = a + b - c;
    let (from_a, from_b, from_c) = ((guess - a).abs(), (guess - b).abs(), (guess - c).abs());
    if from_a <= from_b && from_a <= from_c {
        left
    } else if from_b <= from_c {
        up
    } else {
        corner
    }
}

impl<'f> View<'f, '_> {
    fn added(&self) -> &'f [Revision] {
        &self.file.revisions[..self.revisions]
    }

    /// Every number a revision so far wrote.
    pub(crate) fn edited(self) -> impl Iterator<Item = u32> + use<'f> {
        let added = self.added().iter();
        added.flat_map(|revision| revision.objects.keys().copied())
    }

    /// The object under this number, or nothing when the number is not used.
    pub(crate) fn object(&self, number: u32) -> Option<Rc<Object>> {
        for revision in self.added().iter().rev() {
            if let Some(object) = revision.objects.get(&number) {
                return Some(object.clone());
            }
            // The number is what holds the file together.
            if revision.scaffolding.contains(&number) {
                return Some(Rc::new(Object::packed(Value::Null)));
            }
        }
        self.file.original.object(number).cloned()
    }

    /// Where an object of ours begins that nobody wrote again.
    fn place(&self, number: u32) -> Option<usize> {
        let mut added = self.added().iter();
        let is_ours = added.all(|revision| !revision.objects.contains_key(&number));
        self.file.original.place(number).filter(|_| is_ours)
    }

    /// The dictionary under this number.
    pub(crate) fn numbered(&self, number: u32) -> Result<Dict, Refusal> {
        let object = self.object(number).ok_or_else(unreadable)?;
        dict(self.file.copied(&object.value)?)
    }

    pub(crate) fn trailer(&self) -> &'f Dict {
        self.added()
            .last()
            .map_or(&self.file.original.trailer, |revision| &revision.trailer)
    }

    pub(crate) fn xref_at(&self) -> usize {
        self.added()
            .last()
            .map_or(self.file.original.xref_at, |revision| revision.xref_at)
    }

    pub(crate) fn xref_is_stream(&self) -> bool {
        self.added()
            .last()
            .is_some_and(|revision| revision.xref_is_stream)
    }

    pub(crate) fn size(&self) -> usize {
        get(self.trailer(), "Size")
            .and_then(Value::as_usize)
            .unwrap_or(0)
    }

    /// The value itself, or what its reference leads to.
    pub(crate) fn resolve(&self, value: &Value) -> Result<Value, Refusal> {
        let Value::Ref(mut number) = *value else {
            return self.file.copied(value);
        };
        for _ in 0..MAX_HOPS {
            let Some(object) = self.object(number) else {
                return Ok(Value::Null);
            };
            match object.value {
                Value::Ref(next) => number = next,
                ref found => return self.file.copied(found),
            }
        }
        Err(unreadable())
    }

    pub(crate) fn dict(&self, value: Option<&Value>) -> Result<Dict, Refusal> {
        match value {
            Some(value) => dict(self.resolve(value)?),
            None => Err(unreadable()),
        }
    }

    pub(crate) fn root(&self) -> Result<u32, Refusal> {
        get(self.trailer(), "Root")
            .and_then(Value::as_ref)
            .ok_or_else(unreadable)
    }

    pub(crate) fn catalog(&self) -> Result<Dict, Refusal> {
        self.dict(get(self.trailer(), "Root"))
    }
}
