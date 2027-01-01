-- assets, schema version 5 (spec 114, spec 189): the fixed-asset register, its
-- categories with their accounts, who holds an asset and since when, and the
-- months of depreciation told to the books. An asset names its company.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── categories ─────────────────────────────
--
-- The workspace's list, each with the account its assets stand on, the one
-- their depreciation accumulates on and the one it is an expense of: five
-- sown (names that are dictionary codes, `assets.category.machinery`), the
-- owner's to change and add to. Put away rather than deleted.
DEFINE TABLE OVERWRITE asset_category SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON asset_category TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE asset_category_name ON asset_category FIELDS name UNIQUE;
DEFINE FIELD OVERWRITE asset_account ON asset_category TYPE string DEFAULT '255'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE depreciation_account ON asset_category TYPE string DEFAULT '257'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE expense_account ON asset_category TYPE string DEFAULT '770'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE position ON asset_category TYPE int DEFAULT 100;
DEFINE FIELD OVERWRITE archived ON asset_category TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON asset_category TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE asset_category_version_moves ON TABLE asset_category
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"assets.stale","field":"version"}' };
DEFINE EVENT OVERWRITE asset_category_is_kept ON TABLE asset_category
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"assets.category_kept"}' };

-- ─────────────────────────────── assets ───────────────────────────────
DEFINE TABLE OVERWRITE fixed_asset SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company this asset belongs to (spec 189). A row written before the
-- field has none stored, and a read treats that as `company:the`. The value
-- fills on the next write of that row and then stays. This migration does
-- not rewrite a row.
DEFINE FIELD OVERWRITE company ON fixed_asset TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON fixed_asset TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
-- One of a code in one company, however it is written: DB-001 and db-001 are
-- one asset there. Another company may use the same code (spec 189).
DEFINE FIELD OVERWRITE code_key ON fixed_asset VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE fixed_asset_code ON fixed_asset FIELDS company, code_key UNIQUE;
DEFINE FIELD OVERWRITE name ON fixed_asset TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE category ON fixed_asset TYPE record<asset_category>;
-- The workspace's day it was acquired on; depreciation starts the month after.
DEFINE FIELD OVERWRITE acquired_on ON fixed_asset TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE cost ON fixed_asset TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE salvage ON fixed_asset TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE life_months ON fixed_asset TYPE int
    ASSERT $value > 0 AND $value <= 1200;
DEFINE FIELD OVERWRITE state ON fixed_asset TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'in_repair', 'retired'];
DEFINE FIELD OVERWRITE retired_on ON fixed_asset TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- Whom it is in the custody of now: a staff card, by id; its history is
-- `asset_custody`. Kept here because this row is the guard: two hand-overs
-- at once meet on it, and one holder is left.
DEFINE FIELD OVERWRITE holder ON fixed_asset TYPE option<string>;
DEFINE FIELD OVERWRITE note ON fixed_asset TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE created_by ON fixed_asset TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON fixed_asset TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON fixed_asset TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE fixed_asset_state ON fixed_asset FIELDS state;

-- What it will be worth at the end is less than it cost.
DEFINE EVENT OVERWRITE fixed_asset_salvage_below_cost ON TABLE fixed_asset
    WHEN $event != "DELETE" AND $after.salvage >= $after.cost
    THEN { THROW '{"code":"assets.salvage_below_cost","field":"salvage"}' };
