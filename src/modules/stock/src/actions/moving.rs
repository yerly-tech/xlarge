use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;
use xlarge_platform::{books, ids};

use crate::model::{Cost, Move, Moving, OnHand};
use crate::{SHELF_AND, WAREHOUSE_AND};

use super::lots::{lot_by_code, product_named};
use super::places::location_by_code;

// `record::id` refuses NONE outright — "Expected `record` but found `NONE`" —
// so an optional link is guarded rather than dereferenced. It only shows up
// when a value is really absent, which for a product nobody keeps in batches is
// every row.
const MOVE_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, \
                           product.sku AS sku, \
                           IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant, \
                           IF lot = NONE THEN NONE ELSE record::id(lot) END AS lot, \
                           IF lot = NONE THEN NONE ELSE lot.code END AS lot_code, \
                           location.code AS location, qty, value, reason, reference, at";
// ─────────────────────────────── moving ──────────────────────────────

/// What a caller named, as ids.
pub(crate) struct Named {
    pub(crate) product: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) lot: Option<String>,
    /// The quantity in the product's own unit, whatever it was counted in.
    pub(crate) qty: Decimal,
    /// Which unit that is, by id: checked again inside the write, because a
    /// number is only a quantity in the unit it was counted in.
    pub(crate) unit: String,
}

/// How many places a quantity converted from another unit keeps in the
/// ledger, and how it is cut: six, half to even, at the one place a
/// conversion happens (decided 2026-09-19, ADR 0020). Six places of a kilogram
/// is a milligram. Keeping every digit was refused: a formula of `1 / 3` would
/// book three litres as `0.9999…` kilograms, and the kilogram that really
/// arrived could never be issued.
pub const CONVERTED_PLACES: u32 = 6;
pub const CONVERTED_ROUNDING: xlarge_platform::money::Rounding =
    xlarge_platform::money::Rounding::HalfEven;

/// Turn what a person has in front of them into what the ledger stores.
///
/// A delivery note carries a SKU, two place names and a batch number, and every
/// one of them is a **code**. An id is a thing to look up, and the module that
/// makes a caller look one up has moved its own work onto them.
///
/// One function because both doors — moving stock and asking to adjust it —
/// have to read the same words the same way. They did not: `move_stock` took
/// `lot` as an **id** and `ask_to_adjust` took it as a code, so a delivery note
/// entered through the ordinary door produced `stock.lot_of_another_product`,
/// because a record id that does not exist has no product and NONE is not the
/// product asked for. Nothing caught it: every test that moved a lot wrote to
/// the ledger directly with an id in hand, and the one rehearsal that entered a
/// batch number the way a warehouse does is what found it.
pub(super) async fn named(handle: &Handle, input: &Moving) -> Result<Named> {
    let named_product = product_named(handle, &input.sku).await?;
    let product = named_product.id;
    let from = location_by_code(handle, &input.from, "from").await?;
    let to = location_by_code(handle, &input.to, "to").await?;
    if from == to {
        return Err(AppError::new("stock.same_place").on_field("to"));
    }
    let lot = match input.lot.as_deref() {
        None => None,
        Some(code) => Some(
            lot_by_code(handle, &product, code)
                .await?
                // Named and not there is a different answer from not named, and
                // the refusal has to say which: the one before this said the
                // batch belonged to another product, which sent whoever read it
                // looking for a product that does not exist.
                .ok_or_else(|| AppError::not_found("stock.no_such_lot").on_field("lot"))?
                .id,
        ),
    };
    // A quantity counted in another unit is converted here, before anything
    // is written, and cut once by the named rule above — only when it really
    // was converted: naming the product's own unit is not a conversion, and
    // the same move must book the same with or without it.
    //
    // Two things can change between this reading and the write. The formula:
    // the ledger stores the converted quantity, and the unit and quantity a
    // person typed are in the audit entry's input, so a formula corrected
    // later changes no line already written. And the product's own unit, which
    // would book a number counted in kilograms as grams — so the unit it was
    // counted in travels with the quantity, and the write refuses it if the
    // product is no longer counted in it (`stock.unit_changed`).
    let (qty, unit) = match input.unit.as_deref() {
        None => (input.qty, named_product.unit),
        Some(unit) => {
            let counted =
                xlarge_module_products::published::in_own_unit(handle, &product, input.qty, unit)
                    .await?;
            let qty = if counted.converted {
                CONVERTED_ROUNDING.apply(counted.qty, CONVERTED_PLACES)
            } else {
                counted.qty
            };
            (qty, counted.unit)
        }
    };
    // Positive as typed is checked before. What this catches is a converted
    // quantity the six places cut to nothing, which is no move; a formula that
    // is not positive never gets here, because products reads it again on
    // every use and refuses it (`products.conversion_not_positive`).
    if qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    Ok(Named {
        product,
        from,
        to,
        lot,
        qty,
        unit,
    })
}

/// Move stock from one place to another.
///
/// **Two lines in one transaction**, and that is the design rather than a
/// detail: a receipt is a move out of `supplier` and into the warehouse, an
/// issue is a move out of the warehouse and into the line, and a transfer is
/// two internal places. One shape, so there is one place for the guard to run
/// and one place to get it wrong.
///
/// A refusal on the second line takes the first with it. The previous system
/// wrote one row per move and left the other side implicit, so a half-written
/// transfer was a real state it could reach.
/// `on_day` is the business day of the move in the workspace, and
/// the day the expiry rule judges the lot against.
pub async fn move_stock(
    handle: &Handle,
    by: &str,
    reason: &str,
    input: Moving,
    on_day: &str,
) -> Result<Vec<Move>> {
    move_stock_rated(handle, by, reason, input, on_day, None).await
}

