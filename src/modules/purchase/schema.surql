-- purchase, schema version 35: whoever may change a waiting order takes it back
-- or cancels it, and its approval request ends in that write. Optional, and no
-- old row is rewritten.
--
-- purchase, schema version 34: an offer may name its own currency. Older
-- offers use the currency of their request.
--
-- purchase, schema version 33: offers can leave prices blank. A line from
-- an award records whether it used the list. Older lines stay untouched.
--
-- purchase, schema version 32 (spec 189): a material request belongs to the
-- company it was asked for in. One from before is given its company once, by
-- `give_old_requests_a_company`. Versions 1 to 31 stay.
--
-- purchase, schema version 31 (spec 189): the mark of a document sent to its
-- supplier belongs to the document's company. A mark from before is given it.
--
-- purchase, schema version 30: check receipt and return totals by their indexed keys.
--
-- purchase, schema version 29: an intercompany bill that is not posted may be
-- deleted. The issue of its invoice writes the bill, and takes away one an
-- earlier version wrote before that invoice had a number. A posted bill is kept
-- as before. The bill and its lines store the figures of the issued invoice:
-- net, VAT, what is withheld, the cash rounding and the payable. A draft from
-- before takes them from its invoice at the next boot, in code
-- (`intercompany::take_figures`); no row is rewritten here. Versions 1 to 28 stay.
--
-- purchase, schema version 28: type request lines and isolate the payment lookup.
--
-- purchase, schema version 27: a bill that names no receipt carries its order
-- in `once_per_order`, unique, so a dropship or a subcontracting service is
-- billed once also when two people enter it at once. Versions 1 to 26 stay.
--
-- purchase, schema version 26: an intercompany bill's line keeps the
-- withholding code and fraction of the invoice line it copies. Versions 1 to 25 stay.
--
-- purchase, schema version 25: a supplier's invoice keeps what it would have
-- asked at the order's prices (`at_price`, `at_rates`), and a return that names
-- it comes off it at the invoice's own prices. Versions 1 to 24 stay.
--
-- purchase, schema version 24 (comments only): a note names the rule it
-- keeps, not an internal review id. Versions 1 to 23 stay.
--
-- purchase, schema version 1: purchase orders, receipts and material
-- requests (spec 019).
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── orders ─────────────────────────────
--
-- What the laboratory buys from a supplier, SAS-2026-0001: a draft with
-- lines; sent for approval, it waits for the yes the workspace's tiers ask
-- for, or is approved at once below every tier; approved, it is received in
-- part or in full. An approved order whose price, quantity, currency or
-- supplier changes waits again (the yerly-tech session, 2026-10-02).
DEFINE TABLE OVERWRITE purchase_order SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this order belongs to (spec 189). A row written before the
-- field has none stored, and a read treats that as `company:the`. The value
-- fills on the next write of that row and then stays. This migration does
-- not rewrite a row.
DEFINE FIELD OVERWRITE company ON purchase_order TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON purchase_order TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
-- One number is one order of one company (spec 189). Another company may
-- print the same number from its own series.
DEFINE INDEX OVERWRITE purchase_order_code ON purchase_order FIELDS company, code UNIQUE;
DEFINE FIELD OVERWRITE partner ON purchase_order TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE currency ON purchase_order TYPE string;
DEFINE FIELD OVERWRITE note ON purchase_order TYPE option<string>;
DEFINE FIELD OVERWRITE state ON purchase_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'waiting', 'approved', 'partly_received', 'received', 'cancelled'];
-- The approval request it waits on, when it does, and when it was sent.
DEFINE FIELD OVERWRITE request ON purchase_order TYPE option<string>;
DEFINE FIELD OVERWRITE submitted_at ON purchase_order TYPE option<datetime>;
-- How its last wait ended when somebody took the order back is `taken_back`,
-- which the platform defines here with the event that ends the request
-- (`[[taken_back]]` in module.toml, applied behind this file).
-- Who said yes and when (docs/invariants.md 325); nobody, with the time,
-- when the order was below every tier and approved as it was sent (335).
DEFINE FIELD OVERWRITE approved_at ON purchase_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE approved_by ON purchase_order TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE cancelled_on ON purchase_order TYPE option<string>;
-- What a bill may cover: the quantity ordered, or the quantity received
-- (spec 178). Received is what every order did before the choice existed.
DEFINE FIELD OVERWRITE billing ON purchase_order TYPE string DEFAULT 'received'
    ASSERT $value IN ['ordered', 'received'];
-- Locked, its supplier, currency, note, billing and lines stay as they are.
-- Receiving and cancelling still move.
DEFINE FIELD OVERWRITE locked ON purchase_order TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON purchase_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON purchase_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON purchase_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_order_state ON purchase_order FIELDS state;
-- Forward only (docs/invariants.md 323, 324, 326, 328, 329): a draft is sent
-- or approved at once or cancelled; a waiting order is approved, taken back to
-- draft or cancelled; an approved one waits again when what it costs changes,
-- is received or cancelled; a partly received one is received in full.
DEFINE EVENT OVERWRITE purchase_order_state_moves ON TABLE purchase_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            draft: ['waiting', 'approved', 'cancelled'],
            waiting: ['approved', 'draft', 'cancelled'],
            approved: ['waiting', 'partly_received', 'received', 'cancelled'],
            partly_received: ['received'],
            received: [],
            cancelled: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.order_cannot_move","field":"state","params":{"from":"'
                + 'purchase.order_state.' + $before.state
                + '","to":"' + 'purchase.order_state.' + $after.state + '"}}'
        };
    };
DEFINE EVENT OVERWRITE purchase_order_version_moves ON TABLE purchase_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE purchase_order_is_kept ON TABLE purchase_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.order_is_kept"}' };

-- A line keeps the unit it was ordered in (docs/invariants.md 242): two
-- tonnes ordered are two tonnes on the order and two thousand kilograms on
-- the shelf, converted by stock when they are received.
DEFINE TABLE OVERWRITE purchase_order_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE purchase_order ON purchase_order_line TYPE record<purchase_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON purchase_order_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON purchase_order_line TYPE record<product> READONLY
    ASSERT record::exists($value);
-- purchase, schema version 16: a line names a variant (spec 187). The default
-- variant when none is named. Existing lines keep NONE; they read as the
-- product's default, and nothing else on the line moves.
DEFINE FIELD OVERWRITE variant ON purchase_order_line TYPE option<record<product_variant>>
    ASSERT $value = NONE OR (record::exists($value) AND $value.product = $this.product);
