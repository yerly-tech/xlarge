//! Goods moving along a route: a receipt's steps, opening a picking, and
//! validating one.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::reads::{picking_by_code, picking_by_id};
use super::rules::{route_rules, to_rules};
use super::{Need, Outcome, Picking, Supply, lines_of, plan, receipt_rules};
use crate::model::Moving;
use crate::{PLACE_AND, actions, warehouses};

/// Walk the warehouse's receipt route, one ledger move per step. With no
/// route yet, that is the one step every receipt already was.
pub async fn receive_in(
    handle: &Handle,
    by: &str,
    sku: &str,
    qty: Decimal,
    on_day: &str,
) -> Result<()> {
    if qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let product = crate::actions::product_named(handle, sku).await?;
    let rules = match warehouses::by_code(handle, "ANA").await? {
        Some(warehouse) => to_rules(&route_rules(handle, &warehouse.id, "RECEIPT").await?),
        None => Vec::new(),
    };
    let rules = if rules.is_empty() {
        receipt_rules(1, false, "SUPPLIER", "", "", "STOCK")
    } else {
        rules
    };
    let outcomes = plan(
        &rules,
        &Need {
            product: product.id.clone(),
            qty,
            supply: Supply::Stock,
        },
    );
    for outcome in outcomes {
        let Outcome::Move {
            source,
            destination,
            qty,
            ..
        } = outcome
        else {
            continue;
        };
        let destination = crate::putaway::land(handle, &product.id, &destination, qty).await?;
        let reason = reason_between(handle, &source, &destination).await?;
        crate::actions::move_stock(
            handle,
            by,
            reason,
            Moving {
                sku: sku.to_string(),
                lot: None,
                from: source,
                to: destination,
                qty,
                unit: None,
                value: None,
                reference: None,
            },
            on_day,
        )
        .await?;
    }
    Ok(())
}

/// Open one draft picking. The route opens its own; a short validation needs
/// one that already holds the goods.
pub async fn open_picking(
    handle: &Handle,
    origin: &str,
    operation: &str,
    source: &str,
    destination: &str,
    sku: &str,
    qty: Decimal,
) -> Result<Picking> {
    if qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let product = crate::actions::product_named(handle, sku).await?;
    let warehouse = warehouses::by_code(handle, "ANA").await?;
    let writer = company::write_company(handle, None)?;
    let restricted = handle.company_scope().restricted;
    let code = format!("{origin}-1");
    handle
        .guarded(
            "LET $company = IF $wh = NONE THEN type::record('company', $writer)
                 ELSE (SELECT VALUE company FROM type::record('stock_warehouse', $wh))[0]
                      ?? type::record('company', 'the') END;
             IF $restricted = true AND record::id($company) != $writer {
                 THROW '{\"code\":\"identity.not_in_company\",\"field\":\"company\"}'
             };
             CREATE stock_picking SET
                 code = $code, origin = $origin, sequence = 1, operation = $operation,
                 source = $source, destination = $destination, state = 'draft',
                 company = $company,
                 warehouse = IF $wh = NONE THEN NONE ELSE type::record('stock_warehouse', $wh) END;
             LET $picking = (SELECT VALUE id FROM stock_picking WHERE code = $code LIMIT 1)[0];
             CREATE stock_picking_line SET
                 picking = $picking, product = type::record('product', $product),
                 qty = type::decimal($qty), done = 0dec;",
        )
        .bind("code", code.clone())
        .bind("origin", origin.to_string())
        .bind("operation", operation.to_string())
        .bind("source", source.to_string())
        .bind("destination", destination.to_string())
        .bind("wh", warehouse.map(|row| row.id))
        .bind("product", product.id)
        .bind("qty", qty.to_string())
        .bind("writer", writer)
        .bind("restricted", restricted)
        .run()
        .await?;
    picking_by_code(handle, &code).await
}

