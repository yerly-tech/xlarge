-- project, schema version 10: what a task waits for is read in a query scope
-- of its own, so a person's company session can read it. Versions 1 to 9 stay.
--
-- project, schema version 9 (spec 089; spec 178 A38, C54; spec 183; spec 197; spec 199): projects, their tasks,
-- and the hours people log against them. A confirmed service line can open
-- one project and one task; each records that line's id.
--
-- Nothing derivable is stored: where a project stands (tasks done, hours
-- planned and logged) is worked out from its tasks and hours when it is read
-- (docs/invariants.md 1070). A person's hours on one day never pass 24: every
-- line written takes the person's day row in its own transaction (the guard
-- below), so two lines at once are counted one after the other.

DEFINE TABLE OVERWRITE project SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE name ON project TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE partner ON project TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE manager ON project TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
-- A new project is active (1118); it is closed, and reopened (1123).
DEFINE FIELD OVERWRITE state ON project TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'closed'];
DEFINE FIELD OVERWRITE starts_on ON project TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE deadline ON project TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON project TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
-- What an hour is billed at, before VAT, and the service product it is billed
-- as.
DEFINE FIELD OVERWRITE rate ON project TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE service ON project TYPE option<record<product>>
    ASSERT $value = NONE OR record::exists($value);
-- The sales order line that opened this, when a confirmed service line did
-- (spec 178, A38). An id, not a record: sales is used, not depended on.
DEFINE FIELD OVERWRITE sale_line ON project TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON project TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project TYPE int DEFAULT 1;
-- Closing is refused while a task is being worked on.
DEFINE EVENT OVERWRITE project_closes_with_no_task_in_progress ON TABLE project
    WHEN $event = "UPDATE" AND $before.state = 'active' AND $after.state = 'closed'
         AND array::len(SELECT VALUE id FROM project_task WHERE project = $after.id AND state = 'doing') > 0
    THEN { THROW '{"code":"project.task_in_progress","field":"state"}' };
DEFINE EVENT OVERWRITE project_version_moves ON TABLE project
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

DEFINE TABLE OVERWRITE project_task SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_task TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
-- Only under a project this workspace has (1092).
DEFINE FIELD OVERWRITE project ON project_task TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON project_task TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE assignee ON project_task TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
-- A new task is to do (1118), and goes to doing and done (1124).
DEFINE FIELD OVERWRITE state ON project_task TYPE string DEFAULT 'todo'
    ASSERT $value IN ['todo', 'doing', 'done'];
DEFINE FIELD OVERWRITE priority ON project_task TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 3;
DEFINE FIELD OVERWRITE planned_hours ON project_task TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100000dec;
DEFINE FIELD OVERWRITE deadline ON project_task TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON project_task TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
-- The sales order line that opened this task. An id, as on the project.
DEFINE FIELD OVERWRITE sale_line ON project_task TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON project_task TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project_task TYPE int DEFAULT 1;
-- What this task waits on, read when a new edge is checked for a circle.
-- Not stored: an edge written in this same moment has to be in the walk.
DEFINE FIELD OVERWRITE waiting_on ON project_task COMPUTED {
    -- On 4.1 a company session cannot run this select inline in the field.
    -- The closure runs it, and the edges' company rule still holds.
    LET $edges = |$task: record<project_task>|
        (SELECT VALUE waits_on FROM project_task_dependency WHERE task = $task);
    RETURN $edges($this.id);
};
DEFINE INDEX OVERWRITE project_task_project ON project_task FIELDS project;
DEFINE EVENT OVERWRITE project_task_version_moves ON TABLE project_task
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
-- A closed project takes no new task.
DEFINE EVENT OVERWRITE project_task_in_an_active_project ON TABLE project_task
    WHEN $event = "CREATE" AND $after.project.state != 'active'
    THEN { THROW '{"code":"project.closed"}' };

DEFINE TABLE OVERWRITE project_hours SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_hours TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
-- Only against a task this workspace has (1091).
DEFINE FIELD OVERWRITE task ON project_hours TYPE record<project_task> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE project ON project_hours TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON project_hours TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON project_hours TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- In quarters of an hour, from a quarter to a day.
DEFINE FIELD OVERWRITE hours ON project_hours TYPE decimal
    ASSERT $value >= 0.25dec AND $value <= 24dec AND $value * 4dec = math::floor($value * 4dec);
