-- stock, schema version 64: approval refusals use complete translatable codes.
-- stock, schema version 60: changing the shelf rule also claims the shelf.
-- stock, schema version 59: restricted shelves have a separate guard.
-- stock, schema version 58: arrivals on a restricted shelf share its version.
-- stock, schema version 57 (spec 189): the day a product fell low is kept for
-- each company. Optional: the one day kept before is the first company's.
--
-- stock, schema version 56 (spec 189): a minimum and maximum is one company's,
-- measured against its shelves. A rule from before is kept by each company that
-- has a warehouse, once, by `give_old_rules_a_company`. Versions 1 to 55 stay.
--
-- stock, schema version 55: a place outside the stock from before is given the
-- company that uses it, once, by `give_old_outside_places_a_company` before this
-- file is applied.
--
-- stock, schema version 54: bind the product and move before looking up ledger rows.
--
-- stock, schema version 53: remember the scale of each new landed posting.
--
-- stock, schema version 52: counting a line and closing the sheet both
-- advance the stocktake version so concurrent writes conflict (ADR 0014).
--
-- stock, schema version 51: 4.1 events cannot see transaction LET variables.
-- Each rebuild creates and deletes its own marker in the same transaction.
--
-- stock, schema version 50: reservations hold the ordered size, including
-- existing reservations with a named size on their sales order line.
--
-- stock, schema version 49: an old customer or production place is brought to
-- the expiry floor before the warehouse pass (in the recompute part, below), and a
-- place of another kind written without the flag is given false.
--
-- stock, schema version 48: an on-hand row an older build kept under an id
-- its keys do not name is folded, once, into the row they do name, at the
-- ledger's sum (the recompute section, below).
--
-- stock, schema version 47: the money on a move carries its quantity's sign.
-- Lines written before it stay as they are.
--
-- stock, schema version 46: what a supplier's bill asks beyond or below its
-- receipts is added to the stock value (`stock_value_share`, below).
--
-- stock, schema version 45 (comments only): a note names the rule it
-- keeps, not an internal review id. Versions 1 to 44 stay.
--
-- stock, schema version 10.
--
-- A ledger nobody can edit, a guard that reads other tables at write time, and
-- one row per place-and-lot that the guard keeps. The shape is measured:
-- `src/platform/tests/idiom_12_rule_reads_another_table.rs` is this module in
-- miniature, including what two writers do to each other.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE, so
-- raising schema_version in module.toml changes a database that already has the
-- old one.

-- ───────────────────────────── locations ─────────────────────────────
--
-- Where something is. The kind decides what the rules do, and that is the whole
-- point: **the exemption is a property of the place, never of the caller.** The
-- previous system let a caller ask for the availability check to be skipped,
-- which means the rule held only for callers who did not ask.
DEFINE TABLE OVERWRITE stock_location SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE code ON stock_location TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE code_key ON stock_location VALUE fn::fold_key(code);
DEFINE FIELD OVERWRITE name ON stock_location TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;

-- `internal` is stock this workspace has and is answerable for: going below
-- zero there is impossible, because the goods are on a shelf.
--
-- `supplier`, `customer`, `scrap`, `production` and `inventory` are the other
-- side of a move. Stock does not *sit* there — a receipt is a move out of
-- `supplier` and into an internal place — so a negative balance there is not a
-- shortage, it is a count of everything that has ever come from or gone to it.
--
-- `inventory` is the counting place, and it is what makes an adjustment
-- expressible at all: a stocktake that finds two drums more is a move out of
-- `inventory` and into the warehouse. Without it an adjustment upward would
-- have to come from nowhere, which is a line the ledger cannot carry — the
-- previous system had this place for the same reason and called it `SAY`.
--
-- `transit` is where a transfer's goods lie between the shelf they left and
-- the shelf they reach (spec 017): on no shelf, so free for nothing.
DEFINE FIELD OVERWRITE kind ON stock_location TYPE string
    ASSERT $value IN ['internal', 'supplier', 'customer', 'scrap', 'production',
                      'inventory', 'transit'];

-- Whether what arrives here is issued to work. An expired lot may not be, and
-- scrapping it is the one exemption — which is why this is its own flag and not
-- `kind != 'scrap'`: a workspace may have several places that issue to work and
-- several that do not.
DEFINE FIELD OVERWRITE issues_to_work ON stock_location TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE archived ON stock_location TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON stock_location TYPE datetime
    DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON stock_location TYPE int DEFAULT 1;

-- A shelf assignment writes all 128 slots for that shelf. A shared rule
-- change writes all 128 for the category, regardless of its shelf count.
-- Record ids include the table, so the two sets cannot overlap. The old
-- single key remains the meeting point for restricted arrivals and sends.
DEFINE TABLE OVERWRITE stock_shelf_guard SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE at ON stock_shelf_guard TYPE datetime;

DEFINE INDEX OVERWRITE stock_location_code ON stock_location FIELDS code_key UNIQUE;

DEFINE EVENT OVERWRITE stock_location_version_moves ON TABLE stock_location
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"stock.stale","field":"version"}' };

-- A customer's place and a production line issue to work, whoever adds them.
--
-- `issues_to_work` stays a flag — a workspace may have several internal places
-- that issue to work and several that do not, which is why it is not
-- `kind != 'scrap'` — but for these two kinds it has a floor, because the
-- expiry rule below is keyed off it. Without this, the exemption was a
-- property of a place any `stock.write` caller could create:
-- `stock.add_location` with kind `customer` and the flag left out made a
-- customer place that did not issue to work, and a batch past its day went out
-- of the door to it. Found by the audit of 2026-09-21 — the
-- decision of 2026-09-19, that an expired batch may not be sold, held only for
-- workspaces that never added a second customer.
DEFINE EVENT OVERWRITE stock_location_of_these_kinds_issues_to_work ON TABLE stock_location
    WHEN $event != "DELETE"
         AND $after.kind IN ['customer', 'production']
         AND $after.issues_to_work != true
    THEN { THROW '{"code":"stock.place_issues_to_work","field":"issuesToWork"}' };

-- ─────────────────────────────── lots ────────────────────────────────
--
-- One batch of one product, as the supplier or the production order named it.
DEFINE TABLE OVERWRITE stock_lot SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE product ON stock_lot TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON stock_lot TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;
-- Folded by the platform's own function, so a lot code typed in capitals is the
-- same lot code — in Turkish too, where lowercasing the dotted I produces a
-- letter and a combining mark that nobody typed.
DEFINE FIELD OVERWRITE code_key ON stock_lot VALUE fn::fold_key(code);

-- Calendar days, as a label prints them: 2026-01-15. A day is not an instant
-- (ADR 0007): a lot that expires on the fifteenth expires on the fifteenth
-- wherever the server is. Version 1 kept instants and compared them with the
-- server's clock, so a lot was usable in Istanbul for three hours after its
-- day had ended there. The action parses a real day and writes it zero-padded.
DEFINE FIELD OVERWRITE produced_on ON stock_lot TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_on ON stock_lot TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

DEFINE FIELD OVERWRITE created_at ON stock_lot TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON stock_lot TYPE int DEFAULT 1;

-- Unique per product, not per workspace: two suppliers may use the same batch
-- number for two different things, and refusing the second would be refusing
-- the truth.
DEFINE INDEX OVERWRITE stock_lot_code ON stock_lot FIELDS product, code_key UNIQUE;

-- A shelf life that ends before it starts is a typo, and it is the kind that
-- makes an expired lot look usable for a year.
DEFINE EVENT OVERWRITE stock_lot_expiry_follows_production ON TABLE stock_lot
    WHEN $event != "DELETE"
         AND $after.expires_on != NONE
         AND $after.produced_on != NONE
         AND $after.expires_on < $after.produced_on
    THEN { THROW '{"code":"stock.expiry_before_production","field":"expiresOn"}' };

DEFINE EVENT OVERWRITE stock_lot_version_moves ON TABLE stock_lot
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"stock.stale","field":"version"}' };

-- ────────────────────────────── the ledger ───────────────────────────
--
-- One signed line at one place. A transfer is two lines in one transaction, so
-- a refusal on the second takes the first with it.
-- stock, schema version 31 (spec 189): a warehouse belongs to one company.
-- A move, a picking and a valuation line follow that warehouse. A row
-- written before the field reads as `company:the`. A move and a valuation
-- line are append-only, so this migration does not rewrite them: the read
-- and the rule both treat a missing company as `company:the`. A warehouse
-- and a picking are filled below.
-- A till key belongs to a company. Only the transaction creating the key
-- can see it pending. Record sessions cannot create or reopen keys.
DEFINE TABLE OVERWRITE stock_counter_sale SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON stock_counter_sale TYPE record<company> READONLY;
DEFINE FIELD OVERWRITE pending ON stock_counter_sale TYPE bool;
-- The moment the goods left the shop, and the lines of them whose shelf was
-- counted after it and before the sale arrived: the count had them gone, and
-- the sale takes them again. Nothing is put back by itself. The shelf is asked
-- to be counted once more, and `books::recounts` in the platform reads these.
DEFINE FIELD OVERWRITE sold_at ON stock_counter_sale TYPE option<datetime>;
DEFINE FIELD OVERWRITE recount ON stock_counter_sale TYPE option<bool>;
DEFINE FIELD OVERWRITE recount_lines ON stock_counter_sale TYPE option<array<record<stock_move>>>;
DEFINE INDEX OVERWRITE stock_counter_sale_recount ON stock_counter_sale FIELDS recount;

DEFINE TABLE OVERWRITE stock_move SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE counter_sale ON stock_move TYPE option<record<stock_counter_sale>> READONLY;

DEFINE FIELD OVERWRITE product ON stock_move TYPE record<product>
    ASSERT record::exists($value);
-- stock, schema version 30: a move names a variant (spec 187). NONE is the
-- product's default, which is every line written before this field was.
DEFINE FIELD OVERWRITE variant ON stock_move TYPE option<record<product_variant>>
    ASSERT $value = NONE OR (record::exists($value) AND $value.product = $this.product);
DEFINE FIELD OVERWRITE lot ON stock_move TYPE option<record<stock_lot>>;
DEFINE FIELD OVERWRITE location ON stock_move TYPE record<stock_location>
    ASSERT record::exists($value);
-- The warehouse's company (spec 189). A line written before the field has
-- none stored, and a read treats that as `company:the`. The value is set
-- when the line is written and then stays: a move is never updated.
DEFINE FIELD OVERWRITE company ON stock_move TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');

-- Signed: into this place is positive, out of it is negative. Never zero — a
-- move of nothing is a row that says something happened when nothing did.
DEFINE FIELD OVERWRITE qty ON stock_move TYPE decimal
    ASSERT $value != 0dec;

-- The unit that number is in: the product's own unit when the line was
-- written. A bare `40` used to be forty of whatever the product was counted
-- in at the time, with nothing in the row to say which; a line now says. NONE
-- on the lines written before it did.
DEFINE FIELD OVERWRITE unit ON stock_move TYPE option<record<uom>> READONLY;

-- What was paid for what arrived, net of VAT (docs/invariants.md 220), and only
-- where stock crosses the workspace's edge: an internal transfer has no value
-- because nothing was paid.
--
-- **It rides the line at the internal end of the move, and the guard below
-- refuses it anywhere else.** That is what makes the derivation come out: the
-- money then sits on a line whose quantity carries the same sign, so a
-- reversing move takes both the goods and their value back out of the average.
-- It used to ride the destination line whatever the destination was, so the
-- correction ADR 0019 prescribes — out of the warehouse, back to the supplier,
-- carrying a negative value — put the money on the supplier's line, whose
-- quantity is positive, and the goods sent back were counted as a third
-- receipt.
--
-- A **value**, never a unit cost. The difference is ADR 0019: a value is a fact
-- of the receipt, like the quantity, and a unit cost is a derivation — the
-- previous system stored the derivation, could not correct it after a reversing
-- move, and watched it drift. Here a wrong price is undone by a reversing move
-- carrying a negative value, and the average moves back by itself. The guard
-- below refuses the other sign: money against its quantity.
DEFINE FIELD OVERWRITE value ON stock_move TYPE option<decimal>;

DEFINE FIELD OVERWRITE reason ON stock_move TYPE string
    ASSERT $value IN ['receipt', 'issue', 'transfer', 'adjustment', 'scrap', 'return',
                      'transit', 'dropship'];
DEFINE FIELD OVERWRITE reference ON stock_move TYPE option<string>;

-- An event sees the statement's input, not the caller's LET bindings.
-- Pass the write's slot through $input without storing it on the ledger.
DEFINE FIELD OVERWRITE guard_slot ON stock_move TYPE option<int> VALUE NONE;
-- The same way, for what only the code that writes the move knows. The value
-- is a cost another line left at, whatever its sign, and no person's figure.
DEFINE FIELD OVERWRITE carried ON stock_move TYPE option<bool> VALUE NONE;
-- A late sale undone says the line its goods left by and what they come back
-- at. Kept on its cost line.
DEFINE FIELD OVERWRITE undone ON stock_move TYPE option<object> FLEXIBLE VALUE NONE;
-- The line these goods arrived by, where both ends of the move are shelves.
DEFINE FIELD OVERWRITE arrived ON stock_move TYPE option<string> VALUE NONE;
-- Only a past receipt or shipment carries the operator's answer.
DEFINE FIELD OVERWRITE count_checked ON stock_move TYPE option<bool> READONLY;

DEFINE FIELD OVERWRITE at ON stock_move TYPE datetime DEFAULT time::now() READONLY;
-- The workspace's day the move was made on, written by whoever writes the move
-- from `ctx.today()` (an approval effect from `$today`). The expiry rule below
-- compares a lot's day with this one, never with the database's clock, which
-- knows neither the workspace's timezone nor a rehearsal's (ADR 0014, idiom 19).
DEFINE FIELD OVERWRITE moved_on ON stock_move TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_move TYPE record<app_user>;

