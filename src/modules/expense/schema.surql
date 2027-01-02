-- expense, schema version 10: approval and posting dates can differ.
-- expense, schema version 9: draft numbering by year.
--
-- expense, schema version 8: a line keeps the account it was posted to.
-- Renaming the category afterwards does not change the claim. Versions 1 to
-- 7 stay.
--
-- expense, schema version 7 (spec 189): an advance is money one company gave.
-- A use is reached through the advance. A row written before the field has
-- none stored, and a read treats that as `company:the`. Versions 1 to 6 stay.
--
-- expense, schema version 6 (spec 189): a claim's number belongs to its
-- company. The workspace's first company keeps the series already printed.
-- Another company counts from one. The code is unique inside one company.
-- Versions 1 to 5 stay.
--
-- expense, schema version 5 (spec 189): a claim carries its company. A line
-- is reached through the claim. Approving and paying post into this
-- company's books, never the company the runner is working in. A row written
-- before the field reads as `company:the` and is not rewritten. Versions 1
-- to 4 stay. A person's expense claims, numbered
-- MSR-2026-0001, each line a day, a category, an amount with its VAT, a note
-- and the receipt's file; moved draft → submitted → approved → paid, sent
-- back from submitted to draft with a reason, and approved by somebody other
-- than the claimant.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── categories ─────────────────────────────
--
-- The workspace's list, each with the expense account it posts to: six sown
-- (their names dictionary codes, `expense.category.travel`), the owner's to
-- change and add to. Put away rather than deleted: a line names its category.
DEFINE TABLE OVERWRITE expense_category SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON expense_category TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE expense_category_name ON expense_category FIELDS name UNIQUE;
-- An account of the chart, by its code: 770, or a sub-account of it.
DEFINE FIELD OVERWRITE account ON expense_category TYPE string DEFAULT '770'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE position ON expense_category TYPE int DEFAULT 100;
DEFINE FIELD OVERWRITE archived ON expense_category TYPE bool DEFAULT false;
-- expense, schema version 3 (spec 178, A40): the sales product a re-invoiced
-- expense of this category is written as. The value is the product's SKU.
-- Empty means the category is not re-invoiced.
DEFINE FIELD OVERWRITE reinvoice_product ON expense_category TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE version ON expense_category TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE expense_category_version_moves ON TABLE expense_category
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };
DEFINE EVENT OVERWRITE expense_category_is_kept ON TABLE expense_category
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"expense.category_kept"}' };

-- ────────────────────────── company cards ──────────────────────────
--
-- A card the workspace pays with (spec 178): its name, the account its
-- spending settles against, and the last four digits a person recognises.
DEFINE TABLE OVERWRITE expense_card SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON expense_card TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE expense_card_name ON expense_card FIELDS name UNIQUE;
DEFINE FIELD OVERWRITE account ON expense_card TYPE string DEFAULT '102'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE last_four ON expense_card TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}$');
DEFINE FIELD OVERWRITE archived ON expense_card TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON expense_card TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE expense_card_version_moves ON TABLE expense_card
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };

-- ───────────────────────── re-invoice records ─────────────────────────
--
-- What a claim is billed on to a customer or a project (spec 178, A40): the
-- amount without VAT, the customer's name, the project's name, and either the
-- sales order the lines were written onto or, when that customer has no open
-- order, the draft invoice they were written onto. `advice` is only an old
-- row from before the line was a document.
DEFINE TABLE OVERWRITE expense_reinvoice SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE claim ON expense_reinvoice TYPE record<expense_claim> READONLY;
DEFINE FIELD OVERWRITE customer ON expense_reinvoice TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE project ON expense_reinvoice TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
-- The sales order the lines were written onto, by its id.
DEFINE FIELD OVERWRITE sales_order ON expense_reinvoice TYPE option<string>;
-- The draft invoice the lines were written onto when there was no open order.
DEFINE FIELD OVERWRITE invoice ON expense_reinvoice TYPE option<string>;
DEFINE FIELD OVERWRITE amount ON expense_reinvoice TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE currency ON expense_reinvoice TYPE string READONLY;
DEFINE FIELD OVERWRITE state ON expense_reinvoice TYPE string DEFAULT 'advice'
    ASSERT $value IN ['advice', 'ordered', 'invoiced'];
DEFINE FIELD OVERWRITE by ON expense_reinvoice TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON expense_reinvoice TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON expense_reinvoice TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE expense_reinvoice_claim ON expense_reinvoice FIELDS claim UNIQUE;
DEFINE EVENT OVERWRITE expense_reinvoice_version_moves ON TABLE expense_reinvoice
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };

-- ─────────────────────────────── claims ───────────────────────────────
DEFINE TABLE OVERWRITE expense_claim SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this claim belongs to (spec 189). Approving and paying post
-- into this company's books. A row written before the field has none stored,
-- and a read treats that as `company:the`. The value fills on the next write
-- of that row and then stays. This migration does not rewrite a row.
DEFINE FIELD OVERWRITE company ON expense_claim TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON expense_claim TYPE string;
-- One number is one claim of one company (spec 189). The first company
-- keeps the series already printed. Another company counts from one.
-- Only a draft moving between years may exchange its number.
DEFINE EVENT OVERWRITE expense_claim_number_follows_year ON TABLE expense_claim
    WHEN $event = "UPDATE"
    THEN {
        LET $year = string::slice($after.period, 0, 4);
        LET $moving = $before.state = 'draft' AND $after.state = 'draft'
            AND $year != string::slice($before.period, 0, 4);
        IF ($moving AND ($before.code = $after.code
            OR !string::matches($after.code, $year + '-[0-9]+$')))
            OR (!$moving AND $before.code != $after.code) {
            THROW '{"code":"expense.stale","field":"version"}'
        };
    };
DEFINE INDEX OVERWRITE expense_claim_code ON expense_claim FIELDS company, code UNIQUE;
-- Whose expenses they are: the account that wrote the claim (one's own).
DEFINE FIELD OVERWRITE person ON expense_claim TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE title ON expense_claim TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
-- The month the expenses are of, as `2026-10`.
DEFINE FIELD OVERWRITE period ON expense_claim TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
-- The workspace's currency when it was written: every amount is in it.
DEFINE FIELD OVERWRITE currency ON expense_claim TYPE string READONLY;
-- A new claim is a draft (527).
DEFINE FIELD OVERWRITE state ON expense_claim TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'submitted', 'approved', 'paid'];
-- What was asked for, as submitted: its lines' gross then, which no line may
-- change after (496, 524); the approval posts from the lines and refuses
-- where they say otherwise.
DEFINE FIELD OVERWRITE asked ON expense_claim TYPE option<decimal>;
DEFINE FIELD OVERWRITE submitted_at ON expense_claim TYPE option<datetime>;
-- Sent back from submitted with a reason, which the draft shows until it is
-- submitted again.
DEFINE FIELD OVERWRITE reason ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE refused_by ON expense_claim TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE refused_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE approved_by ON expense_claim TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE approved_at ON expense_claim TYPE option<datetime>;
-- Before version 10 the posting date was always the approval date.
DEFINE FIELD OVERWRITE posted_on ON expense_claim TYPE option<string>;
DEFINE FIELD OVERWRITE approved_on ON expense_claim TYPE option<string>;
DEFINE FIELD OVERWRITE paid_by ON expense_claim TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE paid_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE paid_on ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- The account it was paid from: the cash's, a bank's.
DEFINE FIELD OVERWRITE paid_from ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
-- The company card that paid it (spec 178): the claim is already paid by the
-- company and the settlement goes to the card's own account, never to the
-- person's.
DEFINE FIELD OVERWRITE card ON expense_claim TYPE option<record<expense_card>>
    ASSERT $value = NONE OR record::exists($value);
-- Re-invoiced to a customer (spec 178): the customer or project the advice
-- names, and the advice this claim wrote.
DEFINE FIELD OVERWRITE bill_to ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE project ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE reinvoice ON expense_claim TYPE option<record<expense_reinvoice>>;
DEFINE FIELD OVERWRITE reinvoiced_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON expense_claim TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON expense_claim TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE expense_claim_person ON expense_claim FIELDS person, state;
DEFINE INDEX OVERWRITE expense_claim_state ON expense_claim FIELDS state;

-- A move is one of its ways (526): submitted, sent back, approved from
-- submitted, paid from approved.
DEFINE EVENT OVERWRITE expense_claim_a_move_is_one_of_its_ways ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'submitted'], ['submitted', 'draft'],
             ['submitted', 'approved'], ['approved', 'paid']]
    THEN { THROW '{"code":"expense.not_now","field":"state"}' };
-- Paid, a claim is what it was.
DEFINE EVENT OVERWRITE expense_claim_paid_is_final ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $before.state = 'paid'
    THEN { THROW '{"code":"expense.final","field":"state"}' };
-- Four eyes (spec 037): nobody approves their own claim, a manager's or the
-- owner's included.
DEFINE EVENT OVERWRITE expense_claim_approved_by_another ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $after.state = 'approved' AND $before.state = 'submitted'
         AND ($after.approved_by = NONE OR $after.approved_by = $after.person)
    THEN { THROW '{"code":"expense.needs_another","field":"state"}' };
-- Only a draft's title and period change (496).
DEFINE EVENT OVERWRITE expense_claim_only_a_draft_changes ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $before.state != 'draft'
         AND ($after.title != $before.title OR $after.period != $before.period)
    THEN { THROW '{"code":"expense.not_a_draft","field":"state"}' };
DEFINE EVENT OVERWRITE expense_claim_version_moves ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };
DEFINE EVENT OVERWRITE expense_claim_is_never_deleted ON TABLE expense_claim
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"expense.kept"}' };

