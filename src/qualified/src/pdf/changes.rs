//! What the revision with the signature changed in our bytes.
//!
//! `file` has cut off whatever follows it, so there is one change to explain,
//! against the file we handed out. Every object of it needs a reason to be
//! there. The reasons are few: a signature field and its signature, how its
//! place is drawn and tagged, and the handful of old objects a signature has to
//! touch, each only in the way a signature touches it. An object without a
//! reason is a refusal, so a new trick has to look like a signature to get past
//! here.
//!
//! One program writes a revision before the one it signs: iText 8, told to add
//! the field first, saves the empty field by itself. That revision is explained
//! alone, and then both together, each time against our own file.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use super::file::{File, Object, View};
use super::shown;
use super::value::{Dict, List, Value, get};
use super::xmp;
use crate::check::Refusal;
use crate::messages;

/// Pages and page-tree nodes, and nodes of the parent tree.
const MAX_NODES: usize = 200_000;
/// The metadata of a report is a few kilobytes, padding and all.
const MAX_PACKET: usize = 256 * 1024;

/// The signature. Its byte range covers the file to its last byte.
#[derive(Debug, Clone)]
pub(crate) struct Signature {
    /// The value of `/Contents`, with its padding.
    pub(crate) contents: Vec<u8>,
    /// The bytes that are not covered.
    pub(crate) gap: Range<usize>,
    /// The PAdES profile, and not the older one Acrobat defined.
    pub(crate) pades: bool,
}

fn refuse<T>(key: &'static str) -> Result<T, Refusal> {
    Err(Refusal::new(key))
}

/// The signature, when it is all that came and every page shows what it did.
pub(crate) fn judge(file: &File<'_>) -> Result<Signature, Refusal> {
    let signature = reasons(file)?;
    // The last word is not about reasons: whatever a page shows is the same.
    shown::unchanged(file)?;
    Ok(signature)
}