DEFINE FIELD OVERWRITE text ON project_hours TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE written_by ON project_hours TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE written_on ON project_hours TYPE string READONLY;
-- The sales order these hours were billed by, once.
DEFINE FIELD OVERWRITE billed_by ON project_hours TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON project_hours TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project_hours TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_hours_project ON project_hours FIELDS project, billed_by;
DEFINE INDEX OVERWRITE project_hours_person ON project_hours FIELDS person, day;
DEFINE EVENT OVERWRITE project_hours_version_moves ON TABLE project_hours
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_hours_in_an_active_project ON TABLE project_hours
    WHEN $event = "CREATE" AND $after.project.state != 'active'
    THEN { THROW '{"code":"project.closed"}' };
-- Billed hours are what the customer was charged: never changed again.
DEFINE EVENT OVERWRITE project_hours_billed_are_kept ON TABLE project_hours
    WHEN ($event = "UPDATE" AND $before.billed_by != NONE AND $after.billed_by != NONE
             AND ($after.hours != $before.hours OR $after.text != $before.text))
         OR ($event = "DELETE" AND $before.billed_by != NONE)
    THEN { THROW '{"code":"project.billed"}' };

-- A person's day: the sum of their hours on it, written by every line in the
-- same transaction, and never past 24.
DEFINE TABLE OVERWRITE project_day SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_day TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE hours ON project_day TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 24dec;

-- A sales order line marked to open a project when the order is confirmed
-- (spec 178, A38). The line and the order are ids. Once the project exists,
-- its id and its task's id are kept here so a second confirmation opens nothing.
DEFINE TABLE OVERWRITE project_sale_line SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_sale_line TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE line ON project_sale_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE order ON project_sale_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE project ON project_sale_line TYPE option<string>;
DEFINE FIELD OVERWRITE task ON project_sale_line TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON project_sale_line TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project_sale_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_sale_line_line ON project_sale_line FIELDS line UNIQUE;
DEFINE INDEX OVERWRITE project_sale_line_order ON project_sale_line FIELDS order;
DEFINE EVENT OVERWRITE project_sale_line_version_moves ON TABLE project_sale_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

-- ───────────────────────────── stages (spec 183) ─────────────────────
--
-- Each project owns its columns. `fold` is todo, doing or done, which is
-- the task's state, so a stage is a name for a state the project already had.

DEFINE TABLE OVERWRITE project_stage SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_stage TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE project ON project_stage TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON project_stage TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE name_key ON project_stage TYPE string VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE fold ON project_stage TYPE string
    ASSERT $value IN ['todo', 'doing', 'done'];
DEFINE FIELD OVERWRITE sequence ON project_stage TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON project_stage TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_stage_name ON project_stage FIELDS project, name_key UNIQUE;
DEFINE INDEX OVERWRITE project_stage_order ON project_stage FIELDS project, sequence;
DEFINE EVENT OVERWRITE project_stage_version_moves ON TABLE project_stage
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_stage_is_kept ON TABLE project_stage
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"project.kept"}' };

-- The column a task stands in, and one level of subtask. Defined after
-- `project_stage` exists. Empty on a task written before either did.
DEFINE FIELD OVERWRITE stage ON project_task TYPE option<record<project_stage>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE parent ON project_task TYPE option<record<project_task>>
    ASSERT $value = NONE OR (record::exists($value) AND $value != id);
DEFINE EVENT OVERWRITE project_task_stage_is_its_projects ON TABLE project_task
    WHEN $event != "DELETE" AND $after.stage != NONE
         AND ($after.stage.project != $after.project OR $after.state != $after.stage.fold)
    THEN { THROW '{"code":"project.stage_other_project","field":"stage"}' };
DEFINE EVENT OVERWRITE project_task_parent_is_one_level ON TABLE project_task
    WHEN $event != "DELETE" AND $after.parent != NONE
         AND ($after.parent = $after.id
              OR $after.parent.project != $after.project
              OR $after.parent.parent != NONE
              OR array::len(SELECT VALUE id FROM project_task WHERE parent = $after.id AND id != $after.id) > 0)
    THEN { THROW '{"code":"project.bad_parent","field":"parent"}' };

-- ────────────────────────────── tags ─────────────────────────────────