/// The same, with the rate a value in another currency was turned into the
/// workspace's at, written on both lines (spec 019): a receipt in dollars is
/// costed at its own day's rate, and the move says which.
pub async fn move_stock_rated(
    handle: &Handle,
    by: &str,
    reason: &str,
    input: Moving,
    on_day: &str,
    rate: Option<crate::model::RateUsed>,
) -> Result<Vec<Move>> {
    move_stock_booked(
        handle,
        by,
        reason,
        input,
        on_day,
        rate,
        (books::kind::DELIVERY_COST, books::kind::RETURN_COST),
        None,
    )
    .await
}

/// The same, telling the books goods out to a customer and back from one by
/// the kinds named (spec 090): a service job's parts are its cost, 621 or
/// 770, rather than a delivery's.
///
/// A receipt names a variant. Issue and transfer do not, and `Moving` is
/// shared, so the variant stays an argument of its own.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn move_stock_booked(
    handle: &Handle,
    by: &str,
    reason: &str,
    input: Moving,
    on_day: &str,
    rate: Option<crate::model::RateUsed>,
    kinds: (&'static str, &'static str),
    variant: Option<String>,
) -> Result<Vec<Move>> {
    checked_move(
        handle, by, reason, input, on_day, rate, kinds, variant, None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn checked_move(
    handle: &Handle,
    by: &str,
    reason: &str,
    input: Moving,
    on_day: &str,
    rate: Option<crate::model::RateUsed>,
    kinds: (&'static str, &'static str),
    variant: Option<String>,
    check_count: Option<bool>,
) -> Result<Vec<Move>> {
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let Named {
        product,
        from,
        to,
        lot,
        qty,
        unit,
    } = named(handle, &input).await?;
    let writer = company::write_company(handle, None)?;
    let restricted = handle.company_scope().restricted;
    let (out_id, in_id) = (ids::new_id(), ids::new_id());
    // One move's statements, the same text `moves_statement` runs per row.
    let body = move_body(books::statement());
    let books_reference = input
        .reference
        .as_deref()
        .map(str::trim)
        .filter(|reference| !reference.is_empty())
        .unwrap_or(&input.sku)
        .to_string();

    let (open, companies) = company::bound(handle);
    let loads = shelf_loads();
    let write = || {
        handle
            .guarded(format!(
                "LET $going = [type::record('stock_location', $to_id)];
             {loads}
             LET $to = $going[0];
             LET $incoming = [type::record('product', $product_id)];
             {SHELF_RULE}
             {body}
             RETURN SELECT {MOVE_FIELDS} FROM type::record('stock_move', $out_id), type::record('stock_move', $in_id)
                    WHERE product = $product {READ_AND} ORDER BY at DESC;"
            ))
            .bind("product_id", &product)
            .bind("variant_id", &variant)
            .bind("lot_id", &lot)
            .bind("from_id", &from)
            .bind("to_id", &to)
            .bind("qty", qty.to_string())
            .bind("unit_id", &unit)
            .bind("paid_value", input.value.map(|v| v.to_string()))
            .bind("reason", reason)
            .bind("reference", tidy(input.reference.clone()))
            .bind("by", by)
            .bind("on_day", on_day)
            .bind("check_count", check_count)
            .bind(
                "rate_currency",
                rate.as_ref().map(|rate| rate.currency.clone()),
            )
            .bind("rate", rate.as_ref().map(|rate| rate.rate.to_string()))
            .bind("rate_day", rate.as_ref().map(|rate| rate.day.clone()))
            .bind("out_id", &out_id)
            .bind("in_id", &in_id)
            .bind("delivery_cost", kinds.0)
            .bind("return_cost", kinds.1)
            .bind("books_day", on_day)
            .bind("books_reference", &books_reference)
            .bind("books_partner", Option::<String>::None)
            .bind("xl_open", open)
            .bind("xl_companies", &companies)
            .bind("writer", &writer)
            .bind("restricted", restricted)
            .run()
    };
    let lost = match write().await {
        Ok(mut committed) => return committed.answer(),
        Err(err) if err.outcome_is_unknown() => err,
        Err(err) => return Err(err),
    };
    // The reply was lost. Whoever moves several goods and takes them back when
    // one is refused would leave this one moved, and move it again. Its two
    // lines have the ids picked above, so it is looked for by them, and written
    // once more under them where it is not there: a row is made once.
    match lines_of(handle, &out_id, &in_id).await {
        Err(_) => return Err(lost),
        Ok(lines) if !lines.is_empty() => return Ok(lines),
        Ok(_) => {}
    }
    match write().await {
        Ok(mut committed) => committed.answer(),
        Err(err) => match lines_of(handle, &out_id, &in_id).await {
            Ok(lines) if !lines.is_empty() => Ok(lines),
            Ok(_) => Err(err),
            Err(_) => Err(lost),
        },
    }
}

/// The two lines of one move, or none when it was not written.
async fn lines_of(handle: &Handle, out_id: &str, in_id: &str) -> Result<Vec<Move>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {MOVE_FIELDS} FROM type::record('stock_move', $out_id) WHERE {READ_IN};
             SELECT {MOVE_FIELDS} FROM type::record('stock_move', $in_id) WHERE {READ_IN};"
        ))
        .bind(("out_id", out_id.to_string()))
        .bind(("in_id", in_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut lines: Vec<Move> = found.take(0).map_err(AppError::from)?;
    let coming: Vec<Move> = found.take(1).map_err(AppError::from)?;
    lines.extend(coming);
    Ok(lines)
}

/// Read each kind of stock once for all destinations. Only the lines of
/// visible sent transfers may contribute to the expected products.
pub(crate) fn shelf_loads() -> String {
    format!(
        "LET $strict = (SELECT id, storage_category.allow_new AS rule FROM stock_location
             WHERE id IN $going AND kind = 'internal'
             AND storage_category.allow_new IN ['empty', 'same'] {WAREHOUSE_AND});
         LET $loads = IF array::len($strict) = 0 {{ [] }} ELSE {{
             (SELECT id, to_location FROM stock_transfer
              WHERE to_location IN $strict.id AND state = 'sent' {READ_AND})
         }};
         LET $awaited = IF array::len($loads) = 0 {{ [] }} ELSE {{
             (SELECT transfer, product FROM stock_transfer_line WHERE transfer IN $loads.id)
         }};
         LET $stocked = IF array::len($strict) = 0 {{ [] }} ELSE {{
             (SELECT location, product FROM stock_on_hand
              WHERE location IN $strict.id AND qty > 0dec {SHELF_AND})
         }};"
    )
}

