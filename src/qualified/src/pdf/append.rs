//! One more revision at the end of a file: evidence, a stamp, or both.
//!
//! The bytes that are there stay a prefix. The cross-reference has the form
//! the file already uses, because a reader may refuse a mixture.
//!
//! What is written follows from the bytes before it and the pieces, and from
//! nothing else: no hour, no name of a program and nothing at random. So
//! `tail` can write a revision again and compare. The second half of the
//! file's `/ID`, which changes with each save (ISO 32000-2, 14.4), is a hash of
//! the revision before and of the objects of this one. A byte that is damaged
//! in a piece therefore shows too.

use std::collections::BTreeMap;
use std::ops::Range;

use super::file::{File, View};
use super::tail::Evidence;
use super::value::{Dict, Value, get};
use crate::algorithm::Hash;
use crate::check::Refusal;
use crate::messages;

/// Room for one timestamp with its certificates, in bytes.
pub(crate) const STAMP_ROOM: usize = 24 * 1024;
/// How deep the first page may lie in the page tree.
const MAX_DEPTH: usize = 64;

/// What the revision waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A signature, as another program adds one.
    #[cfg(test)]
    Approval,
    Stamp,
}

/// A file whose last revision waits for the signature over it.
pub(crate) struct Prepared {
    pdf: Vec<u8>,
    gap: Range<usize>,
}

impl Prepared {
    /// What the bytes the signature covers hash to.
    pub(crate) fn digest(&self, hash: Hash) -> Vec<u8> {
        let mut running = hash.running();
        running.update(&self.pdf[..self.gap.start]);
        running.update(&self.pdf[self.gap.end..]);
        running.finish().as_ref().to_vec()
    }

    /// The bytes the signature covers.
    #[cfg(test)]
    pub(crate) fn covered(&self) -> Vec<u8> {
        [&self.pdf[..self.gap.start], &self.pdf[self.gap.end..]].concat()
    }

    /// Put the signature in its place.
    pub(crate) fn embed(mut self, contents: &[u8]) -> Result<Vec<u8>, Refusal> {
        fill(&mut self.pdf[self.gap], contents)?;
        Ok(self.pdf)
    }
}

/// Write a signature between the brackets. Zeros follow it.
fn fill(gap: &mut [u8], contents: &[u8]) -> Result<(), Refusal> {
    let digits = hex::encode(contents);
    let room = gap.len() - 2;
    if digits.len() > room {
        return Err(Refusal::new(messages::TOO_LARGE));
    }
    gap[1..1 + digits.len()].copy_from_slice(digits.as_bytes());
    Ok(())
}

/// Add evidence in a revision of its own.
pub(crate) fn append_evidence(
    file: &File<'_>,
    evidence: &[(Evidence, &[u8])],
) -> Result<Vec<u8>, Refusal> {
    let (added, _) = added(file, evidence, None)?;
    Ok([&file.bytes[..file.end()], &added].concat())
}

/// Add evidence and a signature field whose signature is not there yet.
/// `room` is the longest signature that will fit, in bytes.
pub(crate) fn append_field(
    file: &File<'_>,
    evidence: &[(Evidence, &[u8])],
    kind: Kind,
    room: usize,
) -> Result<Prepared, Refusal> {
    let (added, gap) = added(file, evidence, Some((kind, room)))?;
    let pdf = [&file.bytes[..file.end()], &added].concat();
    Ok(Prepared { pdf, gap })
}

/// The bytes of one revision of ours behind a file, made of these pieces, and
/// the bytes of the file its stamp leaves out.
pub(super) fn written_again(
    file: &File<'_>,
    evidence: &[(Evidence, &[u8])],
    token: Option<&[u8]>,
) -> Result<(Vec<u8>, Range<usize>), Refusal> {
    let (mut added, gap) = added(file, evidence, token.map(|_| (Kind::Stamp, STAMP_ROOM)))?;
    if let Some(token) = token {
        fill(
            &mut added[gap.start - file.end()..gap.end - file.end()],
            token,
        )?;
    }
    Ok((added, gap))
}

fn added(
    file: &File<'_>,
    evidence: &[(Evidence, &[u8])],
    signature: Option<(Kind, usize)>,
) -> Result<(Vec<u8>, Range<usize>), Refusal> {
    let mut update = Update::new(file)?;
    update.evidence(evidence)?;
    let waiting = match signature {
        Some((kind, room)) => Some((update.field(kind)?, kind, room)),
        None => None,
    };
    update.finish(waiting)
}

enum Body<'p> {
    Value(Value),
    Stream(&'p [u8]),
}

struct Update<'f, 'a, 'p> {
    view: View<'f, 'a>,
    next: u32,
    bodies: BTreeMap<u32, Body<'p>>,
    catalog: Dict,
}