DEFINE TABLE OVERWRITE project_tag SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_tag TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE name ON project_tag TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE name_key ON project_tag TYPE string VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE version ON project_tag TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_tag_name ON project_tag FIELDS company, name_key UNIQUE;
DEFINE EVENT OVERWRITE project_tag_version_moves ON TABLE project_tag
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_tag_is_kept ON TABLE project_tag
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"project.kept"}' };

DEFINE TABLE OVERWRITE project_task_tag SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_task_tag TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE task ON project_task_tag TYPE record<project_task> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE tag ON project_task_tag TYPE record<project_tag> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE version ON project_task_tag TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_task_tag_once ON project_task_tag FIELDS task, tag UNIQUE;
DEFINE EVENT OVERWRITE project_task_tag_version_moves ON TABLE project_task_tag
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

-- ─────────────────────────── several assignees ───────────────────────
--
-- The first, in `place` order, is also `project_task.assignee`, which the
-- screens and the billing already read.

DEFINE TABLE OVERWRITE project_task_assignee SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_task_assignee TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE task ON project_task_assignee TYPE record<project_task> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON project_task_assignee TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE place ON project_task_assignee TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON project_task_assignee TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_task_assignee_once ON project_task_assignee FIELDS task, person UNIQUE;
DEFINE EVENT OVERWRITE project_task_assignee_version_moves ON TABLE project_task_assignee
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

-- ─────────────────────────────── links ──────────────────────────────
--
-- A project names a purchase order, a transfer, a manufacturing order or an
-- expense by the id it was given. The row is this module's; it does not read
-- those tables.

DEFINE TABLE OVERWRITE project_link SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_link TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE project ON project_link TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON project_link TYPE string READONLY
    ASSERT $value IN ['purchase', 'transfer', 'manufacturing', 'expense'];
DEFINE FIELD OVERWRITE foreign_id ON project_link TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE label ON project_link TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE version ON project_link TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_link_once ON project_link FIELDS project, kind, foreign_id UNIQUE;
DEFINE EVENT OVERWRITE project_link_version_moves ON TABLE project_link
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

-- ─────────────────────────── dependencies (spec 183) ─────────────────
--
-- A task waits on another task of the same project. Not itself, and not in
-- a circle. It is not marked done while one it waits on is still open.
-- Nothing here is a cost.

DEFINE TABLE OVERWRITE project_task_dependency SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_task_dependency TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE task ON project_task_dependency TYPE record<project_task> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE waits_on ON project_task_dependency TYPE record<project_task> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE version ON project_task_dependency TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_task_dependency_once ON project_task_dependency FIELDS task, waits_on UNIQUE;
DEFINE EVENT OVERWRITE project_task_dependency_version_moves ON TABLE project_task_dependency
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
-- A circle of any length, not only the edge that points straight back.
-- The walk follows `waiting_on` from the task being waited on, inside the
-- create's own transaction, and stops at its bound. When it stops at its
-- bound it refuses: a circle can never slip past the walk by being longer
-- than it. Two hundred and fifty-six tasks in a chain is past any board.
--
-- The `UPSERT` is what makes the rule hold while two people write. SurrealDB
-- notices when two transactions write one key, never when one reads what the
-- other wrote (ADR 0014, idiom 12). Adding C under A while somebody adds B
-- under C writes two different edges, so every new edge also writes the
-- workspace's one dependency-lock row. Two such adds collide, the loser is
-- run again (`Handle::guarded`), and on its second run the walk sees the
-- winner's edge and refuses. The row is made when the module is granted, so
-- two first adds race on a key that already exists rather than on creating it.
DEFINE EVENT OVERWRITE project_task_dependency_is_sound ON TABLE project_task_dependency
    WHEN $event = "CREATE"
    THEN {
        IF $after.task = $after.waits_on OR $after.task.project != $after.waits_on.project {
            THROW '{"code":"project.bad_dependency","field":"waitsOn"}';
        };
        -- Inside an event the walk also collects the NONE past the last task
        -- (measured on the reporting line, surrealdb 3.2), so NONE is taken
        -- out before the rows are counted.
        LET $ahead = array::complement(
            $after.waits_on.{..256+collect+inclusive}.waiting_on, [NONE]);
        IF $after.task IN $ahead {
            THROW '{"code":"project.dependency_cycle","field":"waitsOn"}';
        };
        IF array::len($ahead) > 256 {
            THROW '{"code":"project.dependency_too_deep","field":"waitsOn"}';
        };
        UPSERT project_dependency_lock:only SET at = time::now();
    };