-- Whose goods these are when they are not the workspace's (spec 178). NONE is
-- our own stock, and it is what every line written before this field was. A
-- set owner is consignment: the quantity is kept on its own row and never
-- enters the moving average.
DEFINE FIELD OVERWRITE owner ON stock_move TYPE option<record<partner>> DEFAULT NONE;

-- The event planner in 4.1.5 uses a single-field index with a plain
-- parameter here. The balance index alone scans all moves in the event.
DEFINE INDEX OVERWRITE stock_move_product ON stock_move FIELDS product;
DEFINE INDEX OVERWRITE stock_move_balance ON stock_move FIELDS product, variant, lot, location, owner;
DEFINE INDEX OVERWRITE stock_move_when ON stock_move FIELDS at;

-- The ledger is append-only, or the guard below is decoration: anybody who
-- could edit a posted line could put the balance anywhere. A mistake is
-- corrected with an opposite move that says so.
DEFINE EVENT OVERWRITE stock_move_is_append_only ON TABLE stock_move
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.move_immutable"}' };

-- ─────────────────────────────── the guard ───────────────────────────
--
-- Everything the previous system checked in a handler, checked here instead —
-- inside the writer's own transaction, so a refusal takes the whole write with
-- it, the other lines of a transfer included.
--
-- The `UPSERT` at the end is not only the figure a screen reads. It is the one
-- key every move for one product, lot and place must touch, and that is what
-- makes two writers collide: SurrealDB notices two transactions writing one
-- key, not one reading what the other wrote. Without it, two people issuing the
-- last drum at the same moment both pass and the ledger ends below zero —
-- measured, twenty rounds out of twenty (ADR 0014).
DEFINE EVENT OVERWRITE stock_move_guard ON TABLE stock_move
    WHEN $event = "CREATE"
    THEN {
        -- The number was counted in the unit the line names, and that has to
        -- be the product's unit still: a quantity converted into kilograms and
        -- written after the product moved to grams would be a thousandfold
        -- error with no wrong value anywhere to find. The request for a
        -- stocktake difference can wait days before its approval writes this.
        -- A service never touches a shelf (spec 015).
        IF $after.product.kind = 'service' {
            THROW '{"code":"stock.service_has_no_stock","field":"product"}'
        };
        IF $after.unit != NONE AND $after.unit != $after.product.unit {
            THROW '{"code":"stock.unit_changed","field":"unit"}'
        };

        -- A lot-tracked product moves by its lot and never by the product's
        -- total. The previous system treated a missing lot as *all lots*, so an
        -- issue with no lot named was checked against the sum of every lot and
        -- passed while the lot it meant was empty.
        -- A serial-kept product moves one unit at a time, each by its serial
        -- (spec 093).
        IF $after.product.stock_serial_tracked = true AND $after.lot = NONE {
            THROW '{"code":"stock.serials_needed","field":"serials","params":{"qty":"'
                + <string>math::abs($after.qty) + '"}}'
        };
        IF $after.product.stock_lot_tracked = true AND $after.lot = NONE {
            THROW '{"code":"stock.lot_required","field":"lot"}'
        };
        IF $after.product.stock_serial_tracked = true AND $after.location.kind = 'internal'
            AND math::abs($after.qty) != 1dec {
            THROW '{"code":"stock.serial_is_one_unit","field":"qty"}'
        };
        IF $after.lot != NONE AND $after.lot.product != $after.product {
            THROW '{"code":"stock.lot_of_another_product","field":"lot"}'
        };

        -- The counting place is where an adjustment comes from, and an
        -- adjustment is the one move with nothing behind it in the world — no
        -- delivery note, no work order, no customer. So it is the one that
        -- needs a second person, and **that rule is the place's**.
        --
        -- It was not. It lived in which action the caller chose: an operator
        -- with `stock.write` picked the counting place on the ordinary issue
        -- screen — it is on the same unfiltered list — and `stock.transfer`,
        -- `stock.issue` or `stock.scrap` wrote 999 kilograms into the warehouse
        -- with no request raised and nobody asked. Measured in the audit of
        -- 2026-09-21, and permanent, because the ledger cannot be edited
        -- afterwards. That is exactly the shape this file's own comment names
        -- as the previous system's mistake, sixteen lines from the top.
        --
        -- `from` or `to` by the sign, because that is the box the person typed
        -- the place into, and a refusal names a field a screen can point at.
        IF $after.location.kind = 'inventory' AND $after.reason != 'adjustment' {
            THROW '{"code":"stock.counting_place_moves_only_by_approval","field":"'
                + (IF $after.qty < 0dec THEN 'from' ELSE 'to' END)
                + '","params":{"place":"' + fn::json_text($after.location.code) + '"}}'
        };

        -- In transit is the same kind of place for a transfer (spec 017): what
        -- lies there left one shelf on a transfer that says sent, and leaves it
        -- only when that transfer says received. A move into it from anywhere
        -- else would be goods on their way that no document carries, and
        -- nobody would ever receive them.
        IF $after.location.kind = 'transit' AND $after.reason != 'transit' {
            THROW '{"code":"stock.transit_moves_only_by_a_transfer","field":"'
                + (IF $after.qty < 0dec THEN 'from' ELSE 'to' END) + '"}'
        };

        -- A place outside the stock that a later company made is that
        -- company's: what is in it is its own goods alone, and it is shown so.
        -- Those on the first company's warehouse are every company's.
        LET $place_company = $after.location.warehouse.company ?? type::record('company', 'the');
        IF $after.location.kind != 'internal'
            AND $place_company != type::record('company', 'the')
            AND $place_company != ($after.company ?? type::record('company', 'the')) {
            THROW '{"code":"stock.shelf_of_another_company","field":"'
                + (IF $after.qty < 0dec THEN 'from' ELSE 'to' END) + '"}'
        };
        LET $reference = $after.reference;
        IF $after.reason = 'transit'
            AND (SELECT VALUE state FROM stock_transfer WHERE code = $reference)[0]
                NOT IN ['sent', 'received'] {
            THROW '{"code":"stock.transit_needs_a_transfer"}'
        };

        -- And the other half: a line that calls itself an adjustment names the
        -- request that allowed it, approved, and approved for this work.
        -- `fn::approved_for` is the platform's, because `approval_request` is
        -- the platform's table and a module reads no table it does not own.
        -- The effect writes this line inside the approving transaction, where
        -- the request's state has already moved to `approved`.
        IF $after.reason = 'adjustment'
            AND fn::approved_for($after.reference, 'stock.adjust') = false {
            THROW '{"code":"stock.adjustment_needs_approval"}'
        };

        -- What was paid rides the line at the internal end of the move, and
        -- nowhere else. It rode the destination whatever the destination was,
        -- so a reversing move — the one correction ADR 0019 names — landed its
        -- negative value on the supplier's line, whose quantity is positive,
        -- and the goods sent back were counted as a third receipt. The average
        -- did not come back; it went further wrong, and no move could ever
        -- reduce the quantity it is divided by, because every valued line had a
        -- positive one. Measured: 100 at 1000 then 100 at 2000, reversed in
        -- full, answered an average of 3.33 where it had to answer 10.
        IF $after.value != NONE AND $after.location.kind != 'internal' {
            THROW '{"code":"stock.value_belongs_on_a_shelf","field":"value"}'
        };

        -- And it carries that line's sign (ADR 0019): what comes in is worth
        -- something or nothing, and what goes back takes its worth with it.
        -- A receipt of a negative value, or a return that paid in, left the
        -- shelf at an average no purchase ever had. The signs are compared,
        -- never multiplied: a product of two large decimals can overflow.
        -- A cost carried over from another line keeps the sign it left with:
        -- a shelf filled cheaper than it was sold at ends below nought.
        IF $after.value != NONE AND $input.carried != true
            AND (($after.value < 0dec AND $after.qty > 0dec)
                 OR ($after.value > 0dec AND $after.qty < 0dec)) {
            THROW '{"code":"stock.value_against_the_quantity","field":"value"}'
        };

        -- Consignment is somebody else's goods on our shelf. It is counted,
        -- and it is not ours to value: a price on it would enter the average.
        IF $after.owner != NONE AND $after.value != NONE {
            THROW '{"code":"stock.consignment_is_not_valued","field":"value"}'
        };

        -- Our own stock keeps the id it has always had, so a workspace that
        -- already holds a balance does not grow a second row for the same
        -- shelf. Consignment adds the owner, and the two never share a row.
        LET $parts = IF $after.owner = NONE THEN
            [$after.product, $after.variant, $after.lot, $after.location]
        ELSE
            [$after.product, $after.variant, $after.lot, $after.location, $after.owner]
        END;
        LET $product = $after.product;
        LET $held = type::record('stock_on_hand', $parts);
        LET $balance = ($held.qty ?? 0dec) + $after.qty;
        LET $day = $after.moved_on;
        LET $last = IF $held.last_day = NONE AND $held.qty != NONE AND $day != NONE
                           AND $after.location.kind = 'internal' THEN
            (SELECT VALUE array::max(moved_on) FROM stock_move
             WHERE product = $product AND company = $after.company AND location = $after.location
             AND variant = $after.variant AND lot = $after.lot AND owner = $after.owner
             AND moved_on != NONE GROUP ALL)[0]
            ELSE $held.last_day END;
        -- Only a person entering a past day answers the count question
        -- (false until confirmed). Today's goods move even when posting waits.
        IF $after.count_checked != NONE AND $day != NONE
           AND $after.location.kind = 'internal' AND fn::books_closed($day) {
            THROW '{"code":"stock.closed_movement_day","field":"movedOn"}'
        };
        -- Below zero is impossible where the goods are on a shelf. Everywhere
        -- else a negative balance is not a shortage: a supplier place counts
        -- everything that has ever come from it.
        --
        -- The refusal carries the numbers, because "there is not that much
        -- here" is not something a person can act on and "there are 7 of L-1 in
        -- STOCK and you asked for 11" is. The balance already includes the row
        -- being written, so what was there before it is `$balance - $after.qty`
        -- — and `$after.qty` is negative, which is why this is a subtraction.
        --
        -- Two codes rather than one with an empty batch in the sentence: a
        -- product nobody keeps in batches has no batch to name, and a message
        -- that left a hole where the name goes would be worse than one that
        -- does not mention it.
        --
        -- A code is the person's own word, so it goes through `fn::json_text`
        -- on its way into the refusal's JSON. Joined raw, a place coded `A"B`
        -- or a batch numbered `12"` closed the string early and turned this —
        -- the commonest refusal in a warehouse — into `db.unexpected`, 500,
        -- for every move at that place from then on.
        -- A serial is on one shelf at most: its moves over every internal
        -- place sum to nought or one. Its row is the one key every move of
        -- that serial writes, so two receipts of one serial at once collide
        -- and the second is judged after the first (spec 093).
        IF $after.product.stock_serial_tracked = true AND $after.location.kind = 'internal' {
            LET $units = (SELECT math::sum(qty) AS q FROM stock_move
                          WHERE product = $product AND lot = $after.lot AND company = $after.company
                                AND location.kind = 'internal'
                          GROUP ALL)[0].q ?? 0dec;
            LET $overlap = IF $day != NONE AND $after.qty > 0dec THEN {
                LET $other_days = SELECT moved_on, math::sum(qty) AS change FROM stock_move
                    WHERE product = $product AND company = $after.company AND lot = $after.lot
                      AND location.kind = 'internal' AND moved_on > $day
                    GROUP BY moved_on ORDER BY moved_on DESC;
                LET $history = array::fold($other_days, { qty: $units, duplicate: false },
                    |$state, $row| { RETURN { qty: $state.qty - $row.change,
                        duplicate: $state.duplicate OR ($state.qty - $row.change > 1dec) }; });
                $history.duplicate;
            } ELSE false END;
            IF $units > 1dec OR $overlap {
                THROW '{"code":"stock.serial_on_a_shelf","field":"serials","params":{"serial":"'
                    + fn::json_text($after.lot.code) + '"}}'
            };
            UPSERT type::record('stock_serial', record::id($after.lot)) SET units = $units;
        };
        LET $counter = $after.counter_sale != NONE AND $after.reason = 'issue'
            AND $after.counter_sale.company = $after.company AND $after.counter_sale.pending = true;
        IF !$counter AND $after.qty < 0dec AND $after.location.kind = 'internal' AND $balance < 0dec {
            LET $short = '"asked":"' + <string>math::abs($after.qty)
                + '","available":"' + <string>($balance - $after.qty)
                + '","place":"' + fn::json_text($after.location.code) + '"';
            IF $after.lot = NONE {
                THROW '{"code":"stock.would_go_negative","field":"qty","params":{'
                    + $short + '}}'
            };
            THROW '{"code":"stock.lot_would_go_negative","field":"qty","params":{'
                + $short + ',"lot":"' + fn::json_text($after.lot.code) + '"}}'
        };

        IF $after.count_checked = false AND $after.location.kind = 'internal' {
            LET $counted = (SELECT VALUE count.code FROM stock_count_line
                WHERE product = $product AND location = $after.location
                  AND variant = $after.variant AND lot = $after.lot AND counted != NONE
                  AND count.company = $after.company AND count.state = 'closed'
                  AND count.closed_on > $day LIMIT 1)[0];
            IF $counted != NONE {
                THROW '{"code":"stock.check_count","field":"movedOn","params":{"count":"'
                    + fn::json_text($counted) + '","sku":"' + fn::json_text($product.sku) + '"}}'
            };
        };

        -- Walk back from today's balance, undoing later days. Every
        -- warehouse and batch is a sum of these disjoint shelf balances.
        -- A row from before this version has no watermark yet.
        IF !$counter AND $after.location.kind = 'internal' AND $day != NONE AND $after.qty < 0dec
           AND ($last = NONE OR $last > $day) {
            LET $later = SELECT moved_on, math::sum(qty) AS change FROM stock_move
                WHERE product = $product AND company = $after.company
                  AND location = $after.location AND variant = $after.variant
                  AND lot = $after.lot AND owner = $after.owner AND moved_on > $day
                GROUP BY moved_on ORDER BY moved_on DESC;
            LET $history = array::fold($later, { qty: $balance, bad: NONE },
                |$state, $row| {
                    LET $before_day = $state.qty - $row.change;
                    RETURN { qty: $before_day, bad: IF $before_day < 0dec THEN
                        time::format(type::datetime($row.moved_on + 'T00:00:00Z') - 1d, '%Y-%m-%d')
                        ELSE $state.bad END };
                });
            IF $history.bad != NONE {
                THROW '{"code":"stock.negative_on_day","field":"movedOn","params":{"sku":"'
                    + fn::json_text($product.sku) + '","day":"' + $history.bad
                    + '","place":"' + fn::json_text($after.location.code)
                    + ' (' + <string>($balance - $after.qty) + ')"}}'
            };
        };

        -- Even an unrestricted arrival must collide with an assignment or
        -- rule change. A random slot spreads unrelated writes, even for
        -- product ids with a common prefix. Restricted arrivals also take
        -- the same shelf key as dispatch, regardless of product.
        IF $after.qty > 0dec AND $after.location.kind = 'internal' {
            LET $shelf = $after.location;
            LET $category = $shelf.storage_category;
            -- Single moves and older writers may omit the slot. Only use
            -- keys that a rule change or reassignment will overwrite.
            LET $slot = IF type::is_int($input.guard_slot)
                           AND $input.guard_slot >= 0 AND $input.guard_slot < 128
                        THEN $input.guard_slot ELSE rand::int(0, 127) END;
            IF $category != NONE {
                UPSERT type::record('stock_shelf_guard', [$category, $slot]) SET at = time::now();
            };
            LET $rule = $category.allow_new;
            -- An approved adjustment can also move goods from a shelf
            -- or supplier. Only a count records goods already here. Its
            -- other line left the counting place in this same decision.
            IF $rule IN ['empty', 'same'] AND $after.reason IN ['adjustment', 'issue'] {
                IF $place_company != $after.company {
                    THROW '{"code":"stock.other_company","field":"to"}'
                };
                LET $counted = $after.reason = 'adjustment' AND array::len(
                    SELECT VALUE id FROM stock_move
                    WHERE product = $product AND company = $place_company
                      AND reference = $reference AND reason = 'adjustment'
                      AND variant = $after.variant AND lot = $after.lot
                      AND qty = -$after.qty AND location.kind = 'inventory' LIMIT 1
                ) > 0;
                IF !$counted {
                    LET $sent = SELECT VALUE id FROM stock_transfer
                        WHERE to_location = $shelf AND state = 'sent'
                          AND (company ?? company:the) = $place_company;
                    LET $shelf_details = ',"field":"to","params":{"place":"'
                            + fn::json_text($shelf.code) + '","sku":"' + fn::json_text($after.product.sku)
                            + '","next":"stock.shelf_approval"}}';
                    IF array::len($sent) > 0 AND ($rule = 'empty' OR array::len(
                        SELECT VALUE id FROM stock_transfer_line
                        WHERE transfer IN $sent AND product != $after.product LIMIT 1
                    ) > 0) {
                        IF $rule = 'empty' {
                            THROW '{"code":"stock.incoming_needs_empty"' + $shelf_details
                        };
                        THROW '{"code":"stock.incoming_needs_same"' + $shelf_details
                    };
                    IF array::len(SELECT VALUE id FROM stock_on_hand
                        WHERE location = $shelf AND qty > 0dec
                          AND (location.warehouse.company ?? company:the) = $place_company
                          AND ($rule = 'empty' OR product != $after.product) LIMIT 1) > 0 {
                        IF $rule = 'empty' {
                            THROW '{"code":"stock.shelf_not_empty"' + $shelf_details
                        };
                        THROW '{"code":"stock.shelf_same_product"' + $shelf_details
                    };
                };
            };
            LET $key = IF $rule IN ['empty', 'same']
                       THEN record::id($shelf) ELSE [$shelf, $slot] END;
            UPSERT type::record('stock_shelf_guard', $key) SET at = time::now();
        };

        -- An expired lot is not issued to work, and the exemption belongs to
        -- the destination rather than to whoever is asking. "Expired" is a
        -- question about a day: the lot's last day against the day of the
        -- move. A move the rule has to judge and that carries no day is
        -- refused rather than let through on a guess.
        IF $after.qty > 0dec
            AND $after.location.issues_to_work = true
            AND $after.lot != NONE
            AND $after.lot.expires_on != NONE {
            IF $after.moved_on = NONE {
                THROW '{"code":"stock.move_without_a_day","field":"lot"}'
            };
            IF $after.lot.expires_on < $after.moved_on {
                THROW '{"code":"stock.lot_expired","field":"lot","params":{"lot":"'
                    + fn::json_text($after.lot.code)
                    + '","expiredOn":"' + $after.lot.expires_on + '"}}'
            };
        };

        -- Only this transaction can see the marker. Other writes must
        -- still prove their quantity against the ledger.
        CREATE type::record('stock_rebuild', $parts);
        UPSERT type::record('stock_on_hand', $parts)
            SET product = $after.product, variant = $after.variant, lot = $after.lot,
                location = $after.location, owner = $after.owner,
                qty = $balance, at = time::now(),
                last_day = IF $last > $day THEN $last ELSE $day END;
        DELETE type::record('stock_rebuild', $parts);
    };