/// A sent load can always finish its journey. Distinguish a conflict with
/// that load from one with the goods already here or arriving together.
pub(crate) const SHELF_RULE: &str = r#"LET $sent = $loads.filter(|$load| $load.to_location = $to).map(|$load| $load.id);
         LET $held = $stocked.filter(|$row| $row.location = $to).map(|$row| $row.product);
         LET $rule = $strict.filter(|$s| $s.id = $to)[0].rule;
         LET $refusal = IF $rule = 'empty' {
             IF array::len($sent) > 0 {
                 IF $order_shelf = true THEN 'stock.incoming_needs_empty' ELSE 'stock.shelf_in_transit' END
             } ELSE IF array::len($held) > 0 { 'stock.shelf_not_empty' }
         } ELSE IF $rule = 'same' {
             LET $expected = $awaited.filter(|$row| $row.transfer IN $sent).map(|$row| $row.product);
             IF array::len($expected) > 0 AND array::len(array::distinct(array::concat($expected, $incoming))) > 1 {
                 IF $order_shelf = true THEN 'stock.incoming_needs_same' ELSE 'stock.shelf_in_transit' END
             } ELSE IF array::len(array::distinct(array::concat($held, $incoming))) > 1 { 'stock.shelf_same_product' }
         };
         IF $refusal != NONE {
             LET $goods = array::join(array::distinct($incoming).map(|$item| $item.sku), ', ');
             LET $next = IF $order_shelf = true THEN 'stock.shelf_fixed' ELSE 'stock.shelf_choose' END;
             THROW '{"code":"' + $refusal + '","field":"to","params":{"place":"'
                 + fn::json_text($to.code) + '","sku":"' + fn::json_text($goods)
                 + '","next":"' + $next + '"}}'
         };"#;

