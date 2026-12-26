//! A PDF as the file we handed out plus whole revisions after it.
//!
//! The original is read the way a reader does, from its last cross-reference
//! back. What was added is read the other way, from its first byte on: each
//! byte belongs to an object, a cross-reference, a trailer or a gap, and the
//! cross-reference names exactly the objects that are there.
//!
//! All of it is then read a second time as `rebuilt` says, without the
//! cross-reference. Both readings have to give one document: the same root,
//! and under each number the same object. Whatever makes a viewer stumble and
//! rebuild the file, it finds nothing that was not looked at.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use super::changes::Pages;
use super::rebuilt::{Rebuilt, TRAILER_KEYS, poses};
use super::value::{Broken, Dict, Places, Reader, Value, get, is_space};
use crate::check::Refusal;
use crate::messages;
use crate::work::Work;

/// The whole file.
pub(crate) const MAX_FILE: usize = 96 * 1024 * 1024;
/// Objects in one file.
const MAX_OBJECTS: usize = 2_000_000;
/// Revisions, and cross-references in the original.
const MAX_REVISIONS: usize = 64;
/// Revisions after the one with the signature. The evidence and the first stamp
/// take two or three and each renewal two, so this is some fifty years. Files
/// in use have fewer than ten.
const MAX_LATER: usize = 20;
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
const MAX_PADDING: usize = 256;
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
    /// The second number of its name.
    pub(crate) generation: u16,
    /// The stream's bytes in the file, still packed.
    pub(crate) data: Option<Range<usize>>,
    /// Where the values of the object's own dictionary sit in the file.
    pub(crate) places: Places,
}

