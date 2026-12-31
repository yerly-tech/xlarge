-- partners, schema version 16: withdraw unused credits on refund.
-- partners, schema version 15: look up a tax number by its indexed key.
--
-- partners, schema version 14.
--
-- Written to be applied twice with no effect the second time: the server brings
-- a tenant up to date on its own, nobody runs a migration by hand.
--
-- Every rule here is a rule the application cannot forget, which is the whole
-- point (docs/invariants.md, the private legacy gaps notes section 3.1).

DEFINE TABLE OVERWRITE partner SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE code ON partner TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 24
    -- The client sees a code, never a sentence (ADR 0007).
    PERMISSIONS FULL;
DEFINE FIELD OVERWRITE name ON partner TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE kind ON partner TYPE string
    ASSERT $value IN ["customer", "supplier", "both"]
    DEFAULT "customer";
DEFINE FIELD OVERWRITE tax_number ON partner TYPE option<string>;
-- Optional, and checked where it is written: the rule is the event below, not
-- an ASSERT here, so the refusal carries the code the client already knows.
DEFINE FIELD OVERWRITE email ON partner TYPE option<string>;
-- How to reach them: a telephone number, the postal address and its city.
-- The laboratory's report names the customer's address (ISO/IEC 17025
-- §7.8.2.1 e); an invoice will name it too.
DEFINE FIELD OVERWRITE phone ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE address ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE city ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE archived ON partner TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON partner TYPE datetime DEFAULT time::now() READONLY;
-- Set by the database on every write, so a second code path cannot forget it.
-- The legacy system left this to the repository layer and the field drifted
-- (docs/invariants.md, the patron_notes row).
DEFINE FIELD OVERWRITE updated_at ON partner TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
-- Optimistic concurrency: an update carries the version it read, so two people
-- editing the same partner cannot overwrite each other silently. The previous
-- system wrote the whole record back with no token at all.
DEFINE FIELD OVERWRITE version ON partner TYPE int DEFAULT 1;

-- Optimistic concurrency, enforced. Rust builds `WHERE version = $version`, but
-- a hook, another module or a hand-written statement would not, and an
-- application-layer rule that a second code path can skip is exactly the defect
-- the private legacy gaps notes section 3.1 says loses invariants silently. The version
-- must move by exactly one on every update; anything else is someone writing
-- over a copy they did not read.
DEFINE EVENT OVERWRITE partner_version_moves ON TABLE partner
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"partners.stale","field":"version"}' };

-- An address is an address at every door. `checks = ["email"]` on the form
-- (surfaces/form.toml) refused a malformed one in the browser, and the importer
-- refused one in a spreadsheet, but `partners.create` stored whatever it was
-- given: an agent, a script or the browser's own request replayed put
-- `sadfsadf` in the column and it came back on the list. One rule, three doors,
-- one answer — the promise the catalog's `check` list is written under
-- (src/catalog/src/lib.rs, src/apps/web/src/checks.ts).
--
-- An event rather than an ASSERT, and for a reason of its own: a field rule's
-- refusal reaches the caller as the generic `db.invalid_value`
-- (src/platform/src/error.rs, extract_field_rule), and this one has to carry
-- `field.not_an_email` — the code the client and the importer already answer
-- with — so that the three doors say the same words on the same box. The same
-- choice `maintenance_plan.interval_days` makes, one module away. The thrown
-- text is a literal nobody can type into (error.rs, extract_thrown).
--
-- `string::is_email` takes `dev@localhost` (measured on surrealdb 3.2.4), so
-- this does not repeat the dot rule that once refused the development account.
DEFINE EVENT OVERWRITE partner_email_is_an_address ON TABLE partner
    WHEN $event != "DELETE"
    THEN {
        IF $after.email != NONE AND !string::is_email($after.email) {
            THROW '{"code":"field.not_an_email","field":"email"}'
        };
    };

