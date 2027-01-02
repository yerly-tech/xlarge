-- pos, schema version 14 (spec 178, A46, A47, A50, A51, A52, A53; spec 200): a till's session and
-- the Z report written when it closes; split payments, discounts and quick
-- keys; the cashier whose PIN signs in to it; an offline queue flushed once;
-- the customer display of the till's current sale; and a pay link for the
-- order total, which closes the sale only when that payment is paid.
--
-- A sale is a draft while its lines are written, then completed in one step:
-- numbered from the workspace's gapless series, its goods off the till's
-- shelf (stock's guard refuses a shelf going below zero, and the sale is
-- undone with it), and the books told its revenue, its VAT and its money.
-- A completed sale is never edited; a reversal takes it back. Its totals are
-- worked out from its lines whenever they are read (contract rule 3).

-- pos, schema version 13 (spec 189, spec 198): a till belongs to one company.
-- Its sessions and its sales follow that till. A row written before the field
-- reads as `company:the`. The backfill moves the version, and a completed
-- sale still cannot change its money or its state except by a reversal.
-- A till from before the discount limit, and a sale from before the loyalty
-- amount and the tip, store none for those; the value clause writes nought
-- on the backfill, because a bare default does not. A line's guest flags stay
-- absent: writing them would change the sold lines, which a completed sale
-- refuses.
DEFINE TABLE OVERWRITE pos_till SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this till belongs to (spec 189). A row written before the
-- field reads as `company:the`. The value is set when the till is opened
-- and then stays.
DEFINE FIELD OVERWRITE company ON pos_till TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE name ON pos_till TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 100;
DEFINE FIELD OVERWRITE name_key ON pos_till VALUE fn::fold_key(name);
-- The shelf's code, as stock keeps it: a till sells from one internal place.
DEFINE FIELD OVERWRITE shelf ON pos_till TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE active ON pos_till TYPE bool DEFAULT true;
-- The most per cent discount a cashier may give here without a manager's yes
-- (spec 178, A47). Nought until the owner sets it. A till written before the
-- field has none, and the company backfill must still be able to write the
-- row (spec 198): the value clause turns that none into nought.
DEFINE FIELD OVERWRITE discount_limit ON pos_till TYPE decimal DEFAULT 0dec
    VALUE $value ?? 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
-- The percent the discount button starts at (spec 196). Nought means the
-- cashier types the percent. A till written before the field has none, and
-- the company backfill must still be able to write the row (spec 198): the
-- value clause turns that none into nought, the way the discount limit does.
DEFINE FIELD OVERWRITE discount_percent ON pos_till TYPE decimal DEFAULT 0dec
    VALUE $value ?? 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
-- The product a receipt discount is booked to (spec 196). Absent until named.
DEFINE FIELD OVERWRITE discount_product ON pos_till TYPE option<record<product>>
    ASSERT $value = NONE OR record::exists($value);
-- The SMS a completed receipt sends (spec 196). Placeholders are {code},
-- {amount}, {currency} and {till}. Absent keeps the plain receipt line.
DEFINE FIELD OVERWRITE sms_template ON pos_till TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE created_at ON pos_till TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON pos_till TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_till_name ON pos_till FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE pos_till_version_moves ON TABLE pos_till
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };

-- A cashier's PIN (spec 178, A50): four to six digits, kept only as an argon2
-- hash, with five wrong tries locking it for fifteen minutes. A secret table:
-- no alert rule reads it and no screen does either.
DEFINE TABLE OVERWRITE pos_cashier SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE user ON pos_cashier TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE pin_hash ON pos_cashier TYPE option<string>
    ASSERT $value = NONE OR string::starts_with($value, '$argon2');
DEFINE FIELD OVERWRITE failed_attempts ON pos_cashier TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE locked_until ON pos_cashier TYPE option<datetime>;
DEFINE FIELD OVERWRITE set_at ON pos_cashier TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE pos_cashier_user ON pos_cashier FIELDS user UNIQUE;