/// Validate a draft picking. Short of the line, the rest is a backorder or
/// it is cancelled: saying neither writes nothing. A backorder is a new
/// picking linked to this one, for what was not done.
///
/// One transaction: the picking closed from draft, every line's move, and the
/// backorder. A second validation at the same moment passes the read below
/// and is refused by that write, and a line the shelf cannot give takes the
/// others with it, so validating again never moves a line twice.
pub async fn validate(
    handle: &Handle,
    by: &str,
    on_day: &str,
    id: &str,
    done: Decimal,
    rest: Option<&str>,
) -> Result<Picking> {
    if done < Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("done"));
    }
    let _writer = company::write_company(handle, None)?;
    let rest = match rest.map(str::trim).filter(|text| !text.is_empty()) {
        Some("backorder") => Some("backorder"),
        Some("cancel") => Some("cancel"),
        Some(_) | None => None,
    };
    let picking = picking_by_id(handle, id).await?;
    if picking.state != "draft" {
        return Err(AppError::new("stock.picking_closed").on_field("id"));
    }
    let lines = lines_of(handle, &picking.id).await?;
    if lines.is_empty() {
        return Err(AppError::not_found("stock.no_such_picking").on_field("id"));
    }
    let total: Decimal = lines.iter().map(|line| line.qty).sum();
    if done > total {
        return Err(AppError::new("stock.picking_too_much").on_field("done"));
    }
    let short = done < total;
    if short && lines.len() != 1 {
        return Err(AppError::new("stock.picking_short").on_field("rest"));
    }
    if short && rest.is_none() {
        return Err(AppError::new("stock.picking_short").on_field("rest"));
    }
    let mut moves = Vec::new();
    if done > Decimal::ZERO {
        let reason = reason_between(handle, &picking.source, &picking.destination).await?;
        let from = actions::location_by_code(handle, &picking.source, "from").await?;
        let destination = actions::location_by_code(handle, &picking.destination, "to").await?;
        let mut plan = crate::putaway::Plan::load(handle, &picking.destination).await?;
        for line in &lines {
            let qty = if lines.len() == 1 { done } else { line.qty };
            let to = plan.place(&line.product, line.category.as_deref(), qty);
            let to = to.map_or(destination.as_str(), |(_, id)| id);
            if from == to {
                return Err(AppError::new("stock.same_place").on_field("to"));
            }
            let named = actions::Named {
                product: line.product.clone(),
                from: from.clone(),
                to: to.to_string(),
                qty,
                lot: None,
                unit: line.unit.clone().ok_or_else(|| {
                    AppError::not_found("stock.no_such_product").on_field("product")
                })?,
            };
            moves.push(actions::prepared_named(
                named,
                reason,
                Some(picking.code.clone()),
                picking.code.clone(),
                None,
            ));
        }
    }
    let mut binds = crate::actions::move_binds(handle, by, on_day)?;
    binds.push(("moves", serde_json::Value::Array(moves)));
    let closing = format!(
        "LET $closed = (UPDATE type::record('stock_picking', $id) SET state = 'done'
             WHERE state = 'draft' {READ_AND} RETURN VALUE record::id(company ?? type::record('company', 'the')));
         IF array::len($closed) = 0 {{
             THROW '{{\"code\":\"stock.picking_closed\",\"field\":\"id\"}}'
         }};
         LET $only_company = $closed[0];
         {}",
        crate::actions::moves_statement()
    );
    let remainder = total - done;
    let written = if short && rest == Some("backorder") {
        handle
            .guarded(format!(
                "{closing}
                 UPDATE stock_picking_line SET done = type::decimal($done)
                 WHERE picking = type::record('stock_picking', $id);
                 CREATE stock_picking SET
                     code = $back_code, origin = $origin, sequence = $sequence,
                     operation = $operation, source = $source, destination = $destination,
                     state = 'draft',
                     company = (SELECT VALUE company FROM type::record('stock_picking', $id))[0]
                         ?? type::record('company', 'the'),
                     backorder_of = type::record('stock_picking', $id),
                     warehouse = IF $wh = NONE THEN NONE
                                 ELSE type::record('stock_warehouse', $wh) END;
                 LET $back = (SELECT VALUE id FROM stock_picking WHERE code = $back_code LIMIT 1)[0];
                 CREATE stock_picking_line SET
                     picking = $back, product = type::record('product', $back_product),
                     qty = type::decimal($remainder), done = 0dec;",
            ))
            .bind("id", picking.id.clone())
            .bind("done", done.to_string())
            .bind("back_code", format!("{}-B", picking.code))
            .bind("origin", picking.origin.clone())
            .bind("sequence", picking.sequence)
            .bind("operation", picking.operation.clone())
            .bind("source", picking.source.clone())
            .bind("destination", picking.destination.clone())
            .bind("wh", picking.warehouse.clone())
            .bind("back_product", lines[0].product.clone())
            .bind("remainder", remainder.to_string())
    } else {
        handle
            .guarded(format!(
                "{closing}
                 UPDATE stock_picking_line SET done = IF $one THEN type::decimal($done) ELSE qty END
                 WHERE picking = type::record('stock_picking', $id);",
            ))
            .bind("id", picking.id.clone())
            .bind("done", done.to_string())
            .bind("one", lines.len() == 1)
    };
    binds
        .into_iter()
        .fold(written, |written, (key, value)| written.bind(key, value))
        .run()
        .await?;
    picking_by_id(handle, &picking.id).await
}

async fn reason_between(handle: &Handle, source: &str, destination: &str) -> Result<&'static str> {
    let from = place_kind_of(handle, source).await?;
    let to = place_kind_of(handle, destination).await?;
    Ok(match (from.as_deref(), to.as_deref()) {
        (Some("supplier"), _) => "receipt",
        (_, Some("customer")) => "issue",
        (_, Some("scrap")) => "scrap",
        _ => "transfer",
    })
}

async fn place_kind_of(handle: &Handle, code: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE kind FROM stock_location WHERE code = $code {PLACE_AND} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}