-- What is where, written by the guard and by nothing else.
--
-- Derived, and stored anyway, with the reason named: it is the key two writers
-- meet on. That is the one exception to "nothing derivable is stored" in this
-- module, and `every_number_a_module_stores_is_one_it_declared` is what will
-- ask for it to be argued for again if somebody adds a second.
DEFINE TABLE OVERWRITE stock_on_hand SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON stock_on_hand TYPE record<product>;
DEFINE FIELD OVERWRITE variant ON stock_on_hand TYPE option<record<product_variant>>;
DEFINE FIELD OVERWRITE lot ON stock_on_hand TYPE option<record<stock_lot>>;
DEFINE FIELD OVERWRITE location ON stock_on_hand TYPE record<stock_location>;
-- NONE is our own stock. Set, these goods belong to that partner (spec 178).
DEFINE FIELD OVERWRITE owner ON stock_on_hand TYPE option<record<partner>> DEFAULT NONE;
DEFINE FIELD OVERWRITE last_day ON stock_on_hand TYPE option<string>;
DEFINE FIELD OVERWRITE qty ON stock_on_hand TYPE decimal;
DEFINE FIELD OVERWRITE at ON stock_on_hand TYPE datetime DEFAULT time::now();
-- The row's product, lot and place as one text, which is what `stock.on_hand`
-- pages by: it cannot repeat, and unlike the quantity and the time it never
-- moves, so a line that changes while somebody reads page three stays put.
-- Computed on every write, so the guard above never has to name it.
DEFINE FIELD OVERWRITE key ON stock_on_hand TYPE string
    VALUE <string> record::id(product) + '/'
        + (IF variant = NONE THEN '-' ELSE <string> record::id(variant) END) + '/'
        + (IF lot = NONE THEN '-' ELSE <string> record::id(lot) END) + '/'
        + <string> record::id(location)
        + (IF owner = NONE THEN '' ELSE '/' + <string> record::id(owner) END);
-- Not UNIQUE: a unique index stops the boot of a workspace that already carries
-- a second row for one place and lot, and the events below hold the rule without
-- that: a row under an id its keys do not name is refused on its way in.
DEFINE INDEX OVERWRITE stock_on_hand_product ON stock_on_hand FIELDS product;
DEFINE INDEX OVERWRITE stock_on_hand_key ON stock_on_hand FIELDS key;

-- Each guard advances its own row by the signed quantity. A marker
-- scoped to that exact row exists only during the update, so even two
-- unrelated shelves can advance together. A direct change still has
-- to equal the sum of the ledger.
-- A record session cannot grant itself permission to replace derived rows.
DEFINE TABLE OVERWRITE stock_rebuild SCHEMAFULL PERMISSIONS FOR select FULL;
-- A row is never deleted, with one exception: while the upgrade below folds a
-- row an older build kept under an id its keys do not name (`stock_rebuild:on_hand`),
-- that row, and only such a row, may go. The row its keys name never does.
DEFINE EVENT OVERWRITE stock_on_hand_is_the_guards_to_write ON TABLE stock_on_hand
    WHEN ($event = "DELETE"
          AND (!record::exists(stock_rebuild:on_hand)
               OR $before.id = type::record('stock_on_hand',
                   IF $before.owner = NONE THEN
                       [$before.product, $before.variant, $before.lot, $before.location]
                   ELSE
                       [$before.product, $before.variant, $before.lot, $before.location,
                        $before.owner]
                   END)))
         OR ($event != "DELETE"
             AND $after.qty != $before.qty
             AND !record::exists(type::record('stock_rebuild', record::id($after.id)))
             AND $after.qty != {
                 LET $product = $after.product;
                 (SELECT VALUE math::sum(qty) FROM stock_move
                  WHERE product = $product AND variant = $after.variant
                    AND lot = $after.lot AND location = $after.location
                    AND owner = $after.owner GROUP ALL)[0] ?? 0dec
             })
    THEN { THROW '{"code":"stock.on_hand_is_derived"}' };

-- The row is the one its keys name. The guard writes it at
-- `type::record('stock_on_hand', $parts)` and nothing else writes a row, so one
-- product, variant, lot, place and owner has one row: a second row for them
-- under an id of its own is refused here, whatever quantity it carries. The
-- figure check above could not see it, because that second row carried the sum
-- the ledger answers.
DEFINE EVENT OVERWRITE stock_on_hand_is_the_row_its_keys_name ON TABLE stock_on_hand
    WHEN $event = "CREATE"
    THEN {
        LET $parts = IF $after.owner = NONE THEN
            [$after.product, $after.variant, $after.lot, $after.location]
        ELSE
            [$after.product, $after.variant, $after.lot, $after.location, $after.owner]
        END;
        IF $after.id != type::record('stock_on_hand', $parts) {
            THROW '{"code":"stock.on_hand_is_derived"}'
        };
    };

-- And the keys of a row never move: a row edited onto another product,
-- variant, lot, place or owner is the balance of another shelf wearing the
-- quantity of this one, and the figure check could not see that either,
-- because no quantity changed. The migration's `qty = qty` changes no key.
DEFINE EVENT OVERWRITE stock_on_hand_keys_never_change ON TABLE stock_on_hand
    WHEN $event = "UPDATE"
         AND ($after.product != $before.product
              OR $after.variant != $before.variant
              OR $after.lot != $before.lot
              OR $after.location != $before.location
              OR $after.owner != $before.owner)
    THEN { THROW '{"code":"stock.on_hand_is_derived"}' };

-- ───────────────────── what a thing in stock is worth ─────────────────
--
-- The moving weighted average (spec 079; VUK 274's weighted average, kept as
-- goods move, which replaces the lifetime average of ADR 0019): each valued
-- line at a shelf averages into what is on hand, and an unvalued one goes in
-- or out at the average of its moment. A transfer between two shelves is a
-- line out and a line in at the same cost, so it changes nothing even when the
-- goods wait in transit while another receipt moves the average.
--
-- Written by the event below and by nothing else, in the move's own
-- transaction: `stock_cost` is the one row every move of a product in one
-- company touches, so two writers of one product and company collide and one
-- runs again (the guard is the record itself, ADR 0014), and `stock_move_cost`
-- is what one line cost at its moment, frozen there for the books to post (a
-- delivery's cost of goods sold) and for a day's value to be read back. Moves
-- keep their original cost even when their business day is earlier.
DEFINE TABLE OVERWRITE stock_cost SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The move's warehouse company (spec 199). An old running row is rebuilt from
-- its moves below; one with no source reads as the first company meanwhile.
DEFINE FIELD OVERWRITE company ON stock_cost TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE product ON stock_cost TYPE record<product>;
DEFINE FIELD OVERWRITE variant ON stock_cost TYPE option<record<product_variant>>;
-- What is on every shelf of this company, and what it is worth.
DEFINE FIELD OVERWRITE qty ON stock_cost TYPE decimal;
DEFINE FIELD OVERWRITE value ON stock_cost TYPE decimal;
-- What went onto a shelf while there was no average to put it in at: a count
-- that found goods nothing was ever paid for. Said, never counted as nothing.
DEFINE FIELD OVERWRITE unvalued ON stock_cost TYPE decimal DEFAULT 0dec;
-- A revision invalidates only this product's derived report. Charges and
-- movements both update stock_cost in the same transaction as their source.
DEFINE FIELD OVERWRITE revision ON stock_cost TYPE option<string> VALUE rand::ulid();

-- Disposable report data. The daily amounts and the open FIFO layers are
-- separate so reading the report never loads every unsold receipt.
DEFINE TABLE OVERWRITE stock_day SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON stock_day TYPE record<company>;
DEFINE FIELD OVERWRITE product ON stock_day TYPE record<product>;
DEFINE FIELD OVERWRITE revision ON stock_day TYPE string;
-- A product with newer rows is always read through to the live tail.
DEFINE FIELD OVERWRITE pending ON stock_day TYPE option<bool>;
DEFINE FIELD OVERWRITE checked ON stock_day TYPE option<string>;
DEFINE FIELD OVERWRITE days ON stock_day TYPE string;
DEFINE FIELD OVERWRITE layers ON stock_day TYPE string;
DEFINE INDEX OVERWRITE stock_day_product ON stock_day FIELDS company, product UNIQUE;
DEFINE INDEX OVERWRITE stock_cost_company_product ON stock_cost FIELDS company, product, variant;
DEFINE EVENT OVERWRITE stock_cost_is_the_moves_to_write ON TABLE stock_cost
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"stock.cost_is_derived"}' };

