//! The bytes we hand out, and what they look like.
//!
//! Every PDF of the product is printed by typst, and typst writes one kind of
//! file: a header, the objects from 1 on in the order of their numbers with
//! nothing between them, one table that says where each of them begins, and
//! four entries in the trailer. That is what is asked here, before anything
//! else, and byte for byte where the bytes are always the same. So no number
//! is there twice, no object is packed or has another generation, and a viewer
//! that rebuilds the file finds what the table says. The test beside this
//! prints each kind of page and asks the same.
//!
//! One thing is ours and not typst's: an empty place for a signature, which
//! `with_signature_place` writes into the same single revision.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::rc::Rc;

use super::changes::pages;
use super::file::{File, MAX_FILE, MAX_PADDING, Object, dict, object, unreadable};
use super::rebuilt::{Rebuilt, poses};
use super::value::{Dict, Reader, Value, get};
use crate::check::Refusal;
use crate::messages;
use crate::work::Work;

const HEADER: &[u8] = b"%PDF-1.7\n%\x80\x80\x80\x80\n\n";
/// What a link has. It is the only note typst writes on a page.
const LINK: &[&[u8]] = &[
    b"Type",
    b"Subtype",
    b"Rect",
    b"Border",
    b"A",
    b"Dest",
    b"F",
    b"StructParent",
    b"Contents",
];

/// A file of ours.
pub(crate) struct Original {
    /// Each object and where it begins, from number 1 on.
    objects: Vec<(usize, Rc<Object>)>,
    pub(crate) trailer: Dict,
    pub(crate) xref_at: usize,
    pub(super) length: usize,
}

