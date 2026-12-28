-- procedures, schema version 2: look up the draft by record id for each new step.
--
-- procedures, schema version 1 (spec 107): a versioned template of steps,
-- and an execution whose approval is a second person's. Applying this twice
-- must change nothing.

DEFINE TABLE OVERWRITE procedure SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON procedure TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE version ON procedure TYPE int READONLY ASSERT $value >= 1;
DEFINE INDEX OVERWRITE procedure_code_version ON procedure FIELDS code, version UNIQUE;
DEFINE FIELD OVERWRITE name ON procedure TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE state ON procedure TYPE string
    ASSERT $value IN ['draft', 'active'];
DEFINE FIELD OVERWRITE created_by ON procedure TYPE record<app_user> READONLY;
DEFINE EVENT OVERWRITE procedure_activates_once ON TABLE procedure
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF $before.state != 'draft' OR $after.state != 'active' {
            THROW '{"code":"procedures.cannot_move","field":"state"}'
        };
        LET $steps = array::len(SELECT VALUE id FROM procedure_step WHERE procedure = $after.id);
        IF $steps = 0 {
            THROW '{"code":"procedures.no_steps"}'
        };
    };
DEFINE EVENT OVERWRITE procedure_is_not_deleted ON TABLE procedure
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"procedures.kept"}' };

-- A step, numbered in the order it was added. Written once. An active
-- procedure takes no more (invariant 823).
DEFINE TABLE OVERWRITE procedure_step SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE procedure ON procedure_step TYPE record<procedure> READONLY;
DEFINE FIELD OVERWRITE number ON procedure_step TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 40;
DEFINE INDEX OVERWRITE procedure_step_once ON procedure_step FIELDS procedure, number UNIQUE;
DEFINE FIELD OVERWRITE instruction ON procedure_step TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE check_label ON procedure_step TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE EVENT OVERWRITE procedure_step_only_on_a_draft ON TABLE procedure_step
    WHEN $event = "CREATE"
    THEN {
        LET $state = $after.procedure.state;
        IF $state != 'draft' {
            THROW '{"code":"procedures.active"}'
        };
    };
DEFINE EVENT OVERWRITE procedure_step_is_kept ON TABLE procedure_step
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"procedures.kept"}' };

-- One run of one version. The code and the version are the copy, so a later
-- version does not rewrite this run (invariant 832).
DEFINE TABLE OVERWRITE procedure_execution SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON procedure_execution TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE INDEX OVERWRITE procedure_execution_code ON procedure_execution FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE procedure ON procedure_execution TYPE record<procedure> READONLY;
DEFINE FIELD OVERWRITE procedure_code ON procedure_execution TYPE string READONLY;
DEFINE FIELD OVERWRITE procedure_version ON procedure_execution TYPE int READONLY;
DEFINE FIELD OVERWRITE state ON procedure_execution TYPE string
    ASSERT $value IN ['in_progress', 'completed', 'reviewed', 'approved'];
DEFINE FIELD OVERWRITE operator ON procedure_execution TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE completed_by ON procedure_execution TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE reviewed_by ON procedure_execution TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE approved_by ON procedure_execution TYPE option<record<app_user>>;
DEFINE EVENT OVERWRITE procedure_execution_only_from_active ON TABLE procedure_execution
    WHEN $event = "CREATE"
    THEN {
        LET $state = (SELECT VALUE state FROM procedure WHERE id = $after.procedure)[0];
        IF $state != 'active' {
            THROW '{"code":"procedures.not_active"}'
        };
    };
DEFINE EVENT OVERWRITE procedure_execution_moves_one_step ON TABLE procedure_execution
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { in_progress: ['completed'], completed: ['reviewed'], reviewed: ['approved'], approved: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"procedures.cannot_move","field":"state"}'
        };
        IF $after.state = 'completed' AND $after.completed_by != $after.operator {
            THROW '{"code":"procedures.not_the_operator","field":"state"}'
        };
        IF $after.state = 'completed' {
            LET $open = array::len(SELECT VALUE id FROM procedure_execution_step
                WHERE execution = $after.id AND check_text = NONE);
            IF $open > 0 {
                THROW '{"code":"procedures.unchecked"}'
            };
        };
        -- Review and approval are a second person (spec 107, decision 3).
        IF $after.state = 'reviewed' AND $after.reviewed_by = $after.operator {
            THROW '{"code":"procedures.four_eyes","field":"state"}'
        };
        IF $after.state = 'approved' AND $after.approved_by = $after.operator {
            THROW '{"code":"procedures.four_eyes","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE procedure_execution_names_are_kept ON TABLE procedure_execution
    WHEN $event = "UPDATE" AND (
        ($before.completed_by != NONE AND $after.completed_by != $before.completed_by)
        OR ($before.reviewed_by != NONE AND $after.reviewed_by != $before.reviewed_by)
        OR ($before.approved_by != NONE AND $after.approved_by != $before.approved_by))
    THEN { THROW '{"code":"procedures.kept"}' };
DEFINE EVENT OVERWRITE procedure_execution_is_approved ON TABLE procedure_execution
    WHEN $event = "UPDATE" AND $before.state = 'approved'
    THEN { THROW '{"code":"procedures.kept"}' };
DEFINE EVENT OVERWRITE procedure_execution_is_not_deleted ON TABLE procedure_execution
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"procedures.kept"}' };

-- The step as it stood when the run started, and the check recorded once.
DEFINE TABLE OVERWRITE procedure_execution_step SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE execution ON procedure_execution_step TYPE record<procedure_execution> READONLY;
DEFINE FIELD OVERWRITE number ON procedure_execution_step TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 40;
DEFINE INDEX OVERWRITE procedure_execution_step_once ON procedure_execution_step FIELDS execution, number UNIQUE;
DEFINE FIELD OVERWRITE instruction ON procedure_execution_step TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE check_label ON procedure_execution_step TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE check_text ON procedure_execution_step TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE recorded_by ON procedure_execution_step TYPE option<record<app_user>>;
DEFINE EVENT OVERWRITE procedure_execution_step_records_while_open ON TABLE procedure_execution_step
    WHEN $event = "UPDATE" AND $before.check_text = NONE AND $after.check_text != NONE
    THEN {
        IF $after.recorded_by = NONE OR $after.recorded_by != (SELECT VALUE operator FROM procedure_execution WHERE id = $after.execution)[0] {
            THROW '{"code":"procedures.not_the_operator"}'
        };
        IF (SELECT VALUE state FROM procedure_execution WHERE id = $after.execution)[0] != 'in_progress' {
            THROW '{"code":"procedures.not_open"}'
        };
    };
DEFINE EVENT OVERWRITE procedure_execution_step_check_is_kept ON TABLE procedure_execution_step
    WHEN $event = "UPDATE" AND $before.check_text != NONE AND $after.check_text != $before.check_text
    THEN { THROW '{"code":"procedures.kept"}' };
DEFINE EVENT OVERWRITE procedure_execution_step_recorder_is_kept ON TABLE procedure_execution_step
    WHEN $event = "UPDATE" AND $before.recorded_by != NONE AND $after.recorded_by != $before.recorded_by
    THEN { THROW '{"code":"procedures.kept"}' };
DEFINE EVENT OVERWRITE procedure_execution_step_is_not_deleted ON TABLE procedure_execution_step
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"procedures.kept"}' };