/// The statements that write one move: its two lines, the guard's checks about
/// the pair, and what the books are owed. Every per-move value is a parameter
/// (`$product_id`, `$qty`, ...), so `move_stock` binds them and
/// `moves_statement` sets them from each of its `$moves` in turn: one text for
/// both, and one place for the guard to run.
fn move_body(books: &str) -> String {
    format!(
        "LET $product = type::record('product', $product_id);
             -- None is the product's own shelf. A size is that variant (spec 187).
             LET $variant = IF ($variant_id ?? '') = '' THEN NONE
                            ELSE type::record('product_variant', $variant_id) END;
             LET $lot = IF ($lot_id ?? NONE) = NONE THEN NONE
                        ELSE type::record('stock_lot', $lot_id) END;
             LET $from = type::record('stock_location', $from_id);
             LET $to = type::record('stock_location', $to_id);
             LET $paid = IF ($paid_value ?? NONE) = NONE THEN NONE
                         ELSE type::decimal($paid_value) END;
             -- Which end of this move is a shelf. What was paid is what
             -- crossed the workspace's edge, so the value rides the line at
             -- the internal end — where the quantity carries the same sign as
             -- the money, so that a reversing move undoes a receipt in the
             -- average exactly as it undoes it on the shelf (ADR 0019 §1).
             -- It rode the destination line whatever the destination was, and
             -- a return to the supplier therefore counted the goods sent back
             -- as a third receipt.
             LET $from_is_a_shelf = (SELECT VALUE kind FROM $from)[0] = 'internal';
             LET $to_is_a_shelf = (SELECT VALUE kind FROM $to)[0] = 'internal';
             -- Two internal shelves of two companies do not move goods
             -- between them (spec 189). An intercompany sale is the way.
             -- A customer or supplier place can sit on Ana depo and still
             -- not be that company's shelf: the company follows the shelf.
             -- A shelf with no warehouse is the first company's, here as at
             -- every other read of it.
             LET $from_company = (SELECT VALUE warehouse.company FROM $from)[0];
             LET $to_company = (SELECT VALUE warehouse.company FROM $to)[0];
             IF $from_is_a_shelf = true AND $to_is_a_shelf = true
                AND ($from_company ?? type::record('company', 'the'))
                    != ($to_company ?? type::record('company', 'the')) {{
                 THROW '{{\"code\":\"stock.other_company\",\"field\":\"to\"}}'
             }};
             LET $move_company = IF $to_is_a_shelf = true AND $from_is_a_shelf = true THEN
                     $to_company ?? $from_company ?? type::record('company', 'the')
                 ELSE IF $to_is_a_shelf = true THEN
                     $to_company ?? type::record('company', 'the')
                 ELSE IF $from_is_a_shelf = true THEN
                     $from_company ?? type::record('company', 'the')
                 -- Between two places outside no shelf says whose it is: what
                 -- the supplier ships to the customer is the sale's company's,
                 -- and that is the one worked in.
                 ELSE type::record('company', $writer) END;
             -- A caller whose document has a company of its own names it: its
             -- goods do not reach another company's shelf.
             IF ($only_company ?? NONE) != NONE
                AND record::id($move_company) != $only_company {{
                 THROW '{{\"code\":\"stock.shelf_of_another_company\",\"field\":\"to\"}}'
             }};
             IF $restricted = true AND record::id($move_company) != $writer {{
                 THROW '{{\"code\":\"identity.not_in_company\",\"field\":\"company\"}}'
             }};
             -- Exactly one end, or nobody was paid and nobody received: a
             -- transfer between two of our own places is money nobody paid,
             -- and a move between two places outside reaches no shelf to
             -- carry it. The line's own rule is in the guard; this is the one
             -- about the pair, which one line cannot see.
             IF $paid != NONE AND $from_is_a_shelf = $to_is_a_shelf {{
                 THROW '{{\"code\":\"stock.value_needs_an_outside\",\"field\":\"value\"}}'
             }};
             -- The arriving line first: a move between two of our own
             -- shelves of all there is of a product would otherwise pass
             -- through nothing on hand, and the arriving line would find no
             -- average to be costed at (spec 117). Only internal lines are
             -- costed, so for any other move the order changes nothing.
             CREATE type::record('stock_move', $in_id) SET
                 product = $product, variant = $variant, lot = $lot,
                 location = $to, company = $move_company, guard_slot = $stock_slot,
                 count_checked = $check_count ?? NONE,
                 qty = type::decimal($qty), reason = $reason,
                 value = IF $to_is_a_shelf THEN $paid ELSE NONE END,
                 carried = $carried ?? NONE, undone = $undone ?? NONE,
                 reference = $reference ?? NONE,
                 by = type::record('app_user', $by), moved_on = $on_day,
                 unit = type::record('uom', $unit_id),
                 value_currency = $rate_currency ?? NONE,
                 value_rate = IF ($rate ?? NONE) = NONE THEN NONE ELSE type::decimal($rate) END,
                 value_rate_day = $rate_day ?? NONE;
             CREATE type::record('stock_move', $out_id) SET
                 product = $product, variant = $variant, lot = $lot,
                 location = $from, company = $move_company,
                 counter_sale = $counter_id ?? NONE,
                 qty = -type::decimal($qty), reason = $reason,
                 value = IF $from_is_a_shelf THEN $paid ELSE NONE END,
                 arrived = IF $from_is_a_shelf AND $to_is_a_shelf THEN $in_id ELSE NONE END,
                 reference = $reference ?? NONE,
                 by = type::record('app_user', $by), moved_on = $on_day,
                 unit = type::record('uom', $unit_id),
                 value_currency = $rate_currency ?? NONE,
                 value_rate = IF ($rate ?? NONE) = NONE THEN NONE ELSE type::decimal($rate) END,
                 value_rate_day = $rate_day ?? NONE;
             -- What goods with a price settled of the sales before them.
             IF $to_is_a_shelf AND $paid != NONE {{ {settle} }};
             -- `$paid` is what the supplier's return invoice takes off 153.
             -- Where the shelf gave up another amount, the last of it or less
             -- than that being there, the rest goes between 153 and 621, as a
             -- supplier bill's does.
             IF $reason = 'return' AND $from_is_a_shelf AND $paid != NONE
                 AND (SELECT VALUE kind FROM $to)[0] = 'supplier' {{
                 LET $written = (SELECT VALUE value FROM stock_move_cost
                     WHERE company = $move_company AND move = type::record('stock_move', $out_id))[0];
                 LET $difference = $paid - $written;
                 IF $difference != 0dec {{
                     LET $books_kind = IF $difference > 0dec THEN $delivery_cost ELSE $return_cost END;
                     LET $books_amount = math::abs($difference);
                     LET $books_document = 'stock_move:' + $out_id + ':left';
                     LET $books_company = record::id($move_company);
                     LET $books_partner = NONE;
                     LET $books_lines = SELECT record::id(product) AS product,
                             product.sku AS sku, product.name AS name,
                             '0' AS qty, <string>$books_amount AS cost
                         FROM stock_move_cost WHERE company = $move_company
                             AND move = type::record('stock_move', $out_id);
                     {books};
                 }};
             }};
             -- Goods that went out to a customer, or came back from one, take
             -- their cost out of the books or put it back (spec 079): the
             -- shelf line's cost, as its move just wrote it. A delivery note
             -- says its own (delivery.rs); this is a move made by hand.
             -- Scrap from a shelf into a scrap place is owed to the books at
             -- the shelf line's cost (spec 143). A transfer between shelves,
             -- and a line that cost nothing, post nothing: 153 did not move.
             -- The cost keeps its sign. What empties a shelf that carries less
             -- than nothing costs less than nothing, and the same kind posts
             -- it the other way round.
             LET $books_kind =
                 IF $from_is_a_shelf AND (SELECT VALUE kind FROM $to)[0] = 'customer'
                     THEN $delivery_cost
                 ELSE IF $to_is_a_shelf AND (SELECT VALUE kind FROM $from)[0] = 'customer'
                     THEN $return_cost
                 ELSE IF $reason = 'scrap' AND $from_is_a_shelf
                     AND (SELECT VALUE kind FROM $to)[0] = 'scrap'
                     THEN 'stock.scrap'
                 ELSE NONE END;
             IF $books_kind != NONE {{
                 LET $books_line = IF $from_is_a_shelf THEN $out_id ELSE $in_id END;
                 LET $books_document = 'stock_move:' + $books_line;
                 -- The books of the company whose shelf it is.
                 LET $books_company = record::id($move_company);
                 LET $books_lines = SELECT record::id(product) AS product,
                         product.sku AS sku, product.name AS name,
                         <string> math::abs(qty) AS qty,
                         <string> (IF $from_is_a_shelf THEN 0dec - value ELSE value END) AS cost
                     FROM stock_move_cost WHERE move = type::record('stock_move', $books_line);
                 LET $books_value = (SELECT VALUE value FROM stock_move_cost
                     WHERE move = type::record('stock_move', $books_line))[0] ?? 0dec;
                 LET $books_amount = IF $from_is_a_shelf THEN 0dec - $books_value
                                     ELSE $books_value END;
                 IF $books_kind != 'stock.scrap' OR $books_amount != 0dec {{
                     {books};
                 }};
             }};",
        settle = tell_what_was_settled("$in_id"),
    )
}