fn reference(number: u32) -> Value {
    Value::Ref(number)
}

fn entry(dict: &mut Dict, name: &str, value: Value) {
    dict.insert(name.as_bytes().to_vec(), value);
}

impl<'f, 'a, 'p> Update<'f, 'a, 'p> {
    fn new(file: &'f File<'a>) -> Result<Self, Refusal> {
        let view = file.last();
        Ok(Self {
            view,
            next: u32::try_from(view.size()).map_err(|_| Refusal::new(messages::TOO_LARGE))?,
            bodies: BTreeMap::new(),
            catalog: view.catalog()?,
        })
    }

    fn number(&mut self) -> u32 {
        let number = self.next;
        self.next += 1;
        number
    }

    fn add(&mut self, value: Value) -> u32 {
        let number = self.number();
        self.bodies.insert(number, Body::Value(value));
        number
    }

    /// Change a dictionary where it lives: in its own object when it has one,
    /// or in the value that is returned.
    fn put(&mut self, place: Option<&Value>, value: Value) -> Value {
        match place {
            Some(Value::Ref(number)) => {
                self.bodies.insert(*number, Body::Value(value));
                reference(*number)
            }
            _ => value,
        }
    }

    fn list(&self, value: Option<&Value>) -> Result<Vec<Value>, Refusal> {
        Ok(match value {
            Some(value) => self
                .view
                .resolve(value)?
                .as_list()
                .map(<[Value]>::to_vec)
                .unwrap_or_default(),
            None => Vec::new(),
        })
    }