DEFINE FIELD OVERWRITE description ON purchase_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE qty ON purchase_order_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON purchase_order_line TYPE option<string>;
DEFINE FIELD OVERWRITE list_price_used ON purchase_order_line TYPE option<bool>;
DEFINE FIELD OVERWRITE unit_price ON purchase_order_line TYPE decimal ASSERT $value >= 0dec;
-- A percent taken off the line, 0 to 100 (spec 178). Nought is no discount,
-- which is what every line written before this field was.
DEFINE FIELD OVERWRITE discount ON purchase_order_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
-- The day the line was expected to arrive. A line still open past it is late.
DEFINE FIELD OVERWRITE expected_on ON purchase_order_line TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE vat_code ON purchase_order_line TYPE string;
DEFINE FIELD OVERWRITE vat_rate ON purchase_order_line TYPE decimal;
DEFINE FIELD OVERWRITE version ON purchase_order_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_order_line_of ON purchase_order_line FIELDS purchase_order, position;
-- Lines change on a draft, or on an approved order that then waits again; not
-- while somebody is deciding it, and not once anything arrived.
DEFINE EVENT OVERWRITE purchase_order_line_only_while_open ON TABLE purchase_order_line
    WHEN (IF $event = "DELETE" THEN $before.purchase_order ELSE $after.purchase_order END).state
         NOT IN ['draft', 'approved']
    THEN { THROW '{"code":"purchase.order_not_open","field":"state"}' };
DEFINE EVENT OVERWRITE purchase_order_line_stays_while_locked ON TABLE purchase_order_line
    WHEN (IF $event = "DELETE" THEN $before.purchase_order ELSE $after.purchase_order END).locked = true
    THEN { THROW '{"code":"purchase.locked","field":"state"}' };
DEFINE EVENT OVERWRITE purchase_order_locked_keeps_its_terms ON TABLE purchase_order
    WHEN $event = "UPDATE" AND $before.locked = true AND $after.locked = true
         AND ($before.partner != $after.partner
              OR $before.currency != $after.currency
              OR ($before.note ?? '') != ($after.note ?? '')
              OR ($before.billing ?? 'received') != ($after.billing ?? 'received'))
    THEN { THROW '{"code":"purchase.locked","field":"state"}' };

-- What arrived for one line: how much, in the line's unit, onto which shelf,
-- into which batch, on which day, and what it cost in the workspace's
-- currency — at the rate of that day for an order in another currency, which
-- is kept beside it. Written once, with stock's move, and never changed. A
-- line never receives more than was ordered.
DEFINE TABLE OVERWRITE purchase_receipt SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order_line ON purchase_receipt TYPE record<purchase_order_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON purchase_receipt TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE place ON purchase_receipt TYPE string READONLY;
DEFINE FIELD OVERWRITE lot ON purchase_receipt TYPE option<string> READONLY;
-- purchase, schema version 23: the variant the goods were shelved on (spec
-- 187), so their return leaves the same shelf. NONE is
-- the product's own default, as on stock's move; a receipt written before
-- this field kept NONE, and its goods went to the default.
DEFINE FIELD OVERWRITE variant ON purchase_receipt TYPE option<record<product_variant>> READONLY
    ASSERT $value = NONE OR (record::exists($value) AND $value.product = $this.order_line.product);
DEFINE FIELD OVERWRITE received_on ON purchase_receipt TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE value ON purchase_receipt TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE rate ON purchase_receipt TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE by ON purchase_receipt TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON purchase_receipt TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE purchase_receipt_of ON purchase_receipt FIELDS order_line;
DEFINE EVENT OVERWRITE purchase_receipt_within_the_order ON TABLE purchase_receipt
    WHEN $event = "CREATE"
    THEN {
        LET $line = $after.order_line;
        LET $taken = math::sum(SELECT VALUE qty FROM purchase_receipt
                               WHERE order_line = $line);
        IF <decimal> $taken > $after.order_line.qty {
            THROW '{"code":"purchase.receives_more_than_ordered","field":"qty","params":{"ordered":"'
                + <string> $after.order_line.qty + '","received":"'
                + <string> (<decimal> $taken - $after.qty) + '"}}'
        };
        IF $after.order_line.purchase_order.state NOT IN ['approved', 'partly_received'] {
            THROW '{"code":"purchase.order_not_approved","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE purchase_receipt_is_written_once ON TABLE purchase_receipt
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.receipt_is_kept"}' };

-- ────────────────────────── material requests ──────────────────────────
--
-- Somebody asking for something they need, TAL-2026-0001: a product and how
-- much. A manager approves or rejects it, never their own; the store prepares
-- it, has it ready and delivers it, in that order (docs/invariants.md 522),
-- each step stamped with its time and the decision with who made it (475).
-- An approved request becomes a draft purchase order once.
DEFINE TABLE OVERWRITE material_request SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company it was asked for in, whose managers decide it and whose store
-- prepares it (spec 189): what one company waits for covers no other's need.
DEFINE FIELD OVERWRITE company ON material_request TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON material_request TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE material_request_code ON material_request FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE requester ON material_request TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE product ON material_request TYPE record<product> READONLY
    ASSERT record::exists($value);
-- More than nought (docs/invariants.md 553).
DEFINE FIELD OVERWRITE qty ON material_request TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON material_request TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE note ON material_request TYPE option<string>;
DEFINE FIELD OVERWRITE state ON material_request TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'approved', 'rejected', 'preparing', 'ready', 'delivered'];
DEFINE FIELD OVERWRITE decided_by ON material_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE decided_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE preparing_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE ready_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE delivered_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE purchase_order ON material_request TYPE option<record<purchase_order>>;
DEFINE FIELD OVERWRITE created_at ON material_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON material_request TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE material_request_state ON material_request FIELDS state, requester;
DEFINE EVENT OVERWRITE material_request_moves_in_order ON TABLE material_request
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            pending: ['approved', 'rejected'],
            approved: ['preparing'],
            preparing: ['ready'],
            ready: ['delivered'],
            rejected: [],
            delivered: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.request_cannot_move","field":"state"}'
        };
        IF $after.state IN ['approved', 'rejected'] AND $after.decided_by = $after.requester {
            THROW '{"code":"purchase.own_request","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE material_request_ordered_once ON TABLE material_request
    WHEN $event = "UPDATE" AND $before.purchase_order != NONE
         AND $after.purchase_order != $before.purchase_order
    THEN { THROW '{"code":"purchase.request_ordered","field":"state"}' };
DEFINE EVENT OVERWRITE material_request_version_moves ON TABLE material_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE material_request_is_kept ON TABLE material_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.request_is_kept"}' };

-- ─────────────────── requests for quotation (spec 025) ───────────────────
--
-- One thing asked of several suppliers, TT-2026-0001: a product, how much, in
-- which currency, by when. Draft, open while offers come in, awarded once an
-- offer is picked, closed with or without one (docs/invariants.md 322). The
-- winner is an offer of this request and of no other (331, 333); picking
-- another moves it, until the purchase order is raised, once. The cheapest is
-- never stored: it is worked out from the offers (319).
DEFINE TABLE OVERWRITE rfq SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this request belongs to (spec 189). A row written before the
-- field has none stored, and a read treats that as `company:the`. The value
-- fills on the next write of that row and then stays.
DEFINE FIELD OVERWRITE company ON rfq TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON rfq TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
-- One number is one request of one company (spec 189).
DEFINE INDEX OVERWRITE rfq_code ON rfq FIELDS company, code UNIQUE;
DEFINE FIELD OVERWRITE product ON rfq TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON rfq TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON rfq TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE currency ON rfq TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE needed_by ON rfq TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON rfq TYPE option<string>;
DEFINE FIELD OVERWRITE state ON rfq TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'open', 'awarded', 'closed'];
DEFINE FIELD OVERWRITE winner ON rfq TYPE option<record<rfq_quote>>;
DEFINE FIELD OVERWRITE purchase_order ON rfq TYPE option<record<purchase_order>>;
DEFINE FIELD OVERWRITE created_by ON rfq TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON rfq TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON rfq TYPE int DEFAULT 1;
-- Further lines, beyond the product on the request itself (spec 178, schema
-- version 8). Empty on a request written before this, which stays one
-- product. Added only while the request is a draft. A blank price keeps
-- its place in the offer.
DEFINE FIELD OVERWRITE lines ON rfq TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE lines.*.product ON rfq TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lines.*.sku ON rfq TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE lines.*.name ON rfq TYPE string;
DEFINE FIELD OVERWRITE lines.*.qty ON rfq TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE lines.*.unit ON rfq TYPE option<string>;
DEFINE EVENT OVERWRITE rfq_moves_in_order ON TABLE rfq
    WHEN $event = "UPDATE"
    THEN {
        LET $allowed = {
            draft: ['open', 'closed'],
            open: ['awarded', 'closed'],
            awarded: ['closed'],
            closed: [],
        };
        IF $before.state != $after.state AND !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.rfq_cannot_move","field":"state"}'
        };
        -- A winner only on an awarded request, and only one of its own offers.
        IF $after.winner != NONE {
            IF $after.state != 'awarded' AND !($before.state = 'awarded' AND $after.state = 'closed') {
                THROW '{"code":"purchase.rfq_not_open","field":"state"}'
            };
            IF $after.winner.rfq != $after.id {
                THROW '{"code":"purchase.offer_of_another_request","field":"quote"}'
            };
        };
        IF $after.state = 'awarded' AND $after.winner = NONE {
            THROW '{"code":"purchase.rfq_needs_a_winner","field":"quote"}'
        };
        -- Ordered once; after that the winner stays.
        IF $before.purchase_order != NONE AND ($after.purchase_order != $before.purchase_order
                                              OR $after.winner != $before.winner) {
            THROW '{"code":"purchase.rfq_ordered","field":"state"}'
        };
        IF ($before.state != 'draft') AND (($before.lines ?? []) != ($after.lines ?? [])) {
            THROW '{"code":"purchase.rfq_lines_draft","field":"state"}'
        };
        IF $after.version != $before.version + 1 {
            THROW '{"code":"purchase.stale","field":"version"}'
        };
    };
