//! What this module does only once somebody else has approved it.
//!
//! An **effect** is the work itself, written as SurrealQL, and it runs inside
//! the approving transaction. That is the whole point: the decision and the
//! thing decided land together or neither lands. A module that did its work
//! after the decision returned would have a window in which the request says
//! approved and nothing has happened.
//!
//! The body is handed `$input`, the JSON the asker sent, `$about`, the row the
//! request names, `$asker`, the person who asked, `$request_id`, the request's
//! own id, and `$decider`, the person who said yes — and nothing else the
//! platform happens to have in scope, because a name nobody promised is a name
//! somebody renames (contract rule 10). It never sees the asker's session,
//! because the asker is not the one acting.
//!
//! An effect names the one `subject` it may be approved under. The subject is
//! what chose the policy deciding it, so a request raised under any other
//! subject — however gentle its policy — cannot run this work.
//!
//! Every effect here must also be listed in `module.toml` under
//! `[extends] approvals`, and its `action` must be an action this build has.
//! Both are checked.

use xlarge_platform::approval::EffectDef;

pub fn definitions() -> Vec<EffectDef> {
    vec![
        EffectDef {
            action: "stock.adjust",
            subject: "stock.adjustment",
            summary: "Post the stocktake difference this request asked for",
            // Two lines in the approver's own transaction. Everything the ledger
            // refuses — a lot that belongs to another product, a place that would
            // go below zero, an expired batch going to work — refuses this too, and
            // takes the decision with it: the guard is on the table, so there is no
            // path that reaches the ledger without passing it.
            //
            // `by` is the person who asked, because they are who made the
            // adjustment; `reference` is the request, because that is where the
            // name of whoever allowed it lives. One line each, and the pair of them
            // answers both halves of "who did this".
            //
            // The quantity is a number in the unit the request was counted in, and
            // the request can wait days: a product whose unit changed meanwhile
            // would book two thousand kilograms as two thousand grams. So the unit
            // travels in the request and is written on each line, and the ledger's
            // own guard refuses a line whose unit is no longer the product's (a
            // request from before it carried one is taken as it is).
            //
            // The shelf line's cost, when it is more than nothing, is what the
            // books are owed (spec 143). A surplus came out of the counting
            // place onto the shelf; a shortage went the other way. The
            // approving transaction writes the platform's statement from
            // these binds when the kind is set and the cost is more than
            // nothing. An effect may not name the outbox itself.
            body: "
            LET $qty = type::decimal($input.qty);
            LET $lot = IF ($input.lot ?? NONE) = NONE THEN NONE
                       ELSE type::record('stock_lot', $input.lot) END;
            -- The variant the stocktake counted. A request
            -- asked before it carried one has none: the product's own default.
            LET $variant = IF ($input.variant ?? NONE) = NONE THEN NONE
                           ELSE type::record('product_variant', $input.variant) END;
            LET $unit = IF ($input.unit ?? NONE) = NONE THEN NONE
                        ELSE type::record('uom', $input.unit) END;
            LET $from_loc = type::record('stock_location', $input.from);
            LET $to_loc = type::record('stock_location', $input.to);
            LET $from_kind = (SELECT VALUE kind FROM $from_loc)[0];
            LET $to_kind = (SELECT VALUE kind FROM $to_loc)[0];
            LET $from_company = (SELECT VALUE warehouse.company FROM $from_loc)[0];
            LET $to_company = (SELECT VALUE warehouse.company FROM $to_loc)[0];
            IF $from_kind = 'internal' AND $to_kind = 'internal'
               AND $from_company != NONE AND $to_company != NONE
               AND $from_company != $to_company {
                THROW '{\"code\":\"stock.other_company\",\"field\":\"to\"}'
            };
            LET $move_company = (IF $to_kind = 'internal' THEN $to_company ELSE $from_company END)
                ?? type::record('company', 'the');
            -- Resolve the count through its actual request. A standalone
            -- adjustment cannot supply its own closing date.
            LET $closed = (SELECT VALUE count.closed_on FROM stock_count_line
                WHERE request = $request_id AND count.company = $move_company
                  AND count.state = 'closed' LIMIT 1)[0];
            LET $adjusted_on = IF $closed != NONE AND !fn::books_closed_between($closed, $today)
                THEN $closed ELSE $today END;
            LET $books_kind = IF $from_kind = 'inventory' AND $to_kind = 'internal'
                    THEN 'stocktake.surplus'
                ELSE IF $from_kind = 'internal' AND $to_kind = 'inventory'
                    THEN 'stocktake.shortage'
                ELSE NONE END;
            CREATE stock_move SET
                product = type::record('product', $input.product),
                variant = $variant, lot = $lot,
                location = $from_loc, company = $move_company,
                qty = -$qty, reason = 'adjustment', books_kind = $books_kind,
                reference = $request_id, by = $asker, moved_on = $adjusted_on,
                unit = $unit;
            CREATE stock_move SET
                product = type::record('product', $input.product),
                variant = $variant, lot = $lot,
                location = $to_loc, company = $move_company,
                qty = $qty, reason = 'adjustment', books_kind = $books_kind,
                reference = $request_id, by = $asker, moved_on = $adjusted_on,
                unit = $unit;
            LET $shelf = IF $to_kind = 'internal'
                    THEN type::record('stock_location', $input.to)
                ELSE type::record('stock_location', $input.from) END;
            LET $line = (SELECT VALUE id FROM stock_move
                WHERE company = $move_company AND reference = $request_id AND reason = 'adjustment' AND location = $shelf)[0];
            LET $books_document = IF $line = NONE THEN ''
                ELSE 'stock_move:' + record::id($line) END;
            LET $books_day = $adjusted_on;
            LET $books_reference = $input.reference ?? $input.sku ?? '';
            LET $books_partner = NONE;
            LET $books_company = record::id($move_company);
            LET $books_amount = math::abs(
                (SELECT VALUE value FROM stock_move_cost WHERE move = $line)[0] ?? 0dec);
            LET $books_lines = SELECT record::id(product) AS product,
                    product.sku AS sku, product.name AS name,
                    <string> math::abs(qty) AS qty, <string> math::abs(value) AS cost
                FROM stock_move_cost WHERE move = $line;
            LET $trigger = $line;
            -- Corrections must be literal in an approval effect.
    LET $books_corrections = SELECT move.books_kind AS kind,
        'stock_move:' + record::id(move) AS original,
        IF move.books_kind = NONE AND reason = 'issue' AND reference != NONE THEN {
            LET $delivery_code = reference;
            LET $delivery_day = moved_on;
            (SELECT VALUE 'delivery:' + record::id(id) FROM stock_delivery
             WHERE code = $delivery_code AND (sales_order.company ?? company:the) = $move_company
             AND shipped_on = $delivery_day LIMIT 1)[0];
        } ELSE NONE END AS delivery,
        'stock_revision:' + record::id(revised_by) + ':' + record::id(move) AS document,
        math::abs(value) - math::abs(previous_value) AS amount,
        moved_on AS day, reference ?? product.sku AS reference, move.books_partner AS partner,
        record::id(company) AS company,
        [{product: record::id(product), sku: product.sku, name: product.name,
          qty: '0', cost: <string>(0dec - math::abs(previous_value))},
         {product: record::id(product), sku: product.sku, name: product.name,
          qty: '0', cost: <string>math::abs(value)}] AS lines
        FROM stock_move_cost WHERE revised_by = $trigger AND company = $move_company
            AND previous_value != NONE AND previous_value != value;
    LET $covered = SELECT 'delivery.cost' AS kind,
        'stock_revision:' + record::id(revised_by) + ':cover:' + record::id(move) AS document,
        cover_change AS amount, moved_on AS day, product.sku AS reference,
        record::id(company) AS company,
        [{product: record::id(product), sku: product.sku, name: product.name,
          qty: '0', cost: <string>cover_change}] AS lines
        FROM stock_move_cost WHERE revised_by = $trigger AND company = $move_company
            AND cover_change != 0dec;
    LET $books_corrections = array::concat($books_corrections, $covered);
        ",
        },
        EffectDef {
            action: "stock.issue",
            subject: "stock.issuing",
            summary: "Give out the stock this request asked for",
            // The same two lines a stock issue writes (spec 133), arriving line
            // first, in the approver's transaction: what the ledger refuses — a
            // place that would go below zero, an expired batch going to work, a
            // unit no longer the product's — refuses the decision with it. `by`
            // is the person who asked, `reference` the request.
            body: "
            LET $qty = type::decimal($input.qty);
            LET $lot = IF ($input.lot ?? NONE) = NONE THEN NONE
                       ELSE type::record('stock_lot', $input.lot) END;
            LET $unit = IF ($input.unit ?? NONE) = NONE THEN NONE
                        ELSE type::record('uom', $input.unit) END;
            LET $from_loc = type::record('stock_location', $input.from);
            LET $to_loc = type::record('stock_location', $input.to);
            LET $from_kind = (SELECT VALUE kind FROM $from_loc)[0];
            LET $to_kind = (SELECT VALUE kind FROM $to_loc)[0];
            LET $from_company = (SELECT VALUE warehouse.company FROM $from_loc)[0];
            LET $to_company = (SELECT VALUE warehouse.company FROM $to_loc)[0];
            IF $from_kind = 'internal' AND $to_kind = 'internal'
               AND $from_company != NONE AND $to_company != NONE
               AND $from_company != $to_company {
                THROW '{\"code\":\"stock.other_company\",\"field\":\"to\"}'
            };
            LET $move_company = (IF $from_kind = 'internal' THEN $from_company ELSE $to_company END)
                ?? type::record('company', 'the');
            CREATE stock_move SET
                product = type::record('product', $input.product),
                lot = $lot,
                location = $to_loc, company = $move_company,
                qty = $qty, reason = 'issue',
                reference = $request_id, by = $asker, moved_on = $today,
                unit = $unit;
            CREATE stock_move SET
                product = type::record('product', $input.product),
                lot = $lot,
                location = $from_loc, company = $move_company,
                qty = -$qty, reason = 'issue',
                reference = $request_id, by = $asker, moved_on = $today,
                unit = $unit;
        ",
        },
    ]
}

#[cfg(test)]
#[test]
fn the_count_posts_the_same_corrections_as_a_movement() {
    let effects = definitions();
    let count = effects
        .iter()
        .find(|effect| effect.action == "stock.adjust")
        .expect("count effect");
    assert!(
        count
            .body
            .trim_end()
            .ends_with(crate::actions::changed_costs().trim_end())
    );
}
