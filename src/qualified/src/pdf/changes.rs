//! What the revisions after our bytes changed.
//!
//! Every object of every added revision needs a reason to be there. The
//! reasons are few: a signature field and its signature, a document timestamp,
//! the evidence, and the handful of old objects a signature has to touch, each
//! only in the way a signature touches it. An object without a reason is a
//! refusal, so a new trick has to look like a signature to get past here.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use super::file::{File, Object, Revision, View};
use super::shown;
use super::value::{Dict, List, Value, get};
use super::xmp;
use crate::certificate::is_certificate;
use crate::check::Refusal;
use crate::messages;
use crate::revocation::{is_answer, is_list};

/// Pages and page-tree nodes, and nodes of the parent tree.
const MAX_NODES: usize = 200_000;
/// Certificates, answers and lists in one file. A signature with its stamps
/// needs some dozens after many years.
const MAX_EVIDENCE: usize = 512;
/// The metadata of a report is a few kilobytes, padding and all.
const MAX_PACKET: usize = 256 * 1024;

/// The two kinds of signature a loaded file may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Approval,
    Stamp,
}

/// One signature dictionary whose byte range covers its whole revision.
#[derive(Debug, Clone)]
pub(crate) struct Signature {
    pub(crate) kind: Kind,
    /// The revision it is in, counted from the first one after our bytes.
    pub(crate) revision: usize,
    /// The value of `/Contents`, with its padding.
    pub(crate) contents: Vec<u8>,
    /// The bytes that are not covered.
    pub(crate) gap: Range<usize>,
    /// Where the covered bytes end.
    pub(crate) end: usize,
    /// The PAdES profile, and not the older one Acrobat defined.
    pub(crate) pades: bool,
}

/// What kind of evidence a stream in the DSS is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Evidence {
    Certificate,
    Ocsp,
    Crl,
}

/// One piece of evidence and the revision that brought it.
#[derive(Debug, Clone)]
pub(crate) struct Carried<'a> {
    pub(crate) kind: Evidence,
    pub(crate) revision: usize,
    pub(crate) bytes: Cow<'a, [u8]>,
}

/// What a loaded file turned out to be.
#[derive(Debug)]
pub(crate) struct Judged<'a> {
    pub(crate) approval: Signature,
    /// Document timestamps, oldest first.
    pub(crate) stamps: Vec<Signature>,
    pub(crate) evidence: Vec<Carried<'a>>,
}

fn refuse<T>(key: &'static str) -> Result<T, Refusal> {
    Err(Refusal::new(key))
}

/// Every revision is a signature, a stamp or evidence, and nothing else.
pub(crate) fn judge<'a>(file: &File<'a>) -> Result<Judged<'a>, Refusal> {
    let (approval, stamps) = reasons(file)?;
    // The last word is not about reasons: whatever a page shows is the same.
    shown::unchanged(file, approval.revision)?;
    Ok(Judged {
        approval,
        stamps,
        evidence: evidence(file)?,
    })
}

/// Every object of every revision has a reason to be there. Returns the
/// signature and the stamps.
pub(super) fn reasons(file: &File<'_>) -> Result<(Signature, Vec<Signature>), Refusal> {
    if already_signed(file)? {
        return refuse(messages::MORE_THAN_ONE);
    }
    let mut approval: Option<Signature> = None;
    let mut stamps = Vec::new();
    let mut open: BTreeSet<u32> = BTreeSet::new();
    let mut dangling: BTreeSet<u32> = BTreeSet::new();
    for (index, revision) in file.revisions.iter().enumerate() {
        let mut step = Step::new(file, index, revision, approval.is_some(), &dangling)?;
        step.run()?;
        for number in &step.filled {
            open.remove(number);
        }
        open.extend(&step.left_open);
        // Each covers its whole revision, so there is no room for two.
        if step.signatures.len() > 1 {
            return refuse(messages::MORE_THAN_ONE);
        }
        for signature in step.signatures {
            match signature.kind {
                Kind::Approval if approval.is_some() => return refuse(messages::MORE_THAN_ONE),
                Kind::Approval => approval = Some(signature),
                Kind::Stamp if approval.is_none() => return refuse(messages::SOMETHING_ADDED),
                Kind::Stamp => stamps.push(signature),
            }
        }
        let after = file.view(index + 1);
        let mut refs = Vec::new();
        for object in revision.objects.values() {
            object.value.refs(&mut refs);
        }
        for number in refs {
            if after.object(number)?.is_none() {
                dangling.insert(number);
            }
        }
    }
    let Some(approval) = approval else {
        return refuse(messages::NO_SIGNATURE);
    };
    if !open.is_empty() {
        return refuse(messages::SOMETHING_ADDED);
    }
    let last = file.revisions.len() - 1;
    for signature in std::iter::once(&approval).chain(&stamps) {
        if signature.revision == last && signature.end != file.bytes.len() {
            return refuse(messages::NOT_COVERED);
        }
    }
    Ok((approval, stamps))
}

