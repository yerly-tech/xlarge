//! What a page shows is what it showed before.
//!
//! `changes` asks each added object for its reason. This asks the other
//! question and takes no reason for an answer: starting from the page tree of
//! the file we handed out, every object a page shows or runs is followed
//! through its contents, its resources, what it inherits and its annotations,
//! and each of them has to be the same bytes with the same meaning in every
//! later revision. What a signature adds to a page is followed from then on
//! too. The one thing that may change is an empty place for a signature, and
//! once the file is signed only a place nobody sees.

use std::collections::BTreeSet;

use super::changes::{
    differing, is_drawn, is_signature_field, is_widget, leans_on_the_form, list, pages, same,
    shows_a_widget,
};
use super::file::{File, View};
use super::value::{Dict, Value, get};
use crate::check::Refusal;
use crate::messages;

/// What a document has beside its pages and never shows on one.
const BESIDE: &[&[u8]] = &[
    b"AcroForm",
    b"DSS",
    b"Extensions",
    b"Metadata",
    b"StructTreeRoot",
    b"Version",
];

struct Shown<'f, 'a> {
    file: &'f File<'a>,
    /// The first number the original does not use.
    ours: usize,
    root: u32,
    /// Every object followed so far.
    objects: BTreeSet<u32>,
    pages: Vec<u32>,
    leaves: BTreeSet<u32>,
    /// Whether an earlier revision has the signature.
    signed: bool,
    /// The key for a refusal in the revision that is looked at.
    key: &'static str,
}

/// Every revision leaves what the pages show as it was. `signed_in` is the
/// revision with the signature.
pub(super) fn unchanged(file: &File<'_>, signed_in: usize) -> Result<(), Refusal> {
    let original = file.view(0);
    let catalog = original.catalog()?;
    let pages = pages(original, &catalog)?;
    let mut shown = Shown {
        file,
        ours: original.size(),
        root: original.root()?,
        objects: BTreeSet::new(),
        leaves: pages.iter().copied().collect(),
        pages,
        signed: false,
        key: messages::CONTENT_CHANGED,
    };
    for (name, value) in &catalog {
        if !BESIDE.contains(&name.as_slice()) {
            shown.follow(original, value)?;
        }
    }
    let form = form(original, &catalog)?;
    for (name, value) in &form {
        if !matches!(name.as_slice(), b"Fields" | b"SigFlags") {
            shown.follow(original, value)?;
        }
    }
    for field in list(original, get(&form, "Fields"))? {
        shown.follow(original, &field)?;
    }
    for index in 0..file.revisions.len() {
        if index > signed_in {
            shown.signed = true;
            shown.key = messages::ADDED_AFTER;
        }
        shown.step(index)?;
    }
    Ok(())
}

fn form(view: View<'_, '_>, catalog: &Dict) -> Result<Dict, Refusal> {
    get(catalog, "AcroForm").map_or_else(|| Ok(Dict::new()), |form| view.dict(Some(form)))
}

impl Shown<'_, '_> {
    fn refuse<T>(&self) -> Result<T, Refusal> {
        Err(Refusal::new(self.key))
    }

    /// Note every object `value` leads to. The catalog is looked at by itself.
    fn follow(&mut self, view: View<'_, '_>, value: &Value) -> Result<(), Refusal> {
        let mut waiting = Vec::new();
        links(value, &mut waiting);
        while let Some((number, generation)) = waiting.pop() {
            if number == self.root || !self.objects.insert(number) {
                continue;
            }
            if let Some(object) = view.object(number)? {
                if object.generation != generation {
                    return Err(Refusal::new(messages::UNREADABLE));
                }
                links(&object.value, &mut waiting);
            }
        }
        Ok(())
    }

    fn step(&mut self, index: usize) -> Result<(), Refusal> {
        let (before, after) = (self.file.view(index), self.file.view(index + 1));
        if after.root()? != self.root {
            return self.refuse();
        }
        let (old, new) = (before.catalog()?, after.catalog()?);
        if differing(&old, &new)
            .iter()
            .any(|name| !BESIDE.contains(name) || *name == b"StructTreeRoot")
        {
            return self.refuse();
        }
        let (old_form, new_form) = (form(before, &old)?, form(after, &new)?);
        let places = self.places(before, &old_form)?;
        let lists = self.lists(before)?;
        let revision = &self.file.revisions[index];
        // Before anything this revision brought is followed.
        let (listed, touched): (Vec<u32>, Vec<u32>) = revision
            .objects
            .keys()
            .chain(&revision.scaffolding)
            .filter(|number| self.objects.contains(number) || lists.contains(number))
            .partition(|number| lists.contains(number) || self.leaves.contains(number));
        for number in &touched {
            match (before.object(*number)?, after.object(*number)?) {
                (Some(old), Some(new)) if same(self.file, &old, &new) => {}
                (Some(old), Some(new)) if places.contains(number) => {
                    let (Some(old), Some(new)) = (old.value.as_dict(), new.value.as_dict()) else {
                        return self.refuse();
                    };
                    self.filled(after, *number, old, new)?;
                }
                _ => return self.refuse(),
            }
        }
        if !listed.is_empty() {
            self.annotations(before, after)?;
        }
        self.fields(before, after, &old_form, &new_form)
    }

