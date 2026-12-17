//! Reservations, the pick list and delivery notes for sales orders (spec 015).
//!
//! The order is `sales`'s, read through its published functions; what is held
//! for it, what is taken off the shelves and the note that goes with the goods
//! are this module's. A reservation is one row per order line, and the sum held
//! for a product and size never exceeds the stock of that size (the schema's
//! rule). Shipping writes the note, its lines and their moves in one
//! transaction, so a refusal on the last line takes the first with it.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_sales::published::{LineToDeliver, OrderToDeliver};
use xlarge_platform::company;

use crate::{ORDER_AND, ORDER_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{books, ids, series};

mod picking;
mod reserving;
mod shipping;
mod types;

pub use picking::view;
pub use reserving::{Shipment, hold, refuse_if_shipped, release_order, reserve_order, shipment_of};
pub use shipping::{definitions, deliveries, delivery, sheet, ship_line, ship_order, ship_weighed};
pub use types::{
    ById, Delivery, DeliveryLine, DeliveryRef, LineState, OfOrder, OrderDelivery, Pick, SERIES,
    ShipLine,
};

use picking::{on_shelves, pick_list};
use reserving::{line_states, order_named};
use types::{ShipOrder, out};