DEFINE EVENT OVERWRITE rfq_is_kept ON TABLE rfq
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.rfq_is_kept"}' };

-- A supplier's offer defaults to the request currency and names a unit
-- price, how many days to deliver, a note. Only a supplier offers, and only
-- while the request is open; an offer is kept as it was given.
DEFINE TABLE OVERWRITE rfq_quote SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE rfq ON rfq_quote TYPE record<rfq> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON rfq_quote TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE currency ON rfq_quote TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE unit_price ON rfq_quote TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE discount ON rfq_quote TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 100dec);
-- A unit price for each further line, in the same order. Empty on an offer
-- against a one-product request, whose price is unit_price (spec 178).
DEFINE FIELD OVERWRITE line_prices ON rfq_quote TYPE array DEFAULT [];
DEFINE FIELD OVERWRITE line_prices.* ON rfq_quote TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE lead_days ON rfq_quote TYPE option<int> READONLY
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE note ON rfq_quote TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON rfq_quote TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON rfq_quote TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE rfq_quote_rfq ON rfq_quote FIELDS rfq;
DEFINE EVENT OVERWRITE rfq_quote_from_a_supplier_while_open ON TABLE rfq_quote
    WHEN $event = "CREATE"
    THEN {
        IF !($after.partner.kind IN ['supplier', 'both']) {
            THROW '{"code":"purchase.not_a_supplier","field":"partner"}'
        };
        IF $after.rfq.state != 'open' {
            THROW '{"code":"purchase.rfq_not_open","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE rfq_quote_is_kept ON TABLE rfq_quote
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.offer_is_kept"}' };

-- ───────────────────── supplier scorecards (spec 025) ─────────────────────
--
-- A supplier scored once a period, `2026-Q3`, for quality, delivery and
-- price, each 1 to 5 (docs/invariants.md 332). Only a supplier is scored
-- (334). The averages are worked out from these rows, never stored (320).
-- `on_time` is the percent of that period's receipts, among those whose line
-- named a day, that arrived on or before it (spec 178). Written with the
-- score and kept; the card's average of it is worked out.
DEFINE TABLE OVERWRITE supplier_evaluation SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON supplier_evaluation TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE period ON supplier_evaluation TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-Q[1-4]$');
DEFINE FIELD OVERWRITE quality ON supplier_evaluation TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE delivery ON supplier_evaluation TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE price ON supplier_evaluation TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE on_time ON supplier_evaluation TYPE option<int> READONLY
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 100);
DEFINE FIELD OVERWRITE note ON supplier_evaluation TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE by ON supplier_evaluation TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON supplier_evaluation TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE supplier_evaluation_once ON supplier_evaluation FIELDS partner, period UNIQUE;
DEFINE EVENT OVERWRITE supplier_evaluation_of_a_supplier ON TABLE supplier_evaluation
    WHEN $event = "CREATE"
    THEN {
        IF !($after.partner.kind IN ['supplier', 'both']) {
            THROW '{"code":"purchase.not_a_supplier","field":"partner"}'
        };
    };
DEFINE EVENT OVERWRITE supplier_evaluation_is_kept ON TABLE supplier_evaluation
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.evaluation_is_kept"}' };

-- ───────────────────── returns to a supplier (spec 025) ─────────────────────
--
-- Goods received on an order sent back to the supplier, TIA-2026-0001: some
-- or all of one receipt, never more than it brought less what went back
-- before, with a reason. The stock leaves the receipt's batch at the cost it
-- came in at (`value`, prorated), and the return writes the invoice its
-- returner issues, of type IADE, naming the supplier's own invoice (the
-- invoice module's; accountant question 21, a). Kept as written.
DEFINE TABLE OVERWRITE purchase_return SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON purchase_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE purchase_return_code ON purchase_return FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE receipt ON purchase_return TYPE record<purchase_receipt> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON purchase_return TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE reason ON purchase_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE supplier_invoice_number ON purchase_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE supplier_invoice_date ON purchase_return TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- What left the shelf, in the workspace's currency: the receipt's cost,
-- prorated by the quantity.
DEFINE FIELD OVERWRITE value ON purchase_return TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE invoice ON purchase_return TYPE option<record<invoice>>;
DEFINE FIELD OVERWRITE returned_on ON purchase_return TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON purchase_return TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON purchase_return TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE purchase_return_of ON purchase_return FIELDS receipt;
DEFINE EVENT OVERWRITE purchase_return_within_the_receipt ON TABLE purchase_return
    WHEN $event = "CREATE"
    THEN {
        LET $receipt = $after.receipt;
        LET $back = math::sum((SELECT VALUE qty FROM purchase_return WHERE receipt = $receipt));
        IF $back > $after.receipt.qty {
            -- `$back` already includes this row, so what was left before it is
            -- the receipt less the earlier returns.
            LET $left = <decimal> $after.receipt.qty - <decimal> $back + <decimal> $after.qty;
            THROW '{"code":"purchase.returns_more_than_received","field":"qty","params":{"left":"'
                + <string> $left + '"}}'
        };
    };
DEFINE EVENT OVERWRITE purchase_return_is_kept ON TABLE purchase_return
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.invoice != NONE
                               AND $after.invoice != $before.invoice)
    THEN { THROW '{"code":"purchase.return_is_kept"}' };