/// Goods with a price of their own that come onto a product below zero settle
/// what was sold before they came (`stock_move_cost.settled`, written by the
/// cost rule in the schema). The books are told here, in the transaction and
/// on the day of the goods and never on the sale's own document: as cost of
/// sales, with its sign. `line` is the id of the line that came. Every door
/// such goods come by runs this once: [`move_body`] and a transfer's arrival.
pub(crate) fn tell_what_was_settled(line: &str) -> String {
    format!(
        "LET $settled_line = {line};
         LET $settled = (SELECT VALUE settled FROM stock_move_cost
             WHERE move = type::record('stock_move', $settled_line){READ_AND})[0] ?? 0dec;
         -- The remainder of a division is no money.
         IF math::abs($settled) > 0.000001dec {{
             LET $books_kind = '{kind}';
             LET $books_amount = $settled;
             LET $books_document = 'stock_move:' + $settled_line + ':settled';
             LET $books_day = $on_day;
             LET $books_company = record::id($move_company);
             -- No customer's: which of them took the goods is not known.
             LET $books_partner = NONE;
             LET $books_lines = SELECT record::id(product) AS product,
                     product.sku AS sku, product.name AS name,
                     '0' AS qty, <string> settled AS cost
                 FROM stock_move_cost
                 WHERE move = type::record('stock_move', $settled_line){READ_AND};
             {books};
         }};",
        kind = books::kind::DELIVERY_COST,
        books = books::statement(),
    )
}

/// One move checked and named as `move_stock` checks it, not yet written: a
/// row for `moves_statement`, so that several moves and the document that
/// makes them are one transaction (a picking's lines, spec 181).
pub(crate) async fn prepared(
    handle: &Handle,
    reason: &str,
    input: Moving,
) -> Result<serde_json::Value> {
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let named = named(handle, &input).await?;
    let books_reference = input
        .reference
        .as_deref()
        .map(str::trim)
        .filter(|reference| !reference.is_empty())
        .unwrap_or(&input.sku)
        .to_string();
    Ok(prepared_named(
        named,
        reason,
        tidy(input.reference),
        books_reference,
        input.value,
    ))
}

/// A picking already has the product, unit and location ids for every line.
pub(crate) fn prepared_named(
    named: Named,
    reason: &str,
    reference: Option<String>,
    books_reference: String,
    value: Option<Decimal>,
) -> serde_json::Value {
    let Named {
        product,
        from,
        to,
        lot,
        qty,
        unit,
    } = named;
    serde_json::json!({
        "product_id": product, "variant_id": null, "lot_id": lot,
        "from_id": from, "to_id": to, "qty": qty.to_string(), "unit_id": unit,
        "paid_value": value.map(|v| v.to_string()), "reason": reason,
        "reference": reference,
        "rate_currency": null, "rate": null, "rate_day": null,
        "out_id": ids::new_id(), "in_id": ids::new_id(),
        "books_reference": books_reference,
    })
}

/// Prepare an output without creating its batch until the receipt or order commits.
/// Returned components already name their original batches in the move.
pub(crate) async fn batch_output(
    handle: &Handle,
    reason: &str,
    moving: Moving,
    batch: Option<(String, Option<String>)>,
    day: &str,
) -> Result<serde_json::Value> {
    let mut row = prepared(handle, reason, moving).await?;
    if let Some((code, expires)) = batch {
        let product = row["product_id"]
            .as_str()
            .ok_or_else(|| AppError::internal("stock.no_such_product"))?;
        let expiry = super::lots::expiry_on(handle, product, expires, Some(day)).await?;
        row["batch_code"] = code.trim().into();
        row["expires_on"] = expiry.into();
    }
    Ok(row)
}

/// Check what remains after all issues and before the first output.
pub(crate) fn production_shelves() -> String {
    format!("LET $order_shelf = true; {}", check_shelves("$outputs"))
}

pub(crate) fn batch_outputs_statement() -> String {
    // Resolve the unique product/code pair on every transaction attempt.
    // This also finds a batch made by an earlier output of this order.
    format!(
        "FOR $m IN $outputs {{
            LET $batch = IF $m.batch_code != NONE {{
                LET $item = type::record('product', $m.product_id);
                LET $found = (SELECT VALUE record::id(id) FROM stock_lot
                    WHERE product = $item AND code_key = fn::fold_key($m.batch_code) LIMIT 1)[0];
                IF $found != NONE {{ $found }} ELSE {{
                    (CREATE stock_lot SET product = $item, code = $m.batch_code,
                        produced_on = IF $order_shelf = true THEN $on_day ELSE NONE END,
                        expires_on = $m.expires_on ?? NONE
                        RETURN VALUE record::id(id))[0]
                }}
            }} ELSE {{ $m.lot_id }};
            {write}
            IF $order_shelf = true AND $m.reason = 'receipt' AND ($batch ?? NONE) != NONE {{
                CREATE stock_lot_event SET lot = type::record('stock_lot', $batch),
                    what = 'produced', note = $m.reference, by = type::record('app_user', $by);
            }};
        }};",
        write = write_move("$m.reference", "$m.books_reference", "$batch")
    )
}

