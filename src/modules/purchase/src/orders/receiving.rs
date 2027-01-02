//! Goods arriving for an order's lines, and the lines that are late.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{books, ids};

use super::{base_of, line, money, places_of, row, tidy};
use crate::model::{LateLine, Receiving};
use crate::wall::ORDER_IN;

pub(super) fn outstanding(line: &crate::model::OrderLine) -> Option<Decimal> {
    (line.left > Decimal::ZERO).then_some(line.left)
}

/// Goods arriving for one line: onto a shelf, into the supplier's batch, on
/// the line's variant (the default is stored as none), at what the line was
/// priced, in the workspace's currency at the receipt day's rate. Never more than is left of the line (docs/invariants.md 327).
///
/// Stock's move, the receipt and what the books are owed are one transaction,
/// with the order's state. What is left is checked here before it, and again
/// by the receipt's own rule inside it, so a second person receiving the same
/// line at the same moment is refused there and moves no goods.
pub async fn receive(ctx: &Ctx, input: Receiving) -> Result<crate::model::Received> {
    receive_on(ctx, input, ctx.today().to_string(), None).await
}

pub(crate) async fn receive_on(
    ctx: &Ctx,
    input: Receiving,
    day: String,
    check_count: Option<bool>,
) -> Result<crate::model::Received> {
    let handle = ctx.handle();
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    let found = line(handle, &input.id).await?;
    let order = row(handle, &found.order).await?;
    // Before the approval check, so a draft still says why it cannot be
    // received. A dropship's goods never enter a shelf (spec 178, C18). A
    // subcontracting service is not stock (spec 178, C27).
    if order.service {
        return Err(AppError::new("purchase.service_stays_off_the_shelf").on_field("state"));
    }
    if order.dropship {
        return Err(AppError::new("purchase.dropship_stays_off_the_shelf").on_field("state"));
    }
    if !found.receivable {
        return Err(AppError::new("purchase.order_not_approved").on_field("state"));
    }
    if outstanding(&found.line).is_none_or(|left| input.qty > left) {
        return Err(AppError::new("purchase.receives_more_than_ordered")
            .with("ordered", found.line.qty.to_string())
            .with("received", found.line.received.to_string())
            .on_field("qty"));
    }
    let base = base_of(ctx).await?;
    let base_places = places_of(handle, &base).await?;

    let paid = input.qty * found.line.unit_price * (Decimal::ONE_HUNDRED - found.line.discount)
        / Decimal::ONE_HUNDRED;
    let (value, rate) = if order.currency == base {
        (money(paid, base_places), None)
    } else {
        let rate = xlarge_module_currency::published::rate_on(handle, &order.currency, &day)
            .await?
            .ok_or_else(|| {
                AppError::new("purchase.no_rate")
                    .with("currency", &order.currency)
                    .on_field("currency")
            })?;
        (
            money(paid * rate.rate, base_places),
            Some(xlarge_module_stock::published::RateUsed {
                currency: order.currency.clone(),
                rate: rate.rate,
                day: rate.day,
            }),
        )
    };
    let lot = tidy(input.lot);
    let expires_on = tidy(input.expires_on);
    // The goods arrive in the company that ordered them, onto its shelf and
    // into its books, whichever company the person has open. A later posting
    // run then journals the receipt there too (spec 189).
    let books_company = crate::wall::company_of(
        handle,
        "purchase_order",
        &found.order,
        "purchase.no_such_order",
    )
    .await?;
    let goods = xlarge_module_stock::published::receipt_move(
        handle,
        &ctx.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: found.line.product.clone(),
            lot: lot.clone(),
            produced_on: tidy(input.produced_on),
            expires_on: expires_on.clone(),
            to: input.place.trim().to_string(),
            qty: input.qty,
            unit: found.line.unit.clone(),
            value,
            reference: order.code.clone(),
            rate: rate.clone(),
            variant: found.line.variant.clone(),
        },
        &day,
        &books_company,
    )
    .await?;
    // What arrived enters the books with the receipt (spec 079): its value
    // without VAT, owed to the supplier until their invoice says the rest.
    let receipt = ids::new_id();
    let books = books::statement();
    let (open, companies) = company::bound(handle);
    // Stock's move, the receipt, what the books are owed and the order's
    // state, in one transaction: a stop half way leaves none of them. The
    // receipt's own rule counts the receipts committed by then, and the order
    // is written by every receipt, so a second receipt at the same moment is
    // run again once the first committed, and refused there with its goods.
    // The receipt's values are named apart from the move's (`$receipt_qty`
    // is in the line's unit, the move's `$qty` in the product's).
    let moves = &goods.statement;
    let mut written = handle
        .guarded(format!(
            "{moves};
             CREATE type::record('purchase_receipt', $receipt) SET
                 order_line = type::record('purchase_order_line', $line),
                 qty = type::decimal($receipt_qty), place = $receipt_place,
                 lot = $receipt_lot ?? NONE,
                 variant = IF ($receipt_variant ?? NONE) = NONE THEN NONE
                           ELSE type::record('product_variant', $receipt_variant) END,
                 received_on = $receipt_day, value = type::decimal($receipt_value),
                 rate = IF ($receipt_rate ?? NONE) = NONE THEN NONE
                        ELSE type::decimal($receipt_rate) END,
                 by = type::record('app_user', $by);
             LET $books_kind = $receipt_books_kind;
             LET $books_reference = $receipt_books_reference;
             LET $books_partner = $receipt_books_partner;
             LET $books_company = $receipt_books_company;
             LET $books_document = 'receipt:' + $receipt;
             LET $books_day = $receipt_day;
             LET $books_amount = type::decimal($receipt_value);
             {books};
             -- Received in full when every line is, in part before (328).
             -- No line takes more than it ordered (the receipt's rule, above),
             -- so the order's receipts come to its lines only when each does.
             LET $order = type::record('purchase_order', $order_id);
             LET $ordered = math::sum(SELECT VALUE qty FROM purchase_order_line
                 WHERE purchase_order = $order);
             LET $arrived = math::sum(SELECT VALUE qty FROM purchase_receipt
                 WHERE order_line.purchase_order = $order);
             LET $stepped = (UPDATE $order SET
                     state = IF $arrived >= $ordered THEN 'received' ELSE 'partly_received' END,
                     version = version + 1
                 WHERE state IN ['approved', 'partly_received'] AND {READ_IN}
                 RETURN VALUE id);
             IF array::len($stepped) = 0 {{
                 THROW '{{\"code\":\"purchase.order_not_approved\",\"field\":\"state\"}}'
             }};"
        ))
        .bind("receipt", receipt)
        .bind("receipt_books_kind", books::kind::RECEIPT_STOCK)
        .bind("receipt_books_reference", order.code.clone())
        .bind("receipt_books_partner", Some(order.partner.clone()))
        .bind("receipt_books_company", books_company)
        .bind("line", found.line.id.clone())
        .bind("receipt_qty", input.qty.to_string())
        .bind("receipt_place", input.place.trim().to_string())
        .bind("receipt_lot", lot.clone())
        .bind("receipt_variant", goods.variant.clone())
        .bind("receipt_day", day)
        .bind("check_count", check_count)
        .bind("receipt_value", value.to_string())
        .bind("receipt_rate", rate.map(|rate| rate.rate.to_string()))
        .bind("order_id", found.order.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies);
    for (key, bound) in goods.binds.iter().cloned() {
        written = written.bind(key, bound);
    }
    if let Err(error) = written.run().await {
        // On 4.1 a second receipt at the same moment can use the retry
        // budget and end as busy. Report a line received past its order
        // only if the winning receipt really left too little to take this.
        if error.code == "db.busy"
            && let Ok(now) = line(handle, &found.line.id).await
            && input.qty > now.line.left
        {
            return Err(AppError::new("purchase.receives_more_than_ordered")
                .with("ordered", now.line.qty.to_string())
                .with("received", now.line.received.to_string())
                .on_field("qty"));
        }
        // Stock names its own field, and the form's is the shelf.
        if error.code == "stock.shelf_of_another_company" {
            return Err(error.on_field("place"));
        }
        return Err(error);
    }
    goods.announce(handle).await;
    let now = line(handle, &found.line.id).await?;
    Ok(crate::model::Received {
        order: found.order,
        line: found.line.id,
        qty: input.qty,
        place: input.place.trim().to_string(),
        lot,
        expires_on,
        value,
        received: now.line.received,
        left: now.line.left,
    })
}

