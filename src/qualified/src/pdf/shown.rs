//! What a page shows is what it showed before.
//!
//! `changes` asks each added object for its reason. This asks the other
//! question and takes no reason for an answer: starting from the page tree of
//! the file we handed out, every object a page shows or runs is followed
//! through its contents, its resources, what it inherits and its annotations,
//! and each of them has to be the same bytes with the same meaning in the
//! signed file. The one thing that may change is our own empty place for a
//! signature.

use std::collections::BTreeSet;

use super::changes::{
    differing, is_drawn, is_filled_in, is_signature_field, is_tab_order, is_widget, list, same,
};
use super::file::{File, View};
use super::value::{Dict, Value, get};
use crate::check::Refusal;
use crate::messages;

/// What a document has beside its pages and never shows on one.
const BESIDE: &[&[u8]] = &[
    b"AcroForm",
    b"Extensions",
    b"Metadata",
    b"StructTreeRoot",
    b"Version",
];

fn refuse<T>() -> Result<T, Refusal> {
    Err(Refusal::new(messages::CONTENT_CHANGED))
}

/// What came leaves what the pages show as it was.
pub(super) fn unchanged(file: &File<'_>) -> Result<(), Refusal> {
    let (before, after) = (file.view(0), file.last());
    let root = before.root()?;
    let (old, new) = (before.catalog()?, after.catalog()?);
    let is_beside = |name: &&[u8]| BESIDE.contains(name) && *name != b"StructTreeRoot";
    if after.root()? != root || !differing(&old, &new).iter().all(is_beside) {
        return refuse();
    }
    let mut shown = BTreeSet::from([root]);
    for (name, value) in &old {
        if !BESIDE.contains(&name.as_slice()) {
            follow(before, value, &mut shown);
        }
    }
    let (old_form, new_form) = (form(before, &old)?, form(after, &new)?);
    let fields = list(before, get(&old_form, "Fields"))?;
    let pages = file.pages()?;
    let edited: BTreeSet<u32> = after.edited().filter(|number| *number != root).collect();
    for number in edited {
        let (Some(old), Some(new)) = (before.object(number), after.object(number)) else {
            continue;
        };
        if !shown.contains(&number) || same(file, &old, &new) {
            continue;
        }
        let is_page = pages.contains(&number);
        let may_change = is_page || fields.contains(&Value::Ref(number));
        if !may_change || old.data.is_some() || new.data.is_some() {
            return refuse();
        }
        let (Some(old), Some(new)) = (old.value.as_dict(), new.value.as_dict()) else {
            return refuse();
        };
        for name in differing(old, new) {
            let is_kept = if is_page {
                name == b"Annots" || is_tab_order(old, new, name)
            } else {
                name == b"V" || is_filled_in(after, number, new, name)?
            };
            if !is_kept {
                return refuse();
            }
        }
        if is_page {
            gained(file, get(old, "Annots"), get(new, "Annots"))?;
        }
    }
    for name in differing(&old_form, &new_form) {
        let is_known = match (name, new_form.get(name)) {
            (b"Fields" | b"SigFlags", _) => true,
            (b"DA" | b"DR", Some(_)) => !old_form.contains_key(name),
            (b"NeedAppearances", Some(Value::Bool(false))) => true,
            _ => false,
        };
        if !is_known {
            return refuse();
        }
    }
    gained(file, get(&old_form, "Fields"), get(&new_form, "Fields"))
}

fn form(view: View<'_, '_>, catalog: &Dict) -> Result<Dict, Refusal> {
    get(catalog, "AcroForm").map_or_else(|| Ok(Dict::new()), |form| view.dict(Some(form)))
}

/// Note every object `value` leads to.
fn follow(view: View<'_, '_>, value: &Value, shown: &mut BTreeSet<u32>) {
    let mut waiting = Vec::new();
    links(value, &mut waiting);
    while let Some(number) = waiting.pop() {
        if shown.insert(number)
            && let Some(object) = view.object(number)
        {
            links(&object.value, &mut waiting);
        }
    }
}

/// Everything old is still there in its order, and what came is a place for a
/// signature that covers nothing.
fn gained(file: &File<'_>, old: Option<&Value>, new: Option<&Value>) -> Result<(), Refusal> {
    let (before, after) = (file.view(0), file.last());
    let (old, new) = (list(before, old)?, list(after, new)?);
    let mut left = old.iter().peekable();
    for item in &new {
        if left.peek() == Some(&item) {
            left.next();
            continue;
        }
        let Some(number) = item.as_ref() else {
            return refuse();
        };
        let dict = after.dict(Some(item))?;
        let parent = match get(&dict, "Parent") {
            Some(parent) => after.dict(Some(parent))?,
            None => Dict::new(),
        };
        let acts = get(&dict, "A").is_some() || get(&dict, "AA").is_some();
        if before.object(number).is_some()
            || !(is_signature_field(&dict) || is_signature_field(&parent))
            || acts
            || !is_widget(&dict)
            || is_drawn(after, &dict)?
        {
            return refuse();
        }
    }
    if left.next().is_some() {
        return refuse();
    }
    Ok(())
}

/// Every reference in a value. An entry of an outline names its place in the
/// structure tree, which no page shows and which grows with a signature.
fn links(value: &Value, out: &mut Vec<u32>) {
    match value {
        Value::Ref(number) => out.push(*number),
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
