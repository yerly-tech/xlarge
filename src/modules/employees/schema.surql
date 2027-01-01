-- employees, schema version 9.
--
-- The people who work in this workspace, whether or not they ever sign in, and
-- the positions they hold. One module owns both tables: a position travels
-- with the people who hold it (spec 003), which removes the previous system's
-- cycle between hr and its job titles. Neither table has a column pointing at
-- any hr table (the roadmap, P2).
--
-- An employee's card is the source of truth for everything person-facing in
-- every module. The account somebody signs in with belongs to the platform,
-- and its name is only that account's label.
--
-- What is kept is the decision of 2026-09-18: a name, a work
-- phone, a position, a department, a manager, the day somebody was hired and
-- the day they left, and the account they sign in with. Blood group, birth
-- date, emergency contact, education, notes, photo, role, e-mail, salary,
-- national id, IBAN and address are not columns here at all. The wage is the
-- contract's, in whole kurus (spec 178). A workplace and a leaving reason
-- are named on the card; they are this module's own lists. A field nobody
-- stores is a field nobody has to erase, and
-- `employees_and_positions_carry_no_column_pointing_at_any_hr_table` reads
-- both tables back to prove it.
--
-- Nothing here is deleted (contract rule 16). Somebody who leaves is archived
-- with the day they left; somebody who comes back reopens the same row.
--
-- Applied twice with no effect the second time: the server brings a tenant up
-- to date on its own, and nobody runs a migration by hand.

-- ─────────────────────────────── positions ───────────────────────────

DEFINE TABLE OVERWRITE positions SCHEMAFULL PERMISSIONS FOR select FULL;

-- What a person types and an org chart prints: LAB_TECHNICIAN, ENGINEER.
--
-- Trimmed and upper-cased here rather than in the action, the same way a
-- department code is, so the unique index below compares what is stored and a
-- second write path (the seed, an import) cannot fold the case differently.
--
-- READONLY: other rows and printed documents name a position by its code, so
-- moving it would silently change what they mean. A wrong code is archived
-- and a new one made.
DEFINE FIELD OVERWRITE code ON positions TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;

DEFINE FIELD OVERWRITE name ON positions TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;

-- White collar, blue collar, or neither. A label; nothing computes with it.
--
-- Anything else is refused and never turned into `other`. The previous system
-- coerced every unknown value to "other" without a word, so a typing mistake
-- was stored as a decision somebody seemed to have made.
DEFINE FIELD OVERWRITE collar ON positions TYPE string
    ASSERT $value IN ['white', 'blue', 'other'];

-- Where a position sits in the list a person reads, smallest first. No
-- arithmetic is done on it; it is in `quantities` because every number is.
DEFINE FIELD OVERWRITE sort_order ON positions TYPE int DEFAULT 0;

-- Put away rather than deleted, because a card from last year still points at
-- it (docs/invariants.md 510).
DEFINE FIELD OVERWRITE archived ON positions TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON positions TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON positions TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON positions TYPE int DEFAULT 1;

-- Optimistic concurrency, kept by the database rather than by whichever code
-- path remembers.
DEFINE EVENT OVERWRITE positions_version_moves ON TABLE positions
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.position_stale","field":"version"}' };

-- No action deletes a position, and no statement may either. A position that
-- vanished between a card's `record::exists` and its commit would leave the
-- card pointing at nothing (ADR 0014, idiom 11).
DEFINE EVENT OVERWRITE positions_are_never_deleted ON TABLE positions
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

-- One code per workspace, archived rows included: a code that has been used
-- stays used. A tenant is a database (ADR 0007), so this is simply unique.
DEFINE INDEX OVERWRITE positions_code ON positions FIELDS code UNIQUE;

-- ─────────────────────────────── employees ───────────────────────────

DEFINE TABLE OVERWRITE employees SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE name ON employees TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;