impl Original {
    /// Read `bytes` when they have the shape of a file we wrote.
    pub(super) fn read(bytes: &[u8], work: &Work) -> Result<Self, Refusal> {
        if bytes.len() > MAX_FILE {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        // Both readings of it.
        work.bytes(2 * bytes.len())?;
        Self::written(bytes, work)
            .and_then(|read| read.has_our_kinds().then_some(read).ok_or_else(unreadable))
            .map_err(|refusal| match refusal.key() {
                messages::TOO_LARGE => refusal,
                _ => Refusal::new(messages::NOT_WRITTEN_HERE),
            })
    }

    fn written(bytes: &[u8], work: &Work) -> Result<Self, Refusal> {
        let reader = |at| Reader::new(bytes, at).with_spaces(MAX_PADDING);
        let goes_on = |at: usize, with: &[u8]| {
            let found = bytes.get(at..).is_some_and(|rest| rest.starts_with(with));
            found.then_some(at + with.len()).ok_or_else(unreadable)
        };
        let mut at = goes_on(0, HEADER)?;
        let mut objects = Vec::new();
        while !bytes[at..].starts_with(b"xref") {
            goes_on(at, format!("{} 0 obj\n", objects.len() + 1).as_bytes())?;
            let mut reader = reader(at);
            let (_, found, length) = object(&mut reader)?;
            work.values(reader.spent())?;
            if length.is_some() {
                return Err(unreadable());
            }
            objects.push((at, Rc::new(found)));
            at = goes_on(reader.at, b"\n")?;
        }
        let xref_at = at;
        let places: Vec<usize> = objects.iter().map(|(at, _)| *at).collect();
        let at = goes_on(at, table(&places).as_bytes())?;
        let mut reader = reader(at);
        let trailer = dict(reader.value()?)?;
        let end = goes_on(reader.at, ending(xref_at).as_bytes())?;
        let rebuilt = Rebuilt::read(bytes, 0..bytes.len());
        let is_whole = end == bytes.len()
            && trailer.keys().eq([&b"ID"[..], b"Info", b"Root", b"Size"])
            && get(&trailer, "Size").and_then(Value::as_usize) == Some(objects.len() + 1)
            && rebuilt.headings == places
            && rebuilt.trailers == [at - b"trailer\n".len()]
            && rebuilt.keys.iter().all(|(key, _)| (at..end).contains(key));
        if !is_whole {
            return Err(unreadable());
        }
        Ok(Self {
            objects,
            trailer,
            xref_at,
            length: end,
        })
    }

    /// No form, no field and no note but a link and our own empty place, and
    /// nothing that some viewer takes for a part of the file itself.
    fn has_our_kinds(&self) -> bool {
        let root = get(&self.trailer, "Root").and_then(Value::as_ref);
        let form = root
            .and_then(|root| self.dict(root))
            .and_then(|catalog| get(catalog, "AcroForm"));
        let last = u32::try_from(self.objects.len()).unwrap_or(0);
        let place = form.map(|_| last);
        if form.is_some_and(|form| *form != form_of(last) || !self.is_our_place(last)) {
            return false;
        }
        (1..).zip(&self.objects).all(|(number, (_, object))| {
            let Some(dict) = object.value.as_dict() else {
                return true;
            };
            let notes = match get(dict, "Annots") {
                None => &[],
                Some(Value::List(notes)) => &notes[..],
                Some(_) => return false,
            };
            let is_known =
                |note: u32| Some(note) == place || self.dict(note).is_some_and(is_a_link);
            !poses(object, root == Some(number))
                && (get(dict, "FT").is_none() || place == Some(number))
                && notes.iter().all(|note| note.as_ref().is_some_and(is_known))
        })
    }

    fn is_our_place(&self, number: u32) -> bool {
        let Some(found) = self.dict(number) else {
            return false;
        };
        let (Some(page), Some(sides)) = (
            get(found, "P").and_then(Value::as_ref),
            get(found, "Rect").and_then(Value::as_list),
        ) else {
            return false;
        };
        let sides: Vec<usize> = sides.iter().filter_map(Value::as_usize).collect();
        let is_on_it = self
            .dict(page)
            .and_then(|page| get(page, "Annots")?.as_list())
            .is_some_and(|notes| notes.last() == Some(&Value::Ref(number)));
        is_on_it
            && matches!(sides[..], [left, bottom, right, top]
                if left < right && bottom < top && *found == empty_place(page, [left, bottom, right, top]))
    }

    fn dict(&self, number: u32) -> Option<&Dict> {
        let (_, object) = self.objects.get((number as usize).checked_sub(1)?)?;
        object.value.as_dict()
    }

    pub(super) fn object(&self, number: u32) -> Option<&Rc<Object>> {
        let place = (number as usize).checked_sub(1)?;
        self.objects.get(place).map(|(_, object)| object)
    }

    /// Where an object begins.
    pub(super) fn place(&self, number: u32) -> Option<usize> {
        let place = (number as usize).checked_sub(1)?;
        self.objects.get(place).map(|(at, _)| *at)
    }
}

/// The cross-reference of objects that begin at these places.
fn table(places: &[usize]) -> String {
    let mut out = format!("xref\n0 {}\n0000000000 65535 f\r\n", places.len() + 1);
    for place in places {
        // Writing to a string does not fail.
        let _ = write!(out, "{place:010} 00000 n\r\n");
    }
    out.push_str("trailer\n");
    out
}

fn ending(xref_at: usize) -> String {
    format!("\nstartxref\n{xref_at}\n%%EOF")
}

/// A link leads to a place in the file or to an address, and does nothing else.
fn is_a_link(note: &Dict) -> bool {
    let is_address = |action: &Value| {
        action.as_dict().is_some_and(|action| {
            action.keys().eq([&b"S"[..], b"Type", b"URI"])
                && get(action, "S").is_some_and(|kind| kind.is_name("URI"))
        })
    };
    get(note, "Subtype").is_some_and(|kind| kind.is_name("Link"))
        && note.keys().all(|name| LINK.contains(&name.as_slice()))
        && get(note, "A").is_none_or(is_address)
}

fn dict_of<const N: usize>(entries: [(&str, Value); N]) -> Dict {
    let entries = entries.map(|(name, value)| (name.as_bytes().to_vec(), value));
    BTreeMap::from(entries).into()
}

fn form_of(place: u32) -> Value {
    let fields = Value::List(vec![Value::Ref(place)].into());
    Value::Dict(dict_of([
        ("Fields", fields),
        ("SigFlags", Value::number(1)),
    ]))
}

fn empty_place(page: u32, sides: [usize; 4]) -> Dict {
    dict_of([
        ("Type", Value::name("Annot")),
        ("Subtype", Value::name("Widget")),
        ("FT", Value::name("Sig")),
        ("T", Value::Text(b"Approver".to_vec().into())),
        (
            "Rect",
            Value::List(sides.map(Value::number).to_vec().into()),
        ),
        ("F", Value::number(4)),
        ("P", Value::Ref(page)),
    ])
}

/// Whether a page may go out for signing: it has the shape of an original, so
/// that a signature on it can be held against something when it comes back.
///
/// Every page the product prints has it. The one exception is a page with
/// somebody else's PDF behind it (`with_extra_pdfs`): a name in that file, such
/// as a drawing called `/Info`, cannot be written in other words. The person
/// reads that here, and not after somebody signed.
pub fn ready_to_sign(pdf: &[u8]) -> Result<(), Refusal> {
    match Original::read(pdf, &Work::new()) {
        Err(refusal) if refusal.key() == messages::NOT_WRITTEN_HERE => {
            Err(Refusal::new(messages::CANNOT_GO_OUT))
        }
        read => read.map(|_| ()),
    }
}

/// A PDF of ours with an empty place where the signature may be seen: a
/// rectangle (left, bottom, right, top) in points on a page, counted from 0.
///
/// It stays one revision: the page and the catalog are written where they
/// were, the place comes last, and the table follows. A file that has a place
/// or was signed is refused, and so is one that is not `ready_to_sign`.
pub fn with_signature_place(
    pdf: &[u8],
    page: usize,
    sides: [usize; 4],
) -> Result<Vec<u8>, Refusal> {
    ready_to_sign(pdf)?;
    let file = File::read(pdf, pdf)?;
    let view = file.view(0);
    let (root, mut catalog) = (view.root()?, view.catalog()?);
    let page = *pages(view, &catalog)?.get(page).ok_or_else(unreadable)?;
    let place = view.size() as u32;
    let mut on_page = view.numbered(page)?;
    let mut notes = get(&on_page, "Annots")
        .and_then(Value::as_list)
        .map_or_else(Vec::new, <[Value]>::to_vec);
    notes.push(Value::Ref(place));
    on_page.insert(b"Annots".to_vec(), Value::List(notes.into()));
    if catalog
        .insert(b"AcroForm".to_vec(), form_of(place))
        .is_some()
    {
        return Err(Refusal::new(messages::MORE_THAN_ONE));
    }
    let written = BTreeMap::from([
        (root, catalog),
        (page, on_page),
        (place, empty_place(page, sides)),
    ]);
    let mut trailer = view.trailer().clone();
    trailer.insert(b"Size".to_vec(), Value::number(place as usize + 1));

    let mut out = HEADER.to_vec();
    let mut places = Vec::new();
    for number in 1..=place {
        places.push(out.len());
        let ours = &file.original;
        match (written.get(&number), ours.place(number)) {
            (None, Some(from)) => {
                let to = ours.place(number + 1).unwrap_or(ours.xref_at);
                out.extend(&pdf[from..to]);
            }
            (body, _) => {
                out.extend(format!("{number} 0 obj\n").into_bytes());
                Value::Dict(body.cloned().unwrap_or_default()).write(&mut out);
                out.extend(b"\nendobj\n");
            }
        }
    }
    let xref_at = out.len();
    out.extend(table(&places).into_bytes());
    Value::Dict(trailer).write(&mut out);
    out.extend(ending(xref_at).into_bytes());
    // A place that is no rectangle is refused here.
    Original::read(&out, &Work::new())?;
    Ok(out)
}

#[cfg(test)]
pub(super) mod tests;
