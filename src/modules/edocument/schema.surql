-- edocument, schema version 10: the UUID of a draft is unique in its company, not
-- in the workspace: the index holds both. Every row from before keeps its place,
-- since no two of them have one UUID.
-- Versions 1 to 9 stay.
--
-- edocument, schema version 9: a draft and a Peppol document keep their company
-- (`company`), and a despatch file the delivery it is of (`stock_delivery`), whose
-- company it is. What is received belongs to the company whose tax number the
-- file is addressed to, and a sent document to its invoice's. A row from before
-- is given its supplier invoice's, its purchase order's or its invoice's
-- company once, or the first company where the row does not say.
-- Versions 1 to 8 stay.
--
-- edocument, schema version 8: the despatch file as it was first written
-- (`xml`). Only a field is added; a row from before is given it by its next
-- download.
-- Versions 1 to 7 stay.
--
-- edocument, schema version 7: whether the person said the plate is a foreign one
-- (`foreign_plate`). Only a field is added; a row from before has no answer.
-- Versions 1 to 6 stay.
--
-- edocument, schema version 6: what the tax authority asks of a despatch
-- advice beside its number and plate: the hour, the driver and the carrier.
-- Only fields are added; a row from before keeps its number and plate.
-- Versions 1 to 5 stay.
--
-- edocument, schema version 5: new UBL-TR drafts keep the scale of their amounts.
-- Version 4 drafts and Peppol file amounts are in hundredths.
--
-- edocument, schema version 4: one sent Peppol invoice is one row. A second
-- send of the same invoice finds that row. Versions 1 to 3 stay.
--
-- edocument, schema version 3 (spec 192): a Peppol document and the response
-- messages about it. Versions 1 and 2 stay.
--
-- edocument, schema version 2 (spec 178). The draft is spec 184; the
-- despatch number is spec 178.
-- Applying this twice must change nothing. Write every definition OVERWRITE.
-- An incoming UBL is a draft this module owns. It is not a purchase invoice
-- until a person confirms it onto an order. The file itself is not stored.

DEFINE TABLE OVERWRITE edocument_draft SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- None only between this file and the pass that gives a row from before
-- version 9 its company (`src/company.rs`).
DEFINE FIELD OVERWRITE company ON edocument_draft TYPE option<record<company>>
    DEFAULT type::record('company', 'the')
    VALUE $value ?? $before.company;
DEFINE FIELD OVERWRITE supplier_name ON edocument_draft TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE supplier_tax ON edocument_draft TYPE option<string>;
DEFINE FIELD OVERWRITE number ON edocument_draft TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE day ON edocument_draft TYPE string;
DEFINE FIELD OVERWRITE currency ON edocument_draft TYPE string;
DEFINE FIELD OVERWRITE places ON edocument_draft TYPE option<int> READONLY ASSERT $value = NONE OR $value IN [0, 1, 2, 3, 4];
DEFINE FIELD OVERWRITE net_kurus ON edocument_draft TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE vat_kurus ON edocument_draft TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE uuid ON edocument_draft TYPE string
    ASSERT string::len(string::trim($value)) > 0;
-- The purchase order a person named, as text. Not a record link: this module
-- does not own that table, and a draft may exist before any order is named.
DEFINE FIELD OVERWRITE order_id ON edocument_draft TYPE option<string>;
DEFINE FIELD OVERWRITE confirmed ON edocument_draft TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE purchase_invoice ON edocument_draft TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON edocument_draft TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON edocument_draft TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON edocument_draft TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON edocument_draft TYPE int DEFAULT 1;

-- One file, one time in each company: a copy one company read says nothing about
-- the other's.
DEFINE INDEX OVERWRITE edocument_draft_uuid ON edocument_draft FIELDS company, uuid UNIQUE;

DEFINE EVENT OVERWRITE edocument_draft_version_moves ON TABLE edocument_draft
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"edocument.stale","field":"version"}' };

DEFINE TABLE OVERWRITE edocument_draft_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE draft ON edocument_draft_line TYPE record<edocument_draft>;
DEFINE FIELD OVERWRITE position ON edocument_draft_line TYPE int;
DEFINE FIELD OVERWRITE name ON edocument_draft_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE qty ON edocument_draft_line TYPE decimal;
DEFINE FIELD OVERWRITE net_kurus ON edocument_draft_line TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE vat_kurus ON edocument_draft_line TYPE int ASSERT $value >= 0;

DEFINE INDEX OVERWRITE edocument_draft_line_of ON edocument_draft_line FIELDS draft, position UNIQUE;