-- A work phone, so that colleagues can reach somebody. It is still personal
-- data:
--
-- - Every action of this module declares it `personal`, so the audit chain
--   records that it changed and never what it was or became, and another
--   module's hook is never handed it (`ActionDef.personal`).
-- - A person who has left has no phone. The leaving event below refuses one,
--   so `employees.leave` has to clear it in the same write.
--
-- Checked by an ASSERT rather than by the type alone, so a wrong value is a
-- refusal that names the field and never a database sentence quoting the
-- number.
DEFINE FIELD OVERWRITE phone ON employees TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE OR string::matches($value, '^[0-9+() .-]{3,32}$');

-- Links.
--
-- `TYPE record<...>` checks only the table name, so each link also carries
-- `record::exists` (ADR 0014, idiom 11). An ASSERT does not run on NONE, which
-- is what a link that may be empty needs.
--
-- A workspace is a database, so `record::exists` can only find this
-- workspace's row: naming another workspace's department, position or manager
-- is refused as a row that is not there (docs/invariants.md 512, 516).
--
-- Nothing about the row at the other end is copied here. The position's name
-- and collar, the department's name and the manager's name are read through
-- the link whenever a list asks (docs/invariants.md 483, 489, 492), so a
-- rename is seen everywhere the next time anybody looks.
DEFINE FIELD OVERWRITE position ON employees TYPE option<record<positions>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE department ON employees TYPE option<record<departments>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE manager ON employees TYPE option<record<employees>>
    ASSERT $value = NONE OR record::exists($value);

-- The department this person heads (spec 009). A department names its head
-- through here: the fact sits on the head's own card, as their manager does,
-- because a department cannot name a card without depending on this module.
--
-- One head per department, and a person heads one department at most: the
-- unique index is that rule, skipping the many cards that head nothing (ADR
-- 0014, idiom 10). `employees.name_head` moves it from one card to another in
-- one write, so the index is never met by a person, only by a writer that
-- went round the action.
DEFINE FIELD OVERWRITE heads ON employees TYPE option<record<departments>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE employees_heads ON employees FIELDS heads UNIQUE;

-- Calendar days, as a person means them: 2026-01-15.
--
-- A day is not an instant (ADR 0007). Somebody hired on the fifteenth was
-- hired on the fifteenth wherever the server is, so no timezone is applied and
-- none can move it. The year comes first, so comparing two days as text
-- compares the days.
--
-- Whether it is a real day (no 31 February) is decided before the write by the
-- action, which parses it and writes it back zero-padded. This only says it
-- has the shape of one, whoever writes it.
DEFINE FIELD OVERWRITE hired_at ON employees TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE left_at ON employees TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- Preserve the employment periods that a rehire would otherwise overwrite.
DEFINE FIELD OVERWRITE previous_service ON employees TYPE option<array<object>>;
DEFINE FIELD OVERWRITE previous_service.*.hired_at ON employees TYPE option<string>;
DEFINE FIELD OVERWRITE previous_service.*.left_at ON employees TYPE string;

-- The account this person signs in with, if they sign in at all.
--
-- This is the fact the previous system guessed by matching e-mail addresses,
-- and the guess failed open for every account whose address did not match
-- (spec 003, employees).
--
-- One account is at most one employee, and any number of employees have none:
-- the operator on the floor has no account. A unique index skips NONE (ADR
-- 0014, idiom 10), so the index below is exactly that rule.
--
-- Only `employees.link_user` writes it, and only an owner, in person, may call
-- that. `employees.update` has no field for it and refuses a caller who sends
-- one, and the event below refuses it at creation. The database cannot tell
-- one UPDATE from another (it has no caller), so "only link_user" is held by
-- the missing field and proved by
-- `an_employee_s_user_link_cannot_be_changed_by_an_update`.
DEFINE FIELD OVERWRITE user ON employees TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE employees_user ON employees FIELDS user UNIQUE;

DEFINE EVENT OVERWRITE employees_account_is_linked_by_its_own_act ON TABLE employees
    WHEN $event = "CREATE" AND $after.user != NONE
    THEN { THROW '{"code":"employees.account_linked_separately","field":"user"}' };