-- ───────────────────────────── the session (A46) ─────────────────────────────
--
-- A till is open for a session: opened with the cash counted into its drawer,
-- the sales of that shift belong to it, and closed with the cash counted out.
-- The difference between the counted and the expected cash is posted once, and
-- the Z report written at the close is kept. One open session per till.
DEFINE TABLE OVERWRITE pos_session SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The till's company (spec 189). A session follows the till it was opened
-- on. A row written before the field reads as `company:the`.
DEFINE FIELD OVERWRITE company ON pos_session TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE till ON pos_session TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE opened_by ON pos_session TYPE record<app_user> READONLY
    ASSERT record::exists($value);
-- The cashier whose PIN signed in to this session (spec 178, A50).
DEFINE FIELD OVERWRITE cashier ON pos_session TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE opening_cash ON pos_session TYPE decimal
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE opened_at ON pos_session TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE state ON pos_session TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed'];
DEFINE FIELD OVERWRITE closed_by ON pos_session TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
-- Business clock for offline receipts. closed_at remains the database
-- ordering point used by deferred pay links.
DEFINE FIELD OVERWRITE counted_at ON pos_session TYPE option<datetime>;
DEFINE FIELD OVERWRITE closed_at ON pos_session TYPE option<datetime>;
DEFINE FIELD OVERWRITE counted_cash ON pos_session TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
-- Cash paid from this drawer on returns of another session's late sales.
DEFINE FIELD OVERWRITE refunded_cash ON pos_session TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE expected_cash ON pos_session TYPE option<decimal>;
-- Positive is over, negative short.
DEFINE FIELD OVERWRITE difference ON pos_session TYPE option<decimal>;
DEFINE FIELD OVERWRITE receipts ON pos_session TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE first_code ON pos_session TYPE option<string>;
DEFINE FIELD OVERWRITE last_code ON pos_session TYPE option<string>;
DEFINE FIELD OVERWRITE version ON pos_session TYPE int DEFAULT 1;
-- One open session per till (ADR 0014, idiom 10): the till while open, NONE
-- after, under a unique index that ignores NONE.
DEFINE FIELD OVERWRITE open_key ON pos_session
    VALUE IF (state ?? 'open') = 'open' THEN till ELSE NONE END;
DEFINE INDEX OVERWRITE pos_session_one_open ON pos_session FIELDS open_key UNIQUE;
DEFINE INDEX OVERWRITE pos_session_till ON pos_session FIELDS till, opened_at;
DEFINE EVENT OVERWRITE pos_session_version_moves ON TABLE pos_session
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };
-- A closed session is final: its counted cash and its Z report never change.
DEFINE EVENT OVERWRITE pos_session_closed_is_final ON TABLE pos_session
    WHEN $event = "UPDATE" AND $before.state = 'closed'
    THEN { THROW '{"code":"pos.session_closed"}' };
DEFINE EVENT OVERWRITE pos_session_is_kept ON TABLE pos_session
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"pos.kept"}' };

-- A single writer per counted session, even when several queues arrive
-- together. Its cash is separate from the signed count and the Z report.
DEFINE TABLE OVERWRITE pos_late_cash SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON pos_late_cash TYPE record<company> READONLY;
DEFINE FIELD OVERWRITE cash ON pos_late_cash TYPE decimal ASSERT $value >= 0dec;

-- The Z report: totals by payment method and by VAT rate, the number of
-- receipts, the first and last receipt number. Written by the close, never
-- changed afterwards.
DEFINE TABLE OVERWRITE pos_z SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE session_id ON pos_z TYPE record<pos_session> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE till ON pos_z TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE closed_by ON pos_z TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE closed_at ON pos_z TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE receipts ON pos_z TYPE int READONLY ASSERT $value >= 0;
DEFINE FIELD OVERWRITE first_code ON pos_z TYPE option<string>;
DEFINE FIELD OVERWRITE last_code ON pos_z TYPE option<string>;
DEFINE FIELD OVERWRITE opening_cash ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE expected_cash ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE counted_cash ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE difference ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE net ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE vat ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE gross ON pos_z TYPE decimal READONLY;
DEFINE FIELD OVERWRITE currency ON pos_z TYPE string READONLY;
DEFINE FIELD OVERWRITE methods ON pos_z TYPE array<object>;
DEFINE FIELD OVERWRITE methods.*.method ON pos_z TYPE string;
DEFINE FIELD OVERWRITE methods.*.amount ON pos_z TYPE decimal;
DEFINE FIELD OVERWRITE rates ON pos_z TYPE array<object>;
DEFINE FIELD OVERWRITE rates.*.rate ON pos_z TYPE decimal;
DEFINE FIELD OVERWRITE rates.*.net ON pos_z TYPE decimal;
DEFINE FIELD OVERWRITE rates.*.vat ON pos_z TYPE decimal;
DEFINE INDEX OVERWRITE pos_z_one_per_session ON pos_z FIELDS session_id UNIQUE;
DEFINE EVENT OVERWRITE pos_z_is_kept ON TABLE pos_z
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"pos.z_is_kept"}' };