DEFINE TABLE OVERWRITE stock_move_cost SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The move's company (spec 189). A line written before the field reads as
-- `company:the`. The costing event copies the move's company. A valuation
-- line is never updated, so an old one is not rewritten.
DEFINE FIELD OVERWRITE company ON stock_move_cost TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE move ON stock_move_cost TYPE record<stock_move> READONLY;
DEFINE FIELD OVERWRITE product ON stock_move_cost TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE variant ON stock_move_cost TYPE option<record<product_variant>> READONLY;
DEFINE FIELD OVERWRITE location ON stock_move_cost TYPE record<stock_location> READONLY;
DEFINE FIELD OVERWRITE reason ON stock_move_cost TYPE string READONLY;
DEFINE FIELD OVERWRITE reference ON stock_move_cost TYPE option<string> READONLY;
-- The line's own quantity, and what it moved in money: its value where it
-- carried one, its quantity at the average of the moment where it did not.
DEFINE FIELD OVERWRITE qty ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE value ON stock_move_cost TYPE decimal READONLY;
-- What these goods settled of the cost of what was sold before they came. It
-- is off the shelf's value and in cost of sales, with its sign: what the
-- product is worth moved by `value` less this. NONE on every other line.
DEFINE FIELD OVERWRITE settled ON stock_move_cost TYPE option<decimal> READONLY;
-- How many missing pieces these goods covered, also where they cost what the
-- sale had taken and nothing was settled. NONE where they covered none.
DEFINE FIELD OVERWRITE covered ON stock_move_cost TYPE option<decimal> READONLY;
-- A late sale undone names the line its goods left by, and keeps how many of
-- its pieces had been covered since and what those come back at (`freed`): the
-- next sale undone counts them no more. `there` is how many it puts on the
-- shelf: those, and what it had sold from goods that were there. The rest of it
-- was still missing.
DEFINE FIELD OVERWRITE undoes ON stock_move_cost TYPE option<record<stock_move>> READONLY;
DEFINE FIELD OVERWRITE freed ON stock_move_cost TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE freed_value ON stock_move_cost TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE there ON stock_move_cost TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE there_value ON stock_move_cost TYPE option<decimal> READONLY;
-- What this company held of the product right after it, and the average then:
-- a day's value is the company's last line of that day.
DEFINE FIELD OVERWRITE on_hand_qty ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE on_hand_value ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE average ON stock_move_cost TYPE option<decimal> READONLY;
-- How much of what was held then carried no price.
DEFINE FIELD OVERWRITE unvalued ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE at ON stock_move_cost TYPE datetime READONLY;
DEFINE FIELD OVERWRITE moved_on ON stock_move_cost TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE stock_move_cost_move ON stock_move_cost FIELDS move UNIQUE;
DEFINE INDEX OVERWRITE stock_move_cost_product ON stock_move_cost FIELDS product, at;
DEFINE INDEX OVERWRITE stock_move_cost_reference ON stock_move_cost FIELDS reference;
DEFINE EVENT OVERWRITE stock_move_cost_is_written_once ON TABLE stock_move_cost
    WHEN $event = "UPDATE" OR ($event = "DELETE" AND !record::exists(stock_rebuild:cost))
    THEN { THROW '{"code":"stock.cost_is_derived"}' };

-- One line at a shelf, costed: the running row moved and the line's cost
-- written. The upgrade's catching up at the end of this file runs the same
-- body, word for word between its two markers, and
-- `the_catch_up_costs_a_line_as_the_event_does` holds the two equal. Not a
-- function: a module defines none, since an alert rule a manager writes may
-- call any function there is, and this one writes.
-- A line is frozen once written: every column but its company is READONLY,
-- so costing writes it by replacing the row rather than editing it. The
-- catch-up below runs the same body.
DEFINE EVENT OVERWRITE stock_move_costs ON TABLE stock_move
    WHEN $event = "CREATE" AND $after.location.kind = 'internal' AND $after.owner = NONE
    THEN {
        LET $m = $after;
        LET $pair = $input.arrived;
        LET $beside = IF $pair = NONE THEN NONE
                      ELSE (SELECT VALUE value FROM stock_move_cost
                            WHERE move = type::record('stock_move', $pair))[0] END;
        LET $undone = $input.undone;
        -- a line costed: begin
        LET $company = $m.company ?? type::record('company', 'the');
        LET $cost_key = record::id($m.variant ?? $m.product);
        LET $stored_cost_key = IF record::id($company) = 'the' THEN $cost_key
                               ELSE $cost_key + ':' + record::id($company) END;
        LET $c = type::record('stock_cost', $stored_cost_key);
        LET $q = $c.qty ?? 0dec;
        LET $v = $c.value ?? 0dec;
        -- No average while all there is carries no price: unknown, not free.
        -- Below zero there is one where the shelf carries a value: what it
        -- owes, by how many it is short. Goods with no price of their own
        -- come in at it, and what the count finds is worth what was missing.
        LET $average = IF $q > ($c.unvalued ?? 0dec) OR ($q < 0dec AND $v < 0dec)
                       THEN $v / $q ELSE NONE END;
        -- A supplier credit keeps its face value on the movement. Only
        -- stock still on hand can carry it. The rest adjusts cost of sales.
        -- On the final issue the written cost must include the division
        -- remainder too. The day report sums costs, not closing balances.
        -- Goods moved from one shelf to another take back what their arriving
        -- line brought, where that line found nothing or less on hand.
        LET $moved = IF $beside != NONE AND $q + $m.qty <= 0dec
                     THEN 0dec - $beside
                     ELSE IF ($q > 0dec OR $average != NONE)
                         AND $q + $m.qty = 0dec AND $m.value = NONE
                     THEN 0dec - $v
                     ELSE IF $m.reason = 'return' AND $m.qty < 0dec AND $m.value != NONE
                         AND $q > 0dec AND ($q + $m.qty = 0dec OR $v + $m.value < 0dec)
                     THEN 0dec - $v
                     ELSE IF $m.value != NONE THEN <decimal>$m.value
                     ELSE IF $average != NONE THEN $m.qty * $average
                     ELSE 0dec END;
        LET $unpriced = IF $m.value = NONE AND $average = NONE AND $m.qty > 0dec
                        THEN $m.qty ELSE 0dec END;
        LET $nq = $q + $m.qty;
        -- Goods that come with a price of their own onto a product below zero
        -- first settle what was sold before they came. What is missing is how
        -- many it is short, less those on their way between two shelves: they
        -- are not sold. The goods that cover it were carried at the average
        -- and cost their own price, and the difference is cost of sales. What
        -- is left above zero is worth its own price, and what is still
        -- missing keeps the average it had.
        LET $missing = IF $q < 0dec AND $m.qty > 0dec AND $m.value != NONE {
            LET $item = $m.product;
            LET $size = $m.variant;
            LET $until = $m.at;
            0dec - $q - <decimal>math::sum((SELECT VALUE qty FROM stock_move
                WHERE product = $item AND variant = $size AND owner = NONE
                  AND location.kind = 'transit' AND at <= $until
                  AND (company ?? type::record('company', 'the')) = $company))
        } ELSE { 0dec };
        -- A late sale undone is not new goods. What nothing has covered of it
        -- is missing no more and brings back what it took. The rest is there,
        -- and like any goods it first covers what else is missing.
        LET $fresh = IF $undone = NONE THEN $m.qty ELSE <decimal>$undone.there END;
        LET $fresh_value = IF $undone = NONE THEN <decimal>($m.value ?? 0dec)
                           ELSE <decimal>$undone.there_value END;
        LET $own = $m.qty - $fresh;
        LET $own_value = <decimal>($m.value ?? 0dec) - $fresh_value;
        LET $spared = IF $missing <= 0dec THEN 0dec
                      ELSE IF $own < $missing THEN $own ELSE $missing END;
        LET $covered = IF $missing <= 0dec THEN 0dec
                       ELSE IF $fresh < $missing - $spared THEN $fresh
                       ELSE $missing - $spared END;
        LET $short = $q + $spared;
        -- What is still missing keeps its average, and no value stays on
        -- goods that are not there.
        LET $short_value = IF $missing > 0dec AND $own >= $missing THEN $short * $v / $q
                           ELSE $v + $own_value END;
        LET $nv = IF $missing > 0dec
                  THEN (IF $covered > 0dec
                            THEN ($short + $covered) * $short_value / $short
                            ELSE $short_value END)
                      + (IF $own > $spared
                            THEN ($own - $spared) * $own_value / $own ELSE 0dec END)
                      + (IF $fresh > $covered
                            THEN ($fresh - $covered) * $fresh_value / $fresh ELSE 0dec END)
                  ELSE $v + $moved END;
        LET $settled = IF $missing > 0dec AND $v + $moved != $nv
                       THEN $v + $moved - $nv ELSE NONE END;
        LET $left_unpriced = IF $nq <= 0dec THEN 0dec
                             ELSE ($c.unvalued ?? 0dec) + $unpriced END;
        UPSERT type::record('stock_cost', $stored_cost_key)
        SET company = $company, product = $m.product, variant = $m.variant,
            qty = $nq, value = $nv, unvalued = $left_unpriced;
        LET $move_id = $m.id;
        FOR $row IN (SELECT VALUE id FROM stock_move_cost WHERE move = $move_id) {
            DELETE type::record('stock_move_cost', record::id($row));
        };
        CREATE stock_move_cost SET move = $m.id, product = $m.product, variant = $m.variant,
            location = $m.location,
            company = $company,
            reason = $m.reason, reference = $m.reference, qty = $m.qty, value = $moved,
            settled = $settled,
            covered = IF $covered > 0dec THEN $covered ELSE NONE END,
            undoes = IF $undone = NONE THEN NONE
                     ELSE type::record('stock_move', $undone.line) END,
            freed = $undone.freed, freed_value = $undone.freed_value,
            there = $undone.there, there_value = $undone.there_value,
            on_hand_qty = $nq, on_hand_value = $nv, unvalued = $left_unpriced,
            average = IF $nq > $left_unpriced OR ($nq < 0dec AND $nv < 0dec)
                      THEN $nv / $nq
                      ELSE IF $nq <= 0dec THEN $average ELSE NONE END,
            at = $m.at, moved_on = $m.moved_on;
        -- a line costed: end
    };

-- ───────────────────────── a lot's life ──────────────────────────────
--
-- What happened to a batch, in order, each entry naming who recorded it. Not a
-- log: a quarantine, a release and a recall are facts a person acts on, and the
-- previous system kept them nowhere.
DEFINE TABLE OVERWRITE stock_lot_event SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE lot ON stock_lot_event TYPE record<stock_lot>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE what ON stock_lot_event TYPE string
    ASSERT $value IN ['received', 'produced', 'quarantined', 'released', 'recalled', 'scrapped', 'note'];
DEFINE FIELD OVERWRITE note ON stock_lot_event TYPE option<string>;
DEFINE FIELD OVERWRITE at ON stock_lot_event TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE by ON stock_lot_event TYPE record<app_user>;

DEFINE INDEX OVERWRITE stock_lot_event_order ON stock_lot_event FIELDS lot, at;

DEFINE EVENT OVERWRITE stock_lot_event_is_append_only ON TABLE stock_lot_event
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.lot_event_immutable"}' };

-- stock, schema version 10: the rate a value was turned at (spec 019).
--
-- A receipt paid in another currency is costed at the rate of its own day, in
-- the workspace's currency, and the line says which rate that was: the
-- currency, the rate and its day, so the difference an invoice brings is put
-- right where it belongs (P6).
DEFINE FIELD OVERWRITE value_currency ON stock_move TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE value_rate ON stock_move TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE value_rate_day ON stock_move TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- stock, schema version 9: stocktakes and transfers (spec 017).
--
-- A stocktake is opened for a shelf and the places inside it, SAY-2026-0001,
-- and lists what the books held there when it was opened. People count line
-- by line; each counted line keeps the moment it was counted and what the
-- books held for its place, product and batch at that moment, so a receipt or
-- an issue on the shelf after a line was counted changes no difference. When
-- it is closed, every line that differs raises a stocktake difference for a
-- second person (`stock.adjustment`), and the line names its request.
-- stock, schema version 40: a stocktake belongs to the
-- company of the shelf it counts, and a person reads, counts, closes and
-- cancels only their own companies' stocktakes. Its lines are reached through
-- it. A row written before the field is filled below from its shelf's
-- warehouse.
DEFINE TABLE OVERWRITE stock_count SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON stock_count TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON stock_count TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_count_code ON stock_count FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE location ON stock_count TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON stock_count TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed', 'cancelled'];
DEFINE FIELD OVERWRITE opened_on ON stock_count TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE closed_on ON stock_count TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_count TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_count TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON stock_count TYPE int DEFAULT 1;
-- Only a shelf is counted: the other places are the other side of a move, and
-- their balance counts what has come from them, not what lies there
-- (docs/invariants.md 254).
DEFINE EVENT OVERWRITE stock_count_on_a_shelf ON TABLE stock_count
    WHEN $event = "CREATE" AND $after.location.kind != 'internal'
    THEN { THROW '{"code":"stock.count_on_a_shelf","field":"place"}' };
-- Open, then closed or cancelled, once: a closed count has raised its
-- requests, and a cancelled one raised none. The one change a closed count
-- takes is its first company, given once by the backfill below; state and
-- closing day stay as they were.
DEFINE EVENT OVERWRITE stock_count_closes_once ON TABLE stock_count
    WHEN ($event = "UPDATE" AND $before.state != 'open'
          AND NOT ($before.company = NONE AND $after.state = $before.state
                   AND $after.closed_on = $before.closed_on))
      OR $event = "DELETE"
    THEN { THROW '{"code":"stock.count_is_closed"}' };

DEFINE TABLE OVERWRITE stock_count_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE count ON stock_count_line TYPE record<stock_count> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_count_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_count_line TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE variant ON stock_count_line TYPE option<record<product_variant>> READONLY
    ASSERT $value = NONE OR (record::exists($value) AND $value.product = $this.product);
DEFINE FIELD OVERWRITE lot ON stock_count_line TYPE option<record<stock_lot>> READONLY;
DEFINE FIELD OVERWRITE location ON stock_count_line TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
-- What the books held when the line was written: at the opening, or when a
-- line the books did not have was added (docs/invariants.md 212, 213).
DEFINE FIELD OVERWRITE expected ON stock_count_line TYPE decimal READONLY;
DEFINE FIELD OVERWRITE counted ON stock_count_line TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE counted_at ON stock_count_line TYPE option<datetime>;
-- What the books held for this place, product and batch at `counted_at`,
-- written in the same transaction as the count: the difference is
-- `counted - book`.
DEFINE FIELD OVERWRITE book ON stock_count_line TYPE option<decimal>;
-- The stocktake difference this line raised when the count was closed.
DEFINE FIELD OVERWRITE request ON stock_count_line TYPE option<string>;
DEFINE INDEX OVERWRITE stock_count_line_one ON stock_count_line
    FIELDS count, product, variant, lot, location UNIQUE;
