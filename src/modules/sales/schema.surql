-- sales, schema version 27: confirmation saves and freezes the requested
-- advance in minor units. Existing orders keep their recorded values.
--
-- sales, schema version 24: a draft line edit and automatic confirmation
-- contend on the same order. Installing the event changes no existing rows.
--
-- sales, schema version 22 (spec 189): a team named on a record belongs to the
-- record's company, and a target to the company it was set in. A row from
-- before is given its company once.
--
-- sales, schema version 21 (comments only): a price rule's minimum margin is
-- hundredths of the major unit in every currency.
--
-- sales, schema version 20: versions 13 through 19 stay, and each DEFINE
-- OVERWRITE is idempotent. A second apply does not rewrite a row.
-- Version 20 adds the durable down-payment intent written atomically with a
-- quote's acceptance and its order. No existing row is rewritten.
-- Version 18 freezes the salesperson once the order leaves draft. No row
-- is rewritten.
-- Version 13 (spec 191) is the prepayment percent on a quote, an order and
-- a quote template, and the product's invoice policy stays on products at
-- that module's schema version 7. Version 14 (spec 189) is the company on a
-- quote, an order and a subscription. A row written before the company
-- field reads as `company:the` and is not rewritten. Version 15 keeps both.
-- Version 16 (spec 191, round 3) adds a price list, a partner level that
-- names one, the customer's level, and an optional price list on a rule.
-- No price list means the default list. An older rule is not rewritten.
-- Version 17 (spec 189) is the select wall. The company was stored in
-- version 14. The note beside the subscription table says what a read sees.
--
-- sales, schema version 1: quotes (spec 013).
--
-- A quote is for one customer, in one currency, and its lines say what is
-- offered: a test panel, a product, or words. A line keeps what it was priced
-- with — the quantity, the unit price before tax, the discount and the VAT per
-- cent — and nothing it can be worked out from: a line's amount and a quote's
-- totals are computed where they are read (contract rule 3), half up at the
-- currency's places (ADR 0007).
--
-- Applied twice with no effect the second time.

DEFINE TABLE OVERWRITE quote SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- sales, schema version 14 (spec 189): the company this quote belongs to.
-- A row written before the field has none stored, and a read treats that as
-- `company:the`. The value
-- fills on the next write of that row and then stays. This migration does
-- not rewrite a row.
DEFINE FIELD OVERWRITE company ON quote TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');

-- The number the customer quotes back: TKF-2026-0001, from the workspace's
-- gapless series. A revision keeps the number with the next revision count, so
-- TKF-2026-0001 R1 replaces TKF-2026-0001.
DEFINE FIELD OVERWRITE code ON quote TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE revision ON quote TYPE int READONLY DEFAULT 0
    ASSERT $value >= 0;
-- One number and revision is one quote of one company (spec 189). The
-- workspace's first company keeps the series already printed.
DEFINE INDEX OVERWRITE quote_code_revision ON quote FIELDS company, code, revision UNIQUE;

-- A customer: a partner that is one, read through the link (the partners
-- module publishes `kind`). A supplier is not quoted.
DEFINE FIELD OVERWRITE partner ON quote TYPE record<partner>
    ASSERT record::exists($value) AND $value.kind IN ['customer', 'both'];

-- ISO 4217. Whether the workspace offers it is checked where it is chosen;
-- here, that it is a code.
DEFINE FIELD OVERWRITE currency ON quote TYPE string
    ASSERT string::matches($value, '^[A-Z]{3}$');

-- The last day it may be sent or accepted, in the workspace's own day.
DEFINE FIELD OVERWRITE valid_until ON quote TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON quote TYPE option<string>;
-- What a loyalty code took off the quote, in whole minor units (spec 178, A54;
-- spec 200). Nought until a code is presented; the lines and their VAT are
-- reduced by the same share where the quote is read.
DEFINE FIELD OVERWRITE loyalty_discount ON quote TYPE int DEFAULT 0
    ASSERT $value >= 0;
-- sales, schema version 13 (spec 191): a prepayment percent, or none. An
-- integer from 1 to 100. The amount is worked out from the order's gross.
DEFINE FIELD OVERWRITE prepayment_percent ON quote TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 100);

