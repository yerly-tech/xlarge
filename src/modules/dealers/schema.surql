-- dealers, schema version 4 (spec 189): an order belongs to its sales order's
-- company.
--
-- dealers, schema version 3 (spec 086, spec 178): a partner selling a business's
-- products as its dealer, the catalog it is offered at its tier's price, the
-- one link through which a dealer's Yerly business orders, what it has
-- ordered through it, and a website lead offered to one reseller.
--
-- Every number here is a decimal (contract rule 13). Nothing derivable is
-- stored: a dealer's price is its catalog price less its tier's discount,
-- worked out when it is asked for; what a dealer owes is read from the
-- invoices and from its orders held here.

-- ─────────────────────────────── the card ─────────────────────────────
--
-- One card per partner, its id the partner's, so two people marking one
-- partner write one card (docs/invariants.md 189). The partner is fixed when
-- the card is made (183) and must be this workspace's own (185); the person
-- who made it is kept (182). Archived is the card's own flag: the partner is
-- untouched, and an archived dealer's link answers nobody (855).
DEFINE TABLE OVERWRITE dealer SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON dealer TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE territory ON dealer TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
-- The tier is one of four (190), standard when nobody chose (191).
DEFINE FIELD OVERWRITE tier ON dealer TYPE string DEFAULT 'standard'
    ASSERT $value IN ['standard', 'silver', 'gold', 'platinum'];
-- In the workspace's own currency; none is no limit.
DEFINE FIELD OVERWRITE credit_limit ON dealer TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 1000000000000dec);
DEFINE FIELD OVERWRITE note ON dealer TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE active ON dealer TYPE bool DEFAULT true;
-- On the public reseller list. Off until somebody lists the card, so a
-- partner's name and city are not published by being a dealer alone.
DEFINE FIELD OVERWRITE listed ON dealer TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON dealer TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON dealer TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON dealer TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE dealer_partner ON dealer FIELDS partner UNIQUE;
DEFINE EVENT OVERWRITE dealer_version_moves ON TABLE dealer
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"dealers.stale","field":"version"}' };

-- The turn every order through the door takes for its dealer, in its own
-- transaction (spec 086, decision 4): a read takes part in no conflict, so two
-- orders at once would both count what the dealer owes before either was
-- written, and both pass the limit. Both write this row instead, so one goes
-- again and counts what the other held. Its id is the dealer's.
DEFINE TABLE OVERWRITE dealer_turn SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE turns ON dealer_turn TYPE int DEFAULT 0;

-- ────────────────────────────── the catalog ────────────────────────────
--
-- A tier's discount on the catalog price, 0 to 100 per cent; a tier with no
-- row takes nothing off. Its id is the tier.
DEFINE TABLE OVERWRITE dealer_tier SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE discount ON dealer_tier TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE version ON dealer_tier TYPE int DEFAULT 1;

-- A product the business opens to its dealers, its id the product's: the
-- price before VAT in the workspace's own currency, and the VAT rate an order
-- line takes. Closed is out of the catalog and of new orders (355); the row
-- stays, so opening it again keeps its price.
DEFINE TABLE OVERWRITE dealer_price SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON dealer_price TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE price ON dealer_price TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
DEFINE FIELD OVERWRITE vat ON dealer_price TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE active ON dealer_price TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON dealer_price TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE dealer_price_version_moves ON TABLE dealer_price
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"dealers.stale","field":"version"}' };

-- What the business writes for its dealers, shown on its brand page through
-- the door. One row, `dealer_brand:workspace`.
DEFINE TABLE OVERWRITE dealer_brand SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE text ON dealer_brand TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE version ON dealer_brand TYPE int DEFAULT 1;

-- ─────────────────────────────── the link ──────────────────────────────
--
-- A dealer's one link, its id the dealer's, so a dealer has one live link at
-- most whatever is asked at once: pending while an invitation waits, active
-- once claimed, revoked when the business ends it. The code, the key and the
-- Yerly business are rows of their own whose ids are what is looked up, so
-- each is one at most by its id alone (864, 856).
DEFINE TABLE OVERWRITE dealer_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE dealer ON dealer_link TYPE record<dealer> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON dealer_link TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'active', 'revoked'];
DEFINE FIELD OVERWRITE business_id ON dealer_link TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 64;
DEFINE FIELD OVERWRITE business_name ON dealer_link TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE invited_by ON dealer_link TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE invited_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE code_until ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE claimed_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE revoked_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_call_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON dealer_link TYPE int DEFAULT 1;