/// Keep the per-serial ledger lines, their batches and the shelf check in
/// one transaction. The last unit carries any decimal division remainder.
pub(super) async fn serial_receipt(
    handle: &Handle,
    by: &str,
    mut input: Moving,
    serials: Vec<String>,
    day: &str,
    variant: Option<String>,
    check_count: Option<bool>,
) -> Result<Vec<Move>> {
    let mut remaining = input.value;
    let each = input.value.map(|total| total / input.qty);
    input.qty = Decimal::ONE;
    input.lot = None;
    let mut rows = Vec::with_capacity(serials.len());
    let count = serials.len();
    for serial in serials {
        input.value = if rows.len() + 1 == count {
            remaining
        } else {
            each
        };
        remaining = remaining.zip(input.value).map(|(left, paid)| left - paid);
        let mut row =
            batch_output(handle, "receipt", input.clone(), Some((serial, None)), day).await?;
        row["variant_id"] = variant.clone().into();
        rows.push(row);
    }
    let mut write = handle
        .guarded("LET $stock_slot = rand::int(0, 127)")
        .and(check_shelves("$outputs"))
        .and(batch_outputs_statement())
        .and(format!(
            "RETURN array::concat($outputs.in_id, $outputs.out_id)
             .map(|$key| (SELECT {MOVE_FIELDS} FROM type::record('stock_move', $key)
                 WHERE {READ_IN})[0])
             .filter(|$line| $line != NONE);"
        ))
        .bind("outputs", &rows)
        .bind("check_count", check_count);
    for (key, value) in move_binds(handle, by, day)? {
        write = write.bind(key, value);
    }
    match write.run().await {
        Ok(mut committed) => committed.answer(),
        Err(err) if err.outcome_is_unknown() => {
            // The ids belong to this attempt alone. All pairs committed or none did.
            let mut lines = Vec::with_capacity(2 * count);
            for row in rows {
                let pair = lines_of(
                    handle,
                    row["out_id"].as_str().unwrap_or_default(),
                    row["in_id"].as_str().unwrap_or_default(),
                )
                .await?;
                if pair.len() != 2 {
                    return Err(err);
                }
                lines.extend(pair);
            }
            Ok(lines)
        }
        Err(err) => Err(err),
    }
}

/// Every row of `$moves` written as `move_stock` writes one, for a caller's
/// own transaction. The caller binds `$moves` and what `move_binds` gives.
pub(crate) fn moves_statement() -> String {
    each_move("$m.reference", "$m.books_reference")
}

/// Claim the company's sale key in the transaction that writes its movements.
pub(crate) fn counter_statement(moves: &str) -> String {
    format!(
        "LET $counter_id = type::record('stock_counter_sale', [$writer, $counter_key]);
         IF !record::exists($counter_id) {{
             LET $only_company = $writer;
             LET $on_day = IF fn::books_closed_between($on_day, $counter_today)
                 THEN $counter_today ELSE $on_day END;
             LET $books_day = $on_day;
             CREATE type::record('stock_counter_sale', [$writer, $counter_key])
                 SET company = type::record('company', $writer), pending = true,
                     sold_at = type::datetime($counter_sold_at);
             {moves}
             LET $left_at = type::datetime($counter_sold_at);
             LET $recount_lines = $moves.filter(|$m| {{
                 LET $product = type::record('product', $m.product_id);
                 LET $place = type::record('stock_location', $m.from_id);
                 LET $size = IF ($m.variant_id ?? '') = '' THEN NONE
                             ELSE type::record('product_variant', $m.variant_id) END;
                 LET $batch = IF ($m.lot_id ?? NONE) = NONE THEN NONE
                              ELSE type::record('stock_lot', $m.lot_id) END;
                 array::len((SELECT VALUE id FROM stock_count_line
                     WHERE product = $product AND location = $place
                       AND variant = $size AND lot = $batch
                       AND counted != NONE AND counted_at > $left_at
                       AND record::id(count.company) = $writer
                       AND count.state != 'cancelled' LIMIT 1)) > 0
             }}).map(|$m| type::record('stock_move', $m.out_id));
             UPDATE type::record('stock_counter_sale', [$writer, $counter_key]) SET
                 pending = false,
                 recount = IF array::len($recount_lines) > 0 THEN true ELSE NONE END,
                 recount_lines = IF array::len($recount_lines) > 0 THEN $recount_lines ELSE NONE END;
         }};"
    )
}

/// The same, every move named by `$return_code`: a document whose number is
/// taken in the caller's transaction, above these statements, and is not known
/// when the rows are made.
pub(crate) fn return_moves_statement() -> String {
    each_move("$return_code", "$return_code")
}

fn each_move(reference: &'static str, books_reference: &'static str) -> String {
    each_move_after("", reference, books_reference)
}

/// `before` runs ahead of each row's write, and may put another row in `$m`.
fn each_move_after(before: &str, reference: &'static str, books_reference: &'static str) -> String {
    format!(
        "LET $stock_slot = $stock_slot ?? rand::int(0, 127);
         {checks}
         FOR $m IN $moves {{ {before} {write} }};",
        checks = check_shelves("$moves"),
        write = write_move(reference, books_reference, "$m.lot_id")
    )
}

/// The goods of a late sale undone. A row that names the line its goods left by
/// (`undoes`) takes its cost here, in the transaction that writes it, so goods
/// entered at the same moment are counted or come after it.
pub(crate) fn undone_moves_statement() -> String {
    each_move_after(
        &format!("LET $m = {};", what_comes_back()),
        "$m.reference",
        "$m.books_reference",
    )
}