-- ─────────────────── the supplier's invoice (spec 079) ───────────────────
--
-- purchase, schema version 3. The invoice a supplier sent for what arrived on
-- an order: their number and day, what it says the goods came to without VAT
-- and the VAT on it, in the order's currency, and the same in the workspace's
-- at the rate of its day. It bills every receipt of the order nobody billed
-- before, and what those receipts were worth when they arrived (`received`),
-- so the books post its VAT (191 against 320) and what it asks beyond or
-- below them (153). Kept as written.
DEFINE TABLE OVERWRITE purchase_invoice SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this supplier invoice belongs to (spec 189): its order's
-- company, not whoever entered it. A row written before the field has none
-- stored, and a read treats that as `company:the`. The value fills on the
-- next write of that row and then stays.
DEFINE FIELD OVERWRITE company ON purchase_invoice TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE purchase_order ON purchase_invoice TYPE record<purchase_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON purchase_invoice TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE number ON purchase_invoice TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
-- The number as it is compared: one supplier's invoice is entered once
-- inside one company, however its number is typed. Another company may
-- enter the same number.
DEFINE FIELD OVERWRITE number_key ON purchase_invoice TYPE string READONLY
    VALUE fn::fold_key(string::replace(string::trim($this.number), ' ', ''));
DEFINE FIELD OVERWRITE day ON purchase_invoice TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE currency ON purchase_invoice TYPE string READONLY;
DEFINE FIELD OVERWRITE net ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE rate ON purchase_invoice TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE net_base ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat_base ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE received ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
-- The order again, on a bill that names no receipt (a dropship, a
-- subcontracting service): such an order is billed once, and the unique index
-- below is the guard. NONE on a bill of receipts, whose order may have several
-- and whose receipts are each billed once. A bill written before version 27
-- has none; the check before the write still finds it on its order.
DEFINE FIELD OVERWRITE once_per_order ON purchase_invoice TYPE option<record<purchase_order>> READONLY
    ASSERT $value = NONE OR $value = $this.purchase_order;
-- What the paper would have asked at the order's prices and at the lines' VAT
-- rates, before rounding (schema version 25). Beside `net` and `vat` it says how
-- far the paper is from the order, so a return that names this invoice is at
-- the paper's prices. A row written before has neither and reads as a paper
-- that said what the order did.
DEFINE FIELD OVERWRITE at_price ON purchase_invoice TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE at_rates ON purchase_invoice TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE by ON purchase_invoice TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON purchase_invoice TYPE datetime DEFAULT time::now() READONLY;
-- Moved when a payment is recorded or voided, so two payments of the same
-- remainder meet on this row (spec 142). Nothing else on the invoice moves.
DEFINE FIELD OVERWRITE version ON purchase_invoice TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_invoice_number ON purchase_invoice FIELDS company, partner, number_key UNIQUE;
DEFINE INDEX OVERWRITE purchase_invoice_of ON purchase_invoice FIELDS purchase_order;
DEFINE INDEX OVERWRITE purchase_invoice_once_per_order ON purchase_invoice FIELDS once_per_order UNIQUE;
DEFINE EVENT OVERWRITE purchase_invoice_is_kept ON TABLE purchase_invoice
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND (
        $after.purchase_order != $before.purchase_order
        OR $after.partner != $before.partner OR $after.number != $before.number
        OR $after.day != $before.day OR $after.currency != $before.currency
        OR $after.net != $before.net OR $after.vat != $before.vat
        OR $after.rate != $before.rate OR $after.net_base != $before.net_base
        OR $after.vat_base != $before.vat_base OR $after.received != $before.received
        OR $after.by != $before.by OR $after.at != $before.at
        OR $after.once_per_order != $before.once_per_order
        OR $after.at_price != $before.at_price OR $after.at_rates != $before.at_rates
        OR $after.version != $before.version + 1))
    THEN { THROW '{"code":"purchase.invoice_is_kept"}' };

-- Which receipt an invoice billed. A receipt is billed once: the unique index
-- is the guard, so two people entering invoices for one receipt at the same
-- moment leave one of them (`just rehearse supplier-invoice`).
DEFINE TABLE OVERWRITE purchase_invoice_receipt SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON purchase_invoice_receipt TYPE record<purchase_invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE receipt ON purchase_invoice_receipt TYPE record<purchase_receipt> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE purchase_invoice_receipt_once ON purchase_invoice_receipt FIELDS receipt UNIQUE;
DEFINE INDEX OVERWRITE purchase_invoice_receipt_of ON purchase_invoice_receipt FIELDS invoice;
DEFINE EVENT OVERWRITE purchase_invoice_receipt_is_kept ON TABLE purchase_invoice_receipt
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.invoice_is_kept"}' };

