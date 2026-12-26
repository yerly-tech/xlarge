//! Reading and extending a PDF somebody else signed.
//!
//! `value` reads values, `ours` says whether the first bytes are a file we
//! wrote, `file` cuts off what follows the signature and reads what is before
//! it, `rebuilt` reads that again as a viewer that stumbles does, `changes` says
//! whether a signature came and nothing else, and `shown` that a page shows
//! what it did. `append` writes our own evidence and stamps behind the
//! signature, and `tail` holds what stands there against what it writes.

mod append;
mod changes;
mod file;
mod ours;
mod rebuilt;
mod shown;
mod tail;
mod value;
mod xmp;

pub(crate) use append::{Kind, STAMP_ROOM, append_evidence, append_field};
pub(crate) use changes::judge;
pub(crate) use file::File;
pub use ours::{ready_to_sign, with_signature_place};
pub(crate) use tail::{Carried, Evidence, Tail, read_tail};

#[cfg(test)]
pub(crate) use ours::tests::typeset;
#[cfg(test)]
pub(crate) use tests::last_size;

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