-- Draft, sent, then accepted or rejected — or superseded by its revision. The
-- state machine is the database's, so no second writer moves a quote a way the
-- product does not allow; accepted, rejected and superseded are final.
DEFINE FIELD OVERWRITE state ON quote TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sent', 'accepted', 'rejected', 'superseded'];
DEFINE EVENT OVERWRITE quote_state_moves ON TABLE quote
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            draft: ['sent'],
            sent: ['accepted', 'rejected', 'superseded'],
            accepted: [],
            rejected: [],
            superseded: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"sales.quote_cannot_move","field":"state","params":{"from":"'
                + 'sales.quote_state.' + $before.state
                + '","to":"' + 'sales.quote_state.' + $after.state + '"}}'
        };
    };

-- What the customer was sent is what they decide on: once a quote leaves
-- draft, its customer, currency, validity and note stay as they were sent.
DEFINE EVENT OVERWRITE quote_frozen_once_sent ON TABLE quote
    WHEN $event = "UPDATE" AND $before.state != 'draft'
        AND ($before.partner != $after.partner OR $before.currency != $after.currency
             OR $before.valid_until != $after.valid_until OR $before.note != $after.note
             OR (type::is_decimal($before.loyalty_discount) != true
             AND $before.loyalty_discount != $after.loyalty_discount)
             OR ($before.prepayment_percent ?? NONE) != ($after.prepayment_percent ?? NONE))
    THEN { THROW '{"code":"sales.quote_not_draft","field":"state","params":{"state":"'
        + 'sales.quote_state.' + $before.state + '"}}' };

-- The workspace's days it was sent and decided on, and by whom.
DEFINE FIELD OVERWRITE sent_on ON quote TYPE option<string>;
DEFINE FIELD OVERWRITE decided_on ON quote TYPE option<string>;
DEFINE FIELD OVERWRITE decided_by ON quote TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON quote TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON quote TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON quote TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE quote_version_moves ON TABLE quote
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };

DEFINE INDEX OVERWRITE quote_partner ON quote FIELDS partner;
DEFINE INDEX OVERWRITE quote_state ON quote FIELDS state;

-- One line of a quote.
DEFINE TABLE OVERWRITE quote_line SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE quote ON quote_line TYPE record<quote> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON quote_line TYPE int ASSERT $value >= 1;

-- What is offered: a test panel, a product, or neither, when the words are the
-- whole of it. Never both.
DEFINE FIELD OVERWRITE panel ON quote_line TYPE option<record<test_panel>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE product ON quote_line TYPE option<record<product>>
    ASSERT $value = NONE OR (record::exists($value) AND $this.panel = NONE);

DEFINE FIELD OVERWRITE description ON quote_line TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 500;
-- More than nought and at most a thousand million, as the previous system held.
DEFINE FIELD OVERWRITE qty ON quote_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 1000000000dec;
DEFINE FIELD OVERWRITE unit ON quote_line TYPE option<string>;
-- Before tax, in the quote's currency, at most a million million.
DEFINE FIELD OVERWRITE unit_price ON quote_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
-- A per cent off the line, nought when none.
DEFINE FIELD OVERWRITE discount ON quote_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
-- The VAT rate it was priced with, kept as it was: a rate put away later, or
-- a law that changed, changes no line already written.
DEFINE FIELD OVERWRITE vat_code ON quote_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE vat_rate ON quote_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE version ON quote_line TYPE int DEFAULT 1;
-- Shown on the quote, and out of the total until a choice row says the seller
-- or the customer added it. Set when the line is written; the priced fields
-- stay frozen once the quote is sent, so adding it does not update this row.
DEFINE FIELD OVERWRITE optional ON quote_line TYPE bool DEFAULT false;

DEFINE EVENT OVERWRITE quote_line_version_moves ON TABLE quote_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };

-- A line is written, changed or taken off only while its quote is a draft:
-- what was sent is what the customer decides on.
DEFINE EVENT OVERWRITE quote_line_only_on_a_draft ON TABLE quote_line
    WHEN (IF $event = "DELETE" THEN $before.quote ELSE $after.quote END).state != 'draft'
    THEN { THROW '{"code":"sales.quote_not_draft","field":"state","params":{"state":"'
        + 'sales.quote_state.' + (IF $event = "DELETE" THEN $before.quote ELSE $after.quote END).state
        + '"}}' };

DEFINE INDEX OVERWRITE quote_line_order ON quote_line FIELDS quote, position;