-- Who wrote the card. It comes from the session, never from the caller.
--
-- A link, so the e-mail shown beside it is read through the link and never
-- copied (docs/invariants.md 491). Not optional and READONLY, so there is
-- never a gap to fill from the audit chain (476, refuted).
--
-- No `record::exists`: the machine's own principal (the command line) is
-- `app_user:system`, which has no account row. An import is not the machine:
-- it acts as the person who loaded the file (src/platform/src/import.rs).
DEFINE FIELD OVERWRITE created_by ON employees TYPE record<app_user> READONLY;

-- Archived means left. Only `employees.leave` sets it and only
-- `employees.rehire` clears it; the leaving event below keeps the two facts
-- together whoever writes.
DEFINE FIELD OVERWRITE archived ON employees TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON employees TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON employees TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON employees TYPE int DEFAULT 1;

-- Optimistic concurrency, kept by the database rather than by whichever code
-- path remembers.
DEFINE EVENT OVERWRITE employees_version_moves ON TABLE employees
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };

-- A card outlives the person's time here, because last year's records name
-- them. No action deletes one, and no statement may either.
DEFINE EVENT OVERWRITE employees_are_never_deleted ON TABLE employees
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

-- Leaving is one act, whoever writes it.
--
-- - A leaving day and the archive go together, and a rehire clears both.
-- - A person who has left keeps no work phone; its only purpose was reaching
--   them at work (decided 2026-09-18).
-- - Nobody leaves before they were hired.
--
-- The account is not touched. It is the platform's (contract rule 10), and
-- closing it is a separate step on the platform's own side.
DEFINE EVENT OVERWRITE employees_leaving_is_one_act ON TABLE employees
    WHEN $event != "DELETE"
    THEN {
        IF ($after.left_at != NONE) != $after.archived {
            THROW '{"code":"employees.leaving_is_one_act","field":"leftAt"}'
        };
        IF $after.archived AND $after.phone != NONE {
            THROW '{"code":"employees.left_without_a_phone","field":"phone"}'
        };
        -- Nor heads a department: a department whose head has gone has none
        -- until somebody names one (spec 009).
        IF $after.archived AND $after.heads != NONE {
            THROW '{"code":"employees.left_heads_nothing","field":"heads"}'
        };
        IF $after.left_at != NONE AND $after.hired_at != NONE
            AND $after.left_at < $after.hired_at {
            THROW '{"code":"employees.left_before_hired","field":"leftAt"}'
        };
    };

-- ──────────────────────────── the reporting line ─────────────────────

-- Nobody manages themselves, and a reporting line never comes back round
-- (docs/invariants.md 550, 551). The previous system looked for a loop in a
-- separate step before the write, so two people saving at once could each
-- pass it and close a loop together.
--
-- The walk follows `manager` upwards from the new manager, inside the write's
-- own transaction, and stops at the top, at the first row it has already
-- seen, or at its bound. When it stops at its bound it refuses: a loop can
-- never slip past the walk by being longer than it. Sixty-four levels above
-- somebody's new manager is more than any organisation has.
--
-- The `UPSERT` at the end is what makes the rule hold while two people write.
-- SurrealDB notices when two transactions write one key, never when one reads
-- what the other wrote (ADR 0014, idiom 12; contract rule 10). Setting A under
-- B while somebody sets B under A writes two different rows, so every change
-- of manager also writes the workspace's one reporting-line row. Two such
-- changes collide, the loser is run again (`Handle::guarded`), and on its
-- second run the walk sees the winner's edge and refuses.
--
-- One row per workspace queues every change of manager behind the others,
-- which costs nothing at the speed people reassign each other. The row is
-- made when the module is granted, so two first changes race on a key that
-- already exists rather than on creating it.
DEFINE EVENT OVERWRITE employees_reporting_line_has_no_loop ON TABLE employees
    WHEN $event != "DELETE" AND $after.manager != NONE
         AND ($event = "CREATE" OR $after.manager != $before.manager)
    THEN {
        IF $after.manager = $after.id {
            THROW '{"code":"employees.own_manager","field":"manager"}'
        };
        -- The new manager, their manager, and upwards. `collect` keeps each
        -- row once, which is what stops the walk on a loop. Inside an event
        -- the walk also collects the NONE above the top of the line (measured
        -- on 3.2: a plain query does not), so NONE is taken out before the
        -- rows are counted, or a line exactly at the bound reads as past it.
        LET $above = array::complement(
            $after.manager.{..64+collect+inclusive}.manager, [NONE]);
        IF $after.id IN $above {
            THROW '{"code":"employees.manager_loop","field":"manager"}'
        };
        -- Sixty-five rows is the walk at its bound: it may have stopped
        -- there rather than at the top, so it refuses rather than guess.
        IF array::len($above) > 64 {
            THROW '{"code":"employees.chain_too_deep","field":"manager"}'
        };
        UPSERT employees_reporting_line:only SET at = time::now();
    };