/// The original must not already carry somebody's signature.
fn already_signed(file: &File<'_>) -> Result<bool, Refusal> {
    let view = file.view(0);
    let catalog = view.catalog()?;
    let Some(form) = get(&catalog, "AcroForm") else {
        return Ok(false);
    };
    let form = view.dict(Some(form))?;
    for field in list(view, get(&form, "Fields"))? {
        let field = view.dict(Some(&field))?;
        if is_signature_field(&field) && get(&field, "V").is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn is_signature_field(field: &Dict) -> bool {
    get(field, "FT").is_some_and(|kind| kind.is_name("Sig"))
}

/// A list, whether it is written in place or behind a reference.
pub(super) fn list(view: View<'_, '_>, value: Option<&Value>) -> Result<List, Refusal> {
    match value.map(|value| view.resolve(value)).transpose()? {
        None | Some(Value::Null) => Ok(List::default()),
        Some(Value::List(list)) => Ok(list),
        Some(_) => refuse(messages::UNREADABLE),
    }
}

/// The names whose values are not the same in both.
pub(super) fn differing<'d>(before: &'d Dict, after: &'d Dict) -> BTreeSet<&'d [u8]> {
    before
        .keys()
        .chain(after.keys())
        .filter(|name| before.get(*name) != after.get(*name))
        .map(Vec::as_slice)
        .collect()
}

/// What `after` has that `before` did not, when everything old is still there
/// in its order.
fn grown(before: &[Value], after: &[Value]) -> Option<Vec<Value>> {
    let mut old = before.iter().peekable();
    let mut added = Vec::new();
    for item in after {
        if old.peek() == Some(&item) {
            old.next();
        } else {
            added.push(item.clone());
        }
    }
    old.next().is_none().then_some(added)
}

pub(super) fn same(file: &File<'_>, one: &Object, other: &Object) -> bool {
    let bytes = |object: &Object| object.data.clone().and_then(|range| file.bytes.get(range));
    if one.generation != other.generation || bytes(one) != bytes(other) {
        return false;
    }
    match (&one.value, &other.value) {
        (Value::Dict(first), Value::Dict(second)) if one.data.is_some() => differing(first, second)
            .iter()
            .all(|name| *name == b"Length"),
        (first, second) => first == second,
    }
}

/// Whether an object is still the kind of thing it was: a stream or not, a
/// list or a dictionary, and by its own name the same type.
fn is_still(old: &Object, new: &Object) -> bool {
    old.data.is_some() == new.data.is_some()
        && match (&old.value, &new.value) {
            (Value::Dict(old), Value::Dict(new)) => ["Type", "Subtype"]
                .iter()
                .all(|name| get(old, name) == get(new, name)),
            (Value::List(_), Value::List(_)) => true,
            _ => false,
        }
}

struct Step<'f, 'a> {
    file: &'f File<'a>,
    index: usize,
    revision: &'f Revision,
    before: View<'f, 'a>,
    after: View<'f, 'a>,
    /// The first number the original does not use.
    ours: usize,
    /// Whether an earlier revision has the signature.
    signed: bool,
    /// The key for a changed object: something else once the file is signed.
    changed_key: &'static str,
    added_key: &'static str,
    changed: BTreeSet<u32>,
    new: BTreeSet<u32>,
    explained: BTreeSet<u32>,
    widgets: BTreeSet<u32>,
    /// What a signature's own widgets are drawn with.
    pictures: Vec<Value>,
    /// The streams the lists of the evidence name.
    evidence: BTreeSet<u32>,
    signatures: Vec<Signature>,
    filled: Vec<u32>,
    left_open: Vec<u32>,
}

impl<'f, 'a> Step<'f, 'a> {
    fn new(
        file: &'f File<'a>,
        index: usize,
        revision: &'f Revision,
        signed: bool,
        dangling: &BTreeSet<u32>,
    ) -> Result<Self, Refusal> {
        let before = file.view(index);
        let ours = file.view(0).size();
        let (changed_key, added_key) = if signed {
            (messages::ADDED_AFTER, messages::ADDED_AFTER)
        } else {
            (messages::CONTENT_CHANGED, messages::SOMETHING_ADDED)
        };
        let mut changed = BTreeSet::new();
        let mut new = BTreeSet::new();
        for (number, object) in &revision.objects {
            match before.object(*number)? {
                Some(old) if same(file, &old, object) => {}
                Some(_) => {
                    changed.insert(*number);
                }
                // A number our file left free, or that an earlier object
                // already points at, would give an old object a new meaning.
                None if (*number as usize) < ours || dangling.contains(number) => {
                    return refuse(changed_key);
                }
                None => {
                    new.insert(*number);
                }
            }
        }
        Ok(Self {
            file,
            index,
            revision,
            before,
            after: file.view(index + 1),
            ours,
            signed,
            changed_key,
            added_key,
            changed,
            new,
            explained: BTreeSet::new(),
            widgets: BTreeSet::new(),
            pictures: Vec::new(),
            evidence: BTreeSet::new(),
            signatures: Vec::new(),
            filled: Vec::new(),
            left_open: Vec::new(),
        })
    }

    fn run(&mut self) -> Result<(), Refusal> {
        self.trailer()?;
        let root = self.after.root()?;
        let before = self.before.catalog()?;
        let after = self.after.catalog()?;
        for name in differing(&before, &after) {
            match name {
                b"AcroForm" | b"DSS" | b"Extensions" | b"Metadata" => {}
                b"Version" if matches!(get(&after, "Version"), Some(Value::Name(_))) => {}
                b"Perms" => return refuse(messages::CERTIFYING),
                _ => return refuse(self.changed_key),
            }
        }
        self.explained.insert(root);
        // Names and levels of the standards in use. It has no room for objects.
        let mut led = Vec::new();
        if get(&before, "Extensions") != get(&after, "Extensions")
            && let Some(extensions) = get(&after, "Extensions")
        {
            extensions.refs(&mut led);
        }
        if !led.is_empty() {
            return refuse(self.added_key);
        }
        self.form(&before, &after)?;
        self.pages()?;
        self.evidence(&before, &after)?;
        self.information()?;
        self.metadata(&before, &after)?;
        self.structure(&before)?;
        if self
            .changed
            .iter()
            .any(|number| !self.explained.contains(number))
        {
            return refuse(self.changed_key);
        }
        if self
            .new
            .iter()
            .any(|number| !self.explained.contains(number))
        {
            return refuse(self.added_key);
        }
        self.streams(&after)
    }

    fn trailer(&self) -> Result<(), Refusal> {
        let (before, after) = (self.before.trailer(), self.after.trailer());
        if get(before, "Root") != get(after, "Root") {
            return refuse(self.changed_key);
        }
        // After the signature a trailer says what all of them say, and no more.
        let is_usual = |name: &&[u8]| {
            matches!(
                *name,
                b"Size" | b"Root" | b"Info" | b"ID" | b"Prev" | b"Type" | b"W" | b"Index"
            ) || matches!(*name, b"Filter" | b"DecodeParms" | b"Length")
        };
        let mut said = differing(before, after).into_iter();
        if self.signed && !said.all(|name| is_usual(&name) || !after.contains_key(name)) {
            return refuse(self.changed_key);
        }
        // A trailer may leave the id out. One that has it has ours.
        let first = |trailer| match get(trailer, "ID") {
            Some(Value::List(id)) => Ok(id.first()),
            Some(_) => refuse(messages::UNREADABLE),
            None => Ok(None),
        };
        if let (Some(old), Some(new)) = (first(before)?, first(after)?)
            && old != new
        {
            return refuse(messages::NOT_OUR_FILE);
        }
        Ok(())
    }

    /// Explain every new object `value` leads to.
    fn mark(&mut self, value: Option<&Value>) -> Result<(), Refusal> {
        let mut explained = std::mem::take(&mut self.explained);
        let marked = self.new_behind(value, &mut explained);
        self.explained = explained;
        marked
    }

    /// Add every new object `value` leads to to those that are `known`.
    fn new_behind(&self, value: Option<&Value>, known: &mut BTreeSet<u32>) -> Result<(), Refusal> {
        let mut waiting = Vec::new();
        if let Some(value) = value {
            value.refs(&mut waiting);
        }
        self.file.work.values(waiting.len())?;
        while let Some(number) = waiting.pop() {
            if self.new.contains(&number)
                && known.insert(number)
                && let Some(object) = self.revision.objects.get(&number)
            {
                object.value.refs(&mut waiting);
            }
        }
        Ok(())
    }

    /// What a widget is drawn with has a reason, and may hold streams.
    fn picture(&mut self, value: Option<&Value>) -> Result<(), Refusal> {
        self.pictures.extend(value.cloned());
        self.mark(value)
    }

    /// Every stream that came is one of three things, and says nothing else of
    /// itself: evidence, the metadata, or what a signature is drawn with. The
    /// streams that hold the file together are matched with it in `file`. A
    /// stream anywhere else could be anything, and somebody would have to find
    /// out what each viewer takes it for.
    fn streams(&self, catalog: &Dict) -> Result<(), Refusal> {
        let mut drawn = BTreeSet::new();
        for picture in &self.pictures {
            self.new_behind(Some(picture), &mut drawn)?;
        }
        let metadata = get(catalog, "Metadata").and_then(Value::as_ref);
        for number in self.changed.union(&self.new) {
            let Some(object) = self.revision.objects.get(number) else {
                continue;
            };
            if object.data.is_none() {
                continue;
            }
            let kind = object.value.as_dict().and_then(|dict| get(dict, "Type"));
            let is_one_of = |names: &[&str]| {
                kind.is_none_or(|kind| names.iter().any(|name| kind.is_name(name)))
            };
            let fits = if self.evidence.contains(number) {
                kind.is_none()
            } else if metadata.is_some_and(|(metadata, _)| metadata == *number) {
                is_one_of(&["Metadata"])
            } else {
                drawn.contains(number) && is_one_of(&["XObject", "Pattern", "CMap"])
            };
            if !fits {
                return refuse(self.added_key);
            }
        }
        Ok(())
    }

    fn new_dict(&self, value: &Value) -> Result<(u32, Rc<Object>, Dict), Refusal> {
        let found = value
            .as_ref()
            .filter(|(number, _)| self.new.contains(number))
            .and_then(|(number, _)| {
                let object = self.revision.objects.get(&number)?;
                Some((number, object.clone(), object.value.as_dict()?.clone()))
            });
        found.ok_or_else(|| Refusal::new(self.added_key))
    }

    /// The form gained signature fields, or an empty one was signed.
    fn form(&mut self, before: &Dict, after: &Dict) -> Result<(), Refusal> {
        let old = get(before, "AcroForm");
        let Some(new) = get(after, "AcroForm") else {
            return match old {
                Some(_) => refuse(self.changed_key),
                None => Ok(()),
            };
        };
        let old_form = match old {
            Some(form) => self.before.dict(Some(form))?,
            None => Dict::new(),
        };
        let new_form = self.after.dict(Some(new))?;
        for name in differing(&old_form, &new_form) {
            let fresh = !old_form.contains_key(name);
            match (name, new_form.get(name)) {
                (b"Fields", Some(_)) | (b"SigFlags", Some(Value::Number(_))) => {}
                (b"DA", Some(Value::Text(_))) | (b"DR", Some(_))
                    if fresh && !leans_on_the_form(self.before, before)? => {}
                (b"NeedAppearances", Some(Value::Bool(false))) if fresh && !self.signed => {}
                _ => return refuse(self.changed_key),
            }
        }
        self.explain(new, old)?;
        if !old_form.contains_key(b"DR".as_slice()) {
            self.mark(get(&new_form, "DR"))?;
        }
        if let Some(fields) = get(&new_form, "Fields") {
            self.explain(fields, get(&old_form, "Fields"))?;
        }
        let old_fields = list(self.before, get(&old_form, "Fields"))?;
        let new_fields = list(self.after, get(&new_form, "Fields"))?;
        let Some(added) = grown(&old_fields, &new_fields) else {
            return refuse(self.changed_key);
        };
        for field in &added {
            self.new_field(field)?;
        }
        for field in &old_fields {
            self.old_field(field)?;
        }
        Ok(())
    }

    /// The object behind a reference has a reason when its number was free, or
    /// when the same place led to it before and it is still what it was. A new
    /// reference to an old object is no reason to write that object again.
    fn explain(&mut self, value: &Value, before: Option<&Value>) -> Result<(), Refusal> {
        let Some((number, _)) = value.as_ref() else {
            return Ok(());
        };
        let is_free = self.new.contains(&number);
        let was_here = self.changed.contains(&number) && before == Some(value);
        if is_free || was_here && self.is_what_it_was(number)? {
            self.explained.insert(number);
        }
        Ok(())
    }

    fn is_what_it_was(&self, number: u32) -> Result<bool, Refusal> {
        let (old, new) = (self.before.object(number)?, self.after.object(number)?);
        Ok(matches!((old, new), (Some(old), Some(new)) if is_still(&old, &new)))
    }

    fn new_field(&mut self, field: &Value) -> Result<(), Refusal> {
        let (number, _, dict) = self.new_dict(field)?;
        if !is_signature_field(&dict) {
            return refuse(self.changed_key);
        }
        self.explained.insert(number);
        for name in dict.keys() {
            if !matches!(
                name.as_slice(),
                b"FT" | b"T" | b"TU" | b"V" | b"Ff" | b"Kids" | b"Lock" | b"SV" | b"DA"
            ) && !is_widget_key(name)
            {
                return refuse(self.added_key);
            }
        }
        self.mark(get(&dict, "Lock"))?;
        self.mark(get(&dict, "SV"))?;
        self.new_widget(number, &dict)?;
        for kid in list(self.after, get(&dict, "Kids"))? {
            let (kid, _, widget) = self.new_dict(&kid)?;
            if !widget
                .keys()
                .all(|name| is_widget_key(name) || name == b"Parent")
                || get(&widget, "Parent")
                    .and_then(Value::as_ref)
                    .map(|(up, _)| up)
                    != Some(number)
            {
                return refuse(self.added_key);
            }
            self.explained.insert(kid);
            self.new_widget(kid, &widget)?;
        }
        if let Some(kids) = get(&dict, "Kids") {
            self.explain(kids, None)?;
        }
        match get(&dict, "V") {
            Some(value) => self.signature(value),
            None => {
                self.left_open.push(number);
                Ok(())
            }
        }
    }

    fn new_widget(&mut self, number: u32, widget: &Dict) -> Result<(), Refusal> {
        if is_drawn(self.after, widget)? {
            return refuse(messages::DRAWN);
        }
        if !is_widget(widget) {
            return refuse(self.added_key);
        }
        self.widgets.insert(number);
        for name in ["BS", "OC"] {
            self.mark(get(widget, name))?;
        }
        self.picture(get(widget, "AP"))?;
        self.picture(get(widget, "MK"))
    }

    /// An empty signature field that was there is signed in this revision.
    fn old_field(&mut self, field: &Value) -> Result<(), Refusal> {
        let Some((number, _)) = field.as_ref() else {
            return Ok(());
        };
        let (Some(old), Some(new)) = (self.before.object(number)?, self.after.object(number)?)
        else {
            return Ok(());
        };
        let (Some(old), Some(new)) = (old.value.as_dict(), new.value.as_dict()) else {
            return Ok(());
        };
        if !self.changed.contains(&number) || !is_signature_field(old) || get(old, "V").is_some() {
            return Ok(());
        }
        let Some(value) = get(new, "V") else {
            return refuse(self.changed_key);
        };
        self.appearance(number, old, new, true)?;
        // A widget that was drawn all along would show the new signature.
        if self.signed && shows_a_widget(self.after, new)? {
            return refuse(self.changed_key);
        }
        for kid in list(self.before, get(old, "Kids"))? {
            let Some((kid, _)) = kid.as_ref().filter(|(kid, _)| self.changed.contains(kid)) else {
                continue;
            };
            if let (Some(old), Some(new)) = (self.before.object(kid)?, self.after.object(kid)?)
                && let (Some(old), Some(new)) = (old.value.as_dict(), new.value.as_dict())
            {
                self.appearance(kid, old, new, false)?;
            }
        }
        self.signature(value)?;
        self.filled.push(number);
        Ok(())
    }

    fn appearance(
        &mut self,
        number: u32,
        old: &Dict,
        new: &Dict,
        is_field: bool,
    ) -> Result<(), Refusal> {
        for name in differing(old, new) {
            if !(name == b"V" && is_field || is_filled_in(self.after, number, new, name)?) {
                return refuse(self.changed_key);
            }
        }
        // A place we drew for a signature may show the one signature there
        // is. A field somebody added may not, and nothing that is filled
        // after the signature may, least of all a stamp: anybody can buy one.
        if is_drawn(self.after, new)? {
            if self.signed {
                return refuse(self.changed_key);
            }
            if number as usize >= self.ours {
                return refuse(messages::DRAWN);
            }
        }
        self.explained.insert(number);
        self.mark(get(new, "BS"))?;
        self.picture(get(new, "AP"))?;
        self.picture(get(new, "MK"))
    }

    fn signature(&mut self, value: &Value) -> Result<(), Refusal> {
        let (number, object, dict) = self.new_dict(value)?;
        self.explained.insert(number);
        let named =
            |name: &str, wanted: &str| get(&dict, name).is_some_and(|found| found.is_name(wanted));
        let kind = match get(&dict, "Type") {
            _ if named("Type", "DocTimeStamp") => Kind::Stamp,
            None => Kind::Approval,
            _ if named("Type", "Sig") => Kind::Approval,
            _ => return refuse(self.added_key),
        };
        let pades = named("SubFilter", "ETSI.CAdES.detached");
        let known = match kind {
            Kind::Stamp => named("SubFilter", "ETSI.RFC3161"),
            Kind::Approval => pades || named("SubFilter", "adbe.pkcs7.detached"),
        };
        if !known {
            return refuse(messages::SIGNATURE_UNREADABLE);
        }
        for reference in list(self.after, get(&dict, "Reference"))? {
            let reference = self.after.dict(Some(&reference))?;
            if !get(&reference, "TransformMethod").is_some_and(|method| method.is_name("FieldMDP"))
            {
                return refuse(messages::CERTIFYING);
            }
        }
        self.mark(Some(&Value::Dict(dict.clone())))?;

        let not_covered = || Refusal::new(messages::NOT_COVERED);
        let place = object
            .places
            .get(b"Contents".as_slice())
            .filter(|place| self.file.bytes.get(place.start) == Some(&b'<'))
            .ok_or_else(not_covered)?;
        let Some(Value::Text(contents)) = get(&dict, "Contents") else {
            return refuse(messages::NOT_COVERED);
        };
        let range: Vec<usize> = get(&dict, "ByteRange")
            .and_then(Value::as_list)
            .ok_or_else(not_covered)?
            .iter()
            .map(|number| number.as_usize().ok_or_else(not_covered))
            .collect::<Result<_, _>>()?;
        let [0, first, second, length] = range[..] else {
            return refuse(messages::NOT_COVERED);
        };
        let end = second.checked_add(length).ok_or_else(not_covered)?;
        // The brackets around the digits may be covered or not. Either way
        // nothing but the digits can change.
        let whole = first == place.start && second == place.end;
        let digits = first == place.start + 1 && second + 1 == place.end;
        if !(whole || digits) || end < self.revision.eof_at || end > self.revision.end {
            return refuse(messages::NOT_COVERED);
        }
        self.signatures.push(Signature {
            kind,
            revision: self.index,
            contents: contents.to_vec(),
            gap: first..second,
            end,
            pades,
        });
        Ok(())
    }

    /// Pages may list the new widgets. Nothing else about a page may change.
    fn pages(&mut self) -> Result<(), Refusal> {
        if self
            .changed
            .iter()
            .all(|number| self.explained.contains(number))
        {
            return Ok(());
        }
        for number in self.file.pages()?.touched_by(self.before, &self.changed)? {
            let old = self.before.numbered(number)?;
            let new = self.after.numbered(number)?;
            let (old_notes, new_notes) = (get(&old, "Annots"), get(&new, "Annots"));
            let notes_changed = old_notes
                .and_then(Value::as_ref)
                .is_some_and(|(notes, _)| self.changed.contains(&notes));
            if !self.changed.contains(&number) && !notes_changed {
                continue;
            }
            if differing(&old, &new).iter().any(|name| *name != b"Annots") {
                return refuse(self.changed_key);
            }
            let added = grown(
                &list(self.before, old_notes)?,
                &list(self.after, new_notes)?,
            );
            let ours = |note: &Value| {
                note.as_ref()
                    .is_some_and(|(note, _)| self.widgets.contains(&note))
            };
            if !added.is_some_and(|added| added.iter().all(ours)) {
                return refuse(self.changed_key);
            }
            self.explained.insert(number);
            if let Some(notes) = new_notes {
                self.explain(notes, old_notes)?;
            }
        }
        Ok(())
    }

    fn evidence(&mut self, before: &Dict, after: &Dict) -> Result<(), Refusal> {
        let Some(store) = get(after, "DSS") else {
            return match get(before, "DSS") {
                Some(_) => refuse(self.changed_key),
                None => Ok(()),
            };
        };
        let dict = self.after.dict(Some(store))?;
        if !dict.keys().all(|name| {
            matches!(
                name.as_slice(),
                b"Type" | b"VRI" | b"Certs" | b"OCSPs" | b"CRLs"
            )
        }) {
            return refuse(self.added_key);
        }
        for (name, _) in EVIDENCE {
            let named = list(self.after, get(&dict, name))?;
            let named = named.iter().filter_map(Value::as_ref);
            self.evidence.extend(named.map(|(number, _)| number));
        }
        self.mark(Some(store))?;
        self.mark(Some(&Value::Dict(dict)))?;
        // The store and its lists may be written again where they were,
        // unless a signature's drawing uses the same object. A certificate,
        // an answer or a list of an issuer stays as it came.
        let kept = self.kept(get(before, "DSS"), store)?;
        let drawn = self.reach(get(before, "AcroForm"))?;
        for number in kept {
            if self.changed.contains(&number)
                && number as usize >= self.ours
                && !drawn.contains(&number)
                && let (Some(old), Some(new)) =
                    (self.before.object(number)?, self.after.object(number)?)
                && new.data.is_none()
                && is_still(&old, &new)
            {
                self.explained.insert(number);
                self.mark(Some(&new.value))?;
            }
        }
        Ok(())
    }

    /// The objects the same place led to before and leads to now.
    fn kept(&self, before: Option<&Value>, after: &Value) -> Result<BTreeSet<u32>, Refusal> {
        let mut kept = BTreeSet::new();
        let mut waiting = Vec::from_iter(before.map(|before| (before.clone(), after.clone())));
        while let Some(pair) = waiting.pop() {
            match pair {
                (Value::Ref(old, _), Value::Ref(new, _)) if old == new => {
                    if kept.insert(new)
                        && let (Some(old), Some(new)) =
                            (self.before.object(old)?, self.after.object(new)?)
                    {
                        waiting
                            .push((self.file.copied(&old.value)?, self.file.copied(&new.value)?));
                    }
                }
                (Value::Dict(old), Value::Dict(new)) => {
                    waiting.extend(
                        old.iter()
                            .filter_map(|(name, old)| Some((old.clone(), new.get(name)?.clone()))),
                    );
                }
                // A place in a list is known by what it leads to.
                (Value::List(old), Value::List(new)) => {
                    let new: BTreeSet<u32> = new
                        .iter()
                        .filter_map(Value::as_ref)
                        .map(|(number, _)| number)
                        .collect();
                    waiting.extend(
                        old.into_iter()
                            .filter(|item| {
                                item.as_ref()
                                    .is_some_and(|(number, _)| new.contains(&number))
                            })
                            .map(|item| (item.clone(), item)),
                    );
                }
                _ => {}
            }
        }
        Ok(kept)
    }

    /// The added and changed objects a value led to before this revision.
    fn reach(&self, value: Option<&Value>) -> Result<BTreeSet<u32>, Refusal> {
        let mut waiting = Vec::new();
        if let Some(value) = value {
            value.refs(&mut waiting);
        }
        let mut seen = BTreeSet::new();
        while let Some(number) = waiting.pop() {
            let added = self.file.last_touch(number, self.index).is_some();
            if added
                && seen.insert(number)
                && let Some(object) = self.before.object(number)?
            {
                self.file.work.values(object.value.size())?;
                object.value.refs(&mut waiting);
            }
        }
        Ok(seen)
    }

    /// The document information: when it was changed and by what program.
    fn information(&mut self) -> Result<(), Refusal> {
        let old = get(self.before.trailer(), "Info");
        let new = get(self.after.trailer(), "Info");
        let read = |view: View<'_, '_>, value: Option<&Value>| match value {
            Some(value) => match view.resolve(value)? {
                Value::Dict(dict) => Ok(dict),
                Value::Null => Ok(Dict::new()),
                _ => refuse(messages::UNREADABLE),
            },
            None => Ok(Dict::new()),
        };
        // A trailer that leaves the information out leaves it as it was.
        if new.is_none() {
            return Ok(());
        }
        let (before, after) = (read(self.before, old)?, read(self.after, new)?);
        let allowed = |name: &&[u8]| {
            matches!(*name, b"ModDate" | b"Producer")
                && matches!(after.get(*name), Some(Value::Text(_)))
        };
        if !differing(&before, &after).iter().all(allowed) {
            return refuse(self.changed_key);
        }
        if let Some(new) = new {
            self.explain(new, old)?;
        }
        Ok(())
    }

    /// The metadata may be written again with the same title and author.
    ///
    /// Signing programs built on iText note their name and the hour in the
    /// information and the metadata each time they save, and so again when
    /// they add evidence. Once the file is signed that is only for the packet
    /// that is there: a further revision brings no other one.
    fn metadata(&mut self, before: &Dict, after: &Dict) -> Result<(), Refusal> {
        let (old, new) = (get(before, "Metadata"), get(after, "Metadata"));
        let touched = old
            .and_then(Value::as_ref)
            .is_some_and(|(number, _)| self.changed.contains(&number));
        if old == new && !touched {
            return Ok(());
        }
        if self.signed && old != new {
            return refuse(self.changed_key);
        }
        let read =
            |view: View<'_, '_>, value: Option<&Value>| -> Result<Option<Vec<u8>>, Refusal> {
                let Some((number, _)) = value.and_then(Value::as_ref) else {
                    return Ok(None);
                };
                let Some(object) = view.object(number)? else {
                    return Ok(None);
                };
                if !object
                    .value
                    .as_dict()
                    .and_then(|dict| get(dict, "Type"))
                    .is_some_and(|kind| kind.is_name("Metadata"))
                {
                    return refuse(messages::CONTENT_CHANGED);
                }
                let packed = object.data.as_ref().map_or(0, Range::len);
                let packet = self.file.stream(&object)?;
                if packed.max(packet.len()) > MAX_PACKET {
                    return refuse(messages::TOO_LARGE);
                }
                // Reading one is a few looks at each byte.
                self.file.work.bytes(packet.len().saturating_mul(16))?;
                Ok(Some(packet.into_owned()))
            };
        let old_text = match old {
            Some(_) => read(self.before, old)?,
            None => Some(Vec::new()),
        };
        let Some(old_text) = old_text else {
            return refuse(messages::UNREADABLE);
        };
        let Some(new_text) = read(self.after, new)? else {
            return refuse(self.changed_key);
        };
        if xmp::described(&old_text) != xmp::described(&new_text) {
            return refuse(self.changed_key);
        }
        if let Some(new) = new {
            self.explain(new, old)?;
        }
        Ok(())
    }

    /// A tagged page gains a form element for the signature's widget.
    fn structure(&mut self, catalog: &Dict) -> Result<(), Refusal> {
        let left: Vec<u32> = self
            .changed
            .iter()
            .copied()
            .filter(|number| !self.explained.contains(number))
            .collect();
        let Some((root, _)) = get(catalog, "StructTreeRoot").and_then(Value::as_ref) else {
            return Ok(());
        };
        if left.is_empty() {
            return Ok(());
        }
        let tree = self.before.numbered(root)?;
        let nodes = number_nodes(self.before, get(&tree, "ParentTree"))?;
        for number in left {
            let old = self.before.numbered(number)?;
            let new = self.after.numbered(number)?;
            let names = differing(&old, &new);
            let is_element = get(&old, "Type").is_some_and(|kind| kind.is_name("StructElem"))
                || get(&old, "S").is_some() && get(&old, "P").is_some();
            let fits = if number == root {
                names
                    .iter()
                    .all(|name| matches!(*name, b"K" | b"ParentTree" | b"ParentTreeNextKey"))
                    && matches!(
                        get(&new, "ParentTreeNextKey"),
                        None | Some(Value::Number(_))
                    )
                    && self.kids_grew(&old, &new)?
                    && self.parents_grew(get(&old, "ParentTree"), get(&new, "ParentTree"))?
            } else if nodes.contains(&number) {
                self.numbers_grew(&old, &new)?
            } else {
                is_element
                    && names.iter().all(|name| *name == b"K")
                    && self.kids_grew(&old, &new)?
            };
            if !fits {
                return refuse(self.changed_key);
            }
            self.explained.insert(number);
        }
        Ok(())
    }

    fn kids_grew(&mut self, old: &Dict, new: &Dict) -> Result<bool, Refusal> {
        let kids = |view: View<'_, '_>, dict: &Dict| match get(dict, "K") {
            None => Ok::<_, Refusal>(List::default()),
            Some(value) => match view.resolve(value)? {
                Value::List(list) => Ok(list),
                _ => Ok(vec![value.clone()].into()),
            },
        };
        let Some(added) = grown(&kids(self.before, old)?, &kids(self.after, new)?) else {
            return Ok(false);
        };
        if let Some(kids) = get(new, "K") {
            self.explain_new(kids);
        }
        self.all_form_elements(&added)
    }

    fn explain_new(&mut self, value: &Value) {
        if let Some((number, _)) = value.as_ref()
            && self.new.contains(&number)
        {
            self.explained.insert(number);
        }
    }

    fn parents_grew(&mut self, old: Option<&Value>, new: Option<&Value>) -> Result<bool, Refusal> {
        match (old, new) {
            (Some(Value::Dict(old)), Some(Value::Dict(new))) => self.numbers_grew(old, new),
            (None, Some(Value::Dict(new))) => self.numbers_grew(&Dict::new(), new),
            (old, new) => Ok(old == new),
        }
    }

    fn numbers_grew(&mut self, old: &Dict, new: &Dict) -> Result<bool, Refusal> {
        if differing(old, new)
            .iter()
            .any(|name| !matches!(*name, b"Nums" | b"Limits"))
        {
            return Ok(false);
        }
        let Some(added) = grown(
            &list(self.before, get(old, "Nums"))?,
            &list(self.after, get(new, "Nums"))?,
        ) else {
            return Ok(false);
        };
        let mut elements = Vec::new();
        for pair in added.chunks(2) {
            let [Value::Number(_), element] = pair else {
                return Ok(false);
            };
            elements.push(element.clone());
        }
        self.all_form_elements(&elements)
    }

    fn all_form_elements(&mut self, added: &[Value]) -> Result<bool, Refusal> {
        for element in added {
            let (number, _, dict) = self.new_dict(element)?;
            let known = dict
                .keys()
                .all(|name| matches!(name.as_slice(), b"Type" | b"S" | b"P" | b"K" | b"Pg"));
            if !known || !get(&dict, "S").is_some_and(|kind| kind.is_name("Form")) {
                return Ok(false);
            }
            let kids = match get(&dict, "K")
                .map(|kid| self.after.resolve(kid))
                .transpose()?
            {
                Some(Value::List(kids)) => kids,
                Some(kid) => vec![kid].into(),
                None => List::default(),
            };
            for kid in &kids {
                let kid = self.after.dict(Some(kid))?;
                if !get(&kid, "Obj")
                    .and_then(Value::as_ref)
                    .is_some_and(|(number, _)| self.widgets.contains(&number))
                {
                    return Ok(false);
                }
            }
            self.explained.insert(number);
            self.mark(get(&dict, "K"))?;
        }
        Ok(true)
    }
}

/// Whether anything is drawn the way the form says for all its fields: a
/// field that is not a signature, or free text on a page.
///
/// PDFBox writes /DA and /DR into any form it opens without them
/// (`AcroFormDefaultsProcessor`), and so do the stamping programs built on it.
/// Where nothing leans on them they draw nothing.
pub(super) fn leans_on_the_form(view: View<'_, '_>, catalog: &Dict) -> Result<bool, Refusal> {
    // Free text listens to a form that is not there yet, too.
    let form = match get(catalog, "AcroForm") {
        Some(form) => view.dict(Some(form))?,
        None => Dict::new(),
    };
    let signs = |dict: &Dict, above: bool| match get(dict, "FT") {
        Some(_) => is_signature_field(dict),
        None => above,
    };
    let fields = list(view, get(&form, "Fields"))?;
    let mut waiting: Vec<(Value, bool)> = fields.into_iter().map(|field| (field, false)).collect();
    let mut seen = 0;
    while let Some((field, above)) = waiting.pop() {
        seen += 1;
        if seen > MAX_NODES {
            return refuse(messages::UNREADABLE);
        }
        let field = view.dict(Some(&field))?;
        let is_signature = signs(&field, above);
        let kids = list(view, get(&field, "Kids"))?;
        if kids.is_empty() && !is_signature {
            return Ok(true);
        }
        waiting.extend(kids.into_iter().map(|kid| (kid, is_signature)));
    }
    for page in pages(view, catalog)? {
        for note in list(view, get(&view.numbered(page)?, "Annots"))? {
            let note = view.dict(Some(&note))?;
            let is_kind = |name| get(&note, "Subtype").is_some_and(|kind| kind.is_name(name));
            let above = match get(&note, "Parent") {
                Some(parent) if is_kind("Widget") => is_signature_field(&view.dict(Some(parent))?),
                _ => false,
            };
            let listens = is_kind("Widget") || get(&note, "DA").is_some();
            if is_kind("FreeText") || listens && !signs(&note, above) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether a signing program writes this into an empty place it fills, as it
/// is in `widget`. iText and OpenPDF set /P and /F, PDFBox /F and, when the
/// signature is not to be seen, an empty rectangle.
pub(super) fn is_filled_in(
    view: View<'_, '_>,
    number: u32,
    widget: &Dict,
    name: &[u8],
) -> Result<bool, Refusal> {
    Ok(match (name, widget.get(name)) {
        (b"AP" | b"MK" | b"DA" | b"F" | b"M" | b"BS", _) => true,
        (b"NM", Some(Value::Text(_))) | (b"Ff", Some(Value::Number(_))) => true,
        (b"Rect", Some(_)) => !is_drawn(view, widget)?,
        // The page that lists it, and no other.
        (b"P", Some(page)) => list(view, get(&view.dict(Some(page))?, "Annots"))?
            .iter()
            .filter_map(Value::as_ref)
            .any(|(note, _)| note == number),
        _ => false,
    })
}

/// Whether a note is the kind that stands for a field. Another kind is drawn
/// by rules of its own, whatever its rectangle.
pub(super) fn is_widget(note: &Dict) -> bool {
    get(note, "Subtype").is_none_or(|kind| kind.is_name("Widget"))
}

/// Whether one of a field's widgets covers any of its page.
pub(super) fn shows_a_widget(view: View<'_, '_>, field: &Dict) -> Result<bool, Refusal> {
    for kid in list(view, get(field, "Kids"))? {
        if is_drawn(view, &view.dict(Some(&kid))?)? {
            return Ok(true);
        }
    }
    is_drawn(view, field)
}

/// Whether the widget covers any of the page.
pub(super) fn is_drawn(view: View<'_, '_>, widget: &Dict) -> Result<bool, Refusal> {
    const HIDDEN: usize = 2;
    // Ten flags are defined. A viewer keeps as many bits as it has room for.
    const ALL: usize = 0xffff;
    match get(widget, "F").map(Value::as_usize) {
        Some(None) => return refuse(messages::UNREADABLE),
        Some(Some(flags)) if flags > ALL => return refuse(messages::UNREADABLE),
        Some(Some(flags)) if flags & HIDDEN != 0 => return Ok(false),
        _ => {}
    }
    let rect = list(view, get(widget, "Rect"))?;
    if rect.is_empty() {
        return Ok(false);
    }
    // A number has one spelling once it is read, so two sides are the same
    // when they are written the same.
    let [left, bottom, right, top] = &rect[..] else {
        return refuse(messages::UNREADABLE);
    };
    if !rect.iter().all(|side| matches!(side, Value::Number(_))) {
        return refuse(messages::UNREADABLE);
    }
    Ok(left != right && bottom != top)
}

/// The keys of an annotation that shows a signature. An action is not one.
fn is_widget_key(name: &[u8]) -> bool {
    matches!(
        name,
        b"Type"
            | b"Subtype"
            | b"Rect"
            | b"F"
            | b"P"
            | b"M"
            | b"NM"
            | b"AP"
            | b"AS"
            | b"MK"
            | b"BS"
            | b"Border"
            | b"H"
            | b"C"
            | b"OC"
            | b"Q"
            | b"StructParent"
    )
}

/// The pages of the file we handed out. No revision that is taken changes
/// which they are, so they are looked up once, and a revision only looks at
/// those it touches.
pub(crate) struct Pages {
    leaves: BTreeSet<u32>,
    /// The pages whose list of annotations is this object.
    listed: BTreeMap<u32, Vec<u32>>,
}

impl Pages {
    pub(super) fn read(original: View<'_, '_>) -> Result<Self, Refusal> {
        let leaves = pages(original, &original.catalog()?)?;
        let mut listed: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for page in &leaves {
            if let Some(notes) = notes_of(original, *page)? {
                listed.entry(notes).or_default().push(*page);
            }
        }
        Ok(Self {
            leaves: leaves.into_iter().collect(),
            listed,
        })
    }

    pub(super) fn has(&self, number: u32) -> bool {
        self.leaves.contains(&number)
    }

    /// The pages among `numbers`, and those whose list of annotations is
    /// among them.
    pub(super) fn touched_by(
        &self,
        view: View<'_, '_>,
        numbers: &BTreeSet<u32>,
    ) -> Result<BTreeSet<u32>, Refusal> {
        let edited = view.edited().filter(|number| self.has(*number));
        let listing = numbers.iter().filter_map(|number| self.listed.get(number));
        let mut touched = BTreeSet::new();
        for page in listing.flatten().copied().chain(edited) {
            if notes_of(view, page)?.is_some_and(|notes| numbers.contains(&notes)) {
                touched.insert(page);
            }
        }
        touched.extend(numbers.iter().filter(|number| self.has(**number)));
        Ok(touched)
    }
}

/// The object that is a page's list of annotations, when it is one.
pub(super) fn notes_of(view: View<'_, '_>, page: u32) -> Result<Option<u32>, Refusal> {
    let page = view.numbered(page)?;
    let notes = get(&page, "Annots").and_then(Value::as_ref);
    Ok(notes.map(|(notes, _)| notes))
}

/// The page objects, in order.
pub(crate) fn pages(view: View<'_, '_>, catalog: &Dict) -> Result<Vec<u32>, Refusal> {
    let named = |place: Option<&Value>| {
        place
            .and_then(Value::as_ref)
            .ok_or_else(|| Refusal::new(messages::UNREADABLE))
    };
    let mut waiting = vec![named(get(catalog, "Pages"))?];
    let mut seen = BTreeSet::new();
    let mut pages = Vec::new();
    while let Some((number, _)) = waiting.pop() {
        if !seen.insert(number) || seen.len() > MAX_NODES {
            return refuse(messages::UNREADABLE);
        }
        let node = view.numbered(number)?;
        if get(&node, "Kids").is_some() {
            let kids = list(view, get(&node, "Kids"))?;
            for kid in kids.iter().rev() {
                waiting.push(named(Some(kid))?);
            }
        } else {
            pages.push(number);
        }
    }
    Ok(pages)
}

/// The nodes of a number tree that are objects of their own.
fn number_nodes(view: View<'_, '_>, tree: Option<&Value>) -> Result<BTreeSet<u32>, Refusal> {
    let mut waiting = Vec::from_iter(tree.cloned());
    let mut nodes = BTreeSet::new();
    let mut steps = 0;
    while let Some(node) = waiting.pop() {
        steps += 1;
        if steps > MAX_NODES {
            return refuse(messages::TOO_LARGE);
        }
        if let Some((number, _)) = node.as_ref()
            && !nodes.insert(number)
        {
            return refuse(messages::UNREADABLE);
        }
        let node = view.dict(Some(&node))?;
        waiting.extend(list(view, get(&node, "Kids"))?);
    }
    Ok(nodes)
}

/// The lists of a store and what each is made of.
const EVIDENCE: [(&str, Evidence); 3] = [
    ("Certs", Evidence::Certificate),
    ("OCSPs", Evidence::Ocsp),
    ("CRLs", Evidence::Crl),
];

/// Every certificate, OCSP answer and CRL the file carries, each of them that
/// to its last byte.
fn evidence<'a>(file: &File<'a>) -> Result<Vec<Carried<'a>>, Refusal> {
    let mut seen = BTreeSet::new();
    let mut carried = Vec::new();
    for revision in 0..file.revisions.len() {
        let view = file.view(revision + 1);
        let Some(store) = get(&view.catalog()?, "DSS").cloned() else {
            continue;
        };
        let store = view.dict(Some(&store))?;
        for (name, kind) in EVIDENCE {
            for item in list(view, get(&store, name))? {
                let Some((number, _)) = item.as_ref() else {
                    return refuse(messages::UNREADABLE);
                };
                let Some(object) = view.object(number)? else {
                    return refuse(messages::UNREADABLE);
                };
                // An object rewritten later counts from that revision.
                let since = file.last_touch(number, revision + 1).unwrap_or(revision);
                if seen.insert((number, since, kind)) {
                    if carried.len() >= MAX_EVIDENCE {
                        return refuse(messages::TOO_LARGE);
                    }
                    let bytes = file.stream(&object)?;
                    let is_whole = match kind {
                        Evidence::Certificate => is_certificate(&bytes),
                        Evidence::Ocsp => is_answer(&bytes),
                        Evidence::Crl => is_list(&bytes),
                    };
                    if !is_whole {
                        return refuse(messages::UNREADABLE);
                    }
                    carried.push(Carried {
                        kind,
                        revision: since,
                        bytes,
                    });
                }
            }
        }
    }
    Ok(carried)
}