-- What a product or a test panel sells for (spec 013): its list price before
-- tax, in the workspace's own currency, and the VAT rate a line takes when
-- nobody chooses another. Sales' own table rather than fields on theirs: a
-- module reads only what it owns (contract rule 10), and a price list is the
-- start of the per-customer price lists year two brings. Its id is the item's
-- kind and id, so an item has one entry.
DEFINE TABLE OVERWRITE list_price SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON list_price TYPE option<record<product>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE panel ON list_price TYPE option<record<test_panel>> READONLY
    ASSERT $value = NONE OR (record::exists($value) AND $this.product = NONE);
DEFINE FIELD OVERWRITE price ON list_price TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 1000000000000dec);
-- The rate's code: a rate's code never changes and a rate is never deleted.
DEFINE FIELD OVERWRITE vat ON list_price TYPE option<string>
    ASSERT $value = NONE OR string::len(string::trim($value)) > 0;

-- sales, schema version 2: sales orders (spec 015).
--
-- An order is what the customer asked to be delivered, in one currency, with
-- the same lines a quote has and kept the same way: what each was priced with,
-- and nothing worked out from it. Written by hand or from an accepted quote,
-- once per quote; numbered SIP-2026-0001 from the workspace's gapless series;
-- draft, then confirmed, or cancelled. What is reserved and shipped against it
-- is stock's, which reads the order through this module's published functions.
DEFINE TABLE OVERWRITE sales_order SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- sales, schema version 14 (spec 189): the company this order belongs to.
-- A row written before the field has none stored, and a read treats that as
-- `company:the`. The value
-- fills on the next write of that row and then stays. This migration does
-- not rewrite a row.
DEFINE FIELD OVERWRITE company ON sales_order TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');

DEFINE FIELD OVERWRITE code ON sales_order TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
-- One number is one order of one company (spec 189). Another company may
-- use the same number, counted on its own series.
DEFINE INDEX OVERWRITE sales_order_code ON sales_order FIELDS company, code UNIQUE;
DEFINE FIELD OVERWRITE partner ON sales_order TYPE record<partner>
    ASSERT record::exists($value) AND $value.kind IN ['customer', 'both'];
DEFINE FIELD OVERWRITE currency ON sales_order TYPE string
    ASSERT string::matches($value, '^[A-Z]{3}$');
-- The accepted quote it was written from, if it was: one order per quote,
-- checked where the order is written from it.
DEFINE FIELD OVERWRITE quote ON sales_order TYPE option<record<quote>> READONLY
    ASSERT $value = NONE OR (record::exists($value) AND $value.state = 'accepted');
DEFINE INDEX OVERWRITE sales_order_quote ON sales_order FIELDS quote;
DEFINE FIELD OVERWRITE note ON sales_order TYPE option<string>;
-- What a loyalty code took off the order, in whole minor units (spec 178, A54;
-- spec 200).
DEFINE FIELD OVERWRITE loyalty_discount ON sales_order TYPE int DEFAULT 0
    ASSERT $value >= 0;
-- sales, schema version 13 (spec 191): the percent copied from the quote, and
-- whether that prepayment is still due. A hand-written order has neither.
DEFINE FIELD OVERWRITE prepayment_percent ON sales_order TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 100);
-- The amount the seller asked for at confirmation. Later lines change
-- the sale, but do not reopen its advance.
DEFINE FIELD OVERWRITE confirmed_advance ON sales_order TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE prepayment_state ON sales_order TYPE option<string>
    ASSERT $value = NONE OR $value IN ['due', 'paid'];

-- Draft, then confirmed or cancelled; a confirmed order may still be
-- cancelled, and stock refuses that once anything of it has been shipped.
DEFINE FIELD OVERWRITE state ON sales_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'confirmed', 'cancelled'];
DEFINE EVENT OVERWRITE sales_order_state_moves ON TABLE sales_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            draft: ['confirmed', 'cancelled'],
            confirmed: ['cancelled'],
            cancelled: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"sales.order_cannot_move","field":"state","params":{"from":"'
                + 'sales.order_state.' + $before.state
                + '","to":"' + 'sales.order_state.' + $after.state + '"}}'
        };
    };
-- A prepayment still due is not a confirmed order. Settling sets the state
-- to paid in the same write that confirms (spec 191).
DEFINE EVENT OVERWRITE sales_order_confirms_after_prepayment ON TABLE sales_order
    WHEN $event = "UPDATE" AND $before.state = 'draft' AND $after.state = 'confirmed'
        AND ($before.prepayment_state ?? NONE) = 'due'
        AND ($after.prepayment_state ?? NONE) != 'paid'
    THEN { THROW '{"code":"sales.prepayment_due","field":"state"}' };
