-- repair, schema version 3 (spec 189): an order belongs to the company of the
-- shelf its parts come from. Its quote, its removed parts and its product's trip
-- are reached through it.
--
-- repair, schema version 2 (spec 094; spec 178 C36): repairs of a product brought
-- in, and
-- of one unit of it by its batch or serial, with their spare parts and
-- labour, repaired once and invoiced once.
--
-- An order moves draft → confirmed → under repair → repairing → repaired,
-- or is cancelled before it is repaired (docs/invariants.md 1095).
-- Repairing is three writes, each whole: the order out of repair at the
-- version read (so two repairs at once leave one, 1076), each part off the
-- order's shelf into production through stock's own move, and the order
-- repaired with the books told what the parts cost. A part the shelf has not
-- got puts back the parts before it and the order back under repair.

DEFINE TABLE OVERWRITE repair_order SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON repair_order TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON repair_order TYPE string READONLY;
DEFINE INDEX OVERWRITE repair_order_code ON repair_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE product ON repair_order TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sku ON repair_order TYPE string READONLY;
-- The unit, by its batch's or serial's code, of that product only.
DEFINE FIELD OVERWRITE lot ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE partner ON repair_order TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE priority ON repair_order TYPE int DEFAULT 1
    ASSERT $value >= 0 AND $value <= 3;
DEFINE FIELD OVERWRITE reference ON repair_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 100;
DEFINE FIELD OVERWRITE description ON repair_order TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE planned_at ON repair_order TYPE option<datetime>;
-- The internal place of stock's the parts come from.
DEFINE FIELD OVERWRITE shelf ON repair_order TYPE string;
-- A new order is a draft (1095).
DEFINE FIELD OVERWRITE state ON repair_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'confirmed', 'under_repair', 'repairing', 'repaired', 'cancelled'];
DEFINE FIELD OVERWRITE fitted ON repair_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE fitted.* ON repair_order TYPE object;
DEFINE FIELD OVERWRITE fitted.*.kind ON repair_order TYPE string ASSERT $value IN ['part', 'labour'];
DEFINE FIELD OVERWRITE fitted.*.sku ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE fitted.*.lot ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE fitted.*.name ON repair_order TYPE string;
DEFINE FIELD OVERWRITE fitted.*.qty ON repair_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE fitted.*.price ON repair_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE fitted.*.vat ON repair_order TYPE string;
DEFINE FIELD OVERWRITE fitted.*.rate ON repair_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE fitted.*.chargeable ON repair_order TYPE bool;
-- What the parts cost as they were used, written as the order is repaired.
DEFINE FIELD OVERWRITE parts_cost ON repair_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE repaired_at ON repair_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE repaired_on ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE reason ON repair_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- The invoice draft its chargeable lines became, once.
DEFINE FIELD OVERWRITE invoice ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON repair_order TYPE datetime DEFAULT time::now() READONLY;
-- Who opened it. None where the order was written before the field.
DEFINE FIELD OVERWRITE opened_by ON repair_order TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE version ON repair_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE repair_order_lot ON repair_order FIELDS sku, lot;
-- An order from before version 3 is given its shelf's company by `orders.rs`.
DEFINE EVENT OVERWRITE repair_order_a_move_is_one_of_its_ways ON TABLE repair_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'confirmed'], ['confirmed', 'under_repair'],
             ['under_repair', 'repairing'], ['repairing', 'repaired'], ['repairing', 'under_repair'],
             ['draft', 'cancelled'], ['confirmed', 'cancelled'], ['under_repair', 'cancelled']]
    THEN { THROW '{"code":"repair.not_now","field":"state"}' };
-- Repaired or cancelled, an order is what it was: only its invoice is
-- written, once.
DEFINE EVENT OVERWRITE repair_order_repaired_is_final ON TABLE repair_order
    WHEN $event = "UPDATE" AND $before.state IN ['repaired', 'cancelled']
         AND ($after.state != $before.state OR $after.fitted != $before.fitted
              OR $after.description != $before.description OR $after.shelf != $before.shelf
              OR $after.lot != $before.lot OR $after.partner != $before.partner
              OR ($before.invoice != NONE AND $after.invoice != $before.invoice))
    THEN { THROW '{"code":"repair.repaired","field":"state"}' };
DEFINE EVENT OVERWRITE repair_order_lines_while_open ON TABLE repair_order
    WHEN $event = "UPDATE" AND $after.fitted != $before.fitted
         AND $before.state NOTINSIDE ['draft', 'confirmed', 'under_repair']
    THEN { THROW '{"code":"repair.not_open","field":"fitted"}' };
DEFINE EVENT OVERWRITE repair_order_version_moves ON TABLE repair_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"repair.stale","field":"version"}' };
DEFINE EVENT OVERWRITE repair_order_is_never_deleted ON TABLE repair_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"repair.kept"}' };

-- The quote sent to the customer for the chargeable lines, and whether they
-- accepted it (spec 178, C36). The quote itself belongs to sales.
DEFINE TABLE OVERWRITE repair_quote SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order ON repair_quote TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE quote ON repair_quote TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE accepted ON repair_quote TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON repair_quote TYPE int DEFAULT 1;
-- The order it is reached through (spec 189). A row from before version 3
-- names it by its text only.
DEFINE FIELD OVERWRITE repair_order ON repair_quote TYPE option<record<repair_order>>
    VALUE type::record('repair_order', $this.order);
UPDATE repair_quote SET repair_order = type::record('repair_order', order), version = version + 1
    WHERE repair_order = NONE;
DEFINE INDEX OVERWRITE repair_quote_order ON repair_quote FIELDS order UNIQUE;
DEFINE EVENT OVERWRITE repair_quote_version_moves ON TABLE repair_quote
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"repair.stale","field":"version"}' };

-- A part taken off the product: back onto a shelf, or thrown away.
DEFINE TABLE OVERWRITE repair_removed SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order ON repair_removed TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE sku ON repair_removed TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON repair_removed TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE qty ON repair_removed TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE lot ON repair_removed TYPE option<string>;
DEFINE FIELD OVERWRITE destination ON repair_removed TYPE string
    ASSERT $value IN ['stock', 'scrap'];
DEFINE FIELD OVERWRITE shelf ON repair_removed TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE posted ON repair_removed TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON repair_removed TYPE int DEFAULT 1;
-- The order it is reached through (spec 189). A row from before version 3
-- names it by its text only.
DEFINE FIELD OVERWRITE repair_order ON repair_removed TYPE option<record<repair_order>>
    VALUE type::record('repair_order', $this.order);
UPDATE repair_removed SET repair_order = type::record('repair_order', order), version = version + 1
    WHERE repair_order = NONE;
DEFINE INDEX OVERWRITE repair_removed_order ON repair_removed FIELDS order;

-- The product received onto the order's shelf, and sent back to the customer,
-- each once.
DEFINE TABLE OVERWRITE repair_goods SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order ON repair_goods TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE received ON repair_goods TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE returned ON repair_goods TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON repair_goods TYPE int DEFAULT 1;
-- The order it is reached through (spec 189). A row from before version 3
-- names it by its text only.
DEFINE FIELD OVERWRITE repair_order ON repair_goods TYPE option<record<repair_order>>
    VALUE type::record('repair_order', $this.order);
UPDATE repair_goods SET repair_order = type::record('repair_order', order), version = version + 1
    WHERE repair_order = NONE;
DEFINE INDEX OVERWRITE repair_goods_order ON repair_goods FIELDS order UNIQUE;
DEFINE EVENT OVERWRITE repair_goods_version_moves ON TABLE repair_goods
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"repair.stale","field":"version"}' };