-- The key every change of manager writes. It holds nothing anybody reads; it
-- exists to be written, by the event above and by the grant that makes it.
DEFINE TABLE OVERWRITE employees_reporting_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON employees_reporting_line TYPE datetime DEFAULT time::now();

DEFINE EVENT OVERWRITE employees_reporting_line_stays ON TABLE employees_reporting_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

-- ─────────────────────────────── settings ───────────────────────────

-- The workspace's own choices about its cards (spec 118): whether recording
-- that somebody has left waits for a second person's yes. Off unless the
-- owner turns it on. One row, `the`.
DEFINE TABLE OVERWRITE employees_settings SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE leaving_needs_two ON employees_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON employees_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE employees_settings_version_moves ON TABLE employees_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };

-- ─────────────────────────────── skills ──────────────────────────────
--
-- What a person can do (spec 178): skill types from the workspace's own
-- catalogue, the skills themselves with a level from 1 to 5, what each
-- position needs, a person's own skills, and the lines of their résumé.

DEFINE TABLE OVERWRITE skill_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON skill_type TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;
DEFINE FIELD OVERWRITE name ON skill_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE note ON skill_type TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE archived ON skill_type TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON skill_type TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON skill_type TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE skill_type_code ON skill_type FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE skill_type_version_moves ON TABLE skill_type
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE skill_types_are_never_deleted ON TABLE skill_type
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

DEFINE TABLE OVERWRITE skill SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON skill TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;
DEFINE FIELD OVERWRITE name ON skill TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE type ON skill TYPE record<skill_type>
    ASSERT record::exists($value);
-- Five levels, one the lowest and five the highest. A label, not a figure:
-- the gap report compares two of them.
DEFINE FIELD OVERWRITE level ON skill TYPE int DEFAULT 3
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE note ON skill TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE archived ON skill TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON skill TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON skill TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE skill_code ON skill FIELDS code UNIQUE;
DEFINE INDEX OVERWRITE skill_type ON skill FIELDS type;
DEFINE EVENT OVERWRITE skill_version_moves ON TABLE skill
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE skills_are_never_deleted ON TABLE skill
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

-- What a position asks for. One row per position and skill, so the gap
-- report has one requirement to compare each person against.
DEFINE TABLE OVERWRITE position_skill SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE position ON position_skill TYPE record<positions> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE skill ON position_skill TYPE record<skill> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE required_level ON position_skill TYPE int DEFAULT 3
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE created_at ON position_skill TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON position_skill TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE held ON position_skill
    VALUE string::concat(record::id(position), ':', record::id(skill));
DEFINE INDEX OVERWRITE position_skill_held ON position_skill FIELDS held UNIQUE;
DEFINE EVENT OVERWRITE position_skill_version_moves ON TABLE position_skill
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };

-- A person's own skill and where they stand. One row per card and skill;
-- a second save moves the level rather than adding a second row.
DEFINE TABLE OVERWRITE employee_skill SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON employee_skill TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE skill ON employee_skill TYPE record<skill> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE level ON employee_skill TYPE int DEFAULT 3
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE years ON employee_skill TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 80dec);
DEFINE FIELD OVERWRITE note ON employee_skill TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE assessed_on ON employee_skill TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_at ON employee_skill TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON employee_skill TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE held ON employee_skill
    VALUE string::concat(record::id(employee), ':', record::id(skill));