-- A till's quick keys: the products it shows as buttons (spec 178, A47).
DEFINE TABLE OVERWRITE pos_quick_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE till ON pos_quick_key TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON pos_quick_key TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON pos_quick_key TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE created_at ON pos_quick_key TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE pos_quick_key_once ON pos_quick_key FIELDS till, product UNIQUE;

-- ─────────────────────────── the restaurant floor (A51) ───────────────────────────

-- A floor plan: the room the tables are drawn in.
DEFINE TABLE OVERWRITE pos_floor SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON pos_floor TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 100;
DEFINE FIELD OVERWRITE name_key ON pos_floor VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE active ON pos_floor TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_at ON pos_floor TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON pos_floor TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_floor_name ON pos_floor FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE pos_floor_version_moves ON TABLE pos_floor
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };

-- A table: the floor it stands on and the till that serves it (spec 178, A51).
-- One open order per table at a time. The QR a guest scans is not a field
-- here: it lives on `pos_menu_code`, which an alert rule cannot read.
DEFINE TABLE OVERWRITE pos_table SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE floor ON pos_table TYPE record<pos_floor> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE till ON pos_table TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON pos_table TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE seats ON pos_table TYPE int DEFAULT 2
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE active ON pos_table TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_at ON pos_table TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON pos_table TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_table_name ON pos_table FIELDS floor, name UNIQUE;
DEFINE EVENT OVERWRITE pos_table_version_moves ON TABLE pos_table
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };

-- The code a table's QR carries (spec 178, A52). A secret table: knowing the
-- code orders for the table, and no alert rule reads it. The code is random
-- and never the table's id.
DEFINE TABLE OVERWRITE pos_menu_code SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE table ON pos_menu_code TYPE record<pos_table> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON pos_menu_code TYPE string READONLY
    ASSERT string::len($value) >= 16 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE pos_menu_code_table ON pos_menu_code FIELDS table UNIQUE;
DEFINE INDEX OVERWRITE pos_menu_code_code ON pos_menu_code FIELDS code UNIQUE;

-- The code a counter kiosk's screen carries (spec 178, pos_self_order). A
-- secret table: knowing the code orders at that till, and no alert rule reads
-- it. There is no table. The code is random and never the till's id.
DEFINE TABLE OVERWRITE pos_kiosk_code SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE till ON pos_kiosk_code TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON pos_kiosk_code TYPE string READONLY
    ASSERT string::len($value) >= 16 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE pos_kiosk_code_till ON pos_kiosk_code FIELDS till UNIQUE;
DEFINE INDEX OVERWRITE pos_kiosk_code_code ON pos_kiosk_code FIELDS code UNIQUE;

-- The next order number a kiosk hands a guest, one row per till. The number
-- is what the guest is told; it is not a secret.
DEFINE TABLE OVERWRITE pos_kiosk_number SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE till ON pos_kiosk_number TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE last ON pos_kiosk_number TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE INDEX OVERWRITE pos_kiosk_number_till ON pos_kiosk_number FIELDS till UNIQUE;

-- A ticket the kitchen reads: the lines of one course, sent together, moving
-- new, preparing, ready and served (spec 178, A51).
DEFINE TABLE OVERWRITE pos_kitchen_ticket SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sale ON pos_kitchen_ticket TYPE record<pos_sale> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE table ON pos_kitchen_ticket TYPE option<record<pos_table>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE course ON pos_kitchen_ticket TYPE string
    ASSERT $value IN ['starter', 'main', 'dessert', 'drink'];