-- ─────────────────── paying the supplier (spec 142) ───────────────────
--
-- purchase, schema version 5. Money that left against one supplier invoice,
-- in that invoice's currency, never more than is still open. What is open is
-- worked out, never stored: what the invoice asks, minus payments that still
-- count, minus the gross of returns that name it. A mistake is voided, with
-- a reason, and the row stays. It is never changed and never deleted.
DEFINE TABLE OVERWRITE purchase_payment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON purchase_payment TYPE record<purchase_invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE paid_on ON purchase_payment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON purchase_payment TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE method ON purchase_payment TYPE string READONLY
    ASSERT $value IN ['cash', 'transfer', 'card', 'cheque', 'other'];
DEFINE FIELD OVERWRITE reference ON purchase_payment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON purchase_payment TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON purchase_payment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE voided_at ON purchase_payment TYPE option<datetime>;
DEFINE FIELD OVERWRITE voided_by ON purchase_payment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE void_reason ON purchase_payment TYPE option<string>;
DEFINE FIELD OVERWRITE version ON purchase_payment TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_payment_of ON purchase_payment FIELDS invoice;
DEFINE EVENT OVERWRITE purchase_payment_within_what_is_open ON TABLE purchase_payment
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.owed < 0dec {
            -- `owed` already includes this payment, so what was open before it
            -- is that remainder plus the amount just written.
            LET $open = <decimal> $after.invoice.owed + <decimal> $after.amount;
            THROW '{"code":"purchase.pays_more_than_open","field":"amount","params":{"open":"'
                + <string> $open + '","currency":"' + fn::json_text($after.invoice.currency) + '"}}'
        };
    };
DEFINE EVENT OVERWRITE purchase_payment_is_kept ON TABLE purchase_payment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.payment_kept"}' };
DEFINE EVENT OVERWRITE purchase_payment_is_only_voided ON TABLE purchase_payment
    WHEN $event = "UPDATE"
    THEN {
        IF $after.version != $before.version + 1 {
            THROW '{"code":"purchase.stale","field":"version"}'
        };
        IF $before.voided_at != NONE {
            THROW '{"code":"purchase.already_voided","field":"voidReason"}'
        };
        IF $after.voided_at = NONE OR $after.voided_by = NONE
           OR string::len(string::trim($after.void_reason ?? '')) = 0 {
            THROW '{"code":"purchase.void_needs_a_reason","field":"voidReason"}'
        };
    };

-- What the invoice still has open (spec 142), worked out each time it is read
-- and never stored: what it asks, less payments that still count, less the
-- gross of returns that name it. Below nought the supplier is owed nothing
-- more and the rest is what they owe the workspace, which a payment does not
-- settle. The rule that a payment never takes more reads it.
DEFINE FIELD OVERWRITE owed ON purchase_invoice COMPUTED {
    LET $invoice = $this.id;
    LET $key = $this.number_key;
    LET $supplier = $this.partner;
    -- The number is unique per company. A return in another company that
    -- reuses it does not lower this paper (spec 189). `$this` inside the
    -- return query is the return, so the invoice's company is bound first.
    -- A row written before the field reads as `company:the`.
    LET $company = $this.company ?? type::record('company', 'the');
    LET $gross = <decimal> $this.net + <decimal> $this.vat;
    LET $paid = <decimal> math::sum(
        SELECT VALUE amount FROM purchase_payment
        WHERE invoice = $invoice AND voided_at = NONE);
    -- `$this` inside the return query is the return, so the invoice's number
    -- and supplier are bound first.
    LET $returned = <decimal> math::sum(
        SELECT VALUE fn::money_line_gross(
            qty, receipt.order_line.unit_price, receipt.order_line.discount ?? 0dec,
            receipt.order_line.vat_rate,
            invoice.places ?? 2)
        FROM purchase_return
        WHERE fn::fold_key(string::replace(string::trim(supplier_invoice_number), ' ', '')) = $key
          AND receipt.order_line.purchase_order.partner = $supplier
          AND record::id(receipt.order_line.purchase_order.company ?? type::record('company', 'the')) = record::id($company));
    RETURN $gross - $paid - $returned;
};

-- purchase, schema version 4 (spec 117): the day a material request is
-- needed by, past which its asker is told.
DEFINE FIELD OVERWRITE needed_by ON material_request TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- purchase, schema version 7 (spec 178): a supplier's price for a product.
-- One row is one quantity break. A purchase line takes the break with the
-- greatest minimum the quantity still reaches, valid on the day; the same
-- product, supplier, currency, minimum and first day corrects that row.
-- A price is never removed.
DEFINE TABLE OVERWRITE supplier_price SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON supplier_price TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON supplier_price TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE currency ON supplier_price TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE min_qty ON supplier_price TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit_price ON supplier_price TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE lead_days ON supplier_price TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE supplier_code ON supplier_price TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE valid_from ON supplier_price TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE valid_to ON supplier_price TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE version ON supplier_price TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE supplier_price_break ON supplier_price
    FIELDS product, partner, currency, min_qty, valid_from UNIQUE;
DEFINE EVENT OVERWRITE supplier_price_from_a_supplier ON TABLE supplier_price
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        IF !($after.partner.kind IN ['supplier', 'both']) {
            THROW '{"code":"purchase.not_a_supplier","field":"partner"}'
        };
        IF $after.valid_from != NONE AND $after.valid_to != NONE AND $after.valid_to < $after.valid_from {
            THROW '{"code":"purchase.price_window","field":"validTo"}'
        };
    };
DEFINE EVENT OVERWRITE supplier_price_version_moves ON TABLE supplier_price
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE supplier_price_is_kept ON TABLE supplier_price
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.supplier_price_kept"}' };

-- purchase, schema version 10 (spec 178): an order or a request for quotation
-- handed to the outbox, once per address. The PDF lives with the mail. The
-- mark is what a second ask of the same address gets back.
DEFINE TABLE OVERWRITE purchase_sent SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON purchase_sent TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE kind ON purchase_sent TYPE string READONLY
    ASSERT $value IN ['order', 'rfq'];
DEFINE FIELD OVERWRITE document ON purchase_sent TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE partner ON purchase_sent TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE address ON purchase_sent TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE sent_at ON purchase_sent TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE mail ON purchase_sent TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
UPDATE purchase_sent SET company = (
    IF kind = 'order' THEN type::record('purchase_order', document).company
    ELSE type::record('rfq', document).company END) ?? type::record('company', 'the')
    WHERE company = NONE;
DEFINE INDEX OVERWRITE purchase_sent_once ON purchase_sent FIELDS kind, document, address UNIQUE;