DEFINE INDEX OVERWRITE employee_skill_held ON employee_skill FIELDS held UNIQUE;
DEFINE INDEX OVERWRITE employee_skill_employee ON employee_skill FIELDS employee;
DEFINE EVENT OVERWRITE employee_skill_version_moves ON TABLE employee_skill
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };

-- The lines of a résumé: what somebody did, where, and when. A training that
-- a person finishes is written here too, with `source` naming the record it
-- came from so a second finish adds no second line.
DEFINE TABLE OVERWRITE employee_resume SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON employee_resume TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON employee_resume TYPE string
    ASSERT $value IN ['experience', 'education', 'training', 'certificate', 'skill'];
DEFINE FIELD OVERWRITE title ON employee_resume TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE organization ON employee_resume TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE from_day ON employee_resume TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE to_day ON employee_resume TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE detail ON employee_resume TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
-- The training record, certificate or attempt this line came from.
DEFINE FIELD OVERWRITE source ON employee_resume TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE created_by ON employee_resume TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON employee_resume TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON employee_resume TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE source_key ON employee_resume
    VALUE IF source = NONE THEN NONE
        ELSE string::concat(record::id(employee), ':', source) END;
DEFINE INDEX OVERWRITE employee_resume_source ON employee_resume FIELDS source_key UNIQUE;
DEFINE INDEX OVERWRITE employee_resume_employee ON employee_resume FIELDS employee, from_day;
DEFINE EVENT OVERWRITE employee_resume_version_moves ON TABLE employee_resume
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
-- ───────────────────────────── hourly cost ───────────────────────────
--
-- Schema version 4 (spec 178). What one hour of this person's time costs,
-- typed by hand: a whole number of kurus, from a calendar day. Salary is
-- not a column of the card (the decision of 2026-09-18) and this figure is
-- never worked out from a pay card. The rate in force on a day is the
-- latest valid_from on or before that day. Timesheet and manufacturing
-- read it through what this module publishes. Nothing here is deleted.

DEFINE TABLE OVERWRITE employee_hour_cost SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON employee_hour_cost TYPE record<employees>
    ASSERT record::exists($value);
-- Whole kurus for one hour. Nought is allowed. A fraction is not an int.
DEFINE FIELD OVERWRITE kurus ON employee_hour_cost TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE valid_from ON employee_hour_cost TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE version ON employee_hour_cost TYPE int DEFAULT 1;
-- One rate per person per day. A later correction updates that row.
DEFINE INDEX OVERWRITE employee_hour_cost_day ON employee_hour_cost
    FIELDS employee, valid_from UNIQUE;
DEFINE EVENT OVERWRITE employee_hour_cost_version_moves ON TABLE employee_hour_cost
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE employee_hour_cost_is_kept ON TABLE employee_hour_cost
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };
-- ──────────────────────────── workplace and leaving ───────────────────
--
-- A workplace is an office, a branch or a home (spec 178, C38). A leaving
-- reason is a name the workspace keeps. Neither is deleted: archive one
-- that is no longer offered. A card may name one of each.

DEFINE TABLE OVERWRITE workplace SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON workplace TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE kind ON workplace TYPE string
    ASSERT $value IN ['office', 'branch', 'home'];
DEFINE FIELD OVERWRITE archived ON workplace TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON workplace TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE workplace_name ON workplace FIELDS name UNIQUE;
DEFINE EVENT OVERWRITE workplace_version_moves ON TABLE workplace
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE workplace_is_kept ON TABLE workplace
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.workplace_kept"}' };

DEFINE TABLE OVERWRITE leaving_reason SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON leaving_reason TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE archived ON leaving_reason TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON leaving_reason TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE leaving_reason_name ON leaving_reason FIELDS name UNIQUE;
DEFINE EVENT OVERWRITE leaving_reason_version_moves ON TABLE leaving_reason
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE leaving_reason_is_kept ON TABLE leaving_reason
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.reason_kept"}' };

DEFINE FIELD OVERWRITE workplace ON employees TYPE option<record<workplace>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE leaving_reason ON employees TYPE option<record<leaving_reason>>
    ASSERT $value = NONE OR record::exists($value);

