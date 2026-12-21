-- erp_import, schema version 4: the module is renamed erp_import and
-- migrate() moves rows and permission grants from the names earlier builds kept.
-- Version 3 changed comments only: a note names the rule it
-- keeps, not an internal review id. Versions 1 to 2 stay.
--
-- Version 2 puts the
-- dry run in the company it was made in: `erp_import_preview`, `erp_import_screen` and
-- `erp_import_report` carry a company, and a person reads and writes only the rows
-- of the company they are working in. Rows from before the company was stored
-- are dropped below; a new dry run writes them again.
-- Applying this twice must change nothing. Write every definition OVERWRITE.
-- `erp_import_preview` keeps the digest of a file the owner has dry-run.
-- `erp_import_link` keeps an External ID for a partner, product, account or
-- invoice the commit created, the day of an opening entry, and whether
-- an account was a receivable or a payable. A fingerprint is a hash,
-- never the name, the tax number or the invoice number.

DEFINE TABLE OVERWRITE erp_import_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON erp_import_link TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE external_id ON erp_import_link TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE record_id ON erp_import_link TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE fingerprint ON erp_import_link TYPE string;
DEFINE FIELD OVERWRITE version ON erp_import_link TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE erp_import_link_key ON erp_import_link FIELDS kind, external_id UNIQUE;

DEFINE EVENT OVERWRITE erp_import_link_version_moves ON TABLE erp_import_link
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"erp_import.stale","field":"version"}' };

DEFINE TABLE OVERWRITE erp_import_preview SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON erp_import_preview TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE role ON erp_import_preview TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE digest ON erp_import_preview TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE version ON erp_import_preview TYPE int DEFAULT 1;
DELETE erp_import_preview WHERE company = NONE;
-- The index keeps its name; it was on the role alone before version 2.
DEFINE INDEX OVERWRITE erp_import_preview_role ON erp_import_preview FIELDS company, role UNIQUE;

DEFINE EVENT OVERWRITE erp_import_preview_version_moves ON TABLE erp_import_preview
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"erp_import.stale","field":"version"}' };

-- The files the company's last dry run on the screen could read, so an
-- empty commit there loads those same attachments. A role that could not be
-- read is absent.
DEFINE TABLE OVERWRITE erp_import_screen SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON erp_import_screen TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE role ON erp_import_screen TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE file ON erp_import_screen TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE day ON erp_import_screen TYPE option<string>;
DELETE erp_import_screen WHERE company = NONE;
DEFINE INDEX OVERWRITE erp_import_screen_role ON erp_import_screen FIELDS company, role UNIQUE;

-- The rows the screen lists. `line` is the spreadsheet row. The outcome
-- is the report's own word; the screen maps it when it reads.
DEFINE TABLE OVERWRITE erp_import_report SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON erp_import_report TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE role ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE file ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE line ON erp_import_report TYPE int;
DEFINE FIELD OVERWRITE external_id ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE outcome ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE code ON erp_import_report TYPE option<string>;
DELETE erp_import_report WHERE company = NONE;