-- ──────────────────────────────── lines ────────────────────────────────
--
-- One expense: written, changed and taken off only while its claim is a
-- draft, each in the same transaction as a write to the claim's own row, so
-- a line and a submit at once meet on one record (the write-skew rule; `just
-- rehearse expenses`).
DEFINE TABLE OVERWRITE expense_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE claim ON expense_line TYPE record<expense_claim> READONLY;
DEFINE FIELD OVERWRITE day ON expense_line TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE category ON expense_line TYPE record<expense_category>;
-- What was paid, VAT inside; the VAT at the rate the code had then; the net
-- is what is left. Written together by the code, from the gross and the rate.
DEFINE FIELD OVERWRITE gross ON expense_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE vat_code ON expense_line TYPE option<string>;
DEFINE FIELD OVERWRITE vat_rate ON expense_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat ON expense_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE net ON expense_line TYPE decimal;
DEFINE FIELD OVERWRITE note ON expense_line TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- The receipt: an attachment of the platform's, by its id.
DEFINE FIELD OVERWRITE file ON expense_line TYPE option<string>;
DEFINE FIELD OVERWRITE file_name ON expense_line TYPE option<string>;
-- Filled from the receipt by the workspace's model, for the person to check;
-- cleared when they change the line.
DEFINE FIELD OVERWRITE read ON expense_line TYPE bool DEFAULT false;
-- The account approving posted this line to. Empty until then, and then it
-- stays, so a later rename of the category does not change the claim.
DEFINE FIELD OVERWRITE posted_account ON expense_line TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE created_at ON expense_line TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE expense_line_claim ON expense_line FIELDS claim, day;
DEFINE EVENT OVERWRITE expense_line_adds_up ON TABLE expense_line
    WHEN $event != "DELETE" AND $after.net + $after.vat != $after.gross
    THEN { THROW '{"code":"expense.does_not_add_up","field":"gross"}' };
-- Only a draft's lines are written (496). Approving may record the account
-- it posted, and nothing else, once the claim has left draft.
DEFINE EVENT OVERWRITE expense_line_only_on_a_draft ON TABLE expense_line
    WHEN ($event = "CREATE" AND $after.claim.state != 'draft')
        OR ($event = "DELETE" AND $before.claim.state != 'draft')
        OR ($event = "UPDATE" AND $after.claim.state != 'draft' AND (
            $before.day != $after.day
            OR $before.category != $after.category
            OR $before.gross != $after.gross
            OR $before.vat_code != $after.vat_code
            OR $before.vat_rate != $after.vat_rate
            OR $before.vat != $after.vat
            OR $before.net != $after.net
            OR $before.note != $after.note
            OR $before.file != $after.file
            OR $before.file_name != $after.file_name
            OR $before.read != $after.read
        ))
    THEN { THROW '{"code":"expense.not_a_draft","field":"state"}' };
DEFINE EVENT OVERWRITE expense_line_account_stays ON TABLE expense_line
    WHEN $event = "UPDATE" AND $before.posted_account != NONE
        AND $after.posted_account != $before.posted_account
    THEN { THROW '{"code":"expense.not_now","field":"account"}' };

-- ─────────────────────────────── advances ───────────────────────────────
--
-- Money the company gave a person before they spent it (spec 178). An
-- advance is open until its remaining amount reaches nought; a settlement
-- against an approved claim writes a use row and never changes an old one.
-- expense, schema version 7 (spec 189): an advance is money one company gave.
-- A use is reached through the advance. A row written before the field has
-- none stored, and a read treats that as `company:the`. The value fills on
-- the next write of that row and then stays. This migration does not rewrite
-- a row.
DEFINE TABLE OVERWRITE expense_advance SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON expense_advance TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON expense_advance TYPE string READONLY;
DEFINE INDEX OVERWRITE expense_advance_code ON expense_advance FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE person ON expense_advance TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE currency ON expense_advance TYPE string READONLY;
DEFINE FIELD OVERWRITE amount ON expense_advance TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE remaining ON expense_advance TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE given_on ON expense_advance TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE from_account ON expense_advance TYPE string DEFAULT '100'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE state ON expense_advance TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'settled'];
DEFINE FIELD OVERWRITE note ON expense_advance TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE created_at ON expense_advance TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON expense_advance TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE expense_advance_person ON expense_advance FIELDS person, state;
DEFINE EVENT OVERWRITE expense_advance_version_moves ON TABLE expense_advance
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };
DEFINE EVENT OVERWRITE expense_advance_is_kept ON TABLE expense_advance
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"expense.advance_kept"}' };

-- What one approved claim took out of one advance.
DEFINE TABLE OVERWRITE expense_advance_use SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE advance ON expense_advance_use TYPE record<expense_advance> READONLY;
DEFINE FIELD OVERWRITE claim ON expense_advance_use TYPE record<expense_claim> READONLY;
DEFINE FIELD OVERWRITE amount ON expense_advance_use TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE at ON expense_advance_use TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE by ON expense_advance_use TYPE record<app_user> READONLY;
DEFINE INDEX OVERWRITE expense_advance_use_once ON expense_advance_use FIELDS claim UNIQUE;