    /// The empty places for a signature: the fields and their widgets.
    fn places(&self, view: View<'_, '_>, form: &Dict) -> Result<BTreeSet<u32>, Refusal> {
        let mut places = BTreeSet::new();
        for field in list(view, get(form, "Fields"))? {
            let dict = view.dict(Some(&field))?;
            if is_signature_field(&dict) && get(&dict, "V").is_none() {
                places.extend(field.as_ref().map(|(number, _)| number));
                let kids = list(view, get(&dict, "Kids"))?;
                places.extend(kids.iter().filter_map(Value::as_ref).map(|(kid, _)| kid));
            }
        }
        Ok(places)
    }

    /// The lists of annotations that are objects of their own.
    fn lists(&self, view: View<'_, '_>) -> Result<BTreeSet<u32>, Refusal> {
        let mut lists = BTreeSet::new();
        for page in &self.pages {
            let page = view.numbered(*page)?;
            lists.extend(
                get(&page, "Annots")
                    .and_then(Value::as_ref)
                    .map(|(list, _)| list),
            );
        }
        Ok(lists)
    }

    fn filled(
        &mut self,
        after: View<'_, '_>,
        number: u32,
        old: &Dict,
        new: &Dict,
    ) -> Result<(), Refusal> {
        for name in differing(old, new) {
            if !matches!(name, b"V" | b"AP" | b"MK" | b"DA" | b"F" | b"M") {
                return self.refuse();
            }
            if let Some(value) = new.get(name) {
                self.follow(after, value)?;
            }
        }
        let is_seen = if self.signed {
            shows_a_widget(after, new)?
        } else {
            number as usize >= self.ours && is_drawn(after, new)?
        };
        if is_seen {
            return self.refuse();
        }
        Ok(())
    }

    /// Each page is what it was, and its list of annotations only gained
    /// places nobody sees.
    fn annotations(&mut self, before: View<'_, '_>, after: View<'_, '_>) -> Result<(), Refusal> {
        for number in self.pages.clone() {
            let (old, new) = (before.numbered(number)?, after.numbered(number)?);
            if differing(&old, &new).iter().any(|name| *name != b"Annots") {
                return self.refuse();
            }
            let old = list(before, get(&old, "Annots"))?;
            let new = list(after, get(&new, "Annots"))?;
            self.gained(before, after, &old, &new)?;
        }
        Ok(())
    }

    fn fields(
        &mut self,
        before: View<'_, '_>,
        after: View<'_, '_>,
        old: &Dict,
        new: &Dict,
    ) -> Result<(), Refusal> {
        for name in differing(old, new) {
            match (name, new.get(name)) {
                (b"Fields" | b"SigFlags", _) => {}
                (b"DA" | b"DR", Some(value))
                    if !old.contains_key(name)
                        && !leans_on_the_form(before, &before.catalog()?)? =>
                {
                    self.follow(after, value)?;
                }
                (b"NeedAppearances", Some(Value::Bool(false))) if !self.signed => {}
                _ => return self.refuse(),
            }
        }
        let old = list(before, get(old, "Fields"))?;
        let new = list(after, get(new, "Fields"))?;
        self.gained(before, after, &old, &new)
    }

    /// Everything old is still there in its order, and what came is a place
    /// for a signature that covers nothing.
    fn gained(
        &mut self,
        before: View<'_, '_>,
        after: View<'_, '_>,
        old: &[Value],
        new: &[Value],
    ) -> Result<(), Refusal> {
        let mut left = old.iter().peekable();
        for item in new {
            if left.peek() == Some(&item) {
                left.next();
                continue;
            }
            let Some((number, _)) = item.as_ref() else {
                return self.refuse();
            };
            let dict = after.dict(Some(item))?;
            let parent = match get(&dict, "Parent") {
                Some(parent) => after.dict(Some(parent))?,
                None => Dict::new(),
            };
            let acts = get(&dict, "A").is_some() || get(&dict, "AA").is_some();
            if before.object(number)?.is_some()
                || !(is_signature_field(&dict) || is_signature_field(&parent))
                || acts
                || !is_widget(&dict)
                || is_drawn(after, &dict)?
            {
                return self.refuse();
            }
            self.follow(after, item)?;
        }
        if left.next().is_some() {
            return self.refuse();
        }
        Ok(())
    }
}

/// Every reference in a value. An entry of an outline names its place in the
/// structure tree, which no page shows and which grows with a signature.
fn links(value: &Value, out: &mut Vec<(u32, u16)>) {
    match value {
        Value::Ref(number, generation) => out.push((*number, *generation)),
        Value::List(list) => list.iter().for_each(|item| links(item, out)),
        Value::Dict(dict) => {
            let is_entry = is_outline_entry(dict);
            dict.iter()
                .filter(|(name, _)| !is_entry || name.as_slice() != b"SE")
                .for_each(|(_, item)| links(item, out));
        }
        _ => {}
    }
}

/// An outline's entry has a title and something above it, and no type: that is
/// how it is told from all that a page shows (ISO 32000-1, table 153).
fn is_outline_entry(dict: &Dict) -> bool {
    get(dict, "Title").is_some()
        && get(dict, "Parent").is_some()
        && ["Type", "Subtype", "S"]
            .iter()
            .all(|name| get(dict, name).is_none())
}