impl Object {
    fn packed(value: Value) -> Self {
        Self {
            value,
            generation: 0,
            data: None,
            places: Places::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Free,
    At { offset: usize, generation: u16 },
    Packed { container: u32, index: usize },
}

type Section = BTreeMap<u32, Place>;

/// What may still be opened and read.
struct Budget {
    opened: Cell<u64>,
    values: Cell<usize>,
}

impl Budget {
    /// Ours may be as long as it likes.
    fn for_ours() -> Self {
        Self {
            opened: Cell::new(u64::MAX / 2),
            values: Cell::new(usize::MAX / 2),
        }
    }

    fn for_added() -> Self {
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

/// The bytes we handed out.
pub(crate) struct Original<'a> {
    bytes: &'a [u8],
    places: Section,
    pub(crate) trailer: Dict,
    pub(crate) xref_at: usize,
    pub(crate) xref_is_stream: bool,
    read: RefCell<BTreeMap<u32, Option<Rc<Object>>>>,
    /// Where its cross-references begin.
    sections: Vec<usize>,
    budget: Budget,
}

/// One update somebody appended.
pub(crate) struct Revision {
    pub(crate) objects: BTreeMap<u32, Rc<Object>>,
    /// Objects that only hold the file together.
    pub(crate) scaffolding: BTreeSet<u32>,
    pub(crate) trailer: Dict,
    pub(crate) xref_at: usize,
    pub(crate) xref_is_stream: bool,
    /// Just after `%%EOF`.
    pub(crate) eof_at: usize,
    /// After the spaces that follow it.
    pub(crate) end: usize,
}

fn unreadable() -> Refusal {
    Refusal::new(messages::UNREADABLE)
}

impl From<Broken> for Refusal {
    fn from(_: Broken) -> Self {
        unreadable()
    }
}

/// The original and every revision after it.
pub(crate) struct File<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) original: Original<'a>,
    pub(crate) revisions: Vec<Revision>,
    /// The revisions that have an object under a number, in their order.
    touched: BTreeMap<u32, Vec<usize>>,
    budget: Budget,
    pages: OnceCell<Pages>,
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
    /// Read `bytes` as `original` and what was appended to it.
    pub(crate) fn read(original: &[u8], bytes: &'a [u8]) -> Result<Self, Refusal> {
        if bytes.len() > MAX_FILE {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        if original.is_empty() || !bytes.starts_with(original) {
            return Err(Refusal::new(messages::NOT_OUR_FILE));
        }
        let mut file = Self {
            bytes,
            original: Original::read(&bytes[..original.len()])?,
            revisions: Vec::new(),
            budget: Budget::for_added(),
            work: Work::new(),
            touched: BTreeMap::new(),
            pages: OnceCell::new(),
        };
        file.work.bytes(original.len())?;
        file.original.is_the_same_rebuilt()?;
        let mut at = original.len();
        let mut is_signed = false;
        let mut later = 0;
        while at < bytes.len() {
            if file.revisions.len() >= MAX_REVISIONS || later > MAX_LATER {
                return Err(Refusal::new(messages::TOO_LARGE));
            }
            let mut ahead = Reader::new(bytes, at);
            ahead.spaces();
            if ahead.at == bytes.len() {
                if file.revisions.is_empty() {
                    break;
                }
                // Spaces nobody signed. Enough of them push the end out of
                // the place where a viewer looks for it.
                return Err(Refusal::new(messages::NOT_COVERED));
            }
            let revision = file.revision(at)?;
            at = revision.end;
            is_signed |= revision.objects.values().any(|object| {
                let dict = object.value.as_dict();
                dict.is_some_and(|dict| get(dict, "ByteRange").is_some())
            });
            later += usize::from(is_signed);
            for number in revision.objects.keys().chain(&revision.scaffolding) {
                let touched = file.touched.entry(*number).or_default();
                touched.push(file.revisions.len());
            }
            file.revisions.push(revision);
            file.last().references_fit()?;
        }
        Ok(file)
    }

    pub(crate) fn view(&self, revisions: usize) -> View<'_, 'a> {
        View {
            file: self,
            revisions,
        }
    }

    /// The pages of the original.
    pub(crate) fn pages(&self) -> Result<&Pages, Refusal> {
        if let Some(known) = self.pages.get() {
            return Ok(known);
        }
        let read = Pages::read(self.view(0))?;
        Ok(self.pages.get_or_init(|| read))
    }

    /// A stream's bytes, opened.
    pub(crate) fn stream(&self, object: &Object) -> Result<Cow<'a, [u8]>, Refusal> {
        open(self.bytes, object, &self.budget)
    }

    /// The last of the first `revisions` that has an object under a number.
    pub(crate) fn last_touch(&self, number: u32, revisions: usize) -> Option<usize> {
        let touched = self.touched.get(&number)?;
        let before = touched.partition_point(|index| *index < revisions);
        before.checked_sub(1).map(|place| touched[place])
    }

    /// A value to look through. What it holds is shared and not copied, so the
    /// price is that of the look: a long list is gone through again in every
    /// revision.
    pub(crate) fn copied(&self, value: &Value) -> Result<Value, Refusal> {
        self.work.values(value.width())?;
        Ok(value.clone())
    }

    pub(crate) fn last(&self) -> View<'_, 'a> {
        self.view(self.revisions.len())
    }

    fn revision(&self, start: usize) -> Result<Revision, Refusal> {
        let before = self.last();
        let mut scan = Scan {
            is_exact: true,
            ..Scan::default()
        };
        let mut reader =
            Reader::limited(self.bytes, start, &self.budget.values).with_spaces(MAX_PADDING);
        let (section, trailer, xref_at, span) = loop {
            next_line(&mut reader)?;
            if reader.starts_with(b"xref") {
                let xref_at = reader.at;
                // ISO 32000-1, 7.5.8.4: a table leads to a stream only by
                // its own entry for one. A reader that takes the stream for a
                // table sees another file.
                if before.xref_is_stream() {
                    return Err(unreadable());
                }
                let section = table(&mut reader, &self.budget, true)?;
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
        reader.word(b"%%EOF")?;
        let eof_at = reader.at;
        for _ in 0..MAX_LINE_ENDS {
            if matches!(reader.peek(), Some(b'\r' | b'\n')) {
                line_end(&mut reader)?;
            }
        }
        let end = reader.at;
        self.work.bytes(end - start)?;
        let mut headings: Vec<usize> = scan.found.values().map(|(at, ..)| *at).collect();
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
        if objects.iter().any(|(number, object)| {
            let is_root = root.is_some_and(|(root, _)| root == *number);
            poses(object, is_root)
        }) {
            return Err(unreadable());
        }
        let size = get(&trailer, "Size")
            .and_then(Value::as_usize)
            .ok_or_else(unreadable)?;
        let highest = objects.keys().chain(scan.scaffolding.iter()).max();
        if size < before.size() || highest.is_some_and(|number| *number as usize >= size) {
            return Err(unreadable());
        }
        Ok(Revision {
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
    found: BTreeMap<u32, (usize, u16, Rc<Object>)>,
    /// Streams whose length is itself an object: the number, and the length
    /// that was measured, with and without the line end before the keyword.
    lengths: Vec<(u32, (u32, u16), Range<usize>)>,
    scaffolding: BTreeSet<u32>,
    /// Somebody appended this, so it has to be written the usual way.
    is_exact: bool,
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
        let (number, generation) = heading(reader, self.is_exact)?;
        let (value, places) = reader.placed_dict()?;
        reader.gap();
        let mut data = None;
        if reader.starts_with(b"stream") {
            let entries = value.as_dict().ok_or_else(unreadable)?;
            let start = stream_start(reader)?;
            let range = match get(entries, "Length") {
                Some(Value::Ref(to, generation)) => {
                    let measured = measure(reader.bytes, start).ok_or_else(unreadable)?;
                    self.lengths
                        .push((number, (*to, *generation), measured.clone()));
                    measured
                }
                Some(length) => {
                    let length = length.as_usize().ok_or_else(unreadable)?;
                    let end = start.checked_add(length).ok_or_else(unreadable)?;
                    if end > reader.bytes.len() {
                        return Err(unreadable());
                    }
                    start..end
                }
                None => return Err(unreadable()),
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
            generation,
            data,
            places,
        };
        let kind = object
            .value
            .as_dict()
            .filter(|_| object.data.is_some())
            .and_then(|dict| get(dict, "Type"))
            .cloned();
        if matches!(kind, Some(Value::Ref(..))) {
            return Err(unreadable());
        }
        if kind.as_ref().is_some_and(|kind| kind.is_name("XRef")) {
            if self
                .lengths
                .last()
                .is_some_and(|(held, ..)| *held == number)
            {
                return Err(unreadable());
            }
            let trailer = dict(object.value.clone())?;
            let mut section = stream_section(reader.bytes, &object, budget, self.is_exact)?;
            self.scaffolding.insert(number);
            // It may name itself or not; both are common.
            if let Some(place) = section.remove(&number)
                && place
                    != (Place::At {
                        offset: at,
                        generation,
                    })
            {
                return Err(unreadable());
            }
            if self.found.contains_key(&number) {
                return Err(unreadable());
            }
            return Ok(Some((section, trailer)));
        }
        if self
            .found
            .insert(number, (at, generation, Rc::new(object)))
            .is_some()
        {
            return Err(unreadable());
        }
        Ok(None)
    }

    /// A length that is an object of its own has to be the length we measured.
    fn settle_lengths(&mut self, bytes: &[u8], before: View<'_, '_>) -> Result<(), Refusal> {
        for (number, (to, _), measured) in std::mem::take(&mut self.lengths) {
            let length = match self.found.get(&to) {
                Some((_, _, object)) => object.value.as_usize(),
                None => before
                    .object(to)?
                    .and_then(|object| object.value.as_usize()),
            }
            .ok_or_else(unreadable)?;
            let end = measured.start.checked_add(length).ok_or_else(unreadable)?;
            // The measured end includes the line end before the keyword.
            let rest = bytes.get(end..measured.end).ok_or_else(unreadable)?;
            if rest.len() > 2 || !rest.iter().copied().all(is_space) {
                return Err(unreadable());
            }
            if let Some((_, _, object)) = self.found.get_mut(&number) {
                Rc::make_mut(object).data = Some(measured.start..end);
            }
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
                    if *number != 0 && before.object(*number)?.is_some() {
                        return Err(Refusal::new(messages::CONTENT_CHANGED));
                    }
                }
                Place::At { offset, generation } => match self.found.get(number) {
                    Some((at, found, object)) if *at == offset && *found == generation => {
                        if before.generation_now(*number)? != generation {
                            return Err(unreadable());
                        }
                        objects.insert(*number, object.clone());
                    }
                    Some(_) => return Err(unreadable()),
                    // Some programs list an untouched object again.
                    None if before.place(*number) == Some(*place) => {}
                    None => return Err(unreadable()),
                },
                Place::Packed { container, index } => {
                    if self.found.contains_key(number) || before.generation_now(*number)? != 0 {
                        return Err(unreadable());
                    }
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        opened.entry(container)
                    {
                        let Some((_, _, object)) = self.found.get(&container) else {
                            if before.place(*number) == Some(*place) {
                                continue;
                            }
                            return Err(unreadable());
                        };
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
            if before.object(*number)?.is_some() {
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

fn heading(reader: &mut Reader<'_>, is_exact: bool) -> Result<(u32, u16), Refusal> {
    let apart = |reader: &mut Reader<'_>| {
        let start = reader.at;
        reader.gap();
        if is_exact && reader.bytes[start..reader.at] != *b" " {
            return Err(unreadable());
        }
        Ok(())
    };
    let number = u32::try_from(reader.digits()?).map_err(|_| unreadable())?;
    apart(reader)?;
    let generation = u16::try_from(reader.digits()?).map_err(|_| unreadable())?;
    apart(reader)?;
    if !reader.starts_with(b"obj") || number == 0 {
        return Err(unreadable());
    }
    reader.at += 3;
    Ok((number, generation))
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

/// A number written in the dictionary itself, when the name is there.
fn number(dict: &Dict, name: &str) -> Result<Option<usize>, Refusal> {
    get(dict, name)
        .map(|value| value.as_usize().ok_or_else(unreadable))
        .transpose()
}

fn dict(value: Value) -> Result<Dict, Refusal> {
    match value {
        Value::Dict(dict) => Ok(dict),
        _ => Err(unreadable()),
    }
}

/// A classic cross-reference table. The reader stops before `trailer`.
///
/// A row is twenty bytes, and a reader may go to one by counting. In an update
/// (`is_exact`) there is no other space either.
fn table(reader: &mut Reader<'_>, budget: &Budget, is_exact: bool) -> Result<Section, Refusal> {
    let line = |reader: &mut Reader<'_>| {
        if !is_exact {
            reader.spaces();
            return Ok(());
        }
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
        if is_exact && reader.peek() != Some(b' ') {
            return Err(unreadable());
        }
        reader.at += usize::from(is_exact);
        if !is_exact {
            reader.spaces();
        }
        let count = reader.digits()?;
        line(reader)?;
        for step in 0..count {
            let line = reader
                .bytes
                .get(reader.at..reader.at.saturating_add(18))
                .ok_or_else(unreadable)?;
            let offset = number_in(&line[..10])?;
            let generation = number_in(&line[11..16])?;
            if line[10] != b' ' || line[16] != b' ' {
                return Err(unreadable());
            }
            let place = match line[17] {
                b'n' => Place::At {
                    offset,
                    generation: u16::try_from(generation).map_err(|_| unreadable())?,
                },
                b'f' => Place::Free,
                _ => return Err(unreadable()),
            };
            reader.at += 18;
            if is_exact {
                let end = reader.bytes.get(reader.at..reader.at + 2);
                if !matches!(end, Some(b" \n" | b" \r" | b"\r\n")) {
                    return Err(unreadable());
                }
                reader.at += 2;
            } else {
                reader.spaces();
            }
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
/// In an update (`is_exact`) its numbers have the room real programs give them
/// and no row has one a viewer cannot hold, also where the row says that its
/// number is free.
fn stream_section(
    bytes: &[u8],
    object: &Object,
    budget: &Budget,
    is_exact: bool,
) -> Result<Section, Refusal> {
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
    let most = if is_exact { WIDTHS } else { [1, 8, 8] };
    if one_width == 0 || widths.iter().zip(most).any(|(width, most)| *width > most) {
        return Err(unreadable());
    }
    let parameters = get(entries, "DecodeParms").and_then(Value::as_list);
    if is_exact && parameters.is_some_and(|list| list.contains(&Value::Null)) {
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
            if is_exact && kind == 0 && one > size as u64 {
                return Err(unreadable());
            }
            let place = match kind {
                0 => Place::Free,
                1 => Place::At {
                    offset: usize::try_from(one).map_err(|_| unreadable())?,
                    generation: u16::try_from(two).map_err(|_| unreadable())?,
                },
                2 => Place::Packed {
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

impl<'a> Original<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, Refusal> {
        if !bytes.starts_with(b"%PDF-") {
            return Err(unreadable());
        }
        let word = b"startxref";
        let tail = bytes.len().saturating_sub(2048);
        let found = bytes[tail..]
            .windows(word.len())
            .rposition(|window| window == word)
            .ok_or_else(unreadable)?;
        let mut reader = Reader::new(bytes, tail + found + word.len());
        reader.spaces();
        let xref_at = reader.digits()?;
        let mut original = Self {
            bytes,
            places: Section::new(),
            trailer: Dict::new(),
            xref_at,
            xref_is_stream: false,
            read: RefCell::default(),
            sections: Vec::new(),
            budget: Budget::for_ours(),
        };
        let mut next = Some(xref_at);
        let mut from_a_table = false;
        let mut seen = Vec::new();
        while let Some(at) = next {
            if seen.contains(&at) || seen.len() >= MAX_REVISIONS {
                return Err(unreadable());
            }
            seen.push(at);
            let mut reader = Reader::new(bytes, at);
            let (section, trailer) = if reader.starts_with(b"xref") {
                from_a_table = true;
                let section = table(&mut reader, &original.budget, false)?;
                reader.gap();
                reader.word(b"trailer")?;
                (section, dict(reader.value()?)?)
            } else {
                if from_a_table {
                    return Err(unreadable());
                }
                let mut scan = Scan::default();
                reader.gap();
                let read = scan
                    .object(&mut reader, &original.budget)?
                    .ok_or_else(unreadable)?;
                if seen.len() == 1 {
                    original.xref_is_stream = true;
                }
                read
            };
            for (number, place) in section {
                original.places.entry(number).or_insert(place);
            }
            if let Some(at) = number(&trailer, "XRefStm")? {
                original.sections.push(at);
                let mut reader = Reader::new(bytes, at);
                let (section, _) = Scan::default()
                    .object(&mut reader, &original.budget)?
                    .ok_or_else(unreadable)?;
                for (number, place) in section {
                    original.places.entry(number).or_insert(place);
                }
            }
            original.sections.push(at);
            next = number(&trailer, "Prev")?;
            if original.trailer.is_empty() {
                original.trailer = trailer;
            }
        }
        if get(&original.trailer, "Encrypt").is_some()
            || number(&original.trailer, "Size")?.is_none()
        {
            return Err(unreadable());
        }
        Ok(original)
    }

    /// Hold our own bytes against what a viewer finds that rebuilds them. A
    /// title is somebody's text too. Of several objects under one number, and
    /// of several trailers, the last one counts.
    fn is_the_same_rebuilt(&self) -> Result<(), Refusal> {
        let rebuilt = Rebuilt::read(self.bytes, 0..self.bytes.len());
        let after_spaces = |at: usize| {
            let mut reader = Reader::new(self.bytes, at);
            reader.spaces();
            reader.at
        };
        let mut found: Vec<(u32, usize, Option<usize>)> = Vec::new();
        for at in &rebuilt.headings {
            let number = Reader::new(self.bytes, *at).digits()?;
            let number = u32::try_from(number).map_err(|_| unreadable())?;
            found.push((number, *at, None));
        }
        for at in &rebuilt.packed {
            let above = rebuilt.headings.partition_point(|heading| heading < at);
            let (container, heading, _) = *found[..above].last().ok_or_else(unreadable)?;
            let stream = match self.places.get(&container) {
                Some(Place::At { offset, generation }) if after_spaces(*offset) == heading => {
                    self.at(container, *offset, *generation)?
                }
                _ => return Err(unreadable()),
            };
            let held = open_container(self.bytes, &stream, &self.budget)?;
            let held = held.into_iter().enumerate();
            found.extend(held.map(|(index, (number, _))| (number, heading, Some(index))));
        }
        found.sort_unstable();
        for found in found.chunk_by(|one, next| one.0 == next.0) {
            let Some((number, at, index)) = found.last().copied() else {
                continue;
            };
            let is_ours = match (self.places.get(&number), index) {
                (Some(Place::At { offset, .. }), None) => after_spaces(*offset) == at,
                (
                    Some(Place::Packed {
                        container,
                        index: ours,
                    }),
                    Some(index),
                ) => {
                    let container = self.places.get(container);
                    *ours == index
                        && matches!(container, Some(Place::At { offset, .. }) if after_spaces(*offset) == at)
                }
                _ => false,
            };
            // A compressed cross-reference may leave itself out.
            if !is_ours
                && !self
                    .sections
                    .iter()
                    .any(|section| after_spaces(*section) == at)
            {
                return Err(unreadable());
            }
        }
        for key in TRAILER_KEYS {
            let last = rebuilt.keys.iter().rfind(|(_, found)| *found == key);
            let last = last
                .map(|(at, _)| {
                    let mut reader = Reader::new(self.bytes, *at);
                    reader.name()?;
                    reader.value()
                })
                .transpose()?;
            if last.is_some() && last.as_ref() != get(&self.trailer, key) {
                return Err(unreadable());
            }
        }
        Ok(())
    }

    fn object(&self, number: u32) -> Result<Option<Rc<Object>>, Refusal> {
        if let Some(known) = self.read.borrow().get(&number) {
            return Ok(known.clone());
        }
        let read = match self.places.get(&number) {
            None | Some(Place::Free) => None,
            Some(Place::At { offset, generation }) => {
                Some(Rc::new(self.at(number, *offset, *generation)?))
            }
            Some(Place::Packed { container, index }) => {
                let Some(Place::At { offset, generation }) = self.places.get(container) else {
                    return Err(unreadable());
                };
                let stream = self.at(*container, *offset, *generation)?;
                let held = open_container(self.bytes, &stream, &self.budget)?;
                let mut wanted = None;
                // One opened stream answers for every object in it.
                for (place, (name, value)) in held.into_iter().enumerate() {
                    let here = Place::Packed {
                        container: *container,
                        index: place,
                    };
                    if self.places.get(&name) == Some(&here) {
                        let object = Rc::new(Object::packed(value));
                        self.read.borrow_mut().insert(name, Some(object.clone()));
                        if name == number && place == *index {
                            wanted = Some(object);
                        }
                    }
                }
                Some(wanted.ok_or_else(unreadable)?)
            }
        };
        self.read.borrow_mut().insert(number, read.clone());
        Ok(read)
    }

    fn at(&self, number: u32, offset: usize, generation: u16) -> Result<Object, Refusal> {
        let mut scan = Scan::default();
        let mut reader = Reader::new(self.bytes, offset);
        reader.spaces();
        if scan.object(&mut reader, &self.budget)?.is_some() {
            return Err(unreadable());
        }
        let (_, found, object) = scan.found.remove(&number).ok_or_else(unreadable)?;
        let mut object = Rc::unwrap_or_clone(object);
        if found != generation {
            return Err(unreadable());
        }
        if let Some((_, (to, _), measured)) = scan.lengths.pop() {
            let Some(Place::At { offset, generation }) = self.places.get(&to) else {
                return Err(unreadable());
            };
            let mut reader = Reader::new(self.bytes, *offset);
            if heading(&mut reader, false)? != (to, *generation) {
                return Err(unreadable());
            }
            let length = reader.value()?.as_usize().ok_or_else(unreadable)?;
            let end = measured.start.checked_add(length).ok_or_else(unreadable)?;
            if end > self.bytes.len() {
                return Err(unreadable());
            }
            object.data = Some(measured.start..end);
        }
        Ok(object)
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
    pub(crate) fn object(&self, number: u32) -> Result<Option<Rc<Object>>, Refusal> {
        let Some(index) = self.file.last_touch(number, self.revisions) else {
            return self.file.original.object(number);
        };
        let object = self.file.revisions[index].objects.get(&number);
        // Without one the number is what holds the file together.
        Ok(Some(
            object
                .cloned()
                .unwrap_or_else(|| Rc::new(Object::packed(Value::Null))),
        ))
    }

    fn place(&self, number: u32) -> Option<Place> {
        if self.file.last_touch(number, self.revisions).is_some() {
            return None;
        }
        self.file.original.places.get(&number).copied()
    }

    /// The generation an object number is used with.
    pub(crate) fn generation(&self, number: u32) -> Option<u16> {
        match self.file.original.places.get(&number) {
            Some(Place::At { generation, .. }) => Some(*generation),
            Some(Place::Packed { .. }) => Some(0),
            _ => None,
        }
    }

    /// The generation an object has, or a new one begins with.
    fn generation_now(&self, number: u32) -> Result<u16, Refusal> {
        Ok(self.object(number)?.map_or(0, |object| object.generation))
    }

    /// Every reference the last revision brought names an object by both its
    /// numbers. One that does not leads nowhere for one reader and to the
    /// object for another.
    fn references_fit(&self) -> Result<(), Refusal> {
        let Some(revision) = self.added().last() else {
            return Ok(());
        };
        let mut links = Vec::new();
        for object in revision.objects.values() {
            object.value.links(&mut links);
        }
        revision
            .trailer
            .values()
            .for_each(|value| value.links(&mut links));
        for (number, generation) in links {
            if self
                .object(number)?
                .is_some_and(|object| object.generation != generation)
            {
                return Err(unreadable());
            }
        }
        Ok(())
    }

    /// The dictionary under this number.
    pub(crate) fn numbered(&self, number: u32) -> Result<Dict, Refusal> {
        let object = self.object(number)?.ok_or_else(unreadable)?;
        dict(self.file.copied(&object.value)?)
    }

    /// The reference that leads to this object.
    pub(crate) fn reference(&self, number: u32) -> Result<Value, Refusal> {
        Ok(Value::Ref(number, self.generation_now(number)?))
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
            .map_or(self.file.original.xref_is_stream, |revision| {
                revision.xref_is_stream
            })
    }

    pub(crate) fn size(&self) -> usize {
        get(self.trailer(), "Size")
            .and_then(Value::as_usize)
            .unwrap_or(0)
    }

    /// The value itself, or what its reference leads to.
    pub(crate) fn resolve(&self, value: &Value) -> Result<Value, Refusal> {
        let Value::Ref(mut number, mut generation) = *value else {
            return self.file.copied(value);
        };
        for _ in 0..MAX_HOPS {
            let Some(object) = self.object(number)? else {
                return Ok(Value::Null);
            };
            if object.generation != generation {
                return Err(unreadable());
            }
            match object.value {
                Value::Ref(next, its) => (number, generation) = (next, its),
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
            .map(|(number, _)| number)
            .ok_or_else(unreadable)
    }

    pub(crate) fn catalog(&self) -> Result<Dict, Refusal> {
        self.dict(get(self.trailer(), "Root"))
    }
}