-- What was confirmed is what is delivered: its customer, currency, note
-- and salesperson stay as they were confirmed.
DEFINE EVENT OVERWRITE sales_order_frozen_once_confirmed ON TABLE sales_order
    WHEN $event = "UPDATE" AND $before.state != 'draft'
        AND ($before.partner != $after.partner OR $before.currency != $after.currency
             OR $before.note != $after.note
             OR (type::is_decimal($before.loyalty_discount) != true
             AND $before.loyalty_discount != $after.loyalty_discount)
             OR ($before.confirmed_advance ?? NONE) != ($after.confirmed_advance ?? NONE)
             OR ($before.prepayment_percent ?? NONE) != ($after.prepayment_percent ?? NONE)
             OR ($before.prepayment_state ?? NONE) != ($after.prepayment_state ?? NONE)
             OR ($before.salesperson ?? NONE) != ($after.salesperson ?? NONE))
    THEN { THROW '{"code":"sales.order_not_draft","field":"state","params":{"state":"'
        + 'sales.order_state.' + $before.state + '"}}' };

DEFINE FIELD OVERWRITE confirmed_on ON sales_order TYPE option<string>;
DEFINE FIELD OVERWRITE cancelled_on ON sales_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON sales_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON sales_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON sales_order TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE sales_order_version_moves ON TABLE sales_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE INDEX OVERWRITE sales_order_partner ON sales_order FIELDS partner;
DEFINE INDEX OVERWRITE sales_order_state ON sales_order FIELDS state;

-- sales, schema version 20 (spec 200): the outside payment call cannot join
-- the local acceptance transaction, so its intent commits beside the order.
-- The key is derived from the quote and its accepted version. A pending row
-- remains visible and retryable after a failed call.
DEFINE TABLE OVERWRITE sales_payment_intent SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE quote ON sales_payment_intent TYPE record<quote> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE order ON sales_payment_intent TYPE record<sales_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE accepted_version ON sales_payment_intent TYPE int READONLY
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE key ON sales_payment_intent TYPE string READONLY
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE amount_minor ON sales_payment_intent TYPE int READONLY
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE currency ON sales_payment_intent TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE state ON sales_payment_intent TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'requested'];
DEFINE INDEX OVERWRITE sales_payment_intent_quote ON sales_payment_intent FIELDS quote UNIQUE;
DEFINE INDEX OVERWRITE sales_payment_intent_order ON sales_payment_intent FIELDS order UNIQUE;
DEFINE INDEX OVERWRITE sales_payment_intent_key ON sales_payment_intent FIELDS key UNIQUE;

-- One line of an order, the same shape as a quote's.
DEFINE TABLE OVERWRITE sales_order_line SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE sales_order ON sales_order_line TYPE record<sales_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON sales_order_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE panel ON sales_order_line TYPE option<record<test_panel>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE product ON sales_order_line TYPE option<record<product>>
    ASSERT $value = NONE OR (record::exists($value) AND $this.panel = NONE);