/// What a late sale's goods come back at. As many of them as were covered since
/// return at the price of the goods that covered them, the rest at what the sale
/// took.
///
/// A sale's goods are covered from its own line on, until nothing of the product
/// is missing. Several sales can wait for the same goods. What one of them took
/// back is off what is left for the next, which then counts from the earliest of
/// them, so together they bring back what the goods cost and no more.
fn what_comes_back() -> String {
    format!(
        "IF ($m.undoes ?? NONE) = NONE {{ $m }} ELSE {{
            LET $line = type::record('stock_move', $m.undoes);
            LET $sold = (SELECT at, qty, value, on_hand_qty, product, variant,
                    company ?? type::record('company', 'the') AS company
                FROM stock_move_cost WHERE move = $line{READ_AND})[0];
            LET $item = $sold.product;
            LET $size = $sold.variant;
            LET $of = $sold.company;
            LET $sold_at = $sold.at;
            LET $all_there = (SELECT VALUE at FROM stock_move_cost
                WHERE product = $item AND variant = $size AND at < $sold_at
                  AND (company ?? type::record('company', 'the')) = $of AND on_hand_qty >= 0dec{READ_AND}
                ORDER BY at DESC LIMIT 1)[0];
            LET $there_again = (SELECT VALUE at FROM stock_move_cost
                WHERE product = $item AND variant = $size AND at > $sold_at
                  AND (company ?? type::record('company', 'the')) = $of AND on_hand_qty >= 0dec{READ_AND}
                ORDER BY at LIMIT 1)[0];
            -- The sales that waited for the same goods and are undone already.
            LET $undone_before = (SELECT at, qty, freed, freed_value, undoes, undoes.at AS sold_at
                FROM stock_move_cost
                WHERE product = $item AND variant = $size AND undoes != NONE
                  AND (company ?? type::record('company', 'the')) = $of{READ_AND})
                .filter(|$u| ($all_there = NONE OR $u.sold_at > $all_there)
                    AND ($there_again = NONE OR $u.sold_at <= $there_again));
            LET $from = array::min(array::concat([$sold_at],
                $undone_before.filter(|$u| $u.at > $sold_at).map(|$u| $u.sold_at)));
            LET $taken = $undone_before.filter(|$u| $u.at > $from);
            LET $came = (SELECT covered, IF there > 0dec THEN there_value * covered / there
                             ELSE value * covered / qty END AS cost
                FROM stock_move_cost
                WHERE product = $item AND variant = $size AND covered > 0dec AND at > $from
                  AND ($there_again = NONE OR at <= $there_again)
                  AND (company ?? type::record('company', 'the')) = $of{READ_AND});
            LET $left = <decimal>math::sum($came.covered) - <decimal>math::sum($taken.freed);
            LET $left_value = <decimal>math::sum($came.cost) - <decimal>math::sum($taken.freed_value);
            LET $qty = type::decimal($m.qty);
            -- What the sale took from goods that were there was never missing. Of a sale
            -- that comes back in parts it is the last to come.
            LET $back = <decimal>math::sum((SELECT VALUE qty FROM stock_move_cost
                WHERE product = $item AND undoes = $line{READ_AND}));
            LET $missed = array::min([0dec - $sold.qty, array::max([0dec - $sold.on_hand_qty, 0dec])]);
            LET $waited = array::min([$qty, array::max([$missed - $back, 0dec])]);
            LET $freed = array::min([$waited, array::max([$left, 0dec])]);
            LET $freed_value = IF $freed = 0dec THEN 0dec
                               ELSE IF $freed = $left THEN $left_value
                               ELSE $left_value * $freed / $left END;
            LET $stood = $qty - $waited;
            LET $rest = $qty - $freed;
            LET $rest_value = IF $rest = -$sold.qty THEN 0dec - $sold.value
                              ELSE $rest * $sold.value / $sold.qty END;
            object::extend($m, {{
                paid_value: <string>($freed_value + $rest_value), carried: true,
                undone: {{
                    line: $m.undoes, freed: $freed, freed_value: $freed_value,
                    there: $freed + $stood,
                    there_value: $freed_value + (IF $stood = $rest THEN $rest_value
                                                 ELSE $rest_value * $stood / $rest END)
                }}
            }})
        }}"
    )
}

fn check_shelves(rows: &str) -> String {
    let loads = shelf_loads();
    format!(
        "LET $going = {rows}.map(|$m| type::record('stock_location', $m.to_id));
         {loads}
         FOR $shelf IN $strict {{
             LET $to = $shelf.id;
             LET $incoming = {rows}.filter(|$m| $m.to_id = record::id($to))
                                   .map(|$m| type::record('product', $m.product_id));
             {SHELF_RULE}
         }};"
    )
}

fn write_move(reference: &str, books_reference: &str, lot: &str) -> String {
    format!(
        "LET $product_id = $m.product_id;
             LET $variant_id = $m.variant_id;
             LET $lot_id = {lot};
             LET $from_id = $m.from_id;
             LET $to_id = $m.to_id;
             LET $qty = $m.qty;
             LET $unit_id = $m.unit_id;
             LET $paid_value = $m.paid_value;
             LET $carried = $m.carried ?? NONE;
             LET $undone = $m.undone ?? NONE;
             LET $reason = $m.reason;
             LET $reference = {reference};
             LET $rate_currency = $m.rate_currency;
             LET $rate = $m.rate;
             LET $rate_day = $m.rate_day;
             LET $out_id = $m.out_id;
             LET $in_id = $m.in_id;
             LET $books_reference = {books_reference};
             {body}",
        body = move_body(books::statement())
    )
}

/// What `moves_statement` reads besides `$moves`: who moves, on which day,
/// and the company they may write in.
pub(crate) fn move_binds(
    handle: &Handle,
    by: &str,
    on_day: &str,
) -> Result<Vec<(&'static str, serde_json::Value)>> {
    let writer = company::write_company(handle, None)?;
    let restricted = handle.company_scope().restricted;
    let mut binds = vec![
        ("by", by.into()),
        ("on_day", on_day.into()),
        ("delivery_cost", books::kind::DELIVERY_COST.into()),
        ("return_cost", books::kind::RETURN_COST.into()),
        ("books_day", on_day.into()),
        ("books_partner", serde_json::Value::Null),
        ("writer", serde_json::json!(writer)),
        ("restricted", restricted.into()),
    ];
    company::extend_binds(handle, &mut binds);
    Ok(binds)
}