-- purchase, schema version 12 (spec 178): a blanket order. A period, a
-- supplier and a currency, and one line per product at a price for a total
-- quantity. An open one whose period contains today lends that price to a
-- purchase line, and the quantity still left falls by what the line orders.
-- The draw is the link back, so taking the line off or cancelling the order
-- gives the quantity back. A draw is never updated: a changed quantity
-- deletes it and writes the new one.
-- purchase, schema version 20 (spec 189): a blanket is one company's
-- commitment, the same way a purchase order is. Its line and its draw are
-- reached through it. A row written before the field has none stored, and a
-- read treats that as `company:the`. The value fills on the next write of
-- that row and then stays. This migration does not rewrite a row.
DEFINE TABLE OVERWRITE purchase_blanket SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON purchase_blanket TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON purchase_blanket TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE purchase_blanket_code ON purchase_blanket FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON purchase_blanket TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE currency ON purchase_blanket TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE from_on ON purchase_blanket TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE to_on ON purchase_blanket TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON purchase_blanket TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'open', 'closed'];
DEFINE FIELD OVERWRITE created_by ON purchase_blanket TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON purchase_blanket TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON purchase_blanket TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE purchase_blanket_from_a_supplier ON TABLE purchase_blanket
    WHEN $event = "CREATE"
    THEN {
        IF !($after.partner.kind IN ['supplier', 'both']) {
            THROW '{"code":"purchase.not_a_supplier","field":"partner"}'
        };
        IF $after.to_on < $after.from_on {
            THROW '{"code":"purchase.blanket_window","field":"toOn"}'
        };
    };
DEFINE EVENT OVERWRITE purchase_blanket_state_moves ON TABLE purchase_blanket
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { draft: ['open'], open: ['closed'], closed: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.blanket_cannot_move","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE purchase_blanket_version_moves ON TABLE purchase_blanket
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE purchase_blanket_is_kept ON TABLE purchase_blanket
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.blanket_kept"}' };

DEFINE TABLE OVERWRITE purchase_blanket_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE blanket ON purchase_blanket_line TYPE record<purchase_blanket> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON purchase_blanket_line TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE unit_price ON purchase_blanket_line TYPE decimal READONLY
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE qty ON purchase_blanket_line TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE taken ON purchase_blanket_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE version ON purchase_blanket_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_blanket_line_once ON purchase_blanket_line
    FIELDS blanket, product UNIQUE;
DEFINE EVENT OVERWRITE purchase_blanket_line_while_draft ON TABLE purchase_blanket_line
    WHEN $event = "CREATE" AND $after.blanket.state != 'draft'
    THEN { THROW '{"code":"purchase.blanket_not_draft","field":"state"}' };
DEFINE EVENT OVERWRITE purchase_blanket_line_within_its_qty ON TABLE purchase_blanket_line
    WHEN $event = "UPDATE" AND $after.taken > $after.qty
    THEN { THROW '{"code":"purchase.blanket_short","field":"qty"}' };
DEFINE EVENT OVERWRITE purchase_blanket_line_version_moves ON TABLE purchase_blanket_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE purchase_blanket_line_is_kept ON TABLE purchase_blanket_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.blanket_line_kept"}' };

DEFINE TABLE OVERWRITE purchase_blanket_draw SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order_line ON purchase_blanket_draw TYPE record<purchase_order_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE blanket_line ON purchase_blanket_draw TYPE record<purchase_blanket_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON purchase_blanket_draw TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE INDEX OVERWRITE purchase_blanket_draw_once ON purchase_blanket_draw
    FIELDS order_line UNIQUE;

-- purchase, schema version 13 (spec 178, C18): a dropship.
--
-- The supplier ships to the customer. The goods never enter a shelf here, so
-- the order is not received. `origin` is the sales order's id, as text: this
-- module does not depend on sales. The supplier's e-despatch number is stored
-- and nothing is issued from here.
DEFINE FIELD OVERWRITE origin ON purchase_order TYPE option<string>;
DEFINE FIELD OVERWRITE dropship ON purchase_order TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE supplier_despatch ON purchase_order TYPE option<string>
    ASSERT $value = NONE OR string::len(string::trim($value)) > 0;

-- purchase, schema version 14 (spec 178, C27): a subcontracting service.
--
-- The fee is one service line. It is not received onto a shelf. The VAT is
-- the supplier's invoice, not the line's rate. Withholding (tevkifat) stays
-- out until the accountant says which account it posts to.
DEFINE FIELD OVERWRITE service ON purchase_order TYPE bool DEFAULT false;

-- purchase, schema version 15 (spec 178, A5): a payment term on a supplier's
-- invoice. The term is copied from the invoice module. The bill's own
-- figures stay as entered. Applying the term again replaces this copy.
DEFINE TABLE OVERWRITE purchase_invoice_term SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON purchase_invoice_term TYPE record<purchase_invoice>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON purchase_invoice_term TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE discount_percent ON purchase_invoice_term TYPE option<decimal>
    ASSERT $value = NONE OR ($value > 0dec AND $value < 100dec);
DEFINE FIELD OVERWRITE discount_days ON purchase_invoice_term TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE INDEX OVERWRITE purchase_invoice_term_once ON purchase_invoice_term FIELDS invoice UNIQUE;
DEFINE EVENT OVERWRITE purchase_invoice_term_discount_is_a_pair ON TABLE purchase_invoice_term
    WHEN $event != "DELETE" AND (($after.discount_percent = NONE) != ($after.discount_days = NONE))
    THEN { THROW '{"code":"invoice.payment_term_discount","field":"discountPercent"}' };

DEFINE TABLE OVERWRITE purchase_invoice_term_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE term ON purchase_invoice_term_line TYPE record<purchase_invoice_term>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON purchase_invoice_term_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE percent ON purchase_invoice_term_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE days ON purchase_invoice_term_line TYPE int ASSERT $value >= 0;
DEFINE INDEX OVERWRITE purchase_invoice_term_line_place ON purchase_invoice_term_line
    FIELDS term, position UNIQUE;

-- purchase, schema version 18 (spec 189): company B's bill for company A's
-- issued invoice. No purchase order. This shape exists only for this case.
-- The source invoice id is unique, so an invoice has one bill, written in the
-- transaction that takes its number. A line is reached through the bill.
-- Posting accepts the draft and does not rewrite the lines. It writes the
-- supplier invoice's books events in the bill's company (spec 189, 2026-11-16).
DEFINE TABLE OVERWRITE intercompany_bill SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON intercompany_bill TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE source ON intercompany_bill TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE supplier ON intercompany_bill TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE currency ON intercompany_bill TYPE string READONLY;
DEFINE FIELD OVERWRITE issued_on ON intercompany_bill TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE due_on ON intercompany_bill TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON intercompany_bill TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'posted', 'cancelled'];
DEFINE FIELD OVERWRITE version ON intercompany_bill TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE intercompany_bill_source ON intercompany_bill FIELDS source UNIQUE;
DEFINE EVENT OVERWRITE intercompany_bill_kept ON TABLE intercompany_bill
    WHEN ($event = "DELETE" AND $before.state = 'posted') OR ($event = "UPDATE" AND (
        $after.company != $before.company OR $after.source != $before.source
        OR $after.supplier != $before.supplier OR $after.currency != $before.currency
        OR $after.issued_on != $before.issued_on OR $after.due_on != $before.due_on
        OR ($after.state != $before.state AND (
            $before.state != 'draft' OR $after.state NOT IN ['posted', 'cancelled']))
        OR $after.version != $before.version + 1))
    THEN { THROW '{"code":"purchase.intercompany_cannot_move"}' };