DEFINE FIELD OVERWRITE lines ON pos_kitchen_ticket TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE lines.*.position ON pos_kitchen_ticket TYPE int;
DEFINE FIELD OVERWRITE lines.*.name ON pos_kitchen_ticket TYPE string;
DEFINE FIELD OVERWRITE lines.*.qty ON pos_kitchen_ticket TYPE decimal;
DEFINE FIELD OVERWRITE state ON pos_kitchen_ticket TYPE string DEFAULT 'new'
    ASSERT $value IN ['new', 'preparing', 'ready', 'served', 'cancelled'];
DEFINE FIELD OVERWRITE created_at ON pos_kitchen_ticket TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON pos_kitchen_ticket TYPE datetime
    DEFAULT time::now() VALUE time::now();
DEFINE FIELD OVERWRITE version ON pos_kitchen_ticket TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_ticket_sale ON pos_kitchen_ticket FIELDS sale, created_at;
DEFINE EVENT OVERWRITE pos_ticket_version_moves ON TABLE pos_kitchen_ticket
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };

-- A guest's order from the QR menu or the counter kiosk: no account, and the
-- lines they asked for. A table's order names the table. A kiosk order does
-- not: the guest chose eat-in or take-away and how they pay, and is given an
-- order number. Staff accept it or refuse it (spec 178, A52, pos_self_order).
DEFINE TABLE OVERWRITE pos_guest_order SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE table ON pos_guest_order TYPE option<record<pos_table>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE till ON pos_guest_order TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
-- eat_in or take_away on a kiosk order. A table's QR leaves this empty.
DEFINE FIELD OVERWRITE service ON pos_guest_order TYPE option<string>
    ASSERT $value = NONE OR $value IN ['eat_in', 'take_away'];
-- link (the pay-link QR) or counter (pay at the counter). Empty on a table.
DEFINE FIELD OVERWRITE pay_how ON pos_guest_order TYPE option<string>
    ASSERT $value = NONE OR $value IN ['link', 'counter'];
DEFINE FIELD OVERWRITE order_number ON pos_guest_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 12);
-- The pay link and the payment it belongs to, when the guest chose the link.
DEFINE FIELD OVERWRITE link ON pos_guest_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE payment ON pos_guest_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE amount_kurus ON pos_guest_order TYPE option<int>
    ASSERT $value = NONE OR $value > 0;
DEFINE FIELD OVERWRITE lines ON pos_guest_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE lines.*.product ON pos_guest_order TYPE string;
DEFINE FIELD OVERWRITE lines.*.sku ON pos_guest_order TYPE string;
DEFINE FIELD OVERWRITE lines.*.name ON pos_guest_order TYPE string;
DEFINE FIELD OVERWRITE lines.*.qty ON pos_guest_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE lines.*.price ON pos_guest_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE lines.*.vat ON pos_guest_order TYPE string;
DEFINE FIELD OVERWRITE lines.*.rate ON pos_guest_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE lines.*.course ON pos_guest_order TYPE option<string>;
DEFINE FIELD OVERWRITE note ON pos_guest_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE state ON pos_guest_order TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'accepted', 'refused'];
DEFINE FIELD OVERWRITE created_at ON pos_guest_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE decided_at ON pos_guest_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE decided_by ON pos_guest_order TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE version ON pos_guest_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_guest_pending ON pos_guest_order FIELDS table, state, created_at;
DEFINE EVENT OVERWRITE pos_guest_version_moves ON TABLE pos_guest_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };
DEFINE EVENT OVERWRITE pos_guest_decided_once ON TABLE pos_guest_order
    WHEN $event = "UPDATE" AND $before.state != 'pending'
        AND $after.state != $before.state
    THEN { THROW '{"code":"pos.guest_order_decided","field":"state"}' };

-- ──────────────────────────────── the sale ────────────────────────────────