/// Every object that came has a reason to be there. Returns the signature.
pub(super) fn reasons(file: &File<'_>) -> Result<Signature, Refusal> {
    let last = file.revisions.len();
    if last == 0 {
        return refuse(messages::NO_SIGNATURE);
    }
    for revisions in 1..last {
        let step = Step::run(file.view(revisions))?;
        if step.empty != 1 || !step.signatures.is_empty() {
            return refuse(messages::SOMETHING_ADDED);
        }
    }
    let mut step = Step::run(file.last())?;
    if step.empty > 0 {
        return refuse(messages::SOMETHING_ADDED);
    }
    let signature = step.signatures.pop();
    if !step.signatures.is_empty() {
        return refuse(messages::MORE_THAN_ONE);
    }
    signature.ok_or_else(|| Refusal::new(messages::NO_SIGNATURE))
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

/// Whether the only news is in which order the tab key goes through a page.
/// iText says it when it gives the page an element for a signature.
pub(super) fn is_tab_order(old: &Dict, new: &Dict, name: &[u8]) -> bool {
    name == b"Tabs"
        && get(old, "Tabs").is_none()
        && get(new, "Tabs")
            .is_some_and(|order| ["R", "C", "S"].iter().any(|word| order.is_name(word)))
}

/// Whether a trailer names our file. typst's name for a file has 24 bytes, and
/// OpenPDF keeps the first sixteen, which is how long most are.
fn is_the_id(ours: &Value, theirs: &Value) -> bool {
    const SHORT: usize = 16;
    ours == theirs
        || matches!((ours, theirs), (Value::Text(ours), Value::Text(theirs))
            if theirs.len() == SHORT && ours.starts_with(theirs))
}

pub(super) fn same(file: &File<'_>, one: &Object, other: &Object) -> bool {
    let bytes = |object: &Object| object.data.clone().and_then(|range| file.bytes.get(range));
    if bytes(one) != bytes(other) {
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

/// Our own file and the same with what came.
struct Step<'f, 'a> {
    file: &'f File<'a>,
    before: View<'f, 'a>,
    after: View<'f, 'a>,
    /// Every object that came, as it is in the end.
    objects: BTreeMap<u32, Rc<Object>>,
    changed: BTreeSet<u32>,
    new: BTreeSet<u32>,
    explained: BTreeSet<u32>,
    widgets: BTreeSet<u32>,
    /// The place that was filled, when it names its element of the structure.
    tagged: Option<(u32, usize)>,
    /// Every element that came, under what it was found at: the element that
    /// has it among its kids, or none while only a number leads to it.
    came: BTreeMap<u32, Option<u32>>,
    /// The widgets each of them stands for, once it is looked at.
    elements: BTreeMap<u32, Vec<u32>>,
    /// The notes of the pages that were asked for.
    notes: BTreeMap<u32, BTreeSet<u32>>,
    /// What the signature's own widgets are drawn with.
    pictures: Vec<Value>,
    signatures: Vec<Signature>,
    /// How many fields came that nobody signed.
    empty: usize,
}

impl<'f, 'a> Step<'f, 'a> {
    fn run(after: View<'f, 'a>) -> Result<Self, Refusal> {
        let before = after.file.view(0);
        let mut objects = BTreeMap::new();
        let mut changed = BTreeSet::new();
        let mut new = BTreeSet::new();
        for number in after.edited() {
            let Some(object) = after.object(number) else {
                continue;
            };
            match before.object(number) {
                Some(old) if same(after.file, &old, &object) => {}
                Some(_) => drop(changed.insert(number)),
                None => drop(new.insert(number)),
            }
            objects.insert(number, object);
        }
        let mut step = Self {
            file: after.file,
            before,
            after,
            objects,
            changed,
            new,
            explained: BTreeSet::new(),
            widgets: BTreeSet::new(),
            tagged: None,
            came: BTreeMap::new(),
            elements: BTreeMap::new(),
            notes: BTreeMap::new(),
            pictures: Vec::new(),
            signatures: Vec::new(),
            empty: 0,
        };
        step.explain_all()?;
        Ok(step)
    }

    fn explain_all(&mut self) -> Result<(), Refusal> {
        self.trailer()?;
        self.references()?;
        let root = self.after.root()?;
        let before = self.before.catalog()?;
        let after = self.after.catalog()?;
        for name in differing(&before, &after) {
            match name {
                b"AcroForm" | b"Extensions" | b"Metadata" => {}
                b"Version" if matches!(get(&after, "Version"), Some(Value::Name(_))) => {}
                b"Perms" => return refuse(messages::CERTIFYING),
                _ => return refuse(messages::CONTENT_CHANGED),
            }
        }
        self.explained.insert(root);
        // Names and levels of the standards in use. It has no room for objects.
        let mut led = Vec::new();
        if let Some(extensions) = get(&after, "Extensions") {
            extensions.refs(&mut led);
        }
        if !led.is_empty() {
            return refuse(messages::SOMETHING_ADDED);
        }
        self.form(&before, &after)?;
        self.pages()?;
        self.information()?;
        self.metadata(&before, &after)?;
        self.structure(&before)?;
        self.leftovers()?;
        self.place_has_an_element(&after)?;
        if !self.changed.is_subset(&self.explained) {
            return refuse(messages::CONTENT_CHANGED);
        }
        if !self.new.is_subset(&self.explained) {
            return refuse(messages::SOMETHING_ADDED);
        }
        self.streams(&after)
    }

    /// No object leads to a number past the last one. The evidence we write
    /// behind the signature gets those numbers, and would be what it leads to.
    fn references(&self) -> Result<(), Refusal> {
        let mut led = Vec::new();
        for object in self.objects.values() {
            object.value.refs(&mut led);
        }
        self.file.work.values(led.len())?;
        let size = self.after.size();
        if led.iter().any(|number| *number as usize >= size) {
            return refuse(messages::SOMETHING_ADDED);
        }
        Ok(())
    }

    /// iText 7 leaves two things behind that nothing uses: a font that says
    /// nothing but that it is one, and beside a new field a note that covers
    /// nothing and is on no page.
    fn leftovers(&mut self) -> Result<(), Refusal> {
        for number in self.new.difference(&self.explained.clone()) {
            let Some(object) = self.objects.get(number) else {
                continue;
            };
            let Some(dict) = object.value.as_dict().filter(|_| object.data.is_none()) else {
                continue;
            };
            let is_a_font =
                dict.len() == 1 && get(dict, "Type").is_some_and(|kind| kind.is_name("Font"));
            let is_a_note = dict
                .keys()
                .all(|name| matches!(name.as_slice(), b"P" | b"Rect" | b"Subtype"))
                && get(dict, "Subtype").is_some_and(|kind| kind.is_name("Widget"))
                && !is_drawn(self.after, dict)?;
            if is_a_font || is_a_note {
                self.explained.insert(*number);
            }
        }
        Ok(())
    }

    fn trailer(&self) -> Result<(), Refusal> {
        let (before, after) = (self.before.trailer(), self.after.trailer());
        if get(before, "Root") != get(after, "Root") {
            return refuse(messages::CONTENT_CHANGED);
        }
        // A trailer may leave the id out. One that has it has ours.
        let first = |trailer| match get(trailer, "ID") {
            Some(Value::List(id)) => Ok(id.first()),
            Some(_) => refuse(messages::UNREADABLE),
            None => Ok(None),
        };
        if let (Some(old), Some(new)) = (first(before)?, first(after)?)
            && !is_the_id(old, new)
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
                && let Some(object) = self.objects.get(&number)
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

    /// Every stream that came is the metadata or what the signature is drawn
    /// with, and says nothing else of itself. The streams that hold the file
    /// together are matched with it in `file`. A stream anywhere else could be
    /// anything, and somebody would have to find out what each viewer takes it
    /// for.
    fn streams(&self, catalog: &Dict) -> Result<(), Refusal> {
        let mut drawn = BTreeSet::new();
        for picture in &self.pictures {
            self.new_behind(Some(picture), &mut drawn)?;
        }
        let metadata = get(catalog, "Metadata").and_then(Value::as_ref);
        for number in self.changed.union(&self.new) {
            let Some(object) = self.objects.get(number).filter(|one| one.data.is_some()) else {
                continue;
            };
            let kind = object.value.as_dict().and_then(|dict| get(dict, "Type"));
            let is_one_of = |names: &[&str]| {
                kind.is_none_or(|kind| names.iter().any(|name| kind.is_name(name)))
            };
            let fits = if metadata == Some(*number) {
                is_one_of(&["Metadata"])
            } else {
                drawn.contains(number) && is_one_of(&["XObject", "Pattern", "CMap"])
            };
            if !fits {
                return refuse(messages::SOMETHING_ADDED);
            }
        }
        Ok(())
    }

    fn new_dict(&self, value: &Value) -> Result<(u32, Rc<Object>, Dict), Refusal> {
        let found = value
            .as_ref()
            .filter(|number| self.new.contains(number))
            .and_then(|number| {
                let object = self.objects.get(&number)?;
                Some((number, object.clone(), object.value.as_dict()?.clone()))
            });
        found.ok_or_else(|| Refusal::new(messages::SOMETHING_ADDED))
    }

    /// The form gained signature fields, or an empty one was signed.
    fn form(&mut self, before: &Dict, after: &Dict) -> Result<(), Refusal> {
        let old = get(before, "AcroForm");
        let Some(new) = get(after, "AcroForm") else {
            return match old {
                Some(_) => refuse(messages::CONTENT_CHANGED),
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
                // How fields are drawn. PDFBox writes both into any form it opens
                // (`AcroFormDefaultsProcessor`). No field of ours is drawn by
                // the form, and no note of ours is free text.
                (b"DA", Some(Value::Text(_))) | (b"DR", Some(_)) if fresh => {}
                (b"NeedAppearances", Some(Value::Bool(false))) if fresh => {}
                _ => return refuse(messages::CONTENT_CHANGED),
            }
        }
        self.explain_new(new);
        self.mark(get(&new_form, "DR"))?;
        if let Some(fields) = get(&new_form, "Fields") {
            self.explain_new(fields);
        }
        let old_fields = list(self.before, get(&old_form, "Fields"))?;
        let new_fields = list(self.after, get(&new_form, "Fields"))?;
        let Some(added) = grown(&old_fields, &new_fields) else {
            return refuse(messages::CONTENT_CHANGED);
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
    fn explain(&mut self, value: &Value, before: Option<&Value>) {
        let Some(number) = value.as_ref() else {
            return;
        };
        let is_free = self.new.contains(&number);
        let was_here = self.changed.contains(&number) && before == Some(value);
        if is_free || was_here && self.is_what_it_was(number) {
            self.explained.insert(number);
        }
    }

    fn is_what_it_was(&self, number: u32) -> bool {
        let (old, new) = (self.before.object(number), self.after.object(number));
        matches!((old, new), (Some(old), Some(new)) if is_still(&old, &new))
    }

    fn new_field(&mut self, field: &Value) -> Result<(), Refusal> {
        let (number, _, dict) = self.new_dict(field)?;
        if !is_signature_field(&dict) {
            return refuse(messages::CONTENT_CHANGED);
        }
        self.explained.insert(number);
        // Before anything else about it: the person can choose another kind.
        if is_drawn(self.after, &dict)? {
            return refuse(messages::DRAWN);
        }
        for (name, value) in &dict {
            let is_known = match (name.as_slice(), value) {
                (b"FT" | b"T" | b"TU" | b"V" | b"Ff" | b"Kids" | b"Lock" | b"SV" | b"DA", _) => {
                    true
                }
                // iText 5 and OpenPDF write fonts for the field, and none are in it.
                (b"DR", Value::Dict(fonts)) => fonts.is_empty(),
                // OpenPDF says in words that it is a signature.
                (b"Alt", Value::Text(_)) => true,
                _ => is_widget_key(name),
            };
            if !is_known {
                return refuse(messages::SOMETHING_ADDED);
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
                || get(&widget, "Parent").and_then(Value::as_ref) != Some(number)
            {
                return refuse(messages::SOMETHING_ADDED);
            }
            self.explained.insert(kid);
            self.new_widget(kid, &widget)?;
        }
        if let Some(kids) = get(&dict, "Kids") {
            self.explain_new(kids);
        }
        match get(&dict, "V") {
            Some(value) => self.signature(value),
            None => {
                self.empty += 1;
                Ok(())
            }
        }
    }

    fn new_widget(&mut self, number: u32, widget: &Dict) -> Result<(), Refusal> {
        if is_drawn(self.after, widget)? {
            return refuse(messages::DRAWN);
        }
        // Hidden, printed, read only and locked. Nothing else is said of a place
        // with nothing to see.
        const FLAGS: usize = 2 | 4 | 64 | 128;
        let flags = get(widget, "F").and_then(Value::as_usize).unwrap_or(0);
        if !is_widget(widget) || flags & !FLAGS != 0 {
            return refuse(messages::SOMETHING_ADDED);
        }
        self.widgets.insert(number);
        for name in ["BS", "OC"] {
            self.mark(get(widget, name))?;
        }
        self.picture(get(widget, "AP"))?;
        self.picture(get(widget, "MK"))
    }

    /// The empty place we drew is signed. It may show the one signature there
    /// is, and has no kids.
    fn old_field(&mut self, field: &Value) -> Result<(), Refusal> {
        let Some(number) = field.as_ref().filter(|field| self.changed.contains(field)) else {
            return Ok(());
        };
        let old = self.before.numbered(number)?;
        let new = self.after.numbered(number)?;
        for name in differing(&old, &new) {
            if name != b"V" && !is_filled_in(self.after, number, &new, name)? {
                return refuse(messages::CONTENT_CHANGED);
            }
        }
        let Some(value) = get(&new, "V") else {
            return refuse(messages::CONTENT_CHANGED);
        };
        self.explained.insert(number);
        self.widgets.insert(number);
        let element = get(&new, "StructParent").and_then(Value::as_usize);
        self.tagged = element.map(|element| (number, element));
        for name in ["Lock", "BS"] {
            self.mark(get(&new, name))?;
        }
        for name in ["AP", "MK"] {
            self.picture(get(&new, name))?;
        }
        self.signature(value)
    }

    fn signature(&mut self, value: &Value) -> Result<(), Refusal> {
        let (number, object, dict) = self.new_dict(value)?;
        self.explained.insert(number);
        let named =
            |name: &str, wanted: &str| get(&dict, name).is_some_and(|found| found.is_name(wanted));
        // A stamp over the document is no signature, and has nothing to stamp yet.
        if get(&dict, "Type").is_some() && !named("Type", "Sig") {
            return refuse(messages::SOMETHING_ADDED);
        }
        let pades = named("SubFilter", "ETSI.CAdES.detached");
        if !pades && !named("SubFilter", "adbe.pkcs7.detached") {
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
        if !(whole || digits) || end != self.file.bytes.len() {
            return refuse(messages::NOT_COVERED);
        }
        self.signatures.push(Signature {
            contents: contents.to_vec(),
            gap: first..second,
            pades,
        });
        Ok(())
    }

    /// Pages may list the new widgets. Nothing else about a page may change.
    fn pages(&mut self) -> Result<(), Refusal> {
        let ours = self.file.pages()?;
        let touched: Vec<u32> = self.changed.intersection(ours).copied().collect();
        for number in touched {
            let old = self.before.numbered(number)?;
            let new = self.after.numbered(number)?;
            let is_kept = |name: &&[u8]| *name == b"Annots" || is_tab_order(&old, &new, name);
            if !differing(&old, &new).iter().all(is_kept) {
                return refuse(messages::CONTENT_CHANGED);
            }
            let added = grown(
                &list(self.before, get(&old, "Annots"))?,
                &list(self.after, get(&new, "Annots"))?,
            );
            // A place that was filled is on its page already.
            let is_new = |note: &Value| {
                note.as_ref()
                    .is_some_and(|note| self.widgets.contains(&note) && self.new.contains(&note))
            };
            if !added.is_some_and(|added| added.iter().all(is_new)) {
                return refuse(messages::CONTENT_CHANGED);
            }
            self.explained.insert(number);
            if let Some(notes) = get(&new, "Annots") {
                self.explain_new(notes);
            }
        }
        Ok(())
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
            return refuse(messages::CONTENT_CHANGED);
        }
        if let Some(new) = new {
            self.explain(new, old);
        }
        Ok(())
    }

    /// The metadata may be written again with the same title and author.
    /// Signing programs note their name and the hour there.
    fn metadata(&mut self, before: &Dict, after: &Dict) -> Result<(), Refusal> {
        let (old, new) = (get(before, "Metadata"), get(after, "Metadata"));
        let touched = old
            .and_then(Value::as_ref)
            .is_some_and(|number| self.changed.contains(&number));
        if old == new && !touched {
            return Ok(());
        }
        let read =
            |view: View<'_, '_>, value: Option<&Value>| -> Result<Option<Vec<u8>>, Refusal> {
                let number = value.and_then(Value::as_ref);
                let Some(object) = number.and_then(|number| view.object(number)) else {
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
            return refuse(messages::CONTENT_CHANGED);
        };
        if xmp::described(&old_text) != xmp::described(&new_text) {
            return refuse(messages::CONTENT_CHANGED);
        }
        if let Some(new) = new {
            self.explain(new, old);
            self.explain_length(new);
        }
        Ok(())
    }

    /// iText and PDFBox write how long a stream is as an object of its own,
    /// behind the stream. It has a reason when it is that number and nothing
    /// else; `file` has measured it.
    fn explain_length(&mut self, stream: &Value) {
        let written = |number: u32| self.objects.get(&number);
        let length = stream
            .as_ref()
            .and_then(written)
            .and_then(|stream| get(stream.value.as_dict()?, "Length")?.as_ref())
            .filter(|number| self.new.contains(number))
            .filter(|number| {
                written(*number).is_some_and(|length| {
                    length.data.is_none() && length.value.as_usize().is_some()
                })
            });
        self.explained.extend(length);
    }

    /// A tagged page gains a form element for the signature's widget.
    fn structure(&mut self, catalog: &Dict) -> Result<(), Refusal> {
        let left: Vec<u32> = self
            .changed
            .iter()
            .copied()
            .filter(|number| !self.explained.contains(number))
            .collect();
        let Some(root) = get(catalog, "StructTreeRoot").and_then(Value::as_ref) else {
            return Ok(());
        };
        if left.is_empty() {
            return Ok(());
        }
        let tree = self.before.numbered(root)?;
        let nodes = number_nodes(self.before, get(&tree, "ParentTree"))?;
        let is_counted = left
            .iter()
            .any(|number| *number == root || nodes.contains(number));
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
                    && self.kids_grew(number, &old, &new)?
                    && self.parents_grew(get(&old, "ParentTree"), get(&new, "ParentTree"))?
            } else if nodes.contains(&number) {
                self.numbers_grew(&old, &new)?
            } else {
                is_element
                    && names.iter().all(|name| *name == b"K")
                    && self.kids_grew(number, &old, &new)?
            };
            if !fits {
                return refuse(messages::CONTENT_CHANGED);
            }
            self.explained.insert(number);
        }
        let numbers = get(&self.after.numbered(root)?, "ParentTree").cloned();
        if is_counted && !numbers_rise(self.after, numbers.as_ref())? {
            return refuse(messages::CONTENT_CHANGED);
        }
        for (element, holder) in std::mem::take(&mut self.came) {
            let Some(widgets) = self.stands_for(element, holder)? else {
                return refuse(messages::CONTENT_CHANGED);
            };
            self.explained.insert(element);
            self.elements.insert(element, widgets);
        }
        Ok(())
    }

    /// A place that says under which number the structure knows it is known
    /// there, by an element that came with it and stands for nothing else.
    /// What such an element may say was asked when it came.
    fn place_has_an_element(&self, catalog: &Dict) -> Result<(), Refusal> {
        let Some((place, key)) = self.tagged else {
            return Ok(());
        };
        let tree = self.after.dict(get(catalog, "StructTreeRoot"))?;
        let element = under(self.after, get(&tree, "ParentTree"), key)?;
        let widgets = element.and_then(|element| self.elements.get(&element));
        if widgets.is_none_or(|widgets| widgets[..] != [place]) {
            return refuse(messages::CONTENT_CHANGED);
        }
        Ok(())
    }

    /// An element, or the root, has its old kids and new elements among them.
    fn kids_grew(&mut self, number: u32, old: &Dict, new: &Dict) -> Result<bool, Refusal> {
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
        for element in &added {
            let Some(element) = element.as_ref() else {
                return Ok(false);
            };
            // An element has one place.
            if self.came.insert(element, Some(number)).flatten().is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn explain_new(&mut self, value: &Value) {
        if let Some(number) = value.as_ref()
            && self.new.contains(&number)
        {
            self.explained.insert(number);
        }
    }

    /// The parent tree is what it was and somewhat more. iText 7 and 8 write it
    /// as a new object each time they save.
    fn parents_grew(&mut self, old: Option<&Value>, new: Option<&Value>) -> Result<bool, Refusal> {
        let (Some(new), true) = (new, old != new) else {
            return Ok(old == new);
        };
        let old = match old {
            Some(old) => self.before.dict(Some(old))?,
            None => Dict::new(),
        };
        self.explain_new(new);
        let new = self.after.dict(Some(new))?;
        self.numbers_grew(&old, &new)
    }

    fn numbers_grew(&mut self, old: &Dict, new: &Dict) -> Result<bool, Refusal> {
        if differing(old, new)
            .iter()
            .any(|name| !matches!(*name, b"Nums" | b"Limits"))
        {
            return Ok(false);
        }
        let old = list(self.before, get(old, "Nums"))?;
        let mut old = old.chunks(2).peekable();
        for pair in list(self.after, get(new, "Nums"))?.chunks(2) {
            let [Value::Number(key), element] = pair else {
                return Ok(false);
            };
            let was = old.next_if(|was| matches!(&was[0], Value::Number(was) if was == key));
            match was {
                Some([_, was]) if self.is_a_copy(was, element)? => self.explain_new(element),
                Some(_) => return Ok(false),
                None => {
                    let Some(element) = element.as_ref() else {
                        return Ok(false);
                    };
                    self.came.entry(element).or_default();
                }
            }
        }
        Ok(old.next().is_none())
    }

    /// Whether the same place leads to the same thing. iText writes the list
    /// of a page's elements into an object of its own.
    fn is_a_copy(&self, was: &Value, is: &Value) -> Result<bool, Refusal> {
        if was == is {
            return Ok(true);
        }
        let found = self.after.resolve(is)?;
        let is_new = is.as_ref().is_some_and(|number| self.new.contains(&number));
        Ok(is_new && matches!(found, Value::List(_)) && found == self.before.resolve(was)?)
    }

    /// The widgets a new element stands for, or nothing when it says anything
    /// but that. A screen reader and whoever takes the text out of a page read
    /// what an element and its kids say, in place of what the page shows and
    /// between its lines. So the element names its kind, the element that
    /// really has it, its page and its kids, each kid is a reference to a
    /// widget of this signature, and neither has another key.
    fn stands_for(
        &mut self,
        number: u32,
        holder: Option<u32>,
    ) -> Result<Option<Vec<u32>>, Refusal> {
        let (_, _, dict) = self.new_dict(&Value::Ref(number))?;
        let is_one = dict.iter().all(|(name, value)| match name.as_slice() {
            b"Type" => value.is_name("StructElem"),
            b"S" => value.is_name("Form"),
            b"P" => holder.is_some() && value.as_ref() == holder,
            b"K" | b"Pg" => true,
            _ => false,
        });
        let (Some(kids), true) = (get(&dict, "K"), is_one) else {
            return Ok(None);
        };
        if get(&dict, "S").is_none() || get(&dict, "P").is_none() {
            return Ok(None);
        }
        self.explain_new(kids);
        let kids = match self.after.resolve(kids)? {
            Value::List(kids) => kids,
            _ => vec![kids.clone()].into(),
        };
        let mut widgets = Vec::new();
        for kid in &kids {
            self.explain_new(kid);
            let Value::Dict(kid) = self.after.resolve(kid)? else {
                return Ok(None);
            };
            let is_one = kid.iter().all(|(name, value)| match name.as_slice() {
                b"Type" => value.is_name("OBJR"),
                b"Obj" | b"Pg" => true,
                _ => false,
            });
            let widget = get(&kid, "Obj").and_then(Value::as_ref);
            let widget = widget.filter(|widget| self.widgets.contains(widget));
            let (Some(widget), Some(_), true) = (widget, get(&kid, "Type"), is_one) else {
                return Ok(None);
            };
            for page in [get(&dict, "Pg"), get(&kid, "Pg")].into_iter().flatten() {
                if !self.is_on(widget, page)? {
                    return Ok(None);
                }
            }
            widgets.push(widget);
        }
        Ok((!widgets.is_empty()).then_some(widgets))
    }

    /// Whether this is the page that lists the widget.
    fn is_on(&mut self, widget: u32, page: &Value) -> Result<bool, Refusal> {
        let ours = self.file.pages()?;
        let Some(page) = page.as_ref().filter(|page| ours.contains(page)) else {
            return Ok(false);
        };
        if !self.notes.contains_key(&page) {
            let notes = self.after.numbered(page)?;
            let notes = list(self.after, get(&notes, "Annots"))?;
            let notes = notes.iter().filter_map(Value::as_ref).collect();
            self.notes.insert(page, notes);
        }
        Ok(self.notes[&page].contains(&widget))
    }
}

/// Whether a signing program writes this into an empty place it fills, as it
/// is in `widget`. iText and OpenPDF set /P and /F, PDFBox /F and, when the
/// signature is not to be seen, an empty rectangle. The flags are "print", and
/// with it "read only", "locked" or both: "no zoom" and "no rotate" would let a
/// picture leave its place. The border is none, or a line of one point.
pub(super) fn is_filled_in(
    view: View<'_, '_>,
    number: u32,
    widget: &Dict,
    name: &[u8],
) -> Result<bool, Refusal> {
    Ok(match (name, widget.get(name)) {
        (b"AP" | b"MK" | b"DA" | b"M" | b"BS", _) => true,
        (b"F", Some(flags)) => match flags.as_usize() {
            Some(4 | 68 | 132 | 196) => true,
            // iText 8 locks a place that was not to be printed. One that is seen
            // on the screen and not on paper is refused.
            Some(128) => !is_drawn(view, widget)?,
            _ => false,
        },
        (b"Border", Some(Value::List(sides))) => {
            let sides: Vec<_> = sides.iter().map(Value::as_digits).collect();
            matches!(
                sides[..],
                [Some(("", "")), Some(("", "")), Some(("" | "1", ""))]
            )
        }
        // What it looks like while somebody presses on it.
        (b"H", Some(Value::Name(how))) => {
            matches!(how.as_slice(), b"N" | b"I" | b"O" | b"P" | b"T")
        }
        (b"C", Some(Value::List(colour))) => {
            matches!(colour.len(), 0 | 1 | 3 | 4)
                && colour
                    .iter()
                    .all(|part| matches!(part.as_digits(), Some(("", _) | ("1", ""))))
        }
        // Which element that is, `changes` asks.
        (b"StructParent", Some(element)) => element.as_usize().is_some(),
        (b"Lock", Some(lock)) => is_signature_field(widget) && is_a_lock(&view.dict(Some(lock))?),
        (b"NM", Some(Value::Text(_))) | (b"Ff", Some(Value::Number(_))) => true,
        (b"Rect", Some(_)) => !is_drawn(view, widget)?,
        // The page that lists it, and no other.
        (b"P", Some(page)) => list(view, get(&view.dict(Some(page))?, "Annots"))?
            .iter()
            .filter_map(Value::as_ref)
            .any(|note| note == number),
        _ => false,
    })
}

/// Whether this says which fields a signature locks, and nothing else
/// (ISO 32000-2, table 236). It is a wish to other programs and shows nothing.
fn is_a_lock(lock: &Dict) -> bool {
    let is_known = lock
        .iter()
        .all(|(name, value)| match (name.as_slice(), value) {
            (b"Type", kind) => kind.is_name("SigFieldLock"),
            (b"Action", what) => ["All", "Include", "Exclude"]
                .iter()
                .any(|word| what.is_name(word)),
            (b"Fields", Value::List(names)) => {
                names.iter().all(|name| matches!(name, Value::Text(_)))
            }
            (b"P", level) => matches!(level.as_usize(), Some(1..=3)),
            _ => false,
        });
    let names_all = get(lock, "Action").is_some_and(|what| what.is_name("All"));
    is_known && get(lock, "Action").is_some() && (names_all || get(lock, "Fields").is_some())
}

/// Whether a note is the kind that stands for a field. Another kind is drawn
/// by rules of its own, whatever its rectangle.
pub(super) fn is_widget(note: &Dict) -> bool {
    get(note, "Subtype").is_none_or(|kind| kind.is_name("Widget"))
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
    while let Some(number) = waiting.pop() {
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

/// The object a number tree has under a number, when that is its one place.
fn under(view: View<'_, '_>, tree: Option<&Value>, key: usize) -> Result<Option<u32>, Refusal> {
    let mut nodes = Vec::from_iter(tree.cloned());
    nodes.extend(number_nodes(view, tree)?.into_iter().map(Value::Ref));
    let mut found = BTreeSet::new();
    for node in nodes {
        let numbers = list(view, get(&view.dict(Some(&node))?, "Nums"))?;
        let pairs = numbers.chunks(2);
        let here = pairs.filter(|pair| pair[0].as_usize() == Some(key));
        found.extend(here.map(|pair| pair.get(1).and_then(Value::as_ref)));
    }
    Ok(if found.len() == 1 {
        found.pop_first().flatten()
    } else {
        None
    })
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
        if let Some(number) = node.as_ref()
            && !nodes.insert(number)
        {
            return refuse(messages::UNREADABLE);
        }
        let node = view.dict(Some(&node))?;
        waiting.extend(list(view, get(&node, "Kids"))?);
    }
    Ok(nodes)
}

/// Whether the numbers of a tree rise from its first to its last and none is
/// there twice, and each node that says which it begins and ends with is right.
/// Two viewers would find two different things under a number otherwise.
fn numbers_rise(view: View<'_, '_>, tree: Option<&Value>) -> Result<bool, Refusal> {
    enum Next {
        Node(Value),
        /// Behind a node: its limits, and how many numbers came before it.
        Limits(Value, usize),
    }
    let mut waiting = Vec::from_iter(tree.cloned().map(Next::Node));
    let mut seen = BTreeSet::new();
    let mut numbers: Vec<usize> = Vec::new();
    let mut steps = 0;
    while let Some(next) = waiting.pop() {
        steps += 1;
        if steps > MAX_NODES {
            return refuse(messages::TOO_LARGE);
        }
        let node = match next {
            Next::Node(node) => node,
            Next::Limits(limits, from) => {
                let limits = list(view, Some(&limits))?;
                let limits: Vec<Option<usize>> = limits.iter().map(Value::as_usize).collect();
                let held = &numbers[from..];
                if held.is_empty() || limits != [held.first().copied(), held.last().copied()] {
                    return Ok(false);
                }
                continue;
            }
        };
        if node.as_ref().is_some_and(|number| !seen.insert(number)) {
            return Ok(false);
        }
        let node = view.dict(Some(&node))?;
        if let Some(limits) = get(&node, "Limits") {
            waiting.push(Next::Limits(limits.clone(), numbers.len()));
        }
        for pair in list(view, get(&node, "Nums"))?.chunks(2) {
            let Some(number) = pair[0].as_usize() else {
                return Ok(false);
            };
            if pair.len() != 2 || numbers.last().is_some_and(|last| *last >= number) {
                return Ok(false);
            }
            numbers.push(number);
        }
        let kids = list(view, get(&node, "Kids"))?;
        waiting.extend(kids.iter().rev().cloned().map(Next::Node));
    }
    Ok(true)
}