-- One code per tenant. The database is the tenant, so this is simply unique.
DEFINE INDEX OVERWRITE partner_code_unique ON partner FIELDS code UNIQUE;
DEFINE INDEX OVERWRITE partner_name_search ON partner FIELDS name
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE INDEX OVERWRITE partner_code_search ON partner FIELDS code
    FULLTEXT ANALYZER xlarge_search BM25;

-- partners, schema version 13: what a partner is found by when somebody says
-- its whole name (issue 342). Computed on every write; the platform gives the
-- rows that were here before theirs, once, through the default.
DEFINE FIELD OVERWRITE name_key ON partner TYPE string
    DEFAULT ''
    VALUE fn::name_key(name);
DEFINE INDEX OVERWRITE partner_name_key ON partner FIELDS name_key;

-- Partner codes come from the workspace's number series (`partners.code`), not
-- from counting rows: two requests at the same moment must not receive the same
-- number. They came from a `SEQUENCE` once, whose position a takeout does not
-- carry; the series is a row, and comes back with the rest.

-- partners, schema version 4: a tax number is one partner's (spec 020).
--
-- Its check digits are checked where it is written (`tax_number_checked`); here,
-- that no other partner has it: an invoice names its customer by it, and two
-- partners with one number are one customer counted twice.
DEFINE EVENT OVERWRITE partner_tax_number_is_one_partner_s ON TABLE partner
    WHEN $event != "DELETE" AND $after.tax_number != NONE
    THEN {
        LET $tax_number = $after.tax_number;
        IF count(SELECT id FROM partner
                 WHERE tax_number = $tax_number AND id != $after.id) > 0 {
            THROW '{"code":"partners.tax_number_taken","field":"taxNumber"}'
        };
    };
-- partners, schema version 12: the index is unique, the way a code and a GLN
-- are. The event above still names `partners.tax_number_taken` when it can
-- see the other row. Two creates at once both used to pass that count.
-- NONE is not a number, and a unique index skips it, so many partners may
-- have no tax number. A workspace that already holds two rows with one
-- number keeps those rows: applying this stops and names `partner_tax_number`,
-- and the next boot tries again once that pair is one partner. No tax
-- number is rewritten.
DEFINE INDEX OVERWRITE partner_tax_number ON partner FIELDS tax_number UNIQUE;

-- partners, schema version 5: a company has contacts, invoice and delivery
-- addresses, a split address, a country and a province, a GLN, tags, and its
-- own bank accounts (spec 178). The old address and city stay, so a document
-- that already names them still can.
DEFINE FIELD OVERWRITE street ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE street_number ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE unit ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 20);
DEFINE FIELD OVERWRITE zip ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 16);
DEFINE FIELD OVERWRITE country ON partner TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE province ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
-- partners, schema version 14: what an e-invoice and a despatch advice name
-- apart: the district of the city, and a person's first and family name. All
-- optional. Nothing is guessed from the name or the city a partner already has.
DEFINE FIELD OVERWRITE district ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE first_name ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE family_name ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE gln ON partner TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{13}$');
DEFINE FIELD OVERWRITE parent ON partner TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
-- company, or a contact / invoice address / delivery address under one.
DEFINE FIELD OVERWRITE relation ON partner TYPE string
    ASSERT $value IN ["company", "contact", "invoice", "delivery"]
    DEFAULT "company";
DEFINE INDEX OVERWRITE partner_gln ON partner FIELDS gln UNIQUE;
DEFINE INDEX OVERWRITE partner_parent ON partner FIELDS parent;
DEFINE EVENT OVERWRITE partner_relation_is_under_a_company ON TABLE partner
    WHEN $event != "DELETE"
    THEN {
        IF $after.relation = "company" AND $after.parent != NONE {
            THROW '{"code":"partners.place_has_no_parent","field":"parent"}'
        };
        IF $after.relation != "company"
            AND ($after.parent = NONE OR $after.parent.relation != "company") {
            THROW '{"code":"partners.place_needs_a_company","field":"parent"}'
        };
    };

