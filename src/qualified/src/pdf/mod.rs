//! Reading and extending a PDF somebody else signed.
//!
//! `value` reads values, `ours` says whether the first bytes are a file we
//! wrote, `file` reads the revisions after them, `rebuilt` reads them again as a
//! viewer that stumbles does, `changes` says whether those revisions are a
//! signature and nothing else, and `shown` that a page shows what it did.

mod append;
mod changes;
mod file;
mod ours;
mod rebuilt;
mod shown;
mod value;
mod xmp;

pub(crate) use append::{append_evidence, append_field};
#[cfg(test)]
pub(crate) use changes::Signature;
pub(crate) use changes::{Carried, Evidence, Judged, Kind, judge};
pub(crate) use file::File;
pub use ours::{ready_to_sign, with_signature_place};

#[cfg(test)]
pub(crate) use ours::tests::typeset;
#[cfg(test)]
pub(crate) use tests::last_size;
#[cfg(test)]
pub(crate) use value::write_dict;

#[cfg(test)]
mod attacks;
#[cfg(test)]
mod forged;
#[cfg(test)]
mod hidden;
#[cfg(test)]
mod honest;
#[cfg(test)]
mod printed;
#[cfg(test)]
mod real;
#[cfg(test)]
mod spoken;
#[cfg(test)]
mod tests;
