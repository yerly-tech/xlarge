//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: a module reaches another module's tables only through what
//! that module publishes. The laboratory records which lot a test used, and it
//! needs the lot's code and its expiry day as they are at that moment — so it
//! asks here, and the schema checks the copy against the lot through the link
//! in the same write. A sample drawn from a batch asks which product the batch
//! is of, here too.

pub use crate::actions::with_places;

mod places;
mod planning;
mod receiving;
mod trace;

/// What a customer may be told is there: a shop page, a feed, a mail.
pub use crate::for_sale::{ForSale, for_sale};
/// What purchase hands stock with goods that arrive (spec 019).
pub use crate::model::{RateUsed, Receiving, Selling, SendingBack};
/// What purchase hands stock when a supplier's bill is not what its receipts
/// came in at, and the statement it gets back to run with the bill.
pub use crate::value_share::{BilledDifference, BilledReceipt, ValueShares, billed};
pub use places::*;
pub use planning::*;
pub use receiving::*;
pub use trace::*;
/// Currency precision for modules that value goods as they enter stock.
pub use xlarge_module_sales::published::places_of;