DEFINE FIELD OVERWRITE description ON sales_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE qty ON sales_order_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 1000000000dec;
DEFINE FIELD OVERWRITE unit ON sales_order_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON sales_order_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
DEFINE FIELD OVERWRITE discount ON sales_order_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat_code ON sales_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE vat_rate ON sales_order_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE version ON sales_order_line TYPE int DEFAULT 1;
-- sales, schema version 8 (spec 178, C18): the supplier ships this line
-- straight to the customer. Absent is false, which is every line written
-- before the choice existed.
DEFINE FIELD OVERWRITE dropship ON sales_order_line TYPE bool DEFAULT false;
DEFINE EVENT OVERWRITE sales_order_line_version_moves ON TABLE sales_order_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
-- sales, schema version 9 (spec 178, A40): a confirmed order takes a new
-- line, and that line's VAT can change. A re-invoiced expense is such a
-- line. Quantity, price, product and the rest sales owns stay as confirmed.
-- A line is taken off only while the order is a draft. A cancelled order
-- changes nothing. A confirmed line may still gain another module's own
-- fields: a service line marked for it records the project it opened
-- (spec 178, A38). Once the order has an invoice, invoice's event refuses
-- the new line and the VAT change. Sales does not read that table.
DEFINE EVENT OVERWRITE sales_order_line_only_on_a_draft ON TABLE sales_order_line
    WHEN (IF $event = "DELETE" THEN $before.sales_order ELSE $after.sales_order END).state != 'draft'
        AND (IF $event = "DELETE" THEN true
             ELSE IF $event = "CREATE" THEN
                 (IF $event = "DELETE" THEN $before.sales_order ELSE $after.sales_order END).state != 'confirmed'
             ELSE
                 $before.position != $after.position
                 OR $before.panel != $after.panel
                 OR $before.product != $after.product
                 OR $before.description != $after.description
                 OR $before.qty != $after.qty
                 OR $before.unit != $after.unit
                 OR $before.unit_price != $after.unit_price
                 OR $before.discount != $after.discount
                 OR $before.dropship != $after.dropship
                 OR (
                     (IF $event = "DELETE" THEN $before.sales_order ELSE $after.sales_order END).state != 'confirmed'
                     AND ($before.vat_code != $after.vat_code OR $before.vat_rate != $after.vat_rate)
                 )
             END)
    THEN { THROW '{"code":"sales.order_not_draft","field":"state","params":{"state":"'
        + 'sales.order_state.' + (IF $event = "DELETE" THEN $before.sales_order ELSE $after.sales_order END).state
        + '"}}' };
DEFINE EVENT OVERWRITE sales_order_line_moves_advance ON TABLE sales_order_line
    WHEN $event IN ['CREATE','UPDATE','DELETE'] THEN {
        LET $parent_order = IF $event = 'DELETE' THEN $before.sales_order ELSE $after.sales_order END;
        UPDATE type::record('sales_order',record::id($parent_order)) SET version += 1 WHERE state = 'draft' AND prepayment_state = 'due';
    };
DEFINE INDEX OVERWRITE sales_order_line_order ON sales_order_line FIELDS sales_order, position;

-- sales, schema version 3: subscriptions, salespeople and targets (spec 018).
--
-- A subscription is a customer's standing order for one product at a price,
-- every month or every year, ABO-2026-0001: a draft, then active, then
-- cancelled. While active its quantity, price and period change; a cancelled
-- one changes no more. Its next day is worked out from its first day and how
-- many periods it has written (`periods`), so a subscription that started on
-- the 31st is written on the last day of a short month and on the 31st again
-- after it, rather than drifting to the 28th for ever.
-- sales, schema version 17 (spec 189): the select wall. The company was
-- stored in version 14. A list, a row and the figures read only the
-- companies this request belongs to. The daily renew stays open: it writes
-- each subscription's own order.
DEFINE TABLE OVERWRITE sales_subscription SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- sales, schema version 14 (spec 189): the company the subscription belongs
-- to. The order it writes is that company's, even when the daily job runs
-- with no company of its own.
-- A row written before the field has none stored, and a read treats that as
-- `company:the`. The value fills on the next write of that row and then stays.
-- This migration does not rewrite a row.
DEFINE FIELD OVERWRITE company ON sales_subscription TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON sales_subscription TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE sales_subscription_code ON sales_subscription FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON sales_subscription TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON sales_subscription TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE description ON sales_subscription TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE unit ON sales_subscription TYPE option<string>;
DEFINE FIELD OVERWRITE qty ON sales_subscription TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit_price ON sales_subscription TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat_code ON sales_subscription TYPE string;
DEFINE FIELD OVERWRITE currency ON sales_subscription TYPE string;
DEFINE FIELD OVERWRITE period ON sales_subscription TYPE string
    ASSERT $value IN ['monthly', 'yearly'];
DEFINE FIELD OVERWRITE start_on ON sales_subscription TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE next_on ON sales_subscription TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE periods ON sales_subscription TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE state ON sales_subscription TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'active', 'cancelled'];
DEFINE FIELD OVERWRITE note ON sales_subscription TYPE option<string>;
DEFINE FIELD OVERWRITE salesperson ON sales_subscription TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE created_by ON sales_subscription TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON sales_subscription TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON sales_subscription TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE sales_subscription_due ON sales_subscription FIELDS state, next_on;
DEFINE EVENT OVERWRITE sales_subscription_state_moves ON TABLE sales_subscription
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { draft: ['active', 'cancelled'], active: ['cancelled'], cancelled: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"sales.subscription_cannot_move","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE sales_subscription_ends_cancelled ON TABLE sales_subscription
    WHEN ($event = "UPDATE" AND $before.state = 'cancelled') OR $event = "DELETE"
    THEN { THROW '{"code":"sales.subscription_cancelled","field":"state"}' };
DEFINE EVENT OVERWRITE sales_subscription_version_moves ON TABLE sales_subscription
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };

