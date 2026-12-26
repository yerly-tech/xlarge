//! One more revision at the end of a file: evidence, a signature field, or both.
//!
//! The bytes that are there stay a prefix. The cross-reference has the form
//! the file already uses, because a reader may refuse a mixture.

use std::collections::BTreeMap;
use std::ops::Range;

use super::changes::{Evidence, Kind, pages};
use super::file::{File, View};
use super::value::{Dict, Value, get};
use crate::algorithm::Hash;
use crate::check::Refusal;
use crate::messages;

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
        let digits = hex::encode(contents);
        let start = self.gap.start + 1;
        if digits.len() > self.gap.len() - 2 {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        self.pdf[start..start + digits.len()].copy_from_slice(digits.as_bytes());
        Ok(self.pdf)
    }
}

/// Add evidence in a revision of its own.
pub(crate) fn append_evidence(
    file: &File<'_>,
    evidence: &[(Evidence, Vec<u8>)],
) -> Result<Vec<u8>, Refusal> {
    let mut update = Update::new(file)?;
    update.evidence(evidence)?;
    Ok(update.finish(None)?.0)
}

/// Add evidence and a signature field whose signature is not there yet.
/// `room` is the longest signature that will fit, in bytes.
pub(crate) fn append_field(
    file: &File<'_>,
    evidence: &[(Evidence, Vec<u8>)],
    kind: Kind,
    room: usize,
) -> Result<Prepared, Refusal> {
    let mut update = Update::new(file)?;
    update.evidence(evidence)?;
    let signature = update.field(kind)?;
    let (pdf, gap) = update.finish(Some((signature, kind, room)))?;
    let gap = gap.ok_or_else(|| Refusal::new(messages::UNREADABLE))?;
    Ok(Prepared { pdf, gap })
}

enum Body {
    Value(Value),
    Stream(Dict, Vec<u8>),
}

struct Update<'f, 'a> {
    view: View<'f, 'a>,
    next: u32,
    bodies: BTreeMap<u32, Body>,
    catalog: Dict,
}

fn reference(number: u32) -> Value {
    Value::Ref(number, 0)
}

fn entry(dict: &mut Dict, name: &str, value: Value) {
    dict.insert(name.as_bytes().to_vec(), value);
}

impl<'f, 'a> Update<'f, 'a> {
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
            Some(Value::Ref(number, generation)) => {
                self.bodies.insert(*number, Body::Value(value));
                Value::Ref(*number, *generation)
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

    fn evidence(&mut self, evidence: &[(Evidence, Vec<u8>)]) -> Result<(), Refusal> {
        if evidence.is_empty() {
            return Ok(());
        }
        let place = get(&self.catalog, "DSS").cloned();
        let mut store = match &place {
            Some(place) => self.view.dict(Some(place))?,
            None => Dict::new(),
        };
        entry(&mut store, "Type", Value::name("DSS"));
        for (kind, name) in [
            (Evidence::Certificate, "Certs"),
            (Evidence::Ocsp, "OCSPs"),
            (Evidence::Crl, "CRLs"),
        ] {
            let mut held = self.list(get(&store, name))?;
            let before = held.len();
            for (_, bytes) in evidence.iter().filter(|(found, _)| *found == kind) {
                let number = self.number();
                self.bodies
                    .insert(number, Body::Stream(Dict::new(), bytes.clone()));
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
        let page = *pages(self.view, &self.catalog)?
            .first()
            .ok_or_else(|| Refusal::new(messages::UNREADABLE))?;
        let signature = self.number();
        let field = self.number();
        let word = match kind {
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
        entry(&mut widget, "P", self.view.reference(page)?);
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

        let place = self.view.reference(page)?;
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
        entry(&mut target, "Pg", self.view.reference(page)?);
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

    fn finish(
        mut self,
        signature: Option<(u32, Kind, usize)>,
    ) -> Result<(Vec<u8>, Option<Range<usize>>), Refusal> {
        let root = self.view.root()?;
        let catalog = std::mem::take(&mut self.catalog);
        self.bodies.insert(root, Body::Value(Value::Dict(catalog)));
        let mut out = self.view.file.bytes.to_vec();
        if out.last() != Some(&b'\n') {
            out.push(b'\n');
        }
        let mut places = BTreeMap::new();
        for (number, body) in &self.bodies {
            let generation = self.view.generation(*number).unwrap_or(0);
            places.insert(*number, (out.len(), generation));
            out.extend(format!("{number} {generation} obj\n").into_bytes());
            match body {
                Body::Value(value) => value.write(&mut out),
                Body::Stream(dict, data) => {
                    let mut dict = dict.clone();
                    entry(&mut dict, "Length", Value::number(data.len()));
                    Value::Dict(dict).write(&mut out);
                    out.extend(b"\nstream\n");
                    out.extend(data);
                    out.extend(b"\nendstream");
                }
            }
            out.extend(b"\nendobj\n");
        }
        let mut waiting = None;
        if let Some((number, kind, room)) = signature {
            places.insert(number, (out.len(), 0));
            waiting = Some(placeholder(&mut out, number, kind, room));
        }
        self.cross_reference(&mut out, &places);
        let gap = waiting.map(|(range_at, gap)| {
            let numbers = format!("0 {} {} {}", gap.start, gap.end, out.len() - gap.end);
            out[range_at..range_at + numbers.len()].copy_from_slice(numbers.as_bytes());
            gap
        });
        Ok((out, gap))
    }

    fn cross_reference(&self, out: &mut Vec<u8>, places: &BTreeMap<u32, (usize, u16)>) {
        let at = out.len();
        let stream = self.view.xref_is_stream();
        let mut trailer = Dict::new();
        for name in ["Root", "Info", "ID"] {
            if let Some(value) = get(self.view.trailer(), name) {
                entry(&mut trailer, name, value.clone());
            }
        }
        entry(&mut trailer, "Prev", Value::number(self.view.xref_at()));
        let mut rows: Vec<(u32, usize, u16)> = places
            .iter()
            .map(|(number, (at, generation))| (*number, *at, *generation))
            .collect();
        let mut size = self.next;
        if stream {
            rows.push((size, at, 0));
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
            for (_, at, generation) in &rows {
                data.push(1);
                data.extend_from_slice(&(*at as u64).to_be_bytes()[3..]);
                data.extend_from_slice(&generation.to_be_bytes());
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
                for (_, at, generation) in run {
                    out.extend(format!("{at:010} {generation:05} n\r\n").into_bytes());
                }
            }
            out.extend(b"trailer\n");
            Value::Dict(trailer).write(out);
        }
        out.extend(format!("\nstartxref\n{at}\n%%EOF\n").into_bytes());
    }
}

/// The signature with zeros for its bytes. Returns where the byte range is
/// written and the bytes it leaves out.
fn placeholder(out: &mut Vec<u8>, number: u32, kind: Kind, room: usize) -> (usize, Range<usize>) {
    let (name, filter) = match kind {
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
fn runs(rows: &[(u32, usize, u16)]) -> Vec<&[(u32, usize, u16)]> {
    rows.chunk_by(|one, next| one.0 + 1 == next.0).collect()
}
