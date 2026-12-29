-- subcontracting, schema version 6 (spec 189): each company that sends to a
-- subcontractor has its own place for them, and an order keeps the one its
-- components were sent to. An order from before was the first company's place.
--
-- subcontracting, schema version 5 (spec 189): an order belongs to the company
-- of the shelf its components leave, and what came back is reached through it.
--
-- subcontracting, schema version 1 (spec 117): subcontractors, each a
-- supplier with a place of stock's it holds, and the orders sent to them:
-- components out to their place, the goods made of them back onto a shelf
-- carrying the components' cost and the fee, the fee owed in the books.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- A subcontractor: a supplier partner registered once, by its own id.
DEFINE TABLE OVERWRITE subcontractor SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON subcontractor TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE specialty ON subcontractor TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
-- The internal place of stock's it holds for the first company, by code. What
-- another company sends to is stock's to say.
DEFINE FIELD OVERWRITE place ON subcontractor TYPE string READONLY;
DEFINE FIELD OVERWRITE note ON subcontractor TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE archived ON subcontractor TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON subcontractor TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON subcontractor TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON subcontractor TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE subcontractor_partner ON subcontractor FIELDS partner UNIQUE;
DEFINE EVENT OVERWRITE subcontractor_version_moves ON TABLE subcontractor
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"subcontracting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE subcontractor_is_kept ON TABLE subcontractor
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"subcontracting.kept"}' };

-- An order to a subcontractor: so many of a bill's product, at a fee a
-- unit. Draft → sending → sent → receiving → received, or cancelled as a
-- draft; sending and receiving are the guard moves, made at the version read
-- before a component moves, so two at once leave one.
DEFINE TABLE OVERWRITE subcontract_order SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON subcontract_order TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON subcontract_order TYPE string READONLY;
DEFINE INDEX OVERWRITE subcontract_order_code ON subcontract_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE subcontractor ON subcontract_order TYPE record<subcontractor> READONLY;
-- The bill of manufacturing's it is made by, by id, and what it makes.
DEFINE FIELD OVERWRITE bill ON subcontract_order TYPE string READONLY;
DEFINE FIELD OVERWRITE sku ON subcontract_order TYPE string READONLY;
DEFINE FIELD OVERWRITE qty ON subcontract_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE fee ON subcontract_order TYPE decimal ASSERT $value >= 0dec;
-- The internal place the components leave and the goods come back to.
DEFINE FIELD OVERWRITE shelf ON subcontract_order TYPE string;
-- The place the components were sent to, by code: the sender's own, written as
-- they are sent. An order sent before version 6 has none, and
-- reads the one the subcontractor was registered with.
DEFINE FIELD OVERWRITE place ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE note ON subcontract_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE state ON subcontract_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sending', 'sent', 'receiving', 'received', 'cancelled'];
-- The components as sent: each product, its batch and how many.
DEFINE FIELD OVERWRITE parts ON subcontract_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE parts.* ON subcontract_order TYPE object;
DEFINE FIELD OVERWRITE parts.*.sku ON subcontract_order TYPE string;
DEFINE FIELD OVERWRITE parts.*.lot ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE parts.*.qty ON subcontract_order TYPE decimal ASSERT $value > 0dec;
-- What receiving wrote: the components' cost, the goods' worth and batch.
DEFINE FIELD OVERWRITE materials ON subcontract_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE worth ON subcontract_order TYPE option<decimal>;
-- Version 4 keeps the fee posted at receipt. Earlier receipts have no such field.
DEFINE FIELD OVERWRITE posted_fee ON subcontract_order TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE lot ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE sent_on ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE received_on ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON subcontract_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON subcontract_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON subcontract_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE subcontract_order_state ON subcontract_order FIELDS state;
-- An order from before version 5 is given its shelf's company by `orders.rs`.
DEFINE EVENT OVERWRITE subcontract_order_a_move_is_one_of_its_ways ON TABLE subcontract_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'sending'], ['sending', 'sent'], ['sending', 'draft'],
             ['sent', 'receiving'], ['receiving', 'received'], ['receiving', 'sent'],
             ['draft', 'cancelled']]
    THEN { THROW '{"code":"subcontracting.not_now","field":"state"}' };