-- The subscription a sales order was written for, and the period.
DEFINE FIELD OVERWRITE subscription ON sales_order TYPE option<record<sales_subscription>> READONLY;
DEFINE FIELD OVERWRITE period_on ON sales_order TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE sales_order_subscription ON sales_order FIELDS subscription;
-- One order per subscription and period: its id is the pair, so a job run
-- twice on a day, or a person pressing at the same moment, writes one. Kept
-- apart from the order because most orders have no subscription.
DEFINE TABLE OVERWRITE sales_subscription_period SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sales_order ON sales_subscription_period TYPE record<sales_order> READONLY;
DEFINE EVENT OVERWRITE sales_subscription_period_stays ON TABLE sales_subscription_period
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"sales.period_written"}' };

-- Who sold it: whoever wrote it, changeable while it is a draft.
-- Once the order leaves draft, sales_order_frozen_once_confirmed refuses
-- a later change. Existing rows are not rewritten.
DEFINE FIELD OVERWRITE salesperson ON sales_order TYPE option<record<app_user>>;
DEFINE INDEX OVERWRITE sales_order_salesperson ON sales_order FIELDS salesperson, confirmed_on;

-- A salesperson's target for a month, YYYY-MM, in the workspace's currency,
-- with the commission paid on what they sell. One per person, month and
-- company: it is weighed against that company's orders.
DEFINE TABLE OVERWRITE sales_target SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON sales_target TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE person ON sales_target TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE month ON sales_target TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE amount ON sales_target TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE commission_rate ON sales_target TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 100dec);
DEFINE FIELD OVERWRITE version ON sales_target TYPE int DEFAULT 1;
-- A target from before version 22 is given it by `targets.rs`.
DEFINE INDEX OVERWRITE sales_target_one ON sales_target FIELDS person, month, company UNIQUE;

-- sales, schema version 4: a sales team (spec 178). A name, a leader and its
-- members. Which quote, order, lead or deal it is on is this module's own
-- row: crm already uses sales, so the link is not a field on crm's tables.
DEFINE TABLE OVERWRITE sales_team SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON sales_team TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON sales_team VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE leader ON sales_team TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE archived ON sales_team TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON sales_team TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON sales_team TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE sales_team_name ON sales_team FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE sales_team_version_moves ON TABLE sales_team
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sales_team_is_kept ON TABLE sales_team
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"sales.team_kept"}' };

DEFINE TABLE OVERWRITE sales_team_member SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE team ON sales_team_member TYPE record<sales_team> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE member ON sales_team_member TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE sales_team_member_one ON sales_team_member FIELDS team, member UNIQUE;
DEFINE EVENT OVERWRITE sales_team_member_stays ON TABLE sales_team_member
    WHEN $event = "UPDATE"
    THEN { THROW '{"code":"sales.team_member_stays"}' };

-- One team on one document, in the document's company.
DEFINE TABLE OVERWRITE sales_team_on SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON sales_team_on TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE kind ON sales_team_on TYPE string
    ASSERT $value IN ['quote', 'order', 'lead', 'deal'];
DEFINE FIELD OVERWRITE document ON sales_team_on TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE team ON sales_team_on TYPE record<sales_team>
    ASSERT record::exists($value);
-- A row from before version 22 is given its document's by `teams.rs`.
DEFINE INDEX OVERWRITE sales_team_on_one ON sales_team_on FIELDS company, kind, document UNIQUE;

-- sales, schema version 7: quote templates and optional lines (spec 178, A30).
--
-- A template is lines, a note and how many days a quote stays valid. Applying
-- it appends those lines onto a draft. An optional line is a choice, not a
-- change to the priced row: `quote_line_choice` is the record that it was added,
-- and only then does it count in the total or copy onto the order.