-- An invitation's code, by the SHA-256 of what was shown once: spent by the
-- claim that finds it, so a code is claimed once (864).
DEFINE TABLE OVERWRITE dealer_code SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE link ON dealer_code TYPE record<dealer_link> READONLY;
DEFINE FIELD OVERWRITE until ON dealer_code TYPE datetime READONLY;

-- A claimed link's key, by the SHA-256 of what the claim answered once. Only
-- an active link has one (865); revoking takes it away (862).
DEFINE TABLE OVERWRITE dealer_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE link ON dealer_key TYPE record<dealer_link> READONLY;

-- A Yerly business linked here, by its id: one business, one active link in
-- this workspace.
DEFINE TABLE OVERWRITE dealer_business SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE link ON dealer_business TYPE record<dealer_link> READONLY;

-- ────────────────────────────── the orders ─────────────────────────────
--
-- An order placed through the door, held against the dealer's credit limit
-- until its sales order is invoiced or cancelled, then released; failed
-- when no sales order could be made of it. The lines are what was ordered at
-- the price the server set (369), never one the caller sent: `ordered`.
DEFINE TABLE OVERWRITE dealer_order SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The sales order's company, set as that order is made. One from before version
-- 4 is given it by `orders.rs`.
DEFINE FIELD OVERWRITE company ON dealer_order TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $value ?? $before.company ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE dealer ON dealer_order TYPE record<dealer> READONLY;
DEFINE FIELD OVERWRITE link ON dealer_order TYPE record<dealer_link> READONLY;
DEFINE FIELD OVERWRITE reference ON dealer_order TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 100;
DEFINE FIELD OVERWRITE note ON dealer_order TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 2000;
-- What it comes to with its VAT, in the workspace's own currency.
DEFINE FIELD OVERWRITE amount ON dealer_order TYPE decimal READONLY
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE currency ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered ON dealer_order TYPE array<object> READONLY;
DEFINE FIELD OVERWRITE ordered.*.product ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered.*.sku ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered.*.qty ON dealer_order TYPE decimal READONLY;
DEFINE FIELD OVERWRITE ordered.*.price ON dealer_order TYPE decimal READONLY;
DEFINE FIELD OVERWRITE ordered.*.vat ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered.*.rate ON dealer_order TYPE decimal READONLY;
DEFINE FIELD OVERWRITE state ON dealer_order TYPE string DEFAULT 'held'
    ASSERT $value IN ['held', 'released', 'failed'];
-- The sales order made of it, by id, once.
DEFINE FIELD OVERWRITE sales_order ON dealer_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON dealer_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE dealer_order_by_dealer ON dealer_order FIELDS dealer, state;
DEFINE INDEX OVERWRITE dealer_order_by_link ON dealer_order FIELDS link, created_at;
DEFINE EVENT OVERWRITE dealer_order_once_ordered ON TABLE dealer_order
    WHEN $event = "UPDATE" AND $before.sales_order != NONE
         AND $after.sales_order != $before.sales_order
    THEN { THROW '{"code":"dealers.already_ordered"}' };

-- ──────────────────────── a website lead, offered ─────────────────────
--
-- One row per lead, its id the lead's, so two offers of one lead write one
-- row. The lead itself stays in CRM and is read through the port this
-- module owns. The country, city and province are the visitor's place, kept
-- so a decline can offer the next reseller the same place. `declined` is
-- the resellers who already said no, by id.
DEFINE TABLE OVERWRITE dealer_lead SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE dealer ON dealer_lead TYPE record<dealer>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE country ON dealer_lead TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE city ON dealer_lead TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE province ON dealer_lead TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE how ON dealer_lead TYPE string
    ASSERT $value IN ['place', 'manual'];
DEFINE FIELD OVERWRITE state ON dealer_lead TYPE string
    ASSERT $value IN ['offered', 'accepted', 'declined'];
DEFINE FIELD OVERWRITE declined ON dealer_lead TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE declined.* ON dealer_lead TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE version ON dealer_lead TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE created_at ON dealer_lead TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE dealer_lead_by_dealer ON dealer_lead FIELDS dealer, state;
DEFINE EVENT OVERWRITE dealer_lead_version_moves ON TABLE dealer_lead
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"dealers.stale","field":"version"}' };
