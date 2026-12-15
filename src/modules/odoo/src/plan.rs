//! What a commit would do with one export, decided before anything is written.
//!
//! A row is one of four outcomes: would create, would leave, would refuse,
//! would skip. The account code rule is the chart's own
//! (`^[0-9]{3}([.][0-9A-Z]{1,6})*$` in the accounting schema). A dot is never
//! inserted for the owner.

mod accounts;
mod fields;
mod partners;
mod products;
mod store;
mod types;

pub use accounts::accounts;
pub use partners::partners;
pub use products::products;
pub use types::{
    AccountDraft, CREATE, InvoiceDraft, InvoiceLineDraft, InvoiceName, LEAVE, OpeningDraft,
    OpeningLineDraft, Part, PartnerDraft, PartnerMoney, PdfDraft, ProductDraft, REFUSE, Row, SKIP,
    Unmapped,
};

#[allow(unused_imports)]
pub(crate) use accounts::account_side;
pub(crate) use accounts::code_shape;
pub(crate) use fields::{Headers, cell, done, fold, fold_letters};
pub(crate) use store::{fingerprint, linked, remembered};

use fields::{blank, flag_of, truthy};
use store::{fold_key, is_email};