DEFINE TABLE OVERWRITE partner_tag SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON partner_tag TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON partner_tag VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE partner_tag_name ON partner_tag FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE archived ON partner_tag TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON partner_tag TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE partner_tag_version_moves ON TABLE partner_tag
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"partners.stale","field":"version"}' };
DEFINE EVENT OVERWRITE partner_tag_is_kept ON TABLE partner_tag
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"partners.tag_kept"}' };

DEFINE TABLE OVERWRITE partner_tag_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON partner_tag_link TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE tag ON partner_tag_link TYPE record<partner_tag>
    ASSERT record::exists($value) AND $value.archived = false;
DEFINE INDEX OVERWRITE partner_tag_link_once ON partner_tag_link FIELDS partner, tag UNIQUE;

DEFINE TABLE OVERWRITE partner_bank SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON partner_bank TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE iban ON partner_bank TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) >= 15 AND string::len($value) <= 34);
DEFINE FIELD OVERWRITE holder ON partner_bank TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 120);
DEFINE FIELD OVERWRITE archived ON partner_bank TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON partner_bank TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE partner_bank_iban ON partner_bank FIELDS partner, iban UNIQUE;
DEFINE EVENT OVERWRITE partner_bank_version_moves ON TABLE partner_bank
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"partners.stale","field":"version"}' };
DEFINE EVENT OVERWRITE partner_bank_is_kept ON TABLE partner_bank
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"partners.bank_kept"}' };

-- partners, schema version 6: two partners that are one may be joined (spec
-- 178, B50). The kept partner is the older one. The other is archived, with
-- the kept one named on it, so a picker hides it already and a second merge
-- is refused. What pointed at it that this module owns moves once; the
-- platform's files with `about = partner:<the other>` move with it.
DEFINE FIELD OVERWRITE merged_into ON partner TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE partner_merged_into ON partner FIELDS merged_into;
DEFINE EVENT OVERWRITE partner_merged_stays_merged ON TABLE partner
    WHEN $event = "UPDATE" AND $before.merged_into != NONE
         AND $after.merged_into != $before.merged_into
    THEN { THROW '{"code":"partners.merged_already","field":"mergedInto"}' };

DEFINE TABLE OVERWRITE partner_merge SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kept ON partner_merge TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE merged ON partner_merge TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE by ON partner_merge TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE documents ON partner_merge TYPE int DEFAULT 0 READONLY
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE at ON partner_merge TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE partner_merge_once ON partner_merge FIELDS kept, merged UNIQUE;
DEFINE INDEX OVERWRITE partner_merge_merged ON partner_merge FIELDS merged UNIQUE;
DEFINE EVENT OVERWRITE partner_merge_is_kept ON TABLE partner_merge
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"partners.merge_kept"}' };

-- partners, schema version 7: one address under a company may be the default
-- (spec 178, B14). A company itself stays false. Existing rows read as false
-- until one is chosen; choosing one clears the others in the same write.
DEFINE FIELD OVERWRITE preferred ON partner TYPE bool DEFAULT false;

-- partners, schema version 11 (spec 196): a partner opts in to the daily job
-- posting their future drafts on the draft's own day. Off until chosen, so a
-- partner written before this field is not posted for them.
DEFINE FIELD OVERWRITE auto_post ON partner TYPE bool DEFAULT false;

-- partners, schema version 8: a partner's place on the map (spec 192). The
-- coordinates are decimal degrees, filled by the geocoding port when somebody
-- asks; nothing is looked up in the background.
DEFINE FIELD OVERWRITE latitude ON partner TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= -90dec AND $value <= 90dec);
DEFINE FIELD OVERWRITE longitude ON partner TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= -180dec AND $value <= 180dec);
DEFINE INDEX OVERWRITE partner_coordinates ON partner FIELDS latitude, longitude;

