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
pub(crate) use moving::{
    Named, batch_output, batch_outputs_statement, counter_statement, move_binds, moves_statement,
    prepared, prepared_named, production_shelves, return_moves_statement, tell_what_was_settled,
    undone_moves_statement,
};
pub(crate) use moving::{SHELF_RULE, move_stock_booked, shelf_loads};
#[cfg(test)]
pub(crate) use places::sown_places;
pub(crate) use places::{
    add_location_in, first_outside, give_old_outside_places_a_company, held_by, location_by_code,
    own_by_code, place_warehouse,
};

/// What a lot is, right now: the published question, answered here for this
/// module's own action.
pub use crate::published::lot_status;

use xlarge_platform::error::AppError;
use xlarge_platform::registry::{WriteCompany, record_company};
use xlarge_platform::wire::read;

/// Use the shelf or documents the write uses, even when somebody works
/// in several companies. Only a root location has no shelf to follow.
pub const WRITE_COMPANIES: &[WriteCompany] = &[
    at_shelf("stock.open_count", &["place"]),
    at_shelf("stock.add_location", &["parent"]),
    at_shelf("stock.receive", &["to"]),
    at_shelf("stock.issue", &["from"]),
    at_shelf("stock.scrap", &["from"]),
    at_shelf("stock.pack", &["location"]),
    at_shelf("stock.add_putaway_rule", &["location"]),
    at_shelf("stock.set_storage", &["location"]),
    at_shelf("stock.set_removal", &["location"]),
    of_package("stock.move_package"),
    of_package("stock.nest"),
    WriteCompany {
        action: "stock.update_location",
        fields: &["id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let id: String = read(input["id"].clone())?;
                places::changed_company(ctx.handle(), &id).await.map(Some)
            })
        },
    },
    WriteCompany {
        action: "stock.set_warehouse_flow",
        fields: &["code"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let code: String = read(input["code"].clone())?;
                let warehouse = crate::warehouses::by_code(handle, code.trim())
                    .await?
                    .ok_or_else(|| {
                        AppError::not_found("stock.no_such_warehouse").on_field("code")
                    })?;
                record_company(handle, "stock_warehouse", &warehouse.id, "code").await
            })
        },
    },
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
                let field = ["place", "parent", "from", "to", "location"]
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
                // Goods may come from or go to a place every company uses; a
                // place that is counted or built on is the person's.
                let place = if matches!(field, "from" | "to") {
                    location_by_code(handle, &code, field).await?
                } else {
                    own_by_code(handle, &code, field).await?
                };
                crate::transfers::shelf_company(handle, &place, field)
                    .await
                    .map(Some)
            })
        },
    }
}

/// A package follows the shelf it stands on.
const fn of_package(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["code"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let code: String = read(input["code"].clone())?;
                let package = crate::packages::package(handle, &code).await?;
                let place = location_by_code(handle, &package.location, "code").await?;
                crate::transfers::shelf_company(handle, &place, "code")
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

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("stock.charge_shipping", "order|id", "sales_order"),
            ("stock.fulfil_procurement", "id", "stock_procurement"),
            ("stock.plan_dispatch", "id", "stock_pick_batch"),
            ("stock.post_landed_cost", "id", "stock_landed_cost"),
            ("stock.reserve_order", "order|id", "sales_order"),
            ("stock.scan_pick", "id", "stock_pick_batch"),
            ("stock.ship_line", "line", "sales_order_line"),
            ("stock.ship_order", "order|id", "sales_order"),
            ("stock.validate_picking", "id", "stock_picking"),
        ],
        current: &[
            "stock.add_package_type",
            "stock.add_storage_category",
            "stock.add_warehouse",
            "stock.adjust",
            "stock.find_or_create_lot",
            "stock.keep_by_serial",
            "stock.keep_in_batches",
            "stock.record_lot_event",
            "stock.save_carrier",
            "stock.set_allow_new",
            "stock.set_carrier_rule",
            "stock.set_category_removal",
            "stock.set_product_stock",
            "stock.set_reorder_rule",
            "stock.set_supply",
            "stock.tell_low",
        ],
    };