-- The figures of the issued invoice (schema version 29), in its currency. The
-- bill does not calculate: they are written with the bill, all or none, they
-- add up, and they are never written over. A bill from before has none.
DEFINE FIELD OVERWRITE net ON intercompany_bill TYPE option<decimal>;
DEFINE FIELD OVERWRITE vat ON intercompany_bill TYPE option<decimal>;
DEFINE FIELD OVERWRITE withheld ON intercompany_bill TYPE option<decimal>;
DEFINE FIELD OVERWRITE rounding ON intercompany_bill TYPE option<decimal>;
DEFINE FIELD OVERWRITE rounding_account ON intercompany_bill TYPE option<string>;
DEFINE FIELD OVERWRITE payable ON intercompany_bill TYPE option<decimal>;
DEFINE EVENT OVERWRITE intercompany_bill_figures ON TABLE intercompany_bill
    WHEN $event != "DELETE"
    THEN {
        LET $figures = [$after.net, $after.vat, $after.withheld, $after.rounding, $after.payable];
        LET $stored = array::len($figures[WHERE $this != NONE]);
        IF $event = "UPDATE" AND (
                $figures != [$before.net, $before.vat, $before.withheld, $before.rounding,
                    $before.payable]
                OR $after.rounding_account != $before.rounding_account)
            OR $stored NOT IN [0, 5] {
            THROW '{"code":"purchase.intercompany_figures"}'
        };
        IF $stored = 5 {
            IF $after.payable != $after.net + $after.vat + $after.rounding - $after.withheld {
                THROW '{"code":"purchase.intercompany_figures"}'
            };
        };
    };
-- The end of the figures.

DEFINE TABLE OVERWRITE intercompany_bill_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE bill ON intercompany_bill_line TYPE record<intercompany_bill> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON intercompany_bill_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON intercompany_bill_line TYPE option<record<product>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE qty ON intercompany_bill_line TYPE decimal READONLY ASSERT $value > 0dec;
-- Below nought only on an advance taken off, whose net is below nought too.
DEFINE FIELD OVERWRITE unit_price ON intercompany_bill_line TYPE decimal READONLY
    ASSERT $value >= 0dec OR ($this.net ?? 0dec) < 0dec;
DEFINE FIELD OVERWRITE vat_rate ON intercompany_bill_line TYPE decimal READONLY;
DEFINE FIELD OVERWRITE discount ON intercompany_bill_line TYPE decimal READONLY
    ASSERT $value >= 0dec AND $value <= 100dec;
-- The code and the fraction of the line's VAT the buyer withholds, as the
-- source invoice's line holds them (schema version 26). A line that withholds
-- nothing, and a line written before these fields, has neither. A bill with
-- one is not posted until the withheld part has an account.
DEFINE FIELD OVERWRITE withholding_code ON intercompany_bill_line TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE withholding_fraction ON intercompany_bill_line TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value > 0dec AND $value <= 1dec);
-- The figures of the issued invoice's line, as it kept them.
DEFINE FIELD OVERWRITE net ON intercompany_bill_line TYPE option<decimal>;
DEFINE FIELD OVERWRITE vat ON intercompany_bill_line TYPE option<decimal>;
DEFINE FIELD OVERWRITE withheld ON intercompany_bill_line TYPE option<decimal>;
DEFINE EVENT OVERWRITE intercompany_bill_line_figures ON TABLE intercompany_bill_line
    WHEN $event = "UPDATE" AND ($after.net != $before.net OR $after.vat != $before.vat
        OR $after.withheld != $before.withheld)
    THEN { THROW '{"code":"purchase.intercompany_figures"}' };
-- The end of the figures.
DEFINE INDEX OVERWRITE intercompany_bill_line_place ON intercompany_bill_line
    FIELDS bill, position UNIQUE;

-- purchase, schema version 21 (spec 196): a supplier's invoice whose day has
-- not arrived. The daily job enters it on that day, and only when the
-- supplier has opted in. The paper itself is still `purchase_invoice`, written
-- once, on the day.
DEFINE TABLE OVERWRITE supplier_bill_draft SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order ON supplier_bill_draft TYPE record<purchase_order>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON supplier_bill_draft TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON supplier_bill_draft TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE day ON supplier_bill_draft TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])$');
DEFINE FIELD OVERWRITE net ON supplier_bill_draft TYPE option<decimal>;
DEFINE FIELD OVERWRITE vat ON supplier_bill_draft TYPE option<decimal>;
DEFINE FIELD OVERWRITE state ON supplier_bill_draft TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'entered'];
DEFINE FIELD OVERWRITE invoice ON supplier_bill_draft TYPE option<record<purchase_invoice>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE company ON supplier_bill_draft TYPE record<company>
    DEFAULT type::record('company', 'the');
DEFINE FIELD OVERWRITE version ON supplier_bill_draft TYPE int DEFAULT 1;
-- One supplier number is held once inside one company (schema version 22).
-- The invoice index is already company, partner and number. This index
-- used to be partner and number for the whole workspace, so company A
-- holding `F-1` stopped company B. Existing rows keep their company, and
-- a pair that was unique stays unique when company is added.
DEFINE INDEX OVERWRITE supplier_bill_draft_number ON supplier_bill_draft FIELDS company, partner, number UNIQUE;
DEFINE EVENT OVERWRITE supplier_bill_draft_version ON TABLE supplier_bill_draft
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE supplier_bill_draft_kept ON TABLE supplier_bill_draft
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.state = 'entered' AND $after.state != 'entered')
    THEN { THROW '{"code":"purchase.bill_hold_kept"}' };