-- The key every new dependency writes. It holds nothing anybody reads; it
-- exists to be written, by the event above and by the grant that makes it.
DEFINE TABLE OVERWRITE project_dependency_lock SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_dependency_lock TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE at ON project_dependency_lock TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE project_dependency_lock_stays ON TABLE project_dependency_lock
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"project.dependency_lock"}' };
DEFINE EVENT OVERWRITE project_task_is_not_done_while_it_waits ON TABLE project_task
    WHEN $event = "UPDATE" AND $before.state != 'done' AND $after.state = 'done'
         AND array::len(SELECT VALUE id FROM project_task_dependency
              WHERE task = $after.id AND waits_on.state != 'done') > 0
    THEN { THROW '{"code":"project.blocked","field":"state"}' };

-- ──────────────────────────── milestones (spec 183) ──────────────────
--
-- A named day on a project. A task may stand on one. There is no amount
-- and no bill: billing by milestone is out of this slice.

DEFINE TABLE OVERWRITE project_milestone SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_milestone TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE project ON project_milestone TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON project_milestone TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE name_key ON project_milestone TYPE string VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE deadline ON project_milestone TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reached_on ON project_milestone TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE version ON project_milestone TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_milestone_name ON project_milestone FIELDS project, name_key UNIQUE;
DEFINE EVENT OVERWRITE project_milestone_version_moves ON TABLE project_milestone
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_milestone_is_kept ON TABLE project_milestone
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"project.kept"}' };

DEFINE FIELD OVERWRITE milestone ON project_task TYPE option<record<project_milestone>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE EVENT OVERWRITE project_task_milestone_is_its_projects ON TABLE project_task
    WHEN $event != "DELETE" AND $after.milestone != NONE
         AND $after.milestone.project != $after.project
    THEN { THROW '{"code":"project.milestone_other_project","field":"milestone"}' };

-- ─────────────────────────── recurrence (spec 183) ───────────────────
--
-- One open occurrence. Marking it done opens the next, until the day named
-- here, and the rule moves to that next task. No cost is stored.

DEFINE TABLE OVERWRITE project_recurrence SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_recurrence TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE task ON project_recurrence TYPE record<project_task>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE every ON project_recurrence TYPE string
    ASSERT $value IN ['day', 'week', 'month'];
DEFINE FIELD OVERWRITE step ON project_recurrence TYPE int
    ASSERT $value >= 1 AND $value <= 366;
DEFINE FIELD OVERWRITE until ON project_recurrence TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE ended ON project_recurrence TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON project_recurrence TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_recurrence_task ON project_recurrence FIELDS task UNIQUE;
DEFINE EVENT OVERWRITE project_recurrence_version_moves ON TABLE project_recurrence
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

-- ──────────────────────────── templates (spec 183) ───────────────────
--
-- A named list of tasks. Applying it fills one project. A line may sit one
-- level under an earlier line. No rate and no price.

DEFINE TABLE OVERWRITE project_template SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_template TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE name ON project_template TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE name_key ON project_template TYPE string VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE version ON project_template TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_template_name ON project_template FIELDS company, name_key UNIQUE;
DEFINE EVENT OVERWRITE project_template_version_moves ON TABLE project_template
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_template_is_kept ON TABLE project_template
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"project.kept"}' };

DEFINE TABLE OVERWRITE project_template_line SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_template_line TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE template ON project_template_line TYPE record<project_template> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON project_template_line TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE place ON project_template_line TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE parent_place ON project_template_line TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE planned_hours ON project_template_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100000dec;
DEFINE FIELD OVERWRITE priority ON project_template_line TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 3;
DEFINE FIELD OVERWRITE version ON project_template_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_template_line_place ON project_template_line FIELDS template, place UNIQUE;
DEFINE EVENT OVERWRITE project_template_line_version_moves ON TABLE project_template_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_template_line_parent_is_earlier ON TABLE project_template_line
    WHEN $event != "DELETE" AND $after.parent_place != NONE
         AND ($after.parent_place >= $after.place
              OR array::len(SELECT VALUE id FROM project_template_line
                   WHERE template = $after.template
                     AND place = $after.parent_place
                     AND parent_place = NONE) = 0)
    THEN { THROW '{"code":"project.bad_template_parent","field":"parentPlace"}' };

