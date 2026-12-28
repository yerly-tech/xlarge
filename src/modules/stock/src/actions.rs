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
pub use places::with_places;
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

use xlarge_platform::error::AppError;
use xlarge_platform::registry::WriteCompany;
use xlarge_platform::wire::read;

/// Use the shelf or documents the write uses, even when somebody works
/// in several companies. Only a root location has no shelf to follow.
pub const WRITE_COMPANIES: &[WriteCompany] = &[
    at_shelf("stock.open_count", &["place"]),
    at_shelf("stock.add_location", &["parent"]),
    at_shelf("stock.receive", &["to"]),
    at_shelf("stock.issue", &["from"]),
    at_shelf("stock.scrap", &["from"]),
    WriteCompany {
        action: "stock.new_transfer",
        fields: &["from", "to"],
        resolve: |ctx, input| Box::pin(transfer_company(ctx.handle(), input, true)),
    },
    WriteCompany {
        action: "stock.transfer",
        fields: &["from", "to"],
        resolve: |ctx, input| Box::pin(transfer_company(ctx.handle(), input, false)),
    },
    WriteCompany {
        action: "stock.ask_to_adjust",
        fields: &["from", "to"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let from: String = read(input["from"].clone())?;
                let to: String = read(input["to"].clone())?;
                let from = location_by_code(handle, &from, "from").await?;
                let to = location_by_code(handle, &to, "to").await?;
                adjusting::shelf_company(handle, &from, &to).await.map(Some)
            })
        },
    },
    WriteCompany {
        action: "stock.add_landed_cost",
        fields: &["moves"],
        resolve: |ctx, input| Box::pin(documents(ctx.handle(), input, "moves", "stock_move")),
    },
    WriteCompany {
        action: "stock.open_pick_batch",
        fields: &["pickings"],
        resolve: |ctx, input| Box::pin(documents(ctx.handle(), input, "pickings", "stock_picking")),
    },
];

const fn at_shelf(action: &'static str, fields: &'static [&'static str]) -> WriteCompany {
    WriteCompany {
        action,
        fields,
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let field = ["place", "parent", "from", "to"]
                    .into_iter()
                    .find(|key| input.get(*key).is_some())
                    .expect("one declared shelf");
                if field == "parent"
                    && (input[field].is_null()
                        || input[field].as_str().is_some_and(|s| s.trim().is_empty()))
                {
                    return Ok(None);
                }
                let code: String = read(input[field].clone())?;
                let place = location_by_code(handle, &code, field).await?;
                crate::transfers::shelf_company(handle, &place, field)
                    .await
                    .map(Some)
            })
        },
    }
}

/// A movement follows its internal end, even if an outside place happens
/// to have a warehouse. Draft transfer documents require two distinct
/// internal shelves (stock_transfer_between_shelves).
async fn transfer_company(
    handle: &xlarge_platform::db::Handle,
    input: serde_json::Value,
    draft: bool,
) -> xlarge_platform::error::Result<Option<String>> {
    let from: String = read(input["from"].clone())?;
    let to: String = read(input["to"].clone())?;
    let from = location_by_code(handle, &from, "from").await?;
    let to = location_by_code(handle, &to, "to").await?;
    let leaves = issuing::to_is_internal(handle, &from).await?;
    let arrives = issuing::to_is_internal(handle, &to).await?;
    if draft && (!leaves || !arrives || from == to) {
        return Err(AppError::new("stock.transfer_between_shelves").on_field("to"));
    }
    let company = match (leaves, arrives) {
        (true, true) => {
            let source = crate::transfers::shelf_company(handle, &from, "from").await?;
            if source != crate::transfers::shelf_company(handle, &to, "to").await? {
                return Err(AppError::new("stock.other_company").on_field("to"));
            }
            source
        }
        (true, false) => crate::transfers::shelf_company(handle, &from, "from").await?,
        (false, true) => crate::transfers::shelf_company(handle, &to, "to").await?,
        (false, false) => xlarge_platform::identity::DEFAULT_COMPANY.to_owned(),
    };
    Ok(Some(company))
}

async fn documents(
    handle: &xlarge_platform::db::Handle,
    input: serde_json::Value,
    field: &'static str,
    table: &'static str,
) -> xlarge_platform::error::Result<Option<String>> {
    let ids: Vec<String> = read(input[field].clone())?;
    let mut owner = None;
    for id in ids {
        let company = xlarge_platform::company::reads_record(handle, table, id.trim())
            .await?
            .flatten()
            .ok_or_else(|| AppError::new("identity.not_in_company"))?;
        if owner.as_ref().is_some_and(|first| first != &company) {
            return Err(AppError::new("stock.other_company").on_field(field));
        }
        owner = Some(company);
    }
    owner
        .map(Some)
        .ok_or_else(|| AppError::new("field.required").on_field(field))
}