-- A line is the count's place or a place inside it, and it changes only while
-- the count is open; once counted, it says when and against what.
DEFINE EVENT OVERWRITE stock_count_line_belongs ON TABLE stock_count_line
    WHEN $event != "DELETE"
    THEN {
        IF $after.count.state != 'open' AND ($event = "CREATE" OR $after.counted != $before.counted) {
            THROW '{"code":"stock.count_is_closed"}'
        };
        IF $after.count.location NOT IN [
            $after.location,
            $after.location.parent,
            $after.location.parent.parent,
            $after.location.parent.parent.parent,
            $after.location.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent.parent.parent.parent,
        ] {
            THROW '{"code":"stock.place_outside_the_count","field":"place"}'
        };
        IF $after.counted != NONE AND ($after.counted_at = NONE OR $after.book = NONE) {
            THROW '{"code":"stock.count_without_its_book","field":"counted"}'
        };
    };
DEFINE EVENT OVERWRITE stock_count_line_stays ON TABLE stock_count_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"stock.count_is_closed"}' };

-- A transfer between two shelves, TRF-2026-0001: a draft gathers lines; sent,
-- its goods leave the first shelf for in transit; received, they reach the
-- second. Each step is one transaction with its moves, and the steps go only
-- forward (docs/invariants.md 246): a draft may be cancelled, a sent transfer
-- may not.
-- stock, schema version 39: a transfer belongs to the
-- company of the shelf it leaves, and a person reads and moves only their own
-- companies' transfers. Its lines are reached through it. A row written
-- before the field is filled below from its first shelf's warehouse.
DEFINE TABLE OVERWRITE stock_transfer SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON stock_transfer TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON stock_transfer TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_transfer_code ON stock_transfer FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE from_location ON stock_transfer TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE to_location ON stock_transfer TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON stock_transfer TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sent', 'received', 'cancelled'];
DEFINE FIELD OVERWRITE note ON stock_transfer TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE sent_on ON stock_transfer TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE received_on ON stock_transfer TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE INDEX OVERWRITE stock_transfer_incoming ON stock_transfer FIELDS to_location, state;
DEFINE EVENT OVERWRITE stock_transfer_claims_shelf ON TABLE stock_transfer
    WHEN $after.state = 'sent' AND $before.state != 'sent'
    THEN {
        UPSERT type::record('stock_shelf_guard', record::id($after.to_location)) SET at = time::now();
        LET $category = $after.to_location.storage_category;
        IF $category != NONE {
            UPSERT type::record('stock_shelf_guard', [$category, rand::int(0, 127)]) SET at = time::now();
        };
    };
DEFINE FIELD OVERWRITE by ON stock_transfer TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_transfer TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE stock_transfer_between_shelves ON TABLE stock_transfer
    WHEN $event = "CREATE"
         AND ($after.from_location.kind != 'internal' OR $after.to_location.kind != 'internal'
              OR $after.from_location = $after.to_location)
    THEN { THROW '{"code":"stock.transfer_between_shelves","field":"to"}' };
-- Two warehouses of two companies do not transfer (spec 189). An
-- intercompany sale is the way. A shelf with no warehouse reads as
-- `company:the`, the same way a row written before the field does.
-- stock, schema version 42: it is compared as that
-- company too. It used to pass the check, and South's goods reached a shelf
-- the first company owns.
DEFINE EVENT OVERWRITE stock_transfer_one_company ON TABLE stock_transfer
    WHEN $event = "CREATE"
         AND ($after.from_location.warehouse.company ?? type::record('company', 'the'))
             != ($after.to_location.warehouse.company ?? type::record('company', 'the'))
    THEN { THROW '{"code":"stock.other_company","field":"to"}' };
DEFINE EVENT OVERWRITE stock_transfer_goes_forward ON TABLE stock_transfer
    WHEN ($event = "UPDATE" AND $after.state != $before.state
          AND [$before.state, $after.state] NOT IN
              [['draft', 'sent'], ['draft', 'cancelled'], ['sent', 'received']])
         OR $event = "DELETE"
    THEN { THROW '{"code":"stock.transfer_cannot","field":"state","params":{"from":"'
                 + ($before.state ?? '') + '"}}' };

DEFINE TABLE OVERWRITE stock_transfer_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE transfer ON stock_transfer_line TYPE record<stock_transfer> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_transfer_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_transfer_line TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lot ON stock_transfer_line TYPE option<record<stock_lot>> READONLY;
DEFINE FIELD OVERWRITE qty ON stock_transfer_line TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE INDEX OVERWRITE stock_transfer_line_of ON stock_transfer_line FIELDS transfer;
-- Lines are a draft's: what was sent is what arrives.
DEFINE EVENT OVERWRITE stock_transfer_line_is_a_drafts ON TABLE stock_transfer_line
    WHEN ($event = "CREATE" AND $after.transfer.state != 'draft')
         OR $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.transfer_not_a_draft"}' };

-- stock, schema version 8: a product's chemical identity (spec 016).
--
-- The CAS registry number (its check digit is checked where it is written),
-- the GHS hazard statements, how it is kept, and its default shelf life: a
-- batch received with no last day takes its produced day, or the day it
-- arrived, plus that many days.
DEFINE FIELD OVERWRITE cas ON stock_item TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{2,7}-[0-9]{2}-[0-9]$');
DEFINE FIELD OVERWRITE hazards ON stock_item TYPE option<array<string>>
    ASSERT $value = NONE OR array::all($value, |$h| string::matches($h, '^(H|EUH)[0-9]{3}[A-Za-z]{0,3}$'));
DEFINE FIELD OVERWRITE storage ON stock_item TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE shelf_life_days ON stock_item TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 36500);
-- stock, schema version 24: use, removal and alert, counted back from the
-- expiry day (spec 178). Nought is the expiry day itself.
DEFINE FIELD OVERWRITE use_days ON stock_item TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 36500);
DEFINE FIELD OVERWRITE removal_days ON stock_item TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 36500);
DEFINE FIELD OVERWRITE alert_days ON stock_item TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 36500);
-- How much one unit weighs, in kilograms (gap list C, task 15): what a landed
-- cost is spread by when the document says by weight. A fact of the product as
-- stock keeps it, so products owns nothing new.
DEFINE FIELD OVERWRITE weight_kg ON stock_item TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;

-- stock, schema version 7: what stock knows of a product (spec 016).
--
-- Its own table rather than fields on the product: a module reads only what it
-- owns (contract rule 10), and it is shown as stock's card on the product's
-- screen. Its id is the product's. The reorder point: at or below it, the
-- managers are told every day.
DEFINE TABLE OVERWRITE stock_item SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON stock_item TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE reorder_point ON stock_item TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE version ON stock_item TYPE int DEFAULT 1;

-- stock, schema version 6: a place inside another (spec 016).
--
-- An aisle in a warehouse, a shelf in an aisle. Only internal places nest, and
-- a place is never inside itself or one of its own: its ancestors are read up
-- ten steps, deeper than any warehouse anybody draws.
DEFINE FIELD OVERWRITE parent ON stock_location TYPE option<record<stock_location>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE EVENT OVERWRITE stock_location_nests_among_shelves ON TABLE stock_location
    WHEN $event != "DELETE" AND $after.parent != NONE
    THEN {
        IF $after.kind != 'internal' OR $after.parent.kind != 'internal' {
            THROW '{"code":"stock.only_shelves_nest","field":"parent"}'
        };
        LET $up = [
            $after.parent, $after.parent.parent, $after.parent.parent.parent,
            $after.parent.parent.parent.parent, $after.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent.parent.parent.parent,
        ];
        IF $after.id IN $up {
            THROW '{"code":"stock.place_inside_itself","field":"parent"}'
        };
    };

-- stock, schema version 5: reservations and delivery notes (spec 015).
--
-- What is held for a sales order's line, one row per line (its id is the
-- line's), so the same bottle is not promised twice. The sum held for a
-- product never passes what that order's company has on its internal shelves
-- (spec 189): another company's stock is not this order's to promise. A
-- reservation that would is refused here, whoever writes it. Shipping lowers
-- it; cancelling the order sets it to nought.
-- stock, schema version 35: the check is per company. Rows are not rewritten.
-- stock, schema version 50: a reservation names the size it holds. The sum
-- held for a product and size never passes what that size has on the
-- shelves, so one size is never promised stock of another. A row written
-- before this is filled by the recompute below from the size its order line
-- names; a line naming the product default, a kit row, a row whose line is
-- gone and a row whose size is gone stay without a size.
DEFINE TABLE OVERWRITE stock_reservation SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sales_order ON stock_reservation TYPE record<sales_order> READONLY;
DEFINE FIELD OVERWRITE product ON stock_reservation TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE variant ON stock_reservation TYPE option<record<product_variant>>
    ASSERT $value = NONE OR record::exists($value);
-- The order line this row holds for, by the id the row shares with it. It is
-- computed, so an old row has no column to fill; the recompute reads the
-- size the line names through it without querying a table stock does not own.
DEFINE FIELD OVERWRITE order_line ON stock_reservation TYPE option<record<sales_order_line>>
    COMPUTED {
        RETURN type::record('sales_order_line', record::id(id));
    };
DEFINE FIELD OVERWRITE qty ON stock_reservation TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE at ON stock_reservation TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE stock_reservation_product ON stock_reservation FIELDS product;
DEFINE INDEX OVERWRITE stock_reservation_order ON stock_reservation FIELDS sales_order;
DEFINE EVENT OVERWRITE stock_reservation_within_the_shelves ON TABLE stock_reservation
    WHEN $event != "DELETE" AND $after.qty > ($before.qty ?? 0dec)
    THEN {
        -- The order's company. A row written before the field reads as
        -- company:the, the same way a shelf with no warehouse does.
        LET $company = $after.sales_order.company ?? type::record('company', 'the');
        LET $product = $after.product;
        LET $held = (SELECT math::sum(qty) AS q FROM stock_reservation
                     WHERE product = $product AND variant = $after.variant
                           AND (sales_order.company ?? type::record('company', 'the')) = $company
                     GROUP ALL)[0].q ?? 0dec;
        -- Consignment is on the shelf and is not ours to promise (spec 178).
        LET $there = (SELECT math::sum(qty) AS q FROM stock_on_hand
                      WHERE product = $product AND variant = $after.variant AND location.kind = 'internal'
                            AND owner = NONE
                            AND (location.warehouse.company ?? type::record('company', 'the')) = $company
                      GROUP ALL)[0].q ?? 0dec;
        IF $held > $there {
            THROW '{"code":"stock.over_reserved","field":"qty","params":{"asked":"'
                + <string>($after.qty - ($before.qty ?? 0dec))
                + '","free":"' + <string>($there - $held + $after.qty - ($before.qty ?? 0dec))
                + '"}}'
        };
    };

-- The size a reservation carries is written once: the recompute fills an old
-- row that has none, and a size already stored never changes or goes back to
-- none.
DEFINE EVENT OVERWRITE stock_reservation_variant_stays ON TABLE stock_reservation
    WHEN $event = "UPDATE" AND ($before.variant ?? NONE) != NONE
         AND ($after.variant ?? NONE) != ($before.variant ?? NONE)
    THEN { THROW '{"code":"stock.reservation_variant_stays","field":"variant"}' };

-- A delivery note: what left the shelves for a sales order's customer, on a
-- day, numbered IRS-2026-0001 from its own gapless series. Written once, with
-- its lines and their moves in one transaction, and never changed.
DEFINE TABLE OVERWRITE stock_delivery SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON stock_delivery TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_delivery_code ON stock_delivery FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE sales_order ON stock_delivery TYPE record<sales_order> READONLY;
-- The customer's name as it was printed: the note says what it said.
DEFINE FIELD OVERWRITE partner_name ON stock_delivery TYPE string READONLY;
DEFINE FIELD OVERWRITE shipped_on ON stock_delivery TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_delivery TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_delivery TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE stock_delivery_order ON stock_delivery FIELDS sales_order;
DEFINE EVENT OVERWRITE stock_delivery_is_written_once ON TABLE stock_delivery
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.delivery_immutable"}' };

DEFINE TABLE OVERWRITE stock_delivery_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE delivery ON stock_delivery_line TYPE record<stock_delivery> READONLY
    ASSERT record::exists($value);
-- The sales order line it ships, by id.
DEFINE FIELD OVERWRITE order_line ON stock_delivery_line TYPE string READONLY;
-- Its place on the printed note, in the order the lines were picked.
DEFINE FIELD OVERWRITE position ON stock_delivery_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_delivery_line TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE lot ON stock_delivery_line TYPE option<record<stock_lot>> READONLY;
-- The shelf it was taken from.
DEFINE FIELD OVERWRITE location ON stock_delivery_line TYPE record<stock_location> READONLY;
DEFINE FIELD OVERWRITE qty ON stock_delivery_line TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE description ON stock_delivery_line TYPE string READONLY;
DEFINE INDEX OVERWRITE stock_delivery_line_order_line ON stock_delivery_line FIELDS order_line;
DEFINE EVENT OVERWRITE stock_delivery_line_is_written_once ON TABLE stock_delivery_line
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.delivery_immutable"}' };

-- A carrier (spec 178 C19). With no price rule the shipping line uses the
-- product's existing list price. A rule (spec 178, A35) is the price instead.
-- This build books every carrier through the one domestic client, so
-- `domestic` is always true.
DEFINE TABLE OVERWRITE stock_carrier SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON stock_carrier TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 20;
DEFINE FIELD OVERWRITE code_key ON stock_carrier VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE stock_carrier_code ON stock_carrier FIELDS code_key UNIQUE;
DEFINE FIELD OVERWRITE name ON stock_carrier TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE product ON stock_carrier TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE domestic ON stock_carrier TYPE bool ASSERT $value = true;