DEFINE TABLE OVERWRITE pos_sale SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The till's company (spec 189). A sale follows the till it was rung up on.
-- A row written before the field reads as `company:the`.
DEFINE FIELD OVERWRITE company ON pos_sale TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
-- Its number, taken when it is completed.
DEFINE FIELD OVERWRITE code ON pos_sale TYPE option<string>;
-- Set with the number when stock moves and completion commit together.
-- An older sale in 'completing' may already have moved some of its goods.
DEFINE FIELD OVERWRITE atomic_handover ON pos_sale TYPE option<bool>;
-- The number the till printed while it was offline (spec 178). The SAT-
-- number is taken when the queue is flushed.
DEFINE FIELD OVERWRITE local_code ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE till ON pos_sale TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
-- The session the sale was rung up in (spec 178, A46). A sale never moves to
-- another session.
DEFINE FIELD OVERWRITE till_session ON pos_sale TYPE option<record<pos_session>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE partner ON pos_sale TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE state ON pos_sale TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'completing', 'completed', 'failed', 'reversed'];
-- Each line as it was sold (`sold`): the product, the list price and the price
-- charged before VAT, the VAT rate and its per cent.
DEFINE FIELD OVERWRITE sold ON pos_sale TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE sold.*.product ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.sku ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.name ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.qty ON pos_sale TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE sold.*.list_price ON pos_sale TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE sold.*.price ON pos_sale TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE sold.*.vat ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.rate ON pos_sale TYPE decimal ASSERT $value >= 0dec;
-- A line's own discount in per cent (spec 178, A47), taken off before VAT.
DEFINE FIELD OVERWRITE sold.*.discount ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 100dec);
-- The course a line belongs to, for the kitchen (spec 178, A51): a starter,
-- a main, a dessert or a drink. A line with none goes to the main course.
DEFINE FIELD OVERWRITE sold.*.course ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR $value IN ['starter', 'main', 'dessert', 'drink'];
-- A line the guest ordered from the QR menu, waiting for staff to confirm it
-- (spec 178, A52). Every line staff add is already confirmed. A line written
-- before the flags has neither, which reads as not a guest line and already
-- confirmed. The flags stay optional: filling them would change `sold`, and
-- a completed sale refuses that (spec 198).
DEFINE FIELD OVERWRITE sold.*.guest ON pos_sale TYPE option<bool> DEFAULT false;
DEFINE FIELD OVERWRITE sold.*.confirmed ON pos_sale TYPE option<bool> DEFAULT true;
-- The variant sold (spec 187). Absent on a line written before a till could
-- name one: the product itself, which is what those lines already were.
DEFINE FIELD OVERWRITE sold.*.variant ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
-- What was paid, and what was given back from the cash.
DEFINE FIELD OVERWRITE cash ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE card ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
-- What a bank transfer paid (spec 178, A47).
DEFINE FIELD OVERWRITE transfer ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE change ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
-- The receipt's discount in per cent, taken off every line before its VAT
-- (spec 178, A47).
DEFINE FIELD OVERWRITE discount ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 100dec);
-- The product a receipt discount was booked to, and its name then (spec 196).
-- Absent when the till named no discount product.
DEFINE FIELD OVERWRITE discount_product ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE discount_product_name ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
-- What a loyalty code took off the sale, in whole minor units (spec 178, A54;
-- spec 200). A sale written before the field has none, which is nought. The
-- value clause fills it, so the company backfill can write the row (spec 198).
DEFINE FIELD OVERWRITE loyalty_discount ON pos_sale TYPE int DEFAULT 0
    VALUE $value ?? 0
    ASSERT $value >= 0;
-- The table the sale is on, where the till is a restaurant's (spec 178, A51).
DEFINE FIELD OVERWRITE table ON pos_sale TYPE option<record<pos_table>>
    ASSERT $value = NONE OR record::exists($value);
-- The tip line, in whole kurus, added to what is paid but not to the VAT
-- (spec 178, A51). A sale written before the field has none, which is
-- nought, and the value clause fills it on the backfill (spec 198).
DEFINE FIELD OVERWRITE tip ON pos_sale TYPE decimal DEFAULT 0dec
    VALUE $value ?? 0dec
    ASSERT $value >= 0dec;
-- What a kiosk guest chose, copied onto the sale when staff accept the order.
DEFINE FIELD OVERWRITE service ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR $value IN ['eat_in', 'take_away'];
DEFINE FIELD OVERWRITE kiosk_number ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 12);
-- One open order per table: the table while the sale is a draft, NONE after.
DEFINE FIELD OVERWRITE open_table_key ON pos_sale
    VALUE IF state = 'draft' AND table != NONE THEN table ELSE NONE END;