pub async fn moves(handle: &Handle, page: Page) -> Result<Listing<Move>> {
    let mut binds = Vec::new();
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_move",
            fields: MOVE_FIELDS,
            order_by: "at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter: &[READ_IN],
        },
        &page,
        binds,
        |row: &Move| Cursor::at(row.at.to_rfc3339(), row.id.clone()),
    )
    .await
}

const ON_HAND_FIELDS: &str = "key, record::id(product) AS product, product.sku AS sku, \
                              IF lot = NONE THEN NONE ELSE record::id(lot) END AS lot, \
                              IF lot = NONE THEN NONE ELSE lot.code END AS lot_code, \
                              IF lot = NONE THEN NONE ELSE lot.expires_on END AS expires_on, \
                              location.code AS location, \
                              array::join(array::filter([location.parent.parent.parent.code, \
                                  location.parent.parent.code, location.parent.code, \
                                  location.code], |$v| $v != NONE), ' / ') AS place, qty";

/// What is where, counted from the ledger, a page at a time — and only one
/// product's, when a SKU is given.
///
/// It read the whole table and sorted it by SKU, so a warehouse with ten
/// thousand lines in forty places answered all of them to anybody who asked
/// what was on one shelf. It pages by `key` now: the row's product, lot and
/// place, which cannot repeat and never changes, so a line whose quantity moves
/// while somebody is reading page three stays where it was.
pub async fn on_hand(handle: &Handle, page: Page, sku: Option<&str>) -> Result<Listing<OnHand>> {
    let mut filter = vec![
        // Only the places stock sits. A supplier's balance is the negative of
        // everything that ever came from it — a true number, and not a stock
        // level. On one list beside the warehouse's it is an invitation to add
        // them up.
        "qty != 0dec",
        "location.kind = 'internal'",
        // A shelf is its warehouse's company (spec 189). The page names
        // `$stock_open`, not `$xl_open`, so it stays on the editor: the
        // company session cannot see the other warehouse and would count
        // that shelf as the first company.
        crate::SHELF_PAGE,
    ];
    let mut binds = crate::page_company_binds(handle);
    if let Some(sku) = sku.map(str::trim).filter(|sku| !sku.is_empty()) {
        let product = product_named(handle, sku).await?.id;
        filter.push("product = type::record('product', $product)");
        binds.push(("product", serde_json::Value::String(product)));
    }
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_on_hand",
            fields: ON_HAND_FIELDS,
            order_by: "key",
            sort_key: SortKey::Key,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &OnHand| Cursor::by_id(row.key.clone()),
    )
    .await
}

/// What a product's stock has cost — two averages, each for its own question.
///
/// `average` is what was bought: the total value of everything received over
/// the total quantity received, derived at read time. A wrong price is undone
/// by a reversing move carrying a negative value, and it moves back by itself
/// (ADR 0019). `moving` is what the books use (spec 079): the moving weighted
/// average of what is on hand, kept by the database as goods move; with
/// nothing on hand, the last one the product had.
pub async fn cost(handle: &Handle, sku: &str) -> Result<Cost> {
    let product = product_named(handle, sku).await?;
    let company = handle
        .company_scope()
        .current
        .unwrap_or_else(|| "the".to_string());
    let cost_key = if company == "the" {
        product.id.clone()
    } else {
        format!("{}:{company}", product.id)
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $p = type::record('product', $product);
             -- Over the lines at a shelf, which is what an inbound move is:
             -- a value rides the internal end of its move, so its quantity has
             -- the same sign as the money and a reversal takes both back out.
             -- Without the place in the sum, a return's value landed on the
             -- supplier's line — quantity positive — and the goods sent back
             -- were divided into the money that came back with them.
             -- A move of another company is not this company's cost (spec 189).
             LET $priced = (SELECT math::sum(qty) AS q, math::sum(value) AS v
                            FROM stock_move
                            WHERE product = $p AND value != NONE
                                  AND record::id(company ?? type::record('company', 'the')) = $company
                                  AND location.kind = 'internal'{READ_AND}
                            GROUP ALL)[0];
             -- Cast, every one of them. `math::sum` over a `decimal` column
             -- stays exact — a hundred tenths come to exactly ten, measured —
             -- but the `?? 0dec` fallback over an **empty** set comes back as a
             -- plain number, and a `decimal` field will not take one.
             LET $qty = <decimal>($priced.q ?? 0dec);
             LET $value = <decimal>($priced.v ?? 0dec);
             LET $held = (SELECT * FROM stock_cost
                          WHERE id = type::record('stock_cost', $cost_key)
                            AND {READ_IN})[0];
             LET $last = (SELECT VALUE average FROM stock_move_cost
                          WHERE product = $p
                            AND record::id(company ?? type::record('company', 'the')) = $company
                            {READ_AND}
                          ORDER BY at DESC, id DESC LIMIT 1)[0];
             RETURN {{
                 product: $product,
                 -- The SKU the lookup already answered with. Read back out of
                 -- products' row, this was stock reaching into a table it does
                 -- not own for a value it had been handed a line earlier.
                 sku: $sku,
                 received_qty: $qty,
                 received_value: $value,
                 on_hand_qty: <decimal>($held.qty ?? 0dec),
                 on_hand_value: <decimal>($held.value ?? 0dec),
                 unvalued: <decimal>($held.unvalued ?? 0dec),
                 average: IF $qty = 0dec THEN NONE ELSE $value / $qty END,
                 moving: IF ($held.qty ?? 0dec) > ($held.unvalued ?? 0dec)
                            OR (($held.qty ?? 0dec) < 0dec AND $held.value < 0dec)
                         THEN $held.value / $held.qty ELSE $last END,
             }};",
        ))
        .bind(("product", product.id))
        .bind(("sku", product.sku))
        .bind(("cost_key", cost_key))
        .bind(("company", company))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Cost> = response.take(6).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("stock.cost_not_read"))
}