-- ──────────────────────────── portal share (spec 178, C54) ───────────
--
-- One row means the project's customer may read its tasks and its progress
-- on the portal. There is no amount, no rate and no bill. Withdrawing
-- removes the row.

DEFINE TABLE OVERWRITE project_share SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_share TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE project ON project_share TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE version ON project_share TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_share_project ON project_share FIELDS project UNIQUE;
DEFINE EVENT OVERWRITE project_share_version_moves ON TABLE project_share
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_share_needs_a_customer ON TABLE project_share
    WHEN $event = "CREATE" AND $after.project.partner = NONE
    THEN { THROW '{"code":"project.share_needs_customer","field":"project"}' };

-- ──────────────────────────── status update (spec 197) ───────────────
--
-- A dated note of where the project stands: on track, at risk, off track,
-- on hold or done. Each one is kept. The project card reads the latest.

DEFINE TABLE OVERWRITE project_update SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON project_update TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE project ON project_update TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE status ON project_update TYPE string
    ASSERT $value IN ['on_track', 'at_risk', 'off_track', 'on_hold', 'done'];
DEFINE FIELD OVERWRITE title ON project_update TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE day ON project_update TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON project_update TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE by ON project_update TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE created_at ON project_update TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE project_update_project ON project_update FIELDS project;
DEFINE EVENT OVERWRITE project_update_is_kept ON TABLE project_update
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"project.update_kept"}' };

-- spec 199: a child keeps its parent's company, including on a raw write.
DEFINE EVENT OVERWRITE project_task_is_in_its_company ON TABLE project_task
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.project.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };
DEFINE EVENT OVERWRITE project_hours_are_in_their_company ON TABLE project_hours
    WHEN $event != "DELETE" AND (($after.company ?? company:the) != ($after.project.company ?? company:the)
         OR ($after.company ?? company:the) != ($after.task.company ?? company:the))
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };
DEFINE EVENT OVERWRITE project_stage_is_in_its_company ON TABLE project_stage
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.project.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };
DEFINE EVENT OVERWRITE project_link_is_in_its_company ON TABLE project_link
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.project.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };
DEFINE EVENT OVERWRITE project_milestone_is_in_its_company ON TABLE project_milestone
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.project.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };
DEFINE EVENT OVERWRITE project_share_is_in_its_company ON TABLE project_share
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.project.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };
DEFINE EVENT OVERWRITE project_update_is_in_its_company ON TABLE project_update
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.project.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"project"}' };

DEFINE EVENT OVERWRITE project_task_tag_is_in_its_company ON TABLE project_task_tag
    WHEN $event != "DELETE" AND (($after.company ?? company:the) != ($after.task.company ?? company:the)
         OR ($after.company ?? company:the) != ($after.tag.company ?? company:the))
    THEN { THROW '{"code":"project.company_mismatch","field":"tag"}' };
DEFINE EVENT OVERWRITE project_assignee_is_in_its_company ON TABLE project_task_assignee
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.task.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"task"}' };
DEFINE EVENT OVERWRITE project_dependency_is_in_its_company ON TABLE project_task_dependency
    WHEN $event != "DELETE" AND (($after.company ?? company:the) != ($after.task.company ?? company:the)
         OR ($after.company ?? company:the) != ($after.waits_on.company ?? company:the))
    THEN { THROW '{"code":"project.company_mismatch","field":"waitsOn"}' };
DEFINE EVENT OVERWRITE project_recurrence_is_in_its_company ON TABLE project_recurrence
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.task.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"task"}' };
DEFINE EVENT OVERWRITE project_template_line_is_in_its_company ON TABLE project_template_line
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.template.company ?? company:the)
    THEN { THROW '{"code":"project.company_mismatch","field":"template"}' };

-- Rows written before the company wall belong to the first company.
UPDATE project SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_task SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_hours SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_day SET company = company:the WHERE company = NONE;
UPDATE project_sale_line SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_stage SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_tag SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_task_tag SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_task_assignee SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_link SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_task_dependency SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_dependency_lock SET company = company:the WHERE company = NONE;
UPDATE project_milestone SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_recurrence SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_template SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_template_line SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_share SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE project_update SET company = company:the WHERE company = NONE;
