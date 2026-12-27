//! The file as a viewer reads it that cannot follow the cross-reference.
//!
//! Such a viewer goes through the bytes and takes what looks like an object or
//! a trailer. `xlarge_pdf_words` finds what any of three viewers would find,
//! and `file` then holds it against its own reading. Such a viewer also opens
//! every stream that calls itself an object stream for the objects inside,
//! whoever refers to it: `poses` keeps those out.

pub(super) use xlarge_pdf_words::{Rebuilt, TRAILER_KEYS};

use super::file::Object;
use super::value::{Value, get};

/// Whether some viewer takes this object for what holds the file together,
/// though our reading does not. pdf.js asks a cross-reference for no type,
/// and MuPDF asks one for no stream.
pub(super) fn poses(object: &Object, is_root: bool) -> bool {
    let Some(dict) = object.value.as_dict() else {
        return false;
    };
    let has = |name| get(dict, name).is_some();
    let is = |name| get(dict, "Type").is_some_and(|kind: &Value| kind.is_name(name));
    let is_stream = object.data.is_some();
    is("XRef")
        || is("ObjStm")
        || is("Catalog") && !is_root
        || has("Root")
        || is_stream && (has("W") || has("N") && has("First"))
}
