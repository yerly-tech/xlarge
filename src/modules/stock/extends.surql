-- What this module adds to another module's table.
--
-- Whether a product is kept in batches is a fact about *stock*, not about the
-- product: it changes what a move must name and what a shortage is checked
-- against, and `products` has no opinion on either. So it lives here, added to
-- `product` without editing the module that owns it.
--
-- Prefixed with this module's key, which is the rule two modules extending one
-- table live by: `DEFINE FIELD OVERWRITE` over a field that already exists
-- raises no error and the last definition wins, so an unprefixed `lot_tracked`
-- would be a name the next module could take without anybody noticing.
--
-- False by default, because most things are not batches and a product that
-- became lot-tracked by arriving would refuse every move that did not name one.
DEFINE FIELD OVERWRITE stock_lot_tracked ON product TYPE bool DEFAULT false;

-- How a category's products give their lots out (spec 181, slice 5). Absent
-- leaves the decision to the shelf. The name is prefixed: this is stock's
-- field on a table products owns.
DEFINE FIELD OVERWRITE stock_removal ON product_category TYPE option<string>
    ASSERT $value = NONE OR $value IN ['fifo', 'fefo', 'closest'];

-- Kept by serial number (spec 093): each unit its own serial, which is a lot
-- of one. A serial-kept product is kept in batches too.
DEFINE FIELD OVERWRITE stock_serial_tracked ON product TYPE bool DEFAULT false;

-- Once anything has moved, the unit is frozen.
--
-- A stored quantity is a bare number: `40` in the ledger means forty of
-- whatever the product was counted in **at the time**, and nothing in the row
-- says which. Change the product from kilograms to grams afterwards and every
-- line already written is silently reinterpreted — a thousandfold error, in
-- both directions, across the whole history, with no wrong value anywhere to
-- find. The previous system held this with a trigger for the same reason and
-- fired it only on a real change of unit, which is what `WHEN` does here.
--
-- Everything else about the product stays editable: a name, a barcode, a
-- customs code carry no arithmetic. This is why the rule is about the unit
-- alone and not about the product being "in use".
--
-- Under two writers at once — the contract asks every cross-module rule to name
-- the key both sides write, or to say why the order cannot matter — this is the
-- second kind. The event reads the ledger and writes no key a move writes, so
-- a unit change and the product's very first move can both commit. But the
-- outcome is one of the two orders the rule already allows: the unit changed,
-- then the first move was recorded in the new unit. What the rule protects is
-- every line that existed **before** the change, and in that race there was
-- none. The one hazard left — a screen that showed kilograms while somebody
-- switched to grams — exists without any concurrency, and is a screen's to
-- solve by carrying the unit it showed, not this event's. Writing a shared
-- per-product key here would make every move of a product collide with every
-- other across all its places, for no rule it would make any truer.
--
-- A move counted in another unit changes that argument, and so does a
-- stocktake difference waiting for its approval: the number is converted into
-- the unit the product had when it was read. So the move carries that unit,
-- and its write — and the approval's — refuses a product whose unit is no
-- longer it (`stock.unit_changed`). That closes the long window, a request
-- that waits days. What is left is a first-ever move and a unit change
-- committing in the same instant, each reading the other's old state; the
-- move's check is a read and does not collide with the product's write. It is
-- accepted, because choosing a product's unit is a set-up act done before its
-- first receipt, and it is written here so nobody takes the check for a lock.
--
-- It lives here because it is a fact about *stock* — `products` has no ledger
-- and cannot know whether anything has moved — and a rule one module declares
-- on another's table survives that owner's next schema version, measured in
-- `src/platform/tests/extension_points.rs`.
DEFINE EVENT OVERWRITE stock_product_unit_is_frozen_once_it_has_moved ON TABLE product
    WHEN $event = "UPDATE" AND $after.unit != $before.unit
    THEN {
        LET $product = $after.id;
        LET $moved = (SELECT count() AS n FROM stock_move
                      WHERE product = $product GROUP ALL)[0].n ?? 0;
        IF $moved > 0 {
            THROW '{"code":"stock.unit_is_frozen_once_it_has_moved","field":"unit"}'
        };
    };

-- Whether a product is kept in batches is decided before anything of it moves.
--
-- Turned on after stock arrived without batches, that stock would be in no
-- batch an issue could name, and a batch-kept product refuses a move that
-- names none; turned off, the batches would be stock no move could reach. The
-- same shape as the unit above, for the same reason: a row already written
-- would be reinterpreted by a later change. The flag had no door until
-- 2026-09-19 (`stock.keep_in_batches`), so nothing could change it but a raw
-- query, which this now refuses too.
--
-- Under two writers — the product's first move and the flag changing at the
-- same moment — this is the unit's argument again: the event reads the ledger
-- and writes no key a move writes, so both can commit, and the first move is
-- judged by whichever flag it read. What the rule protects is every line that
-- existed before the change, and in that race there was none. Deciding
-- batches is a set-up act, done before a product is first received.
DEFINE EVENT OVERWRITE stock_batches_are_decided_before_the_first_move ON TABLE product
    WHEN $event = "UPDATE" AND $after.stock_lot_tracked != ($before.stock_lot_tracked ?? false)
    THEN {
        LET $product = $after.id;
        LET $moved = (SELECT count() AS n FROM stock_move
                      WHERE product = $product GROUP ALL)[0].n ?? 0;
        IF $moved > 0 {
            THROW '{"code":"stock.batches_are_decided_before_the_first_move","field":"batches"}'
        };
    };

-- Serial keeping is turned on only where every unit already has its serial:
-- no stock on a shelf outside a lot, and no lot with more than one on it
-- (spec 093). A product kept by serial is kept in batches.
DEFINE EVENT OVERWRITE stock_serials_only_over_units_on_serials ON TABLE product
    WHEN $event = "UPDATE" AND $after.stock_serial_tracked = true AND ($before.stock_serial_tracked ?? false) != true
    THEN {
        IF $after.stock_lot_tracked != true {
            THROW '{"code":"stock.serials_need_batches","field":"serials"}'
        };
        LET $product = $after.id;
        LET $loose = (SELECT VALUE qty FROM stock_on_hand
                      WHERE product = $product AND location.kind = 'internal'
                        AND qty != 0dec AND (lot = NONE OR qty > 1dec OR qty < 0dec));
        IF array::len($loose) > 0 {
            THROW '{"code":"stock.serials_need_units_on_serials","field":"serials"}'
        };
    };
