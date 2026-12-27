-- okr, schema version 4: look up history by key result before removing it.
--
-- okr, schema version 3 (spec 124): objectives for a period with an owner,
-- their key results each with a start, a target and the value now, and the
-- values written over time. Progress is read from them, never kept.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── objectives ─────────────────────────────
DEFINE TABLE OVERWRITE objective SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON objective TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE title ON objective TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE description ON objective TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
-- A year (2026) or a quarter of one (2026-Q4).
DEFINE FIELD OVERWRITE period ON objective TYPE string
    ASSERT string::matches($value, '^[0-9]{4}(-Q[1-4])?$');
-- The staff card that owns it, by its id, read through employees' door.
DEFINE FIELD OVERWRITE owner ON objective TYPE option<string>;
-- A new objective is active, whatever is asked (1119); achieved and back,
-- or archived (1093).
DEFINE FIELD OVERWRITE state ON objective TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'achieved', 'archived'];
DEFINE FIELD OVERWRITE created_by ON objective TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON objective TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON objective TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE objective_period ON objective FIELDS period;
DEFINE EVENT OVERWRITE objective_starts_active ON TABLE objective
    WHEN $event = "CREATE" AND $after.state != 'active'
    THEN { THROW '{"code":"okr.starts_active","field":"state"}' };
DEFINE EVENT OVERWRITE objective_a_move_is_one_of_its_ways ON TABLE objective
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'achieved'], ['achieved', 'active'], ['active', 'archived']]
    THEN { THROW '{"code":"okr.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE objective_version_moves ON TABLE objective
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"okr.stale","field":"version"}' };
DEFINE EVENT OVERWRITE objective_is_kept ON TABLE objective
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"okr.kept"}' };

-- ───────────────────────────── key results ─────────────────────────────
DEFINE TABLE OVERWRITE key_result SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON key_result TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE objective ON key_result TYPE record<objective> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE title ON key_result TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE unit ON key_result TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE FIELD OVERWRITE start_value ON key_result TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE target_value ON key_result TYPE decimal;
-- The value now: the last one written, its day with it. The day is the same
-- shape as a history row's, so a raw string cannot sort after every real day
-- and freeze the value now.
DEFINE FIELD OVERWRITE current_value ON key_result TYPE decimal;
DEFINE FIELD OVERWRITE current_on ON key_result TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_at ON key_result TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON key_result TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE key_result_objective ON key_result FIELDS objective;
DEFINE EVENT OVERWRITE key_result_moves_somewhere ON TABLE key_result
    WHEN $event != "DELETE" AND $after.target_value = $after.start_value
    THEN { THROW '{"code":"okr.target_is_the_start","field":"target"}' };
DEFINE EVENT OVERWRITE key_result_version_moves ON TABLE key_result
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"okr.stale","field":"version"}' };
-- A removal takes the history with it. The action deletes both; a direct
-- delete of the key result used to leave the value rows.
DEFINE EVENT OVERWRITE key_result_takes_its_history ON TABLE key_result
    WHEN $event = "DELETE"
    THEN {
        LET $result = $before.id;
        FOR $row IN (SELECT VALUE id FROM key_result_value WHERE key_result = $result) {
            DELETE type::record('key_result_value', record::id($row));
        };
    };

-- Every value written, with its day: the history, kept as written while
-- its key result is.
DEFINE TABLE OVERWRITE key_result_value SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE key_result ON key_result_value TYPE record<key_result> READONLY;
DEFINE FIELD OVERWRITE value ON key_result_value TYPE decimal READONLY;
DEFINE FIELD OVERWRITE measured_on ON key_result_value TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE written_by ON key_result_value TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON key_result_value TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE key_result_value_of ON key_result_value FIELDS key_result;
DEFINE EVENT OVERWRITE key_result_value_is_as_written ON TABLE key_result_value
    WHEN $event = "UPDATE"
    THEN { THROW '{"code":"okr.as_written"}' };


-- recompute
-- Existing objectives belong to the first company; their key results follow
-- their parent. Versions move as the tables' own events require.
UPDATE objective SET company = type::record('company', 'the'), version = version + 1
    WHERE company = NONE;
UPDATE key_result SET company = objective.company ?? type::record('company', 'the'),
    version = version + 1 WHERE company = NONE;