-- ──────────────────────────── contract history ────────────────────────
--
-- One row is one engagement (spec 178, C38): the day it starts, the day it
-- ends (none while it runs), the kind, the wage in whole kurus, and the
-- working calendar it follows (an id the attendance module checks when that
-- module is on). The wage is not on the card. Payroll reads the row that
-- covers the month's last day, and a card shows the row that covers its own
-- first day. A later wage is a new row; this one is only ever ended.
--
-- Two rows of one person never cover the same day. The check is a read, so
-- two writers would each miss the other (ADR 0014, idiom 12). Every write
-- also updates the one lock row. They meet there, the loser runs again, and
-- the second run sees the winner's row. The lock is made when the module is
-- granted, and again below for a workspace that already had the module.

DEFINE TABLE OVERWRITE employment_contract SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON employment_contract TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE starts_on ON employment_contract TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE ends_on ON employment_contract TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE kind ON employment_contract TYPE string READONLY
    ASSERT $value IN ['fixed', 'open', 'part'];
DEFINE FIELD OVERWRITE wage_kurus ON employment_contract TYPE int READONLY
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE calendar ON employment_contract TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9A-Za-z]{1,40}$');
DEFINE FIELD OVERWRITE created_by ON employment_contract TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE version ON employment_contract TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE employment_contract_of ON employment_contract FIELDS employee, starts_on;
DEFINE EVENT OVERWRITE employment_contract_is_kept ON TABLE employment_contract
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.contract_kept"}' };
DEFINE EVENT OVERWRITE employment_contract_version_moves ON TABLE employment_contract
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE employment_contract_no_overlap ON TABLE employment_contract
    WHEN $event != "DELETE"
    THEN {
        IF $after.ends_on != NONE AND $after.ends_on < $after.starts_on {
            THROW '{"code":"employees.contract_ends_first","field":"endsOn"}'
        };
        LET $until = IF $after.ends_on = NONE THEN "9999-12-31" ELSE $after.ends_on END;
        LET $hit = (SELECT VALUE id FROM employment_contract
            WHERE employee = $after.employee AND id != $after.id
              AND starts_on <= $until
              AND (ends_on = NONE OR ends_on >= $after.starts_on)
            LIMIT 1);
        IF array::len($hit) > 0 {
            THROW '{"code":"employees.contract_overlaps","field":"startsOn"}'
        };
        UPSERT employment_contract_lock:only SET at = time::now();
    };

DEFINE TABLE OVERWRITE employment_contract_lock SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON employment_contract_lock TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE employment_contract_lock_stays ON TABLE employment_contract_lock
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

-- ───────────────────────────── tags (spec 178, C38) ───────────────────
--
-- A catalogue of names, and the many a card carries. The names are not
-- columns of the card: the link table holds them, and a list narrowed by
-- one tag reads that link. A tag is archived, never deleted.

DEFINE TABLE OVERWRITE employee_tag SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON employee_tag TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON employee_tag VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE employee_tag_name ON employee_tag FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE archived ON employee_tag TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON employee_tag TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE employee_tag_version_moves ON TABLE employee_tag
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };
DEFINE EVENT OVERWRITE employee_tag_is_kept ON TABLE employee_tag
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.tag_kept"}' };

DEFINE TABLE OVERWRITE employee_tag_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON employee_tag_link TYPE record<employees>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE tag ON employee_tag_link TYPE record<employee_tag>
    ASSERT record::exists($value) AND $value.archived = false;
DEFINE INDEX OVERWRITE employee_tag_link_once ON employee_tag_link FIELDS employee, tag UNIQUE;

-- recompute
-- One lock row, made once (spec 198). A later apply leaves its clock: two
-- contract writers still meet on this row, and a schema pass is not a writer.
-- Setting `at` to now on every apply moved the row each time an index was
-- still building and the file was offered again.
IF array::len(SELECT VALUE id FROM employment_contract_lock:only) = 0 {
    CREATE employment_contract_lock:only SET at = time::now();
};