DEFINE TABLE OVERWRITE quote_template SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON quote_template TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE note ON quote_template TYPE option<string>;
DEFINE FIELD OVERWRITE validity_days ON quote_template TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
-- sales, schema version 13 (spec 191): applying the template copies this
-- percent onto the quote. None copies nothing.
DEFINE FIELD OVERWRITE prepayment_percent ON quote_template TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 100);
DEFINE FIELD OVERWRITE version ON quote_template TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE created_by ON quote_template TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON quote_template TYPE datetime DEFAULT time::now() READONLY;

DEFINE TABLE OVERWRITE quote_template_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE template ON quote_template_line TYPE record<quote_template> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON quote_template_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE panel ON quote_template_line TYPE option<record<test_panel>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE product ON quote_template_line TYPE option<record<product>>
    ASSERT $value = NONE OR (record::exists($value) AND $this.panel = NONE);
DEFINE FIELD OVERWRITE description ON quote_template_line TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE qty ON quote_template_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 1000000000dec;
DEFINE FIELD OVERWRITE unit ON quote_template_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON quote_template_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
DEFINE FIELD OVERWRITE discount ON quote_template_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat_code ON quote_template_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE vat_rate ON quote_template_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE optional ON quote_template_line TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON quote_template_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE quote_template_line_order ON quote_template_line FIELDS template, position;

-- One row per optional line that was added. The line itself is not updated, so
-- a sent quote's priced fields stay what was sent. Deleted only while the
-- quote is still a draft; once added on a sent quote, it stays added.
DEFINE TABLE OVERWRITE quote_line_choice SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE line ON quote_line_choice TYPE record<quote_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE quote ON quote_line_choice TYPE record<quote> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE added_by ON quote_line_choice TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE created_at ON quote_line_choice TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE quote_line_choice_line ON quote_line_choice FIELDS line UNIQUE;
DEFINE INDEX OVERWRITE quote_line_choice_quote ON quote_line_choice FIELDS quote;

DEFINE EVENT OVERWRITE quote_line_choice_is_an_optional_line ON TABLE quote_line_choice
    WHEN $event = "CREATE"
    THEN {
        IF $after.line.optional != true {
            THROW '{"code":"sales.line_not_optional","field":"line"}'
        };
        IF $after.quote != $after.line.quote {
            THROW '{"code":"sales.line_not_found","field":"line"}'
        };
        LET $state = $after.quote.state;
        IF !($state IN ['draft', 'sent']) {
            THROW '{"code":"sales.quote_not_open","field":"state","params":{"state":"'
                + 'sales.quote_state.' + $state + '"}}'
        };
    };
DEFINE EVENT OVERWRITE quote_line_choice_leaves_only_a_draft ON TABLE quote_line_choice
    WHEN $event = "DELETE" AND $before.quote.state != 'draft'
    THEN { THROW '{"code":"sales.quote_not_draft","field":"state","params":{"state":"'
        + 'sales.quote_state.' + $before.quote.state + '"}}' };
DEFINE EVENT OVERWRITE quote_line_choice_is_not_rewritten ON TABLE quote_line_choice
    WHEN $event = "UPDATE"
    THEN { THROW '{"code":"sales.stale","field":"line"}' };

-- PDF pages appended to the printed quote, in `position` order. The file is
-- an attachment id: the bytes stay in the file store. Written only while the
-- quote is a draft, so a sent quote prints the pages it was sent with.
DEFINE TABLE OVERWRITE quote_extra_page SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE quote ON quote_extra_page TYPE record<quote> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON quote_extra_page TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE file ON quote_extra_page TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON quote_extra_page TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE pages ON quote_extra_page TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE created_at ON quote_extra_page TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE quote_extra_page_place ON quote_extra_page FIELDS quote, position UNIQUE;
DEFINE INDEX OVERWRITE quote_extra_page_quote ON quote_extra_page FIELDS quote;

DEFINE EVENT OVERWRITE quote_extra_page_only_on_a_draft ON TABLE quote_extra_page
    WHEN (IF $event = "DELETE" THEN $before.quote ELSE $after.quote END).state != 'draft'
    THEN { THROW '{"code":"sales.quote_not_draft","field":"state","params":{"state":"'
        + 'sales.quote_state.' + (IF $event = "DELETE" THEN $before.quote ELSE $after.quote END).state
        + '"}}' };

-- sales, schema version 10: one ordered list of price rules (spec 178, A27).
--
-- The first rule in the user's own order that matches is the price. A lower
-- sequence is earlier. The same sequence breaks the tie by id, ascending.
-- An empty customer and an empty group are everyone, including a walk-in.
-- An empty product is every product. A rule is archived, never deleted.