-- Schema version 26 (spec 178 C19). Written with the note, and never after:
-- a printed note does not change.
DEFINE FIELD OVERWRITE carrier ON stock_delivery TYPE option<record<stock_carrier>> READONLY;
DEFINE FIELD OVERWRITE tracking ON stock_delivery TYPE option<string> READONLY
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE weight_kg ON stock_delivery TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE parcels ON stock_delivery TYPE option<int> READONLY
    ASSERT $value = NONE OR $value >= 1;

-- Which carrier a draft order was charged for, and the sales line that holds
-- the price. One per order.
DEFINE TABLE OVERWRITE stock_order_shipping SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sales_order ON stock_order_shipping TYPE record<sales_order>
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE stock_order_shipping_order ON stock_order_shipping FIELDS sales_order UNIQUE;
DEFINE FIELD OVERWRITE carrier ON stock_order_shipping TYPE record<stock_carrier>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE line ON stock_order_shipping TYPE string
    ASSERT string::len($value) > 0;

-- The note's file number (spec 163, schema version 15). Written once, beside
-- the note, so the note itself is not edited to make the file and a second
-- download reads the same number. The letters, the year and the nine digits
-- are the number; the note keeps its own IRS- code.
DEFINE TABLE OVERWRITE stock_despatch_file SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE delivery ON stock_despatch_file TYPE record<stock_delivery> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON stock_despatch_file TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_despatch_file_delivery ON stock_despatch_file FIELDS delivery UNIQUE;
DEFINE EVENT OVERWRITE stock_despatch_file_is_written_once ON TABLE stock_despatch_file
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.despatch_immutable"}' };

-- ───────────────────────────── serials ───────────────────────────────
--
-- One row per serial a move has touched: how many units of it are on the
-- workspace's shelves, nought or one (spec 093). Written by every move of a
-- serial-kept product, in its transaction, which is what makes two writers
-- of one serial meet.
DEFINE TABLE OVERWRITE stock_serial SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE units ON stock_serial TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1dec;

-- stock, schema version 14 (spec 117): a shelf held by a subcontractor, and
-- the day a product fell to its reorder point.
--
-- A subcontractor's place is an internal place held by that partner: what is
-- sent there is still ours, on hand and worth what it was, until it is made
-- into goods. The day a product fell to or below its reorder point is kept
-- while it stays there, so the bell rings once a fall and again after it rose.
DEFINE FIELD OVERWRITE holder ON stock_location TYPE option<string>;
DEFINE INDEX OVERWRITE stock_location_holder ON stock_location FIELDS holder;
DEFINE FIELD OVERWRITE low_since ON stock_item TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- `low_since` is the first company's day. Another company's is here, under its
-- id, while the product stays low on its own shelves.
DEFINE FIELD OVERWRITE low_since_in ON stock_item TYPE option<object> FLEXIBLE
    ASSERT $value = NONE OR array::all(object::values($value),
        |$day| string::matches($day, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$'));

-- stock, schema version 16 (spec 178): consignment. An owner on a move and on
-- the balance it keeps. That stock stays out of the moving average, and a
-- reservation cannot promise it. Our own rows keep the id they had.

-- stock, schema version 17 (spec 181): a warehouse over the places.
--
-- `kind` stays what the ledger already decided. Rewriting today's places to
-- `internal` would put a supplier's negative balance on the stock list, so
-- the migration attaches each place to Ana depo and records a `usage` beside
-- the kind. `usage` is what a route reads; `kind` is what a move still obeys.
DEFINE TABLE OVERWRITE stock_warehouse SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this warehouse belongs to (spec 189). A row written before
-- the field reads as `company:the`. The value fills on the next write and
-- then stays. The recompute below fills the ones already stored.
DEFINE FIELD OVERWRITE company ON stock_warehouse TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');

DEFINE FIELD OVERWRITE code ON stock_warehouse TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON stock_warehouse TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE address ON stock_warehouse TYPE option<record<partner>>;
-- How many steps a receipt or a delivery takes. One is what every warehouse
-- already did: supplier straight to stock, stock straight to the customer.
DEFINE FIELD OVERWRITE receipt_steps ON stock_warehouse TYPE int DEFAULT 1
    ASSERT $value IN [1, 2];
DEFINE FIELD OVERWRITE delivery_steps ON stock_warehouse TYPE int DEFAULT 1
    ASSERT $value IN [1, 2, 3];
DEFINE FIELD OVERWRITE quality_on_receipt ON stock_warehouse TYPE bool DEFAULT false;
DEFINE INDEX OVERWRITE stock_warehouse_code ON stock_warehouse FIELDS code UNIQUE;

-- `inventory` is the spec's inventory-loss usage. `view` is a warehouse's
-- own place, which holds no stock. `scrap` keeps its kind and takes this usage.
DEFINE FIELD OVERWRITE usage ON stock_location TYPE option<string>
    ASSERT $value = NONE OR $value IN ['internal', 'view', 'supplier', 'customer', 'transit', 'inventory', 'production'];
DEFINE FIELD OVERWRITE warehouse ON stock_location TYPE option<record<stock_warehouse>>;

DEFINE TABLE OVERWRITE stock_operation_type SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE warehouse ON stock_operation_type TYPE record<stock_warehouse>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON stock_operation_type TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON stock_operation_type TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE kind ON stock_operation_type TYPE string
    ASSERT $value IN ['receipt', 'delivery', 'internal', 'manufacturing'];
DEFINE FIELD OVERWRITE sequence ON stock_operation_type TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE source ON stock_operation_type TYPE option<record<stock_location>>;
DEFINE FIELD OVERWRITE destination ON stock_operation_type TYPE option<record<stock_location>>;
DEFINE INDEX OVERWRITE stock_operation_type_code ON stock_operation_type FIELDS warehouse, code UNIQUE;

-- stock, schema version 18 (spec 181): routes, the rules on them, a
-- procurement request, and a picking that can be validated short.
--
-- A procurement stays here. Stock does not depend on purchase or
-- manufacturing, so a make-to-order sale stores a request of that kind
-- rather than a row in either of those modules.
DEFINE TABLE OVERWRITE stock_route SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE warehouse ON stock_route TYPE record<stock_warehouse>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON stock_route TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON stock_route TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE sequence ON stock_route TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE stock_route_code ON stock_route FIELDS warehouse, code UNIQUE;

DEFINE TABLE OVERWRITE stock_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE route ON stock_rule TYPE record<stock_route>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sequence ON stock_rule TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE action ON stock_rule TYPE string
    ASSERT $value IN ['pull', 'push', 'pull_push'];
DEFINE FIELD OVERWRITE procure ON stock_rule TYPE string
    ASSERT $value IN ['stock', 'mto', 'mixed'];
DEFINE FIELD OVERWRITE operation ON stock_rule TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE source ON stock_rule TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE destination ON stock_rule TYPE string
    ASSERT string::len($value) > 0;
DEFINE INDEX OVERWRITE stock_rule_order ON stock_rule FIELDS route, sequence UNIQUE;

-- How a product is supplied when a rule does not simply take it from the
-- shelf. Absent means from stock, which is what every product already did.
DEFINE FIELD OVERWRITE supply ON stock_item TYPE option<string>
    ASSERT $value = NONE OR $value IN ['stock', 'purchase', 'manufacture'];

DEFINE TABLE OVERWRITE stock_procurement SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON stock_procurement TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON stock_procurement TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE kind ON stock_procurement TYPE string
    ASSERT $value IN ['purchase', 'manufacture', 'move', 'dropship'];
DEFINE FIELD OVERWRITE origin ON stock_procurement TYPE string;
DEFINE FIELD OVERWRITE state ON stock_procurement TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE warehouse ON stock_procurement TYPE option<record<stock_warehouse>>;
DEFINE INDEX OVERWRITE stock_procurement_origin ON stock_procurement FIELDS origin;

DEFINE TABLE OVERWRITE stock_picking SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The warehouse's company (spec 189). A row written before the field reads
-- as `company:the`. The recompute fills one that already names a warehouse.
DEFINE FIELD OVERWRITE company ON stock_picking TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON stock_picking TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_picking_code ON stock_picking FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE origin ON stock_picking TYPE string;
DEFINE FIELD OVERWRITE sequence ON stock_picking TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE operation ON stock_picking TYPE string;
DEFINE FIELD OVERWRITE source ON stock_picking TYPE string;
DEFINE FIELD OVERWRITE destination ON stock_picking TYPE string;
DEFINE FIELD OVERWRITE state ON stock_picking TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE backorder_of ON stock_picking TYPE option<record<stock_picking>>;
DEFINE FIELD OVERWRITE warehouse ON stock_picking TYPE option<record<stock_warehouse>>;
DEFINE INDEX OVERWRITE stock_picking_origin ON stock_picking FIELDS origin, sequence;

DEFINE TABLE OVERWRITE stock_picking_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE picking ON stock_picking_line TYPE record<stock_picking>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON stock_picking_line TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON stock_picking_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE done ON stock_picking_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE INDEX OVERWRITE stock_picking_line_of ON stock_picking_line FIELDS picking;

-- stock, schema version 19 (spec 181, slice 4): putaway and storage categories.
--
-- A storage category is a capacity a shelf may hold, in units of whatever
-- sits there. A putaway rule sends one product, or every product of one
-- category, to a shelf inside the place a receipt was headed. A product
-- rule wins over a category rule. A shelf that cannot take the quantity is
-- skipped, and with nowhere to go the goods stay where the route sent them.
DEFINE TABLE OVERWRITE stock_storage_category SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON stock_storage_category TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON stock_storage_category VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE stock_storage_category_name ON stock_storage_category FIELDS name_key UNIQUE;
-- None is no limit. Zero holds nothing.
DEFINE FIELD OVERWRITE max_qty ON stock_storage_category TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;

DEFINE FIELD OVERWRITE storage_category ON stock_location TYPE option<record<stock_storage_category>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE TABLE OVERWRITE stock_putaway_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON stock_putaway_rule TYPE option<record<product>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE category ON stock_putaway_rule TYPE option<record<product_category>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE location ON stock_putaway_rule TYPE record<stock_location>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sequence ON stock_putaway_rule TYPE int DEFAULT 1
    ASSERT $value >= 1;
DEFINE INDEX OVERWRITE stock_putaway_product ON stock_putaway_rule FIELDS product;
DEFINE INDEX OVERWRITE stock_putaway_category ON stock_putaway_rule FIELDS category;
DEFINE EVENT OVERWRITE stock_putaway_is_one_and_a_shelf ON TABLE stock_putaway_rule
    WHEN $event != "DELETE"
    THEN {
        IF ($after.product = NONE AND $after.category = NONE)
           OR ($after.product != NONE AND $after.category != NONE) {
            THROW '{"code":"stock.putaway_one","field":"product"}';
        };
        IF $after.location.kind != 'internal' {
            THROW '{"code":"stock.putaway_shelf","field":"location"}';
        };
    };

-- stock, schema version 20 (spec 181, slice 5): how a shelf gives its lots out.
--
-- Absent keeps the pick list's own order, which is the soonest expiry first.
-- `fifo` opens the oldest lot, `fefo` the one that expires first, `closest`
-- the shelf whose path comes first. A category's own strategy, added on
-- `product_category`, wins over this one.
DEFINE FIELD OVERWRITE removal ON stock_location TYPE option<string>
    ASSERT $value = NONE OR $value IN ['fifo', 'fefo', 'closest'];

-- stock, schema version 21 (spec 181, slice 6): packages.
--
-- A package type is a box or a pallet, with a size in millimetres and the
-- most it may weigh, in grams. A package sits on one shelf and names what is
-- in it. Moving the package moves those lines through the ordinary ledger,
-- so the shelves and the package stay the same story. The SSCC is eighteen
-- digits: extension digit 0, this workspace's own serial on sixteen digits,
-- and the GS1 check digit. There is no company prefix in it.
DEFINE TABLE OVERWRITE stock_package_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON stock_package_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON stock_package_type VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE stock_package_type_name ON stock_package_type FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE kind ON stock_package_type TYPE string
    ASSERT $value IN ['box', 'pallet'];
DEFINE FIELD OVERWRITE length_mm ON stock_package_type TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE width_mm ON stock_package_type TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE height_mm ON stock_package_type TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE max_weight_g ON stock_package_type TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;

DEFINE TABLE OVERWRITE stock_package SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON stock_package TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE code_key ON stock_package VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE stock_package_code ON stock_package FIELDS code_key UNIQUE;
-- The workspace serial the SSCC is built from. Sixteen digits at most.
DEFINE FIELD OVERWRITE serial ON stock_package TYPE int
    ASSERT $value >= 0 AND $value < 10000000000000000;
DEFINE INDEX OVERWRITE stock_package_serial ON stock_package FIELDS serial UNIQUE;
DEFINE FIELD OVERWRITE sscc ON stock_package TYPE string
    ASSERT string::len($value) = 18;
DEFINE FIELD OVERWRITE package_type ON stock_package TYPE option<record<stock_package_type>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE location ON stock_package TYPE record<stock_location>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE version ON stock_package TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE stock_package_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE package ON stock_package_line TYPE record<stock_package>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON stock_package_line TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sku ON stock_package_line TYPE string;
DEFINE FIELD OVERWRITE lot ON stock_package_line TYPE option<record<stock_lot>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE qty ON stock_package_line TYPE decimal
    ASSERT $value > 0dec;
DEFINE INDEX OVERWRITE stock_package_line_package ON stock_package_line FIELDS package;

-- stock, schema version 22 (gap list C, task 11): min and max.
--
-- Below the minimum, replenishment proposes enough to reach the maximum.
-- One rule per product and company. Planning reads it and tops its own
-- proposal up.
DEFINE TABLE OVERWRITE stock_reorder_rule SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON stock_reorder_rule TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE product ON stock_reorder_rule TYPE record<product>
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE stock_reorder_rule_product ON stock_reorder_rule
    FIELDS company, product UNIQUE;
DEFINE FIELD OVERWRITE min_qty ON stock_reorder_rule TYPE decimal
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE max_qty ON stock_reorder_rule TYPE decimal
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE version ON stock_reorder_rule TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE stock_reorder_rule_max_covers_min ON TABLE stock_reorder_rule
    WHEN $event != "DELETE" AND $after.max_qty < $after.min_qty
    THEN { THROW '{"code":"stock.reorder_max","field":"maxQty"}' };

-- stock, schema version 23 (gap list C, task 21): a kit's components.
--
-- Manufacturing writes these when a phantom bill is the product's. Sales
-- reserves and ships the components, and the kits that left are not the sum
-- of those component quantities.
DEFINE TABLE OVERWRITE stock_kit SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON stock_kit TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE component ON stock_kit TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sku ON stock_kit TYPE string;
DEFINE FIELD OVERWRITE name ON stock_kit TYPE string;
DEFINE FIELD OVERWRITE qty ON stock_kit TYPE decimal
    ASSERT $value > 0dec;
DEFINE INDEX OVERWRITE stock_kit_part ON stock_kit FIELDS product, component UNIQUE;

-- How many kits a delivery line stands for. None means the line's own
-- quantity is what the order line shipped, which is every line written
-- before kits.
DEFINE FIELD OVERWRITE counts ON stock_delivery_line TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value >= 0dec;

-- stock, schema version 25 (gap list C, task 17): a pick list names the
-- vehicle, the driver and the dock, and the load against that vehicle's
-- capacity. The fill is worked out when the list is read.
--
-- stock, schema version 24 (gap list C, task 16): batch and wave picking.
--
-- A batch groups whole transfers for one person. A wave is that same list
-- with one row per product and shelf. Scanning a barcode raises `picked`.
-- The list is done when every row is picked. A transfer already on an open
-- list is not grouped again.
-- stock, schema version 33 (spec 189): a pick list belongs to the company of
-- the transfers it groups. Its lines are reached through it. A row written
-- before the field has none stored, and a read treats that as `company:the`.
-- The value fills on the next write of that row and then stays. This
-- migration does not rewrite a row.
DEFINE TABLE OVERWRITE stock_pick_batch SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON stock_pick_batch TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON stock_pick_batch TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_pick_batch_code ON stock_pick_batch FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE kind ON stock_pick_batch TYPE string
    ASSERT $value IN ['batch', 'wave'];
DEFINE FIELD OVERWRITE responsible ON stock_pick_batch TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON stock_pick_batch TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE version ON stock_pick_batch TYPE int DEFAULT 1;
-- The dispatch: which vehicle, who drives it, which dock. The capacity and
-- the load are what was true when the list was planned, so a later change
-- to the vehicle does not rewrite this trip. The fill is not stored.
DEFINE FIELD OVERWRITE vehicle ON stock_pick_batch TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE driver ON stock_pick_batch TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE dock ON stock_pick_batch TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE capacity_kg ON stock_pick_batch TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE capacity_m3 ON stock_pick_batch TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE load_kg ON stock_pick_batch TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE load_m3 ON stock_pick_batch TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;

DEFINE TABLE OVERWRITE stock_pick_batch_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE batch ON stock_pick_batch_line TYPE record<stock_pick_batch>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_pick_batch_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_pick_batch_line TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sku ON stock_pick_batch_line TYPE string;
DEFINE FIELD OVERWRITE source ON stock_pick_batch_line TYPE string;
DEFINE FIELD OVERWRITE qty ON stock_pick_batch_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE picked ON stock_pick_batch_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE pickings ON stock_pick_batch_line TYPE array<string> DEFAULT [];
DEFINE INDEX OVERWRITE stock_pick_batch_line_batch ON stock_pick_batch_line FIELDS batch;
DEFINE EVENT OVERWRITE stock_pick_batch_line_not_over ON TABLE stock_pick_batch_line
    WHEN $event != "DELETE" AND $after.picked > $after.qty
    THEN { THROW '{"code":"stock.picked_over","field":"picked"}' };

-- stock, schema version 27 (spec 178, C18): a dropship.
--
-- The supplier ships straight to the customer. The procurement's kind is
-- `dropship`, and the ledger's reason is `dropship`. Neither end is a shelf,
-- so the move carries no value and account 153 is not touched.

-- stock, schema version 28 (spec 178, C15): landed costs.
--
-- What it cost to bring goods in — freight, customs, insurance — as a document
-- of its own, spread over the receipt lines it names by quantity, weight, value
-- or equally. The amount and every share are whole minor currency units, and the remainder
-- sits on the last line. Posting adds the shares to the products' running
-- value once and writes one entry due to the books.
-- stock, schema version 32 (spec 189): the document belongs to the company of
-- the receipts it spreads over. Its lines are reached through it. A row
-- written before the field has none stored, and a read treats that as
-- `company:the`. The value fills on the next write of that row and then
-- stays. This migration does not rewrite a row.
DEFINE TABLE OVERWRITE stock_landed_cost SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON stock_landed_cost TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON stock_landed_cost TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE stock_landed_cost_code ON stock_landed_cost FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE kind ON stock_landed_cost TYPE string
    ASSERT $value IN ['freight', 'customs', 'insurance', 'other'];
DEFINE FIELD OVERWRITE method ON stock_landed_cost TYPE string
    ASSERT $value IN ['equal', 'qty', 'weight', 'value'];
-- Whole minor currency units, never a fraction of one.
DEFINE FIELD OVERWRITE amount ON stock_landed_cost TYPE int ASSERT $value > 0;
-- An older posting without a scale keeps its original two decimal places.
-- New postings and their line shares use the recorded currency scale.
DEFINE FIELD OVERWRITE places ON stock_landed_cost TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 4);
DEFINE FIELD OVERWRITE state ON stock_landed_cost TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'posted'];
DEFINE FIELD OVERWRITE day ON stock_landed_cost TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON stock_landed_cost TYPE option<string>;
DEFINE FIELD OVERWRITE by ON stock_landed_cost TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE at ON stock_landed_cost TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE posted_at ON stock_landed_cost TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON stock_landed_cost TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE stock_landed_cost_moves_its_version ON TABLE stock_landed_cost
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"stock.stale","field":"version"}' };
DEFINE EVENT OVERWRITE stock_landed_cost_is_posted_once ON TABLE stock_landed_cost
    WHEN $event = "UPDATE" AND $before.state = 'posted'
    THEN { THROW '{"code":"stock.landed_cost_already_posted"}' };