DEFINE INDEX OVERWRITE pos_sale_one_open_table ON pos_sale FIELDS open_table_key UNIQUE;
DEFINE FIELD OVERWRITE reason ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE by ON pos_sale TYPE record<app_user> READONLY;
-- The cashier the session carried when the sale was rung up (spec 178, A50).
DEFINE FIELD OVERWRITE cashier ON pos_sale TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE created_at ON pos_sale TYPE datetime DEFAULT time::now() READONLY;
-- The offline decision survives a stop after numbering. Older rows have none.
DEFINE FIELD OVERWRITE booked_at ON pos_sale TYPE option<datetime> READONLY;
DEFINE FIELD OVERWRITE booked_on ON pos_sale TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE till_at ON pos_sale TYPE option<datetime> READONLY;
-- Written with the draft, and again where a month closed before the goods left.
DEFINE FIELD OVERWRITE date_reason ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR $value IN ['missing', 'old', 'future', 'closed', 'closed_later', 'session'];
DEFINE FIELD OVERWRITE added_later ON pos_sale TYPE option<bool>;
DEFINE FIELD OVERWRITE after_count ON pos_sale TYPE option<bool>;
DEFINE FIELD OVERWRITE completed_at ON pos_sale TYPE option<datetime>;
DEFINE FIELD OVERWRITE completed_on ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reversed_at ON pos_sale TYPE option<datetime>;
-- Kept by the transaction that finishes the reversal. Older sales have no receipt.
DEFINE FIELD OVERWRITE reversal_finish ON pos_sale TYPE option<object> FLEXIBLE
    ASSERT $value = NONE OR (type::is_datetime($value.at) AND type::is_bool($value.goods_already_back)
        AND (($value.by = NONE AND $value.skipped = NONE)
            OR ($value.goods_already_back AND record::tb($value.by) = 'app_user'
                AND type::is_array($value.skipped) AND array::all($value.skipped, |$line|
                    type::is_string($line.sku) AND type::is_decimal($line.qty)
                    AND $line.qty > 0dec AND $line.qty < 1000000000000000dec))));
DEFINE FIELD OVERWRITE version ON pos_sale TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_sale_code ON pos_sale FIELDS code UNIQUE;
DEFINE INDEX OVERWRITE pos_sale_day ON pos_sale FIELDS till, completed_on;
DEFINE EVENT OVERWRITE pos_sale_version_moves ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };
-- A sale that left its draft has the lines it was sold with, for good.
DEFINE EVENT OVERWRITE pos_sale_lines_are_kept ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $before.state != 'draft' AND $after.sold != $before.sold
    THEN { THROW '{"code":"pos.not_a_draft"}' };
-- A loyalty discount is written while the sale is a draft, and not after.
-- A row from before the field had none, which is the same as nought.
DEFINE EVENT OVERWRITE pos_sale_loyalty_on_a_draft ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $before.state != 'draft'
        AND (type::is_decimal($before.loyalty_discount) != true
             AND ($after.loyalty_discount ?? 0) != ($before.loyalty_discount ?? 0))
    THEN { THROW '{"code":"pos.loyalty_only_on_a_draft","field":"document"}' };
-- A completed sale is moved only by its reversal. Setting the company on a
-- row that was written before the field is not a move: the money, the lines
-- and the state stay. Nought and an absent amount are the same amount.
DEFINE EVENT OVERWRITE pos_sale_completed_is_final ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $before.state = 'completed' AND $after.state != 'reversed'
        AND (
            $after.state != $before.state
            OR $after.sold != $before.sold
            OR ($after.cash ?? 0dec) != ($before.cash ?? 0dec)
            OR ($after.card ?? 0dec) != ($before.card ?? 0dec)
            OR ($after.transfer ?? 0dec) != ($before.transfer ?? 0dec)
            OR ($after.change ?? 0dec) != ($before.change ?? 0dec)
            OR ($after.discount ?? 0dec) != ($before.discount ?? 0dec)
            OR (type::is_decimal($before.loyalty_discount) != true
             AND ($after.loyalty_discount ?? 0) != ($before.loyalty_discount ?? 0))
            OR ($after.tip ?? 0dec) != ($before.tip ?? 0dec)
            OR ($after.reason ?? '') != ($before.reason ?? '')
        )
    THEN { THROW '{"code":"pos.completed"}' };
