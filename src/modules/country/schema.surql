-- Country (spec 186), schema version 4.
--
-- The one row that says which package this workspace chose lives in the
-- identity schema (`workspace_country`), so the chart and tax seeds can see
-- it before this module is migrated.
--
-- The exemption codes of the Turkish package, copied from a dated GIB list. The
-- version and the two dates sit on every row. A code already stored is left
-- as it is. Tevkifat is not a second table: the package fills the one
-- invoice already has. Version 4 adds the list `diger`: 555, a code for a line
-- that has VAT at a rate the seller's activity does not have.

DEFINE TABLE OVERWRITE country_exemption SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON country_exemption TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON country_exemption TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE list ON country_exemption TYPE string
    ASSERT $value IN ["kismi", "tam", "otv", "konaklama", "diger"];
DEFINE FIELD OVERWRITE source_version ON country_exemption TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE source_dated ON country_exemption TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE source_in_force ON country_exemption TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE INDEX OVERWRITE country_exemption_code ON country_exemption FIELDS list, code UNIQUE;

-- A code stays once it is stored. No action deletes one, and a query may
-- not either: the screen cannot put back a code a statement removed.
DEFINE EVENT OVERWRITE country_exemption_is_never_deleted ON TABLE country_exemption
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"country.exemption_kept"}' };