-- Received or cancelled, an order is what it was: received once. One from
-- before version 5 takes its company, once.
DEFINE EVENT OVERWRITE subcontract_order_done_is_final ON TABLE subcontract_order
    WHEN $event = "UPDATE" AND $before.state IN ['received', 'cancelled']
         AND ($before.company != NONE OR $after.state != $before.state)
    THEN { THROW '{"code":"subcontracting.final","field":"state"}' };
DEFINE EVENT OVERWRITE subcontract_order_version_moves ON TABLE subcontract_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"subcontracting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE subcontract_order_is_never_deleted ON TABLE subcontract_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"subcontracting.kept"}' };

-- subcontracting, schema version 2 (spec 178, C27): the purchase order
-- raised for the fee when the order is sent. The id as text. The order is
-- written through purchase's door, and this field is not a record link.
DEFINE FIELD OVERWRITE purchase_order ON subcontract_order TYPE option<string>;

-- subcontracting, schema version 3 (spec 178, C27): the subcontractor's own
-- portal, and what they say came back. A link is one per subcontractor, its
-- secret kept only as a digest; a return is one per order, recorded by the
-- subcontractor from the portal and read by the workshop before it receives.

DEFINE TABLE OVERWRITE subcontractor_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE subcontractor ON subcontractor_link TYPE record<subcontractor>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE link_hash ON subcontractor_link TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE issued_by ON subcontractor_link TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE issued_at ON subcontractor_link TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE expires_at ON subcontractor_link TYPE datetime;
DEFINE FIELD OVERWRITE withdrawn_at ON subcontractor_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_opened_at ON subcontractor_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON subcontractor_link TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE subcontractor_link_hash ON subcontractor_link FIELDS link_hash UNIQUE;
DEFINE EVENT OVERWRITE subcontractor_link_is_one_per_subcontractor ON TABLE subcontractor_link
    WHEN $event = "CREATE"
         AND count(SELECT id FROM subcontractor_link
                   WHERE subcontractor = $after.subcontractor LIMIT 1) > 1
    THEN { THROW '{"code":"subcontracting.link_exists","field":"subcontractor"}' };
DEFINE EVENT OVERWRITE subcontractor_link_version_moves ON TABLE subcontractor_link
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"subcontracting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE subcontractor_link_is_kept ON TABLE subcontractor_link
    WHEN $event = "DELETE" THEN { THROW '{"code":"subcontracting.kept"}' };

-- What the subcontractor says came back: how many, which batch, and a note.
-- One row per order, its id the order's, so a second answer replaces the first
-- until the workshop receives the goods.
DEFINE TABLE OVERWRITE subcontract_return SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order ON subcontract_return TYPE record<subcontract_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON subcontract_return TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE lot ON subcontract_return TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE note ON subcontract_return TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE returned_on ON subcontract_return TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE recorded_by ON subcontract_return TYPE string;
DEFINE FIELD OVERWRITE recorded_at ON subcontract_return TYPE datetime
    VALUE $before ?? time::now();
DEFINE FIELD OVERWRITE version ON subcontract_return TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE subcontract_return_version_moves ON TABLE subcontract_return
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"subcontracting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE subcontract_return_is_kept ON TABLE subcontract_return
    WHEN $event = "DELETE" THEN { THROW '{"code":"subcontracting.kept"}' };
DEFINE EVENT OVERWRITE subcontract_return_belongs_to_a_sent_order ON TABLE subcontract_return
    WHEN $event != "DELETE" AND $after.order.state != 'sent'
    THEN { THROW '{"code":"subcontracting.return_not_open","field":"state"}' };
