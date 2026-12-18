//! What this module publishes (spec 020): invoices, their lines, issuing and
//! cancelling, the printed page and the UBL-TR file, the workspace's fiscal
//! identity and what invoice keeps on a partner.

mod definitions;
mod fiscal;
mod invoicing;
mod parties;
mod settlement;
mod subjects;
mod support;
mod terms;

pub use definitions::definitions;
pub use subjects::SUBJECTS;
