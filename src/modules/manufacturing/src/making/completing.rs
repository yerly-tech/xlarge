use std::collections::HashMap;

use rust_decimal::Decimal;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{At, Completing, Order, OrderRow};

use super::{a_day, cost_shares, not_now, operations_cost, order, order_row, stale, today};

/// One step of an order from the state it is in, refused out of turn.
pub async fn step(ctx: &Ctx, at: At, from: &[&str], to: &str) -> Result<OrderRow> {
    let handle = ctx.handle();
    let order = order_row(handle, &at.id).await?;
    company::write_company(handle, Some(&order.company))?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    if !from.contains(&order.state.as_str()) {
        return Err(not_now());
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('mfg_order', $id) SET state = $to, version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("from", &order.state)
        .bind("to", to)
        .run()
        .await?;
    order_row(handle, &at.id).await
}

/// "SKU=BATCH" pairs, by commas or new lines.
fn picked(picks: Option<String>) -> HashMap<String, String> {
    picks
        .unwrap_or_default()
        .split([',', '\n', ';'])
        .filter_map(|pair| pair.split_once('='))
        .map(|(sku, lot)| (sku.trim().to_uppercase(), lot.trim().to_string()))
        .filter(|(sku, lot)| !sku.is_empty() && !lot.is_empty())
        .collect()
}

/// Completed: the components off the shelf, the goods made onto it carrying
/// what they cost, and the order done with the books told what the
/// operations added.
/// The scrap an order completes with: what is typed, or else what its runs
/// scrapped (spec 116), or else none.
pub fn scrap_to_complete(order: &OrderRow, typed: Option<Decimal>) -> Decimal {
    typed.unwrap_or(order.runs_scrap)
}

/// A centre still running this order. The copied steps stay planned while
/// a floor run is open, so complete has to look at the runs themselves.
async fn run_still_open(handle: &Handle, order: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM mfg_run
             WHERE of_order = type::record('mfg_order', $order) AND stopped_at = NONE {READ_AND}
             ORDER BY id LIMIT 1"
        ))
        .bind(("order", order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

pub(super) async fn completable(handle: &Handle, order: &OrderRow) -> Result<()> {
    if order.state != "in_progress" {
        return Err(not_now());
    }
    if order
        .copied_steps
        .iter()
        .any(|step| step.state == "started")
        || run_still_open(handle, &order.id).await?
    {
        return Err(AppError::new("manufacturing.operation_open").on_field("state"));
    }
    Ok(())
}

pub async fn complete(ctx: &Ctx, input: Completing) -> Result<Order> {
    let handle = ctx.handle();
    let order = order_row(handle, &input.id).await?;
    // The goods move in the order's company, whichever one the person has open.
    let company = company::write_company(handle, Some(&order.company))?;
    let handle = &handle.working_in(&company)?;
    if order.version != input.version {
        return Err(stale(&input.id));
    }
    completable(handle, &order).await?;
    let scrap = scrap_to_complete(&order, input.scrap);
    if scrap < Decimal::ZERO || scrap >= order.qty {
        return Err(AppError::new("manufacturing.bad_scrap").on_field("scrap"));
    }
    let operator = match tidy(input.operator) {
        Some(email) => xlarge_platform::identity::get_user(handle, &email)
            .await
            .map(|user| user.id)
            .map_err(|_| {
                AppError::not_found("manufacturing.no_such_person").on_field("operator")
            })?,
        None => ctx.principal().user.clone(),
    };
    // A component kept by batch is used from the batch picked for it; one
    // with none picked is refused by stock (`stock.lot_required`), and that
    // is said as a batch to pick (1128).
    let picks = picked(input.picks);
    let using: Vec<xlarge_module_stock::published::Selling> = order
        .copied_parts
        .iter()
        .map(|part| xlarge_module_stock::published::Selling {
            sku: part.sku.clone(),
            lot: picks.get(&part.sku.to_uppercase()).cloned(),
            shelf: order.shelf.clone(),
            qty: part.qty,
            reference: order.code.clone(),
        })
        .collect();
    // Asked before anything is written, where the shelf shows batches of it,
    // so a person who forgot one is told without the order moving.
    let day = today(ctx);
    for part in &using {
        if let Some(lot) = &part.lot {
            xlarge_module_stock::published::check_batch_removal(handle, &part.sku, lot, &day)
                .await?;
        } else if !xlarge_module_stock::published::batches_on(handle, &part.sku, &order.shelf, &day)
            .await?
            .is_empty()
        {
            return Err(AppError::new("manufacturing.pick_a_batch")
                .with("sku", &part.sku)
                .on_field("picks"));
        }
    }
    let lot_asked = tidy(input.lot.clone());
    let expires_on = a_day(input.expires_on, "expiresOn")?;
    let places =
        xlarge_platform::money::base_places(ctx, xlarge_module_stock::published::places_of).await?;
    let conversion = operations_cost(&order.copied_steps, places);
    let produced = order.qty - scrap;
    ctx.refuse_read_only("stock", "manufacturing.complete")?;

    // Out of progress at the version read: one of two completions goes on.
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('mfg_order', $id) SET state = 'completing',
                 version = version + 1 WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .run()
        .await?;

    // The components, one by one, and the goods; a step refused puts back
    // what was taken.
    let by = ctx.principal().user.clone();
    let mut taken: Vec<(xlarge_module_stock::published::Selling, Decimal)> = Vec::new();
    let mut refused = None;
    for part in &using {
        match xlarge_module_stock::published::consume_in_company(
            handle,
            &by,
            part.clone(),
            &day,
            &order.company,
        )
        .await
        {
            Ok(cost) => taken.push((part.clone(), cost)),
            Err(err) => {
                refused = Some(if err.code == "stock.lot_required" {
                    AppError::new("manufacturing.pick_a_batch")
                        .with("sku", &part.sku)
                        .on_field("picks")
                } else {
                    err
                });
                break;
            }
        }
    }
    let materials: Decimal = taken.iter().map(|(_, cost)| *cost).sum();
    // By-products take their share of the cost, rounded down. The
    // finished goods keep the rest, and both go onto the shelf.
    let (by_values, goods_value) =
        cost_shares(materials + conversion, &order.copied_byproducts, places);
    // The goods, in the batch asked for; a product kept by batch with none
    // asked is refused by stock, and is made in a batch named by the order.
    let mut lot = lot_asked.clone();
    let mut laid: Vec<xlarge_module_stock::published::Producing> = Vec::new();
    if refused.is_none() {
        let mut outputs = vec![(
            order.sku.clone(),
            produced,
            goods_value,
            lot_asked.clone(),
            true,
        )];
        for (line, value) in order.copied_byproducts.iter().zip(by_values) {
            outputs.push((line.sku.clone(), line.qty, value, None, false));
        }
        for (sku, qty, value, asked, finished) in outputs {
            let lay = |batch: Option<String>| xlarge_module_stock::published::Producing {
                sku: sku.clone(),
                lot: batch,
                produced_on: Some(day.clone()),
                expires_on: if finished { expires_on.clone() } else { None },
                shelf: order.shelf.clone(),
                qty,
                value,
                reference: order.code.clone(),
            };
            let mut batch = asked;
            let mut made = xlarge_module_stock::published::produce_in_company(
                handle,
                &by,
                lay(batch.clone()),
                &day,
                &order.company,
            )
            .await;
            if batch.is_none()
                && made
                    .as_ref()
                    .is_err_and(|err| err.code == "stock.lot_required")
            {
                batch = Some(order.code.clone());
                made = xlarge_module_stock::published::produce_in_company(
                    handle,
                    &by,
                    lay(batch.clone()),
                    &day,
                    &order.company,
                )
                .await;
            }
            if let Err(err) = made {
                refused = Some(err);
                break;
            }
            if finished {
                lot = batch.clone();
            }
            laid.push(lay(batch));
        }
    }
    if let Some(err) = refused {
        for goods in laid.iter().rev() {
            xlarge_module_stock::published::put_back_what_was_made_in_company(
                handle,
                &by,
                goods.clone(),
                &day,
                &order.company,
            )
            .await?;
        }
        for (part, cost) in &taken {
            xlarge_module_stock::published::put_back_from_production_in_company(
                handle,
                &by,
                part.clone(),
                *cost,
                &day,
                &order.company,
            )
            .await?;
        }
        handle
            .guarded(
                "UPDATE type::record('mfg_order', $id) SET state = 'in_progress', version = version + 1;",
            )
            .bind("id", &input.id)
            .run()
            .await?;
        return Err(err);
    }

    // Done, and the books told what the operations added.
    let books = books::statement();
    handle
        .guarded(format!(
            "UPDATE type::record('mfg_order', $id) SET state = 'done',
                 scrap = <decimal>$scrap, produced = <decimal>$produced,
                 operator = type::record('app_user', $operator), team = $team ?? NONE,
                 lot = $lot ?? NONE, materials = <decimal>$materials,
                 conversion = <decimal>$conversion, places = $places, done_at = time::now(), done_on = $day,
                 version = version + 1;
             IF <decimal>$conversion > 0dec {{ {books}; }};"
        ))
        .bind("id", &input.id)
        .bind("scrap", scrap.to_string())
        .bind("produced", produced.to_string())
        .bind("operator", operator)
        .bind("team", tidy(input.team))
        .bind("lot", lot)
        .bind("materials", materials.to_string())
        .bind("conversion", conversion.to_string())
        .bind("places", i64::from(places))
        .bind("day", &day)
        .bind("books_document", format!("mfg_order:{}", input.id))
        .bind("books_kind", books::kind::PRODUCTION_CONVERSION)
        .bind("books_day", &day)
        .bind("books_reference", &order.code)
        .bind("books_partner", Option::<String>::None)
        .bind("books_company", &order.company)
        .bind("books_amount", conversion.to_string())
        .run()
        .await?;
    self::order(ctx, &input.id).await
}