-- A draft whose pay link is open or expired is held (spec 178): the guest is
-- paying the amount the link was opened for, so its lines, its discount, its
-- loyalty discount and its tip stay as they are until the link is cancelled
-- or paid. An expiry is only the till's clock: the provider's attempt stays
-- pending. Every path that writes a draft meets this rule.
DEFINE EVENT OVERWRITE pos_sale_held_by_its_pay_link ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $before.state = 'draft'
        AND (
            $after.sold != $before.sold
            OR ($after.discount ?? 0dec) != ($before.discount ?? 0dec)
            OR (type::is_decimal($before.loyalty_discount) != true
             AND ($after.loyalty_discount ?? 0) != ($before.loyalty_discount ?? 0))
            OR ($after.tip ?? 0dec) != ($before.tip ?? 0dec)
        )
        AND array::len(SELECT id FROM pos_pay_link
            WHERE sale = $after.id AND state IN ['open', 'expired']) > 0
    THEN { THROW '{"code":"pos.pay_open"}' };
DEFINE EVENT OVERWRITE pos_sale_is_kept ON TABLE pos_sale
    WHEN $event = "DELETE" AND $before.state != 'draft'
    THEN { THROW '{"code":"pos.kept"}' };

-- A sale queued at the till while the line was down (spec 178). The key is
-- the till's own; sending the queue twice writes each sale once.
DEFINE TABLE OVERWRITE pos_offline_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE key ON pos_offline_key TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE till ON pos_offline_key TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE local_code ON pos_offline_key TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE sale ON pos_offline_key TYPE option<record<pos_sale>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE created_at ON pos_offline_key TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE pos_offline_key_once ON pos_offline_key FIELDS key UNIQUE;

-- The customer display: one row per till, the draft being rung up, followed
-- so a second screen updates live (spec 178).
DEFINE TABLE OVERWRITE pos_display SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE till ON pos_display TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sale ON pos_display TYPE option<record<pos_sale>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE version ON pos_display TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE pos_display_version_moves ON TABLE pos_display
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };

-- A pay link for one draft (spec 178). The payment module holds the attempt.
-- This row is what the till shows, and whether the sale may close on it.
-- One sale has one link; opening again after a cancel updates that row.
DEFINE TABLE OVERWRITE pos_pay_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sale ON pos_pay_link TYPE record<pos_sale>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE payment ON pos_pay_link TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE link ON pos_pay_link TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE amount_kurus ON pos_pay_link TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE state ON pos_pay_link TYPE string
    ASSERT $value IN ["open", "paid", "cancelled", "expired"];
DEFINE FIELD OVERWRITE expires_at ON pos_pay_link TYPE datetime;
DEFINE INDEX OVERWRITE pos_pay_link_sale ON pos_pay_link FIELDS sale UNIQUE;

-- recompute
-- A till, a session and a sale written before the company field belong to
-- the first company. A session and a sale follow the till when it already
-- has one (spec 189). The version moves with the row, which is what the
-- version event requires; a second apply finds the company set and writes
-- nothing (spec 198).
-- A till written before the default percent starts at nought, so the
-- discount button does not invent a percent (spec 196). Both gaps close in
-- one statement: a field's DEFAULT fills only a new row, so an older till
-- written by either update alone would fail the other field's type.
UPDATE pos_till SET
        company = company ?? type::record('company', 'the'),
        discount_percent = discount_percent ?? 0dec,
        version = version + 1
    WHERE company = NONE OR discount_percent = NONE;
UPDATE pos_session SET company = till.company ?? type::record('company', 'the'), version = version + 1
    WHERE company = NONE;
UPDATE pos_sale SET company = till.company ?? type::record('company', 'the'), version = version + 1
    WHERE company = NONE;
-- `loyalty_discount` held major-unit decimals while documented as whole kurus
-- (spec 200). One scale now: whole minor units. A stored 12.00 becomes 1,200.
-- Only a former decimal row moves, nought included, so a later schema apply
-- cannot scale it again. The version moves with the write. The final-sale
-- guards admit only this change of type and scale, not a later money edit.
UPDATE pos_sale SET loyalty_discount = <int>(loyalty_discount * 100), version = version + 1
    WHERE type::is_decimal(loyalty_discount);