-- A move is one of its ways: into repair and back, retired from either.
DEFINE EVENT OVERWRITE fixed_asset_a_move_is_one_of_its_ways ON TABLE fixed_asset
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'in_repair'], ['in_repair', 'active'],
             ['active', 'retired'], ['in_repair', 'retired']]
    THEN { THROW '{"code":"assets.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE fixed_asset_retired_is_final ON TABLE fixed_asset
    WHEN $event = "UPDATE" AND $before.state = 'retired'
    THEN { THROW '{"code":"assets.final","field":"state"}' };
-- What its plan is read from stays as it was once a month of it is in the
-- books: the posted months would no longer add up.
DEFINE EVENT OVERWRITE fixed_asset_plan_kept_once_posted ON TABLE fixed_asset
    WHEN $event = "UPDATE"
         AND ($after.cost != $before.cost OR $after.salvage != $before.salvage
              OR $after.life_months != $before.life_months
              OR $after.acquired_on != $before.acquired_on
              OR $after.first_month != $before.first_month OR $after.category != $before.category)
         AND array::len(SELECT VALUE id FROM asset_depreciation WHERE asset = $after.id LIMIT 1) > 0
    THEN { THROW '{"code":"assets.posted_already","field":"cost"}' };
DEFINE EVENT OVERWRITE fixed_asset_version_moves ON TABLE fixed_asset
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"assets.stale","field":"version"}' };
DEFINE EVENT OVERWRITE fixed_asset_is_never_deleted ON TABLE fixed_asset
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"assets.kept"}' };

-- ────────────────────────────── custody ──────────────────────────────
--
-- Who held an asset, from a day until a day; the one without an end holds it
-- now. Written only with a write to the asset's own row.
DEFINE TABLE OVERWRITE asset_custody SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE asset ON asset_custody TYPE record<fixed_asset> READONLY;
DEFINE FIELD OVERWRITE employee ON asset_custody TYPE string READONLY;
DEFINE FIELD OVERWRITE from_day ON asset_custody TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE until_day ON asset_custody TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON asset_custody TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE by ON asset_custody TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON asset_custody TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE asset_custody_asset ON asset_custody FIELDS asset, from_day;
-- Given back on a day no earlier than it was handed over; ended once.
DEFINE EVENT OVERWRITE asset_custody_ends_after_it_starts ON TABLE asset_custody
    WHEN $event != "DELETE" AND $after.until_day != NONE AND $after.until_day < $after.from_day
    THEN { THROW '{"code":"assets.back_before_given","field":"day"}' };
DEFINE EVENT OVERWRITE asset_custody_ends_once ON TABLE asset_custody
    WHEN $event = "UPDATE" AND $before.until_day != NONE
    THEN { THROW '{"code":"assets.ended","field":"day"}' };
DEFINE EVENT OVERWRITE asset_custody_is_kept ON TABLE asset_custody
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"assets.kept"}' };

-- ──────────────────────────── depreciation ────────────────────────────
--
-- One month of one asset, told to the books once: its id is the asset and
-- the month, so a second run finds it there. Never changed or deleted.
DEFINE TABLE OVERWRITE asset_depreciation SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE asset ON asset_depreciation TYPE record<fixed_asset> READONLY;
DEFINE FIELD OVERWRITE month ON asset_depreciation TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE amount ON asset_depreciation TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE at ON asset_depreciation TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE asset_depreciation_once ON asset_depreciation FIELDS asset, month UNIQUE;
DEFINE EVENT OVERWRITE asset_depreciation_is_kept ON TABLE asset_depreciation
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"assets.posted_kept"}' };

-- No backfill on upgrade. The first automatic run saves its boundary for
-- pre-existing assets, separately so even retired cards stay untouched.
DEFINE FIELD OVERWRITE first_month_chosen ON fixed_asset TYPE option<bool>;
DEFINE FIELD OVERWRITE first_month ON fixed_asset TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE TABLE OVERWRITE asset_review SCHEMAFULL PERMISSIONS FOR select WHERE (asset.company ?? company:the) IN $auth.companies;
DEFINE FIELD OVERWRITE asset ON asset_review TYPE record<fixed_asset> READONLY;
DEFINE FIELD OVERWRITE cutoff ON asset_review TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE decision ON asset_review TYPE option<string>
    ASSERT $value = NONE OR $value IN ['post', 'carried'];
DEFINE EVENT OVERWRITE asset_review_once ON TABLE asset_review
    WHEN $event = 'DELETE' OR ($event = 'UPDATE' AND $before.decision != NONE)
    THEN { THROW '{"code":"assets.stale","field":"version"}' };