DEFINE TABLE OVERWRITE stock_landed_cost_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE landed ON stock_landed_cost_line TYPE record<stock_landed_cost>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_landed_cost_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE move ON stock_landed_cost_line TYPE record<stock_move>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON stock_landed_cost_line TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON stock_landed_cost_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE weight_kg ON stock_landed_cost_line TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
-- The line's own cost, as the receipt wrote it: what the value method spreads by.
DEFINE FIELD OVERWRITE base_value ON stock_landed_cost_line TYPE decimal
    ASSERT $value >= 0dec;
-- Its share, in whole minor currency units, filled when the document is posted.
DEFINE FIELD OVERWRITE amount ON stock_landed_cost_line TYPE int DEFAULT 0 ASSERT $value >= 0;
-- The part of it that found none of the product left, or less than none: in
-- cost of sales and not on the stock value. NONE on a line posted before.
DEFINE FIELD OVERWRITE left_already ON stock_landed_cost_line TYPE option<int>;
DEFINE INDEX OVERWRITE stock_landed_cost_line_place ON stock_landed_cost_line FIELDS landed, position UNIQUE;
DEFINE INDEX OVERWRITE stock_landed_cost_line_move ON stock_landed_cost_line FIELDS landed, move UNIQUE;
DEFINE INDEX OVERWRITE stock_landed_cost_line_landed ON stock_landed_cost_line FIELDS landed;
DEFINE INDEX OVERWRITE stock_landed_cost_product ON stock_landed_cost_line FIELDS product;
DEFINE EVENT OVERWRITE stock_landed_cost_line_is_a_drafts ON TABLE stock_landed_cost_line
    WHEN ($event = "CREATE" AND $after.landed.state != 'draft')
         OR ($event = "UPDATE" AND $before.landed.state = 'posted')
         OR $event = "DELETE"
    THEN { THROW '{"code":"stock.landed_cost_not_a_draft"}' };

-- stock, schema version 46: a supplier's bill on the stock value.
--
-- A bill that asks more or less than its receipts were received at moves 153
-- by the difference, so it moves the goods' worth too: one row per billed
-- receipt, `value` what its share added to the running value (`stock_cost`)
-- or took off it, and `left_already` the part the shelf could not carry,
-- which the same transaction sends from 153 to the cost of goods. Written
-- once, with the bill; a day's value reads it as it reads a landed cost.
DEFINE TABLE OVERWRITE stock_value_share SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON stock_value_share TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE product ON stock_value_share TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE variant ON stock_value_share TYPE option<record<product_variant>> READONLY;
-- The bill and the receipt as the books name them, and the supplier's number.
DEFINE FIELD OVERWRITE bill ON stock_value_share TYPE string READONLY;
DEFINE FIELD OVERWRITE document ON stock_value_share TYPE string READONLY;
DEFINE FIELD OVERWRITE reference ON stock_value_share TYPE string READONLY;
-- The day the books put the difference on.
DEFINE FIELD OVERWRITE day ON stock_value_share TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE value ON stock_value_share TYPE decimal READONLY;
DEFINE FIELD OVERWRITE left_already ON stock_value_share TYPE decimal READONLY;
DEFINE FIELD OVERWRITE by ON stock_value_share TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_value_share TYPE datetime DEFAULT time::now() READONLY;
-- A receipt takes one share of a bill.
DEFINE INDEX OVERWRITE stock_value_share_once ON stock_value_share FIELDS bill, document UNIQUE;
DEFINE INDEX OVERWRITE stock_value_share_product ON stock_value_share FIELDS product, at;
DEFINE EVENT OVERWRITE stock_value_share_is_written_once ON TABLE stock_value_share
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.cost_is_derived"}' };

-- stock, schema version 29 (spec 178, A35): a carrier's delivery price.
--
-- One kind: a fixed fee, bands by weight in grams, bands by amount in whole
-- minor currency units, or free once the goods pass an amount. The fee is whole minor currency units. The
-- line on the order is written once and moved while the order is a draft.
DEFINE TABLE OVERWRITE stock_carrier_band SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE carrier ON stock_carrier_band TYPE record<stock_carrier>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_carrier_band TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE kind ON stock_carrier_band TYPE string
    ASSERT $value IN ['fixed', 'weight', 'amount', 'free'];
-- Grams for weight bands, hundredths of the major unit for money thresholds.
DEFINE FIELD OVERWRITE from_value ON stock_carrier_band TYPE int ASSERT $value >= 0;
-- Hundredths of the major unit in every currency, including JPY and KWD.
DEFINE FIELD OVERWRITE fee_kurus ON stock_carrier_band TYPE int ASSERT $value >= 0;
DEFINE INDEX OVERWRITE stock_carrier_band_place ON stock_carrier_band FIELDS carrier, position UNIQUE;

-- stock, schema version 34 (spec 197): a package inside a package, and whether
-- a shelf of a storage category may take a new product.
--
-- `parent_package` is none until a package is put inside another. Moving the
-- outer package moves the inner ones with it. `allow_new` is mixed unless an
-- admin says the shelf must be empty, or must already hold only this product.
-- A category written before the field is mixed, so a shelf already in use
-- does not start refusing receipts. These definitions sit above `-- recompute`:
-- a workspace being born skips everything under that line.
-- A package may name another package. The action refuses a package inside
-- itself; the field only stores the link.
DEFINE FIELD OVERWRITE parent_package ON stock_package TYPE option<record<stock_package>>;
DEFINE FIELD OVERWRITE allow_new ON stock_storage_category TYPE string DEFAULT 'mixed'
    ASSERT $value IN ['empty', 'same', 'mixed'];

-- A category is shared. Its rule changes for all its shelves together.
-- Only their private guard keys move, never stock or shelf edit versions.
DEFINE INDEX OVERWRITE stock_location_storage ON stock_location FIELDS storage_category;
DEFINE EVENT OVERWRITE stock_rule_claims_shelves ON TABLE stock_storage_category
    WHEN $event = "UPDATE" AND $before.allow_new != $after.allow_new
    THEN {
        FOR $slot IN 0..128 {
            UPSERT type::record('stock_shelf_guard', [$after.id, $slot]) SET at = time::now();
        };
    };
DEFINE EVENT OVERWRITE stock_shelf_changes_category ON TABLE stock_location
    WHEN $event = "UPDATE" AND $before.storage_category != $after.storage_category
    THEN {
        UPSERT type::record('stock_shelf_guard', record::id($after.id)) SET at = time::now();
        FOR $slot IN 0..128 {
            UPSERT type::record('stock_shelf_guard', [$after.id, $slot]) SET at = time::now();
        };
    };