/// Lines still open past the day they were expected, on an order that can
/// still be received (spec 178). Soonest first.
pub async fn late(handle: &Handle, today: &str) -> Result<Vec<LateLine>> {
    #[derive(Deserialize, SurrealValue)]
    struct Open {
        line: String,
        order: String,
        code: String,
        partner_name: String,
        product: String,
        expected_on: String,
        qty: Decimal,
    }
    #[derive(Deserialize, SurrealValue)]
    struct Arrived {
        line: String,
        qty: Decimal,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS line, record::id(purchase_order) AS order,
                    purchase_order.code AS code, purchase_order.partner.name AS partner_name,
                    product.sku AS product, expected_on, qty
             FROM purchase_order_line
             WHERE expected_on != NONE AND expected_on < $today
               AND purchase_order.state IN ['approved', 'partly_received']
               AND {ORDER_IN}
             ORDER BY expected_on, code;
             SELECT record::id(order_line) AS line, <decimal> math::sum(qty) AS qty
             FROM purchase_receipt
             WHERE order_line.expected_on != NONE AND order_line.expected_on < $today
               AND order_line.purchase_order.state IN ['approved', 'partly_received']
               AND ($xl_open = true OR record::id(order_line.purchase_order.company ?? type::record('company', 'the')) IN $xl_companies)
             GROUP BY line;"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("today", today.to_string()))
        .await
        .map_err(AppError::from)?;
    let open: Vec<Open> = response.take(0).map_err(AppError::from)?;
    let arrived: Vec<Arrived> = response.take(1).map_err(AppError::from)?;
    let arrived: BTreeMap<String, Decimal> =
        arrived.into_iter().map(|row| (row.line, row.qty)).collect();
    Ok(open
        .into_iter()
        .filter_map(|row| {
            let received = arrived.get(&row.line).copied().unwrap_or_default();
            let left = row.qty - received;
            if left <= Decimal::ZERO {
                return None;
            }
            Some(LateLine {
                left,
                order: row.order,
                code: row.code,
                partner_name: row.partner_name,
                line: row.line,
                product: row.product,
                expected_on: row.expected_on,
                qty: row.qty,
            })
        })
        .collect())
}