-- The number of one delivery's e-despatch file (spec 178). The delivery's id
-- is the record id, so a second download keeps the number and the plate.
-- No amounts are stored. Sending the file stays enterprise.
DEFINE TABLE OVERWRITE edocument_despatch SCHEMAFULL PERMISSIONS FOR select FULL;
-- The delivery its id says, as a link: the file is read in the delivery's
-- company, which is its order's.
DEFINE FIELD OVERWRITE stock_delivery ON edocument_despatch TYPE record<stock_delivery>
    VALUE type::record('stock_delivery', record::id($this.id));
DEFINE FIELD OVERWRITE number ON edocument_despatch TYPE string
    ASSERT string::matches($value, '^[A-Z]{3}[0-9]{13}$');
DEFINE FIELD OVERWRITE plate ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR (
        string::len(string::trim($value)) > 0 AND string::len($value) <= 20);
-- Schema 5. Typed when the file is first written, then kept: a second write is
-- the same file. A driver has all three, or none.
DEFINE FIELD OVERWRITE shipped_at ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE driver_first_name ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE driver_family_name ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE driver_number ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE carrier_name ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE carrier_tax_number ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{10,11}$');
-- Schema 6. What the person said of a plate that is not shaped like a Turkish
-- one. NONE on a row written before anybody was asked.
DEFINE FIELD OVERWRITE foreign_plate ON edocument_despatch TYPE option<bool>;
-- Schema 7. The file as it was first written, so that a later change to a card
-- does not reach it. NONE on a row written before: its next download keeps it.
DEFINE FIELD OVERWRITE xml ON edocument_despatch TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE written_at ON edocument_despatch TYPE option<datetime>;
UPDATE edocument_despatch SET stock_delivery = type::record('stock_delivery', record::id(id))
    WHERE stock_delivery = NONE;

-- ─────────────────────── Peppol documents ───────────────────────
--
-- One row for each document this workspace sent or received over Peppol
-- (spec 192, group G). A sent row names the invoice it came from; a received
-- row names the supplier invoice draft it became. The participant ids are the
-- partner's electronic address (spec 191), scheme and id kept apart.
DEFINE TABLE OVERWRITE account_peppol SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- None only between this file and the pass that gives a row from before
-- version 9 its company (`src/company.rs`).
DEFINE FIELD OVERWRITE company ON account_peppol TYPE option<record<company>>
    DEFAULT type::record('company', 'the')
    VALUE $value ?? $before.company;
DEFINE FIELD OVERWRITE direction ON account_peppol TYPE string
    ASSERT $value IN ['sent', 'received'];
DEFINE FIELD OVERWRITE document_id ON account_peppol TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE sender_scheme ON account_peppol TYPE string;
DEFINE FIELD OVERWRITE sender_id ON account_peppol TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE receiver_scheme ON account_peppol TYPE string;
DEFINE FIELD OVERWRITE receiver_id ON account_peppol TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE document_type ON account_peppol TYPE string;
DEFINE FIELD OVERWRITE state ON account_peppol TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE invoice ON account_peppol TYPE option<string>;
DEFINE FIELD OVERWRITE draft ON account_peppol TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON account_peppol TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON account_peppol TYPE int DEFAULT 1 ASSERT $value >= 1;
DEFINE INDEX OVERWRITE account_peppol_document ON account_peppol FIELDS document_id, direction UNIQUE;
-- One sent row per invoice. Empty for a received document, and a unique
-- index holds none of those (ADR 0014, idiom 10).
DEFINE FIELD OVERWRITE sent_key ON account_peppol
    VALUE IF direction = 'sent' AND invoice != NONE THEN invoice ELSE NONE END;
DEFINE INDEX OVERWRITE account_peppol_sent_once ON account_peppol FIELDS sent_key UNIQUE;

-- One row for each response message: acknowledged, accepted, or rejected with
-- its reason. `direction` says whether this workspace sent it or read it.
DEFINE TABLE OVERWRITE account_peppol_response SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON account_peppol_response TYPE record<account_peppol>;
DEFINE FIELD OVERWRITE direction ON account_peppol_response TYPE string
    ASSERT $value IN ['sent', 'received'];
DEFINE FIELD OVERWRITE status ON account_peppol_response TYPE string
    ASSERT $value IN ['acknowledged', 'accepted', 'rejected'];
DEFINE FIELD OVERWRITE reason ON account_peppol_response TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON account_peppol_response TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON account_peppol_response TYPE int DEFAULT 1 ASSERT $value >= 1;
DEFINE INDEX OVERWRITE account_peppol_response_of ON account_peppol_response
    FIELDS document, status, created_at;