-- recompute
--
-- `key` arrived after the first rows did. Any write of a row computes it, and
-- `qty = qty` is the smallest write there is; the `WHERE` keeps an edit anywhere
-- else in this file from touching a row that already has one.
-- One transaction for everything below: a refusal leaves no half-run backfill
-- behind, and the file is offered again on the next boot.
BEGIN TRANSACTION;
UPDATE stock_on_hand SET qty = qty WHERE key = NONE;
-- An older build's guard kept a shelf's row under `[product, lot, place]`;
-- this one names `[product, variant, lot, place]` and the owner when there is
-- one. Left alone, the old row stayed beside the one the next move wrote, and
-- every total counted the shelf twice. Once, and only while such a row exists:
-- each is deleted and the row its keys name written with the ledger's own sum
-- for them, so a figure on either row is never added to the other. The
-- marker lets the DELETE through `stock_on_hand_is_the_guards_to_write`
-- for a row whose id its keys do not name, and for nothing else.
LET $fold_on_hand = array::len(
    SELECT VALUE id FROM stock_on_hand
    WHERE id != type::record('stock_on_hand',
        IF owner = NONE THEN [product, variant, lot, location]
        ELSE [product, variant, lot, location, owner] END)
    LIMIT 1
) > 0;
IF $fold_on_hand {
    CREATE stock_rebuild:on_hand;
    LET $strays = SELECT id, product, variant, lot, location, owner FROM stock_on_hand
        WHERE id != type::record('stock_on_hand',
            IF owner = NONE THEN [product, variant, lot, location]
            ELSE [product, variant, lot, location, owner] END);
    FOR $r IN $strays {
        DELETE stock_on_hand WHERE id = $r.id;
        LET $parts = IF $r.owner = NONE THEN
            [$r.product, $r.variant, $r.lot, $r.location]
        ELSE
            [$r.product, $r.variant, $r.lot, $r.location, $r.owner]
        END;
        LET $sum = (SELECT VALUE math::sum(qty) FROM stock_move
                    WHERE product = $r.product
                          AND variant = $r.variant
                          AND lot = $r.lot
                          AND location = $r.location
                          AND owner = $r.owner
                    GROUP ALL)[0] ?? 0dec;
        UPSERT type::record('stock_on_hand', $parts)
            SET product = $r.product, variant = $r.variant, lot = $r.lot,
                location = $r.location, owner = $r.owner, qty = $sum, at = time::now();
    };
    DELETE stock_rebuild:on_hand;
};
-- The running rows written before spec 199 mixed every company. Rebuild both
-- derived tables once from the append-only moves, whose warehouse carries the
-- company. One transaction (opened above) does the zeroing and the rebuild, so
-- a stop leaves the old totals for the next boot instead of a zero. The
-- event cannot see a transaction's LET in 4.1. The marker is created and
-- deleted in this transaction, invisible to any other writer. Later
-- migrations only catch up a move that has no valuation line yet.
LET $rebuild_company_cost = array::len(
    SELECT VALUE id FROM stock_cost WHERE company = NONE LIMIT 1
) > 0;
IF $rebuild_company_cost {
    CREATE stock_rebuild:cost;
    UPDATE stock_cost SET company = type::record('company', 'the'),
        qty = 0dec, value = 0dec, unvalued = 0dec
    WHERE company = NONE;
};
-- The moves written before their cost was kept (spec 079), costed in the
-- order they happened; nothing at all once every line has its cost.
FOR $m IN (SELECT * FROM stock_move
           WHERE location.kind = 'internal'
             AND owner = NONE
             AND ($rebuild_company_cost = true OR
                  { LET $move = $this.id;
                    count(SELECT VALUE id FROM stock_move_cost WHERE move = $move) = 0 })
           ORDER BY at, id) {
        LET $beside = NONE;
        LET $undone = NONE;
        -- a line costed: begin
        LET $company = $m.company ?? type::record('company', 'the');
        LET $cost_key = record::id($m.variant ?? $m.product);
        LET $stored_cost_key = IF record::id($company) = 'the' THEN $cost_key
                               ELSE $cost_key + ':' + record::id($company) END;
        LET $c = type::record('stock_cost', $stored_cost_key);
        LET $q = $c.qty ?? 0dec;
        LET $v = $c.value ?? 0dec;
        -- No average while all there is carries no price: unknown, not free.
        -- Below zero there is one where the shelf carries a value: what it
        -- owes, by how many it is short. Goods with no price of their own
        -- come in at it, and what the count finds is worth what was missing.
        LET $average = IF $q > ($c.unvalued ?? 0dec) OR ($q < 0dec AND $v < 0dec)
                       THEN $v / $q ELSE NONE END;
        -- A supplier credit keeps its face value on the movement. Only
        -- stock still on hand can carry it. The rest adjusts cost of sales.
        -- On the final issue the written cost must include the division
        -- remainder too. The day report sums costs, not closing balances.
        -- Goods moved from one shelf to another take back what their arriving
        -- line brought, where that line found nothing or less on hand.
        LET $moved = IF $beside != NONE AND $q + $m.qty <= 0dec
                     THEN 0dec - $beside
                     ELSE IF ($q > 0dec OR $average != NONE)
                         AND $q + $m.qty = 0dec AND $m.value = NONE
                     THEN 0dec - $v
                     ELSE IF $m.reason = 'return' AND $m.qty < 0dec AND $m.value != NONE
                         AND $q > 0dec AND ($q + $m.qty = 0dec OR $v + $m.value < 0dec)
                     THEN 0dec - $v
                     ELSE IF $m.value != NONE THEN <decimal>$m.value
                     ELSE IF $average != NONE THEN $m.qty * $average
                     ELSE 0dec END;
        LET $unpriced = IF $m.value = NONE AND $average = NONE AND $m.qty > 0dec
                        THEN $m.qty ELSE 0dec END;
        LET $nq = $q + $m.qty;
        -- Goods that come with a price of their own onto a product below zero
        -- first settle what was sold before they came. What is missing is how
        -- many it is short, less those on their way between two shelves: they
        -- are not sold. The goods that cover it were carried at the average
        -- and cost their own price, and the difference is cost of sales. What
        -- is left above zero is worth its own price, and what is still
        -- missing keeps the average it had.
        LET $missing = IF $q < 0dec AND $m.qty > 0dec AND $m.value != NONE {
            LET $item = $m.product;
            LET $size = $m.variant;
            LET $until = $m.at;
            0dec - $q - <decimal>math::sum((SELECT VALUE qty FROM stock_move
                WHERE product = $item AND variant = $size AND owner = NONE
                  AND location.kind = 'transit' AND at <= $until
                  AND (company ?? type::record('company', 'the')) = $company))
        } ELSE { 0dec };
        -- A late sale undone is not new goods. What nothing has covered of it
        -- is missing no more and brings back what it took. The rest is there,
        -- and like any goods it first covers what else is missing.
        LET $fresh = IF $undone = NONE THEN $m.qty ELSE <decimal>$undone.there END;
        LET $fresh_value = IF $undone = NONE THEN <decimal>($m.value ?? 0dec)
                           ELSE <decimal>$undone.there_value END;
        LET $own = $m.qty - $fresh;
        LET $own_value = <decimal>($m.value ?? 0dec) - $fresh_value;
        LET $spared = IF $missing <= 0dec THEN 0dec
                      ELSE IF $own < $missing THEN $own ELSE $missing END;
        LET $covered = IF $missing <= 0dec THEN 0dec
                       ELSE IF $fresh < $missing - $spared THEN $fresh
                       ELSE $missing - $spared END;
        LET $short = $q + $spared;
        -- What is still missing keeps its average, and no value stays on
        -- goods that are not there.
        LET $short_value = IF $missing > 0dec AND $own >= $missing THEN $short * $v / $q
                           ELSE $v + $own_value END;
        LET $nv = IF $missing > 0dec
                  THEN (IF $covered > 0dec
                            THEN ($short + $covered) * $short_value / $short
                            ELSE $short_value END)
                      + (IF $own > $spared
                            THEN ($own - $spared) * $own_value / $own ELSE 0dec END)
                      + (IF $fresh > $covered
                            THEN ($fresh - $covered) * $fresh_value / $fresh ELSE 0dec END)
                  ELSE $v + $moved END;
        LET $settled = IF $missing > 0dec AND $v + $moved != $nv
                       THEN $v + $moved - $nv ELSE NONE END;
        LET $left_unpriced = IF $nq <= 0dec THEN 0dec
                             ELSE ($c.unvalued ?? 0dec) + $unpriced END;
        UPSERT type::record('stock_cost', $stored_cost_key)
        SET company = $company, product = $m.product, variant = $m.variant,
            qty = $nq, value = $nv, unvalued = $left_unpriced;
        LET $move_id = $m.id;
        FOR $row IN (SELECT VALUE id FROM stock_move_cost WHERE move = $move_id) {
            DELETE type::record('stock_move_cost', record::id($row));
        };
        CREATE stock_move_cost SET move = $m.id, product = $m.product, variant = $m.variant,
            location = $m.location,
            company = $company,
            reason = $m.reason, reference = $m.reference, qty = $m.qty, value = $moved,
            settled = $settled,
            covered = IF $covered > 0dec THEN $covered ELSE NONE END,
            undoes = IF $undone = NONE THEN NONE
                     ELSE type::record('stock_move', $undone.line) END,
            freed = $undone.freed, freed_value = $undone.freed_value,
            there = $undone.there, there_value = $undone.there_value,
            on_hand_qty = $nq, on_hand_value = $nv, unvalued = $left_unpriced,
            average = IF $nq > $left_unpriced OR ($nq < 0dec AND $nv < 0dec)
                      THEN $nv / $nq
                      ELSE IF $nq <= 0dec THEN $average ELSE NONE END,
            at = $m.at, moved_on = $m.moved_on;
        -- a line costed: end
};

IF $rebuild_company_cost {
    DELETE stock_rebuild:cost;
};

-- warehouse (spec 181)
--
-- One default warehouse, "Ana depo". Each place that has none takes its
-- parent's (up to four places up, as far as a path is drawn), and a place that
-- hangs on no warehouse is attached to Ana depo (a shelf
-- under a southern shelf is the south's). A place with no usage takes one
-- from its kind. A second run finds
-- nothing still empty, so it writes nothing: the version event refuses a
-- write that does not move the version, and these updates move it only where
-- the WHERE still matches. The four operation types are created once, by
-- code, over the places the workspace already has.
IF array::len(SELECT VALUE id FROM stock_warehouse WHERE code = 'ANA' LIMIT 1) = 0 {
    CREATE stock_warehouse:ana SET code = 'ANA', name = 'Ana depo',
        company = type::record('company', 'the');
};
-- A customer or production place an older build wrote without the flag is
-- brought to the floor first (the event above `-- recompute`): the
-- warehouse pass below rewrites the row, and the event would refuse that
-- write and stop the upgrade. Writing the flag here takes it out of the
-- filling of missing fields for the whole table, so a place of another kind
-- written without it is given false here; one that has it keeps it. A second
-- run finds none below the floor and none without the flag.
UPDATE stock_location SET
    issues_to_work = IF kind IN ['customer', 'production'] THEN true
                     ELSE issues_to_work ?? false END,
    version = version + 1
WHERE (kind IN ['customer', 'production'] AND issues_to_work != true)
   OR issues_to_work = NONE;
UPDATE stock_location SET
    warehouse = IF warehouse = NONE THEN
                    parent.warehouse ?? parent.parent.warehouse ?? parent.parent.parent.warehouse
                    ?? parent.parent.parent.parent.warehouse ?? stock_warehouse:ana
                ELSE warehouse END,
    usage = IF usage != NONE THEN usage
            ELSE IF kind = 'supplier' THEN 'supplier'
            ELSE IF kind = 'customer' THEN 'customer'
            ELSE IF kind = 'production' THEN 'production'
            ELSE IF kind = 'transit' THEN 'transit'
            ELSE IF kind = 'inventory' OR kind = 'scrap' THEN 'inventory'
            ELSE 'internal' END,
    version = version + 1
WHERE warehouse = NONE OR usage = NONE;
-- The step places (input, quality, packing, output) are not sown here.
-- The first internal place by code is the shelf a job draws from when nobody
-- names one, and an empty dock that sorts before STOCK would be that shelf.
-- Opening a warehouse creates its own five places, under its own code.
LET $ana_stock = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK' LIMIT 1)[0];
LET $ana_supplier = (SELECT VALUE id FROM stock_location WHERE code = 'SUPPLIER' LIMIT 1)[0];
LET $ana_customer = (SELECT VALUE id FROM stock_location WHERE code = 'CUSTOMER' LIMIT 1)[0];
LET $ana_production = (SELECT VALUE id FROM stock_location WHERE code = 'PRODUCTION' LIMIT 1)[0];
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'IN' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'IN', name = 'Receipt',
        kind = 'receipt', sequence = 'ANA/IN', source = $ana_supplier, destination = $ana_stock;
};
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'OUT' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'OUT', name = 'Delivery',
        kind = 'delivery', sequence = 'ANA/OUT', source = $ana_stock, destination = $ana_customer;
};
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'INT' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'INT', name = 'Internal',
        kind = 'internal', sequence = 'ANA/INT', source = $ana_stock, destination = $ana_stock;
};
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'MO' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'MO', name = 'Manufacturing',
        kind = 'manufacturing', sequence = 'ANA/MO', source = $ana_production, destination = $ana_stock;
};
-- A warehouse and a picking written before the company field belong to
-- company:the. A move and a valuation line are append-only, so they are
-- not rewritten: a read treats a missing company as company:the.
UPDATE stock_warehouse SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE stock_picking SET company = warehouse.company ?? type::record('company', 'the')
WHERE company = NONE;
-- A transfer written before the company field belongs to the company of the
-- shelf it leaves, as a new one does.
UPDATE stock_transfer SET company = from_location.warehouse.company ?? type::record('company', 'the')
WHERE company = NONE;
-- A stocktake written before the company field belongs to the company of the
-- shelf it counts, as a new one does; closed and cancelled ones too, which
-- the stock_count_closes_once event lets through for this one change.
UPDATE stock_count SET company = location.warehouse.company ?? type::record('company', 'the'),
    version = (version ?? 1) + 1
WHERE company = NONE;
-- A storage category from before `allow_new` takes a mix, which is what it
-- already did. Left alone once somebody has named a rule.
UPDATE stock_storage_category SET allow_new = 'mixed' WHERE allow_new = NONE;

-- A reservation written before it named a size takes the size its order line
-- names. A line that names the product default size stores none, as a receipt
-- of the default does; a kit row, a row whose line is gone and a row whose
-- size no longer exists stay as they are. The quantity does not move, so the
-- shelf check is not asked, and a second run finds no row without a size to
-- fill.
UPDATE stock_reservation
SET variant = order_line.variant
WHERE variant = NONE
  AND record::exists(order_line)
  AND order_line.variant != NONE
  AND record::exists(order_line.variant)
  AND order_line.variant.combination_key != '';

COMMIT TRANSACTION;