-- purchase, schema version 19 (spec 189): company A pays company B's supplier
-- invoice from A's bank. The row is A's. The books pair is unique on this
-- payment: A's document and B's document. A payment is kept, never edited
-- and never deleted. `owed` below counts it, so a second payment cannot pass
-- what is still open. There is no old row to keep: the table is new.
DEFINE TABLE OVERWRITE intercompany_payment SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON intercompany_payment TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE invoice ON intercompany_payment TYPE record<purchase_invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE bank_account ON intercompany_payment TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE ledger_account ON intercompany_payment TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE amount ON intercompany_payment TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE paid_on ON intercompany_payment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE supplier ON intercompany_payment TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE bill_company ON intercompany_payment TYPE record<company> READONLY;
DEFINE FIELD OVERWRITE counterparty ON intercompany_payment TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_by ON intercompany_payment TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE reference ON intercompany_payment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE payer_document ON intercompany_payment TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE bill_document ON intercompany_payment TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE reconciled ON intercompany_payment TYPE bool VALUE true;
DEFINE INDEX OVERWRITE intercompany_payment_once ON intercompany_payment FIELDS payer_document UNIQUE;
DEFINE INDEX OVERWRITE intercompany_payment_bill_once ON intercompany_payment FIELDS bill_document UNIQUE;
DEFINE INDEX OVERWRITE intercompany_payment_invoice ON intercompany_payment FIELDS invoice;
DEFINE EVENT OVERWRITE intercompany_payment_within_what_is_open ON TABLE intercompany_payment
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.owed < 0dec {
            -- `owed` already includes this payment, so what was open before it
            -- is that remainder plus the amount just written.
            LET $open = <decimal> $after.invoice.owed + <decimal> $after.amount;
            THROW '{"code":"purchase.pays_more_than_open","field":"amount","params":{"open":"'
                + <string> $open + '","currency":"' + fn::json_text($after.invoice.currency) + '"}}'
        };
    };
DEFINE EVENT OVERWRITE intercompany_payment_is_kept ON TABLE intercompany_payment
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.intercompany_payment_kept"}' };

-- What is still open counts an intercompany payment as well as a supplier
-- payment (spec 189). The first definition, above, is what a workspace had
-- before this table existed. This overwrite is the one a read uses.
-- Schema version 22: the return match stays inside this invoice's company.
-- The supplier's number is already unique per company, and another company
-- may enter the same number. A return there does not change this remainder.
-- Nothing stored moves: `owed` is computed, and a row already written stays.
-- Schema version 25: a return comes off at this invoice's prices, not the
-- order's. The line's price is moved by what the paper asked over what it
-- would have asked at the order's prices, and its rate so that the VAT moves
-- the same way; the return invoice is written with the same two numbers
-- (`Asked::factors`). A paper that says what the order did, and a row without
-- the two fields, move nothing.
DEFINE FIELD OVERWRITE owed ON purchase_invoice COMPUTED {
    LET $invoice = $this.id;
    LET $key = $this.number_key;
    LET $supplier = $this.partner;
    -- The number is unique per company. A return in another company that
    -- reuses it does not lower this paper (spec 189). `$this` inside the
    -- return query is the return, so the invoice's company is bound first.
    -- A row written before the field reads as `company:the`.
    LET $company = $this.company ?? type::record('company', 'the');
    LET $gross = <decimal> $this.net + <decimal> $this.vat;
    LET $paid = <decimal> math::sum(
        SELECT VALUE amount FROM purchase_payment
        WHERE invoice = $invoice AND voided_at = NONE);
    -- Keep the payment table's company permission in its own query scope.
    -- On 4.1 a restricted session cannot compile this select inline in owed.
    LET $intercompany_total = |$bill: record<purchase_invoice>| <decimal> math::sum(
        SELECT VALUE amount FROM intercompany_payment WHERE invoice = $bill);
    LET $across = $intercompany_total($invoice);
    -- `$this` inside the return query is the return, so the invoice's number
    -- and supplier are bound first.
    LET $net = <decimal> $this.net;
    LET $vat = <decimal> $this.vat;
    LET $at_price = $this.at_price;
    LET $at_rates = $this.at_rates;
    LET $returned = <decimal> math::sum(
        SELECT VALUE {
            LET $line = $this.receipt.order_line;
            LET $places = $this.invoice.places ?? 2;
            LET $as_ordered = $at_price = NONE OR $at_rates = NONE
                OR (fn::money_half_up($at_price, $places) = $net
                    AND fn::money_half_up($at_rates, $places) = $vat);
            LET $by_price = IF $as_ordered OR $at_price <= 0dec THEN 1dec
                ELSE $net / $at_price END;
            LET $by_rate = IF $as_ordered OR $at_rates <= 0dec OR $by_price <= 0dec THEN 1dec
                ELSE $vat / $at_rates / $by_price END;
            RETURN fn::money_line_gross(
                $this.qty,
                $line.unit_price * ((100dec - ($line.discount ?? 0dec)) / 100dec) * $by_price,
                0dec, $line.vat_rate * $by_rate, $places);
        }
        FROM purchase_return
        WHERE fn::fold_key(string::replace(string::trim(supplier_invoice_number), ' ', '')) = $key
          AND receipt.order_line.purchase_order.partner = $supplier
          AND record::id(receipt.order_line.purchase_order.company ?? type::record('company', 'the')) = record::id($company));
    LET $debited = <decimal> math::sum(
        SELECT VALUE net + vat FROM purchase_debit_note WHERE invoice = $invoice);
    RETURN $gross + $debited - $paid - $across - $returned;
};

-- A debit note on a supplier's invoice (spec 196, 2026-11-17). Its own
-- sequence, the day the person chose, and the extra net and VAT. It raises
-- what is still open. Kept as written. Schema version 21.
DEFINE TABLE OVERWRITE purchase_debit_note SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON purchase_debit_note TYPE record<purchase_invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON purchase_debit_note TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z0-9]{3}[0-9]{4}[0-9]{9}$');
DEFINE FIELD OVERWRITE day ON purchase_debit_note TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE net ON purchase_debit_note TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat ON purchase_debit_note TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE reason ON purchase_debit_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE company ON purchase_debit_note TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the')
    READONLY;
DEFINE FIELD OVERWRITE created_by ON purchase_debit_note TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON purchase_debit_note TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE purchase_debit_note_number ON purchase_debit_note FIELDS company, number UNIQUE;
DEFINE INDEX OVERWRITE purchase_debit_note_of ON purchase_debit_note FIELDS invoice;
DEFINE EVENT OVERWRITE purchase_debit_note_is_kept ON TABLE purchase_debit_note
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.debit_kept"}' };
