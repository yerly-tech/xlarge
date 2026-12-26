//! Reading and extending a PDF somebody else signed.
//!
//! `value` reads values, `file` reads our bytes and the revisions after them,
//! `rebuilt` reads them again as a viewer that stumbles does, `changes` says
//! whether those revisions are a signature and nothing else, and `shown` that
//! a page shows what it did.

mod append;
mod changes;
mod file;
mod rebuilt;
mod shown;
mod value;
mod xmp;

pub(crate) use append::{append_evidence, append_field};
#[cfg(test)]
pub(crate) use changes::Signature;
pub(crate) use changes::{Carried, Evidence, Judged, Kind, judge};
pub(crate) use file::File;

#[cfg(test)]
mod attacks;
#[cfg(test)]
mod forged;
#[cfg(test)]
mod hidden;
#[cfg(test)]
mod honest;
#[cfg(test)]
mod tests;