    fn evidence(&mut self, evidence: &[(Evidence, &'p [u8])]) -> Result<(), Refusal> {
        if evidence.is_empty() {
            return Ok(());
        }
        let place = get(&self.catalog, "DSS").cloned();
        let mut store = match &place {
            Some(place) => self.view.dict(Some(place))?,
            None => Dict::new(),
        };
        entry(&mut store, "Type", Value::name("DSS"));
        for (name, kind) in Evidence::LISTS {
            let mut held = self.list(get(&store, name))?;
            let before = held.len();
            for (_, bytes) in evidence.iter().filter(|(found, _)| *found == kind) {
                let number = self.number();
                self.bodies.insert(number, Body::Stream(bytes));
                held.push(reference(number));
            }
            if held.len() > before {
                let at = get(&store, name).cloned();
                let value = self.put(at.as_ref(), Value::List(held.into()));
                entry(&mut store, name, value);
            }
        }
        let store = match place {
            Some(place) => self.put(Some(&place), Value::Dict(store)),
            None => reference(self.add(Value::Dict(store))),
        };
        entry(&mut self.catalog, "DSS", store);
        Ok(())
    }

    /// The field, its widget on the first page, and its place in the
    /// structure tree. Returns the number the signature will have.
    fn field(&mut self, kind: Kind) -> Result<u32, Refusal> {
        let page = first_page(self.view, &self.catalog)?;
        let signature = self.number();
        let field = self.number();
        let word = match kind {
            #[cfg(test)]
            Kind::Approval => "Signature",
            Kind::Stamp => "Timestamp",
        };
        let mut widget = Dict::new();
        entry(&mut widget, "Type", Value::name("Annot"));
        entry(&mut widget, "Subtype", Value::name("Widget"));
        entry(&mut widget, "FT", Value::name("Sig"));
        entry(
            &mut widget,
            "Rect",
            Value::List(vec![Value::number(0); 4].into()),
        );
        entry(&mut widget, "F", Value::number(132));
        entry(&mut widget, "P", reference(page));
        entry(&mut widget, "V", reference(signature));
        // The field's own number makes the name its own.
        entry(
            &mut widget,
            "T",
            Value::Text(format!("{word}{field}").into_bytes().into()),
        );
        if let Some(key) = self.tag(page, field)? {
            entry(&mut widget, "StructParent", Value::number(key));
        }
        self.bodies.insert(field, Body::Value(Value::Dict(widget)));

        let place = reference(page);
        let mut dict = self.view.dict(Some(&place))?;
        let at = get(&dict, "Annots").cloned();
        let mut notes = self.list(at.as_ref())?;
        notes.push(reference(field));
        let notes = self.put(at.as_ref(), Value::List(notes.into()));
        if at.as_ref() != Some(&notes) {
            entry(&mut dict, "Annots", notes);
            self.put(Some(&place), Value::Dict(dict));
        }

        let at = get(&self.catalog, "AcroForm").cloned();
        let mut form = match &at {
            Some(form) => self.view.dict(Some(form))?,
            None => Dict::new(),
        };
        let fields_at = get(&form, "Fields").cloned();
        let mut fields = self.list(fields_at.as_ref())?;
        fields.push(reference(field));
        let fields = self.put(fields_at.as_ref(), Value::List(fields.into()));
        entry(&mut form, "Fields", fields);
        entry(&mut form, "SigFlags", Value::number(3));
        let form = self.put(at.as_ref(), Value::Dict(form));
        entry(&mut self.catalog, "AcroForm", form);
        Ok(signature)
    }

    /// A tagged page names its widget in the structure tree. A tree with a
    /// shape we do not write is left alone.
    fn tag(&mut self, page: u32, field: u32) -> Result<Option<usize>, Refusal> {
        let Some(place) = get(&self.catalog, "StructTreeRoot").cloned() else {
            return Ok(None);
        };
        let mut root = self.view.dict(Some(&place))?;
        let first = match get(&root, "K") {
            Some(Value::List(kids)) => kids.first().cloned(),
            other => other.cloned(),
        };
        let (Some(document @ Value::Ref(..)), Some(key), Some(Value::Dict(parents))) = (
            first,
            get(&root, "ParentTreeNextKey").and_then(Value::as_usize),
            get(&root, "ParentTree").cloned(),
        ) else {
            return Ok(None);
        };
        let mut element = self.view.dict(Some(&document))?;
        let (Some(Value::List(mut numbers)), Some(Value::List(mut kids))) =
            (get(&parents, "Nums").cloned(), get(&element, "K").cloned())
        else {
            return Ok(None);
        };
        let mut target = Dict::new();
        entry(&mut target, "Type", Value::name("OBJR"));
        entry(&mut target, "Obj", reference(field));
        entry(&mut target, "Pg", reference(page));
        let mut form = Dict::new();
        entry(&mut form, "Type", Value::name("StructElem"));
        entry(&mut form, "S", Value::name("Form"));
        entry(&mut form, "P", document.clone());
        entry(&mut form, "K", Value::Dict(target));
        let form = reference(self.add(Value::Dict(form)));

        kids.push(form.clone());
        entry(&mut element, "K", Value::List(kids));
        self.put(Some(&document), Value::Dict(element));
        numbers.extend([Value::number(key), form]);
        let mut parents = parents;
        entry(&mut parents, "Nums", Value::List(numbers));
        entry(&mut root, "ParentTree", Value::Dict(parents));
        entry(&mut root, "ParentTreeNextKey", Value::number(key + 1));
        self.put(Some(&place), Value::Dict(root));
        Ok(Some(key))
    }

    /// The bytes this adds, and those of the whole file that wait for the
    /// signature.
    fn finish(
        mut self,
        signature: Option<(u32, Kind, usize)>,
    ) -> Result<(Vec<u8>, Range<usize>), Refusal> {
        let root = self.view.root()?;
        let catalog = std::mem::take(&mut self.catalog);
        self.bodies.insert(root, Body::Value(Value::Dict(catalog)));
        let file = self.view.file;
        let before = &file.bytes[..file.end()];
        // Lists may be long, so there is one copy of them and not a second one
        // from growing.
        let pieces = self.bodies.values().map(|body| match body {
            Body::Value(_) => 0,
            Body::Stream(data) => data.len(),
        });
        let mut out = Vec::with_capacity(pieces.sum::<usize>() + 4 * STAMP_ROOM);
        if before.last() != Some(&b'\n') {
            out.push(b'\n');
        }
        let mut places = BTreeMap::new();
        for (number, body) in &self.bodies {
            places.insert(*number, before.len() + out.len());
            out.extend(format!("{number} 0 obj\n").into_bytes());
            match body {
                Body::Value(value) => value.write(&mut out),
                Body::Stream(data) => {
                    let mut dict = Dict::new();
                    entry(&mut dict, "Length", Value::number(data.len()));
                    Value::Dict(dict).write(&mut out);
                    out.extend(b"\nstream\n");
                    out.extend_from_slice(data);
                    out.extend(b"\nendstream");
                }
            }
            out.extend(b"\nendobj\n");
        }
        let last = file.revisions.last().map_or(0, |revision| revision.start);
        file.work.bytes(before.len() - last + out.len())?;
        let mut print = Hash::Sha256.running();
        print.update(&before[last..]);
        print.update(&out);
        let print = print.finish().as_ref()[..16].to_vec();

        let mut waiting = None;
        if let Some((number, kind, room)) = signature {
            places.insert(number, before.len() + out.len());
            waiting = Some(placeholder(&mut out, number, kind, room));
        }
        self.cross_reference(&mut out, &places, print);
        let Some((range_at, gap)) = waiting else {
            return Ok((out, 0..0));
        };
        let whole = before.len() + gap.start..before.len() + gap.end;
        let numbers = format!("0 {} {} {}", whole.start, whole.end, out.len() - gap.end);
        out[range_at..range_at + numbers.len()].copy_from_slice(numbers.as_bytes());
        Ok((out, whole))
    }

    fn cross_reference(&self, out: &mut Vec<u8>, places: &BTreeMap<u32, usize>, print: Vec<u8>) {
        let at = self.view.file.end() + out.len();
        let stream = self.view.xref_is_stream();
        let mut trailer = Dict::new();
        for name in ["Root", "Info"] {
            if let Some(value) = get(self.view.trailer(), name) {
                entry(&mut trailer, name, value.clone());
            }
        }
        // A program may leave the id out or shorten it. Ours has it whole.
        let ours = get(&self.view.file.original.trailer, "ID").and_then(Value::as_list);
        if let Some(first) = ours.and_then(<[Value]>::first) {
            let id = vec![first.clone(), Value::Text(print.into())];
            entry(&mut trailer, "ID", Value::List(id.into()));
        }
        entry(&mut trailer, "Prev", Value::number(self.view.xref_at()));
        let mut rows: Vec<(u32, usize)> =
            places.iter().map(|(number, at)| (*number, *at)).collect();
        let mut size = self.next;
        if stream {
            rows.push((size, at));
            size += 1;
        }
        entry(&mut trailer, "Size", Value::number(size as usize));
        let runs = runs(&rows);
        if stream {
            let index: Vec<Value> = runs
                .iter()
                .flat_map(|run| [Value::number(run[0].0 as usize), Value::number(run.len())])
                .collect();
            let mut data = Vec::new();
            for (_, at) in &rows {
                data.push(1);
                data.extend_from_slice(&(*at as u64).to_be_bytes()[3..]);
                data.extend([0, 0]);
            }
            entry(&mut trailer, "Type", Value::name("XRef"));
            entry(
                &mut trailer,
                "W",
                Value::List([1, 5, 2].map(Value::number).to_vec().into()),
            );
            entry(&mut trailer, "Index", Value::List(index.into()));
            entry(&mut trailer, "Length", Value::number(data.len()));
            out.extend(format!("{} 0 obj\n", size - 1).into_bytes());
            Value::Dict(trailer).write(out);
            out.extend(b"\nstream\n");
            out.extend(data);
            out.extend(b"\nendstream\nendobj");
        } else {
            out.extend(b"xref\n");
            for run in runs {
                out.extend(format!("{} {}\n", run[0].0, run.len()).into_bytes());
                for (_, at) in run {
                    out.extend(format!("{at:010} 00000 n\r\n").into_bytes());
                }
            }
            out.extend(b"trailer\n");
            Value::Dict(trailer).write(out);
        }
        out.extend(format!("\nstartxref\n{at}\n%%EOF\n").into_bytes());
    }
}

fn first_page(view: View<'_, '_>, catalog: &Dict) -> Result<u32, Refusal> {
    let unreadable = || Refusal::new(messages::UNREADABLE);
    let mut next = get(catalog, "Pages").and_then(Value::as_ref);
    for _ in 0..MAX_DEPTH {
        let number = next.ok_or_else(unreadable)?;
        let node = view.numbered(number)?;
        let Some(kids) = get(&node, "Kids") else {
            return Ok(number);
        };
        next = view
            .resolve(kids)?
            .as_list()
            .and_then(|kids| kids.first()?.as_ref());
    }
    Err(unreadable())
}

/// The signature with zeros for its bytes. Returns where the byte range is
/// written and the bytes it leaves out.
fn placeholder(out: &mut Vec<u8>, number: u32, kind: Kind, room: usize) -> (usize, Range<usize>) {
    let (name, filter) = match kind {
        #[cfg(test)]
        Kind::Approval => ("Sig", "ETSI.CAdES.detached"),
        Kind::Stamp => ("DocTimeStamp", "ETSI.RFC3161"),
    };
    out.extend(
        format!(
            "{number} 0 obj\n<< /Type /{name} /Filter /Adobe.PPKLite /SubFilter /{filter} /ByteRange ["
        )
        .into_bytes(),
    );
    let range_at = out.len();
    out.extend([b' '; 48]);
    out.extend(b"] /Contents ");
    let start = out.len();
    out.push(b'<');
    out.extend(std::iter::repeat_n(b'0', room * 2));
    out.push(b'>');
    let end = out.len();
    out.extend(b" >>\nendobj\n");
    (range_at, start..end)
}

/// Rows whose numbers follow each other.
fn runs(rows: &[(u32, usize)]) -> Vec<&[(u32, usize)]> {
    rows.chunk_by(|one, next| one.0 + 1 == next.0).collect()
}