-- partners, schema version 9 (spec 191): one electronic address, and a
-- Leitweg-ID for an XRechnung buyer reference. A row written before the
-- fields reads as none. The check digits are checked where the value is
-- written. A partner bank account may also name its BIC.
DEFINE FIELD OVERWRITE leitweg_id ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) >= 5 AND string::len($value) <= 48);
DEFINE FIELD OVERWRITE endpoint_scheme ON partner TYPE option<string>
    ASSERT $value = NONE OR $value IN ['0088', '0204', '0106', '0208', '9952'];
DEFINE FIELD OVERWRITE endpoint_id ON partner TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 48);
DEFINE FIELD OVERWRITE bic ON partner_bank TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{6}[A-Z0-9]{2}([A-Z0-9]{3})?$');

-- ─────────────────────────── credits (spec 192) ───────────────────────────
--
-- turkish-on-purpose: the lira's minor unit is named by its own name.
-- One wallet a workspace, in credits. A purchase is paid in whole kuruş
-- through the payment engine; a call to an outside service spends credits.
-- Nothing here holds a key or a person's data. The wallet may not go below
-- nought, and the ledger keeps every move after it.
DEFINE TABLE OVERWRITE credit_wallet SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE left ON credit_wallet TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON credit_wallet TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE credit_wallet_version_moves ON TABLE credit_wallet
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"partners.stale","field":"version"}' };

-- What one move did, and what was left. `kind` names the service that spent
-- it, never free text a screen writes.
DEFINE TABLE OVERWRITE credit_entry SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON credit_entry TYPE string
    ASSERT $value IN ['purchase', 'sms', 'enrichment', 'mining', 'reveal', 'grant', 'refund'];
DEFINE FIELD OVERWRITE credits ON credit_entry TYPE int ASSERT $value != 0;
DEFINE FIELD OVERWRITE left_after ON credit_entry TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE reference ON credit_entry TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 120;
DEFINE FIELD OVERWRITE note ON credit_entry TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE at ON credit_entry TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE credit_entry_at ON credit_entry FIELDS at;

-- A purchase of credits, waiting on its payment. The transaction is the
-- payment module's id as text, so this schema does not require its tables.
DEFINE TABLE OVERWRITE credit_purchase SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE credits ON credit_purchase TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE amount_kurus ON credit_purchase TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE currency ON credit_purchase TYPE string ASSERT string::len($value) = 3;
DEFINE FIELD OVERWRITE state ON credit_purchase TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'paid', 'cancelled', 'refunded'];
DEFINE FIELD OVERWRITE transaction ON credit_purchase TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 120;
DEFINE FIELD OVERWRITE created_at ON credit_purchase TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON credit_purchase TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE credit_purchase_version_moves ON TABLE credit_purchase
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"partners.stale","field":"version"}' };
DEFINE EVENT OVERWRITE credit_purchase_moves ON TABLE credit_purchase
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['pending', 'paid'], ['pending', 'cancelled'], ['paid', 'refunded']]
    THEN { THROW '{"code":"partners.credits_cannot_move","field":"state"}' };


-- Later top-ups cannot replace a package already spent. The lowest credit count
-- since this package arrived bounds what can be taken from it.
DEFINE FIELD OVERWRITE unused ON credit_purchase COMPUTED {
    LET $ref = 'purchase:' + record::id($this.id);
    LET $at = (SELECT VALUE at FROM credit_entry WHERE reference = $ref AND kind = 'purchase' LIMIT 1)[0];
    IF $at = NONE { 0 } ELSE {
        math::min(array::append((SELECT VALUE left_after FROM credit_entry WHERE at >= $at), $this.credits))
    }
};
DEFINE EVENT OVERWRITE credit_purchase_return ON TABLE credit_purchase
    WHEN $event = 'UPDATE' AND $before.state = 'paid' AND $after.state = 'refunded'
    THEN {
        LET $unused = $after.id.unused;
        IF $unused > 0 {
            LET $remaining = (UPDATE credit_wallet:the SET left -= $unused, version += 1 RETURN VALUE left);
            CREATE credit_entry SET kind = 'refund', credits = -$unused, left_after = $remaining[0],
                reference = 'purchase:' + record::id($after.id);
        };
    };
