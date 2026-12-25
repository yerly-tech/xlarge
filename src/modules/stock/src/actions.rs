//! What a person can do with stock.
//!
//! Every rule this module holds is in `schema.surql`, not here. These are the
//! doors, and a door that forgot a check would still be refused — which is the
//! whole reason the checks are where they are. The previous system kept
//! availability, expiry and lot ownership in handlers, so an import or a second
//! route went round all three.

mod adjusting;
mod issuing;
mod lot_life;
mod lots;
mod moving;
mod places;
mod publishing;

pub(crate) use adjusting::{Difference, difference};
pub use adjusting::{ask_to_adjust, ask_to_adjust_variant, place_waiting_requests};
pub use issuing::{ISSUING, after_the_crowd, issue};
pub use lot_life::{lot_events, record_lot_event};
pub use lots::{
    SerialsTyped, find_or_create_lot, find_or_create_lot_on, keep_by_serial, keep_in_batches, lots,
    receive_with_serials, scan,
};
pub use moving::{
    CONVERTED_PLACES, CONVERTED_ROUNDING, cost, move_stock, move_stock_rated, moves, on_hand,
};
pub use places::{
    add_location, declare_rules, held_place, location, locations, move_locations, seed,
    seed_locations, shelves, update_location,
};
pub use publishing::{SUBJECTS, definitions};

pub(crate) use lots::{lot_by_code, product_named, receipt_variant, return_variant};
pub(crate) use moving::move_stock_booked;
pub(crate) use moving::{move_binds, moves_statement, prepared, return_moves_statement};
pub(crate) use places::{add_location_in, location_by_code, place_warehouse};

/// What a lot is, right now: the published question, answered here for this
/// module's own action.
pub use crate::published::lot_status;
