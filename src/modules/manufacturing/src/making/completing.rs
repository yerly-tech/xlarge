use std::collections::HashMap;

use rust_decimal::Decimal;
use xlarge_module_stock::published::{self as stock, Production, Selling};
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{At, Completing, Order, OrderRow};

use super::{a_day, not_now, operations_cost, order, order_row, stale, today};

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
    let using: Vec<Selling> = order
        .copied_parts
        .iter()
        .map(|part| Selling {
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
            stock::check_batch_removal(handle, &part.sku, lot, &day).await?;
        } else if stock::needs_batch(handle, &part.sku).await?
            || !stock::batches_on(handle, &part.sku, &order.shelf, &day)
                .await?
                .is_empty()
        {
            return Err(AppError::new("manufacturing.pick_a_batch")
                .with("sku", &part.sku)
                .on_field("picks"));
        }
    }
    let lot_asked = tidy(input.lot);
    let expires_on = a_day(input.expires_on, "expiresOn")?;
    let places = xlarge_platform::money::base_places(ctx, stock::places_of).await?;
    let conversion = operations_cost(&order.copied_steps, places);
    let produced = order.qty - scrap;
    ctx.refuse_read_only("stock", "manufacturing.complete")?;

    let mut outputs = vec![Selling {
        sku: order.sku.clone(),
        lot: lot_asked,
        shelf: order.shelf.clone(),
        qty: produced,
        reference: order.code.clone(),
    }];
    outputs.extend(order.copied_byproducts.iter().map(|line| Selling {
        sku: line.sku.clone(),
        lot: None,
        shelf: order.shelf.clone(),
        qty: line.qty,
        reference: order.code.clone(),
    }));
    let moves = stock::production_moves(
        handle,
        &ctx.principal().user,
        &day,
        &order.company,
        using,
        outputs,
        Production::Build {
            expires_on: expires_on.clone(),
        },
    )
    .await?;

    // The claim stays inside the transaction. Even a refusal on the last
    // output or the books leaves the original version ready for retry.
    let claim = handle.guarded(
        "LET $moved = (UPDATE type::record('mfg_order', $id) SET state = 'completing',
             version = version + 1 WHERE version = $version AND state = 'in_progress'
             AND (company ?? company:the) = type::record('company', $only_company) RETURN VALUE id);
         IF array::len($moved) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
    )
    .bind("version", input.version);
    // cost_shares at the actual issue cost, including on a conflict retry.
    let valued = moves
        .take
        .append_to(claim)
        .and(
            "LET $total = $materials + <decimal>$conversion;
             LET $unit = <decimal>$factor;
             LET $sides = $shares.map(|$pct|
                 <decimal>math::floor(($total * <decimal>$pct / 100dec) * $unit) / $unit);
             LET $output_values = array::concat([$total - math::sum($sides)], $sides);",
        )
        .bind(
            "shares",
            order
                .copied_byproducts
                .iter()
                .map(|line| line.share.to_string())
                .collect::<Vec<_>>(),
        )
        .bind("factor", 10_i64.pow(places));
    let books = books::statement();
    let batches: Vec<stock::OutputBatch> = moves.lay.append_to(valued)
        .and(format!(
            "UPDATE type::record('mfg_order', $id) SET state = 'done',
                 scrap = <decimal>$scrap, produced = <decimal>$produced,
                 operator = type::record('app_user', $operator), team = $team ?? NONE,
                 lot = $lot ?? NONE, materials = <decimal>$materials,
                 conversion = <decimal>$conversion, places = $places, done_at = time::now(), done_on = $day,
                 version = version + 1 WHERE (company ?? company:the) = type::record('company', $only_company);
             IF <decimal>$conversion > 0dec {{ {books}; }};"
        ))
        .bind("id", &input.id)
        .bind("scrap", scrap.to_string())
        .bind("produced", produced.to_string())
        .bind("operator", operator)
        .bind("team", tidy(input.team))
        .bind("lot", moves.lot)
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
        .and(stock::output_batches())
        .run()
        .await?
        .answer()?;
    let mut done = self::order(ctx, &input.id).await?;
    done.said = batch_notice(&batches, &order.sku, expires_on.as_deref());
    Ok(done)
}

fn batch_notice(
    batches: &[stock::OutputBatch],
    sku: &str,
    requested: Option<&str>,
) -> Option<serde_json::Value> {
    let changed = batches
        .iter()
        .find(|b| b.sku == sku && requested.is_some() && b.expiry.as_deref() != requested);
    let names = |status: &str| {
        let mut names = batches
            .iter()
            .filter(|b| b.restriction.as_deref() == Some(status))
            .map(|b| format!("{} / {}", b.sku, b.code))
            .collect::<Vec<_>>();
        names.sort();
        names.dedup();
        names.join(", ")
    };
    let held = names("quarantined");
    let recalled = names("recalled");
    let code = match (changed.is_some(), !held.is_empty() || !recalled.is_empty()) {
        (false, false) => return None,
        (true, false) => "manufacturing.batch_expiry_kept",
        (false, true) => "manufacturing.batch_restricted",
        (true, true) => "manufacturing.batch_expiry_and_restriction",
    };
    Some(serde_json::json!({"code":code, "params":{
        "batch": changed.map(|b| b.code.as_str()).unwrap_or_default(),
        "expiry": changed.and_then(|b| b.expiry.as_deref()).unwrap_or("manufacturing.no_batch_expiry"),
        "held":if held.is_empty() { "—" } else { &held }, "recalled":if recalled.is_empty() { "—" } else { &recalled },
    }}))
}