DEFINE TABLE OVERWRITE sale_price_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sequence ON sale_price_rule TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE product ON sale_price_rule TYPE option<record<product>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE partner ON sale_price_rule TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE partner_tag ON sale_price_rule TYPE option<record<partner_tag>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE min_qty ON sale_price_rule TYPE decimal DEFAULT 1dec
    ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE valid_from ON sale_price_rule TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])$');
DEFINE FIELD OVERWRITE valid_to ON sale_price_rule TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])$');
DEFINE FIELD OVERWRITE basis ON sale_price_rule TYPE string
    ASSERT $value IN ['fixed', 'list', 'cost'];
DEFINE FIELD OVERWRITE amount ON sale_price_rule TYPE decimal ASSERT $value >= 0dec;
-- Minimum margin in hundredths of the major unit in every currency.
DEFINE FIELD OVERWRITE min_margin_kurus ON sale_price_rule TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE archived ON sale_price_rule TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON sale_price_rule TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE sale_price_rule_version_moves ON TABLE sale_price_rule
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sale_price_rule_is_kept ON TABLE sale_price_rule
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"sales.price_rule_kept"}' };
DEFINE EVENT OVERWRITE sale_price_rule_dates ON TABLE sale_price_rule
    WHEN ($event = "CREATE" OR $event = "UPDATE")
        AND $after.valid_from != NONE AND $after.valid_to != NONE
        AND $after.valid_to < $after.valid_from
    THEN { THROW '{"code":"sales.price_rule_range"}' };

-- sales, schema version 12: a product line names a variant (spec 187).
-- The default variant when none is named. A text or panel line has none.
-- Existing lines keep NONE in the column; they read as the product's default
-- variant (the migration of spec 187: nothing else on the line moves).
DEFINE FIELD OVERWRITE variant ON quote_line TYPE option<record<product_variant>>
    ASSERT $value = NONE OR (record::exists($value)
        AND $this.product != NONE AND $value.product = $this.product);
DEFINE FIELD OVERWRITE variant ON sales_order_line TYPE option<record<product_variant>>
    ASSERT $value = NONE OR (record::exists($value)
        AND $this.product != NONE AND $value.product = $this.product);
DEFINE FIELD OVERWRITE created_at ON sales_order_line TYPE datetime DEFAULT time::now() READONLY;

-- sales, schema version 16 (spec 191, round 3): a price list, a partner level
-- that names one, and which customers are on that level and shown in public.
-- A rule with no price list stays on the default list. DEFINE OVERWRITE does
-- not rewrite a row. The most specific price is chosen in the application:
-- a rule for this customer, then the level's list, then the default list,
-- then the product's list price.

DEFINE TABLE OVERWRITE sale_price_list SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON sale_price_list TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE version ON sale_price_list TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE sale_price_list_version_moves ON TABLE sale_price_list
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sale_price_list_is_kept ON TABLE sale_price_list
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"sales.price_list_kept"}' };

DEFINE TABLE OVERWRITE sale_partner_level SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON sale_partner_level TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE price_list ON sale_partner_level TYPE record<sale_price_list>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sequence ON sale_partner_level TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON sale_partner_level TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE sale_partner_level_version_moves ON TABLE sale_partner_level
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sale_partner_level_is_kept ON TABLE sale_partner_level
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"sales.partner_level_kept"}' };

DEFINE TABLE OVERWRITE sale_customer_level SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON sale_customer_level TYPE record<partner>
    ASSERT record::exists($value) AND $value.kind IN ['customer', 'both'];
DEFINE FIELD OVERWRITE level ON sale_customer_level TYPE record<sale_partner_level>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE public ON sale_customer_level TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON sale_customer_level TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE sale_customer_level_partner ON sale_customer_level FIELDS partner UNIQUE;
DEFINE EVENT OVERWRITE sale_customer_level_version_moves ON TABLE sale_customer_level
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sale_customer_level_is_kept ON TABLE sale_customer_level
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"sales.customer_level_kept"}' };

-- An empty price list is the default list. A rule written before this field
-- reads as NONE and is not rewritten.
DEFINE FIELD OVERWRITE price_list ON sale_price_rule TYPE option<record<sale_price_list>>
    ASSERT $value = NONE OR record::exists($value);
