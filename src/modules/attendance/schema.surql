-- attendance, schema version 10: manual annual balance resets.
--
-- attendance, schema version 9 adds the write time of each clock line.
-- Older lines keep their original IDs and are never rewritten.
--
-- attendance, schema version 8 (spec 112, spec 167, spec 178, spec 205): leave with
-- configurable types, allocations and two-step approval; shifts and the
-- roster, handovers, the time clock, kiosk check-in, where a person works
-- each day, and work rows of a day, a type and hours. A work row is not pay.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- A person's own row, moved in every leave request's and every clock line's
-- transaction: two at once for one person meet on it, and the second goes
-- again after the first and reads what the first wrote. It is the guard of
-- the rules over several of a person's rows: no two live leave requests
-- overlap, and one clock-in is open at most.
DEFINE TABLE OVERWRITE attendance_turn SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE turns ON attendance_turn TYPE int DEFAULT 0;

-- The workspace's working days (1 Monday … 7 Sunday) and its public
-- holidays, the owner's. One row, 'the'; Monday to Friday where none.
DEFINE TABLE OVERWRITE attendance_settings SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE working_days ON attendance_settings TYPE array<int> DEFAULT [1, 2, 3, 4, 5]
    ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE holidays ON attendance_settings TYPE array<string> DEFAULT [];

-- The workspace's leave types (spec 178), sown with the Turkish Labour Law's
-- paid leaves and the owner's to add to. `kind` on an old request still holds
-- its four legacy words, so old rows go on reading and counting unchanged.
DEFINE TABLE OVERWRITE leave_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE key ON leave_type TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE INDEX OVERWRITE leave_type_key ON leave_type FIELDS key UNIQUE;
DEFINE FIELD OVERWRITE name ON leave_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE paid ON leave_type TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE requires_document ON leave_type TYPE bool DEFAULT false;
-- How many approvals it takes: one, or two for a long or paid leave.
DEFINE FIELD OVERWRITE steps ON leave_type TYPE int DEFAULT 1
    ASSERT $value >= 1 AND $value <= 2;
-- The least working days one request of this type must cover. Nought means
-- there is no least.
DEFINE FIELD OVERWRITE mandatory_days ON leave_type TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 366;
DEFINE FIELD OVERWRITE annual_days ON leave_type TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 366dec;
DEFINE FIELD OVERWRITE active ON leave_type TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE position ON leave_type TYPE int DEFAULT 100;
DEFINE FIELD OVERWRITE version ON leave_type TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE leave_type_version_moves ON TABLE leave_type
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };
DEFINE EVENT OVERWRITE leave_type_is_kept ON TABLE leave_type
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"attendance.type_kept"}' };

-- What a person is granted of a type in a year (spec 178), with the document
-- that says why: a birth certificate, a marriage paper, a doctor's report.
DEFINE TABLE OVERWRITE leave_allocation SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON leave_allocation TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE leave_type ON leave_allocation TYPE string READONLY;
DEFINE FIELD OVERWRITE year ON leave_allocation TYPE int READONLY
    ASSERT $value >= 2000 AND $value <= 2100;
DEFINE FIELD OVERWRITE days ON leave_allocation TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 366dec;
DEFINE FIELD OVERWRITE hours ON leave_allocation TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 8784dec;
DEFINE FIELD OVERWRITE document ON leave_allocation TYPE option<string>;
DEFINE FIELD OVERWRITE document_name ON leave_allocation TYPE option<string>;
DEFINE FIELD OVERWRITE note ON leave_allocation TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE created_at ON leave_allocation TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON leave_allocation TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE leave_allocation_of ON leave_allocation FIELDS person, leave_type, year UNIQUE;
DEFINE EVENT OVERWRITE leave_allocation_version_moves ON TABLE leave_allocation
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };

DEFINE TABLE OVERWRITE leave_request SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON leave_request TYPE record<app_user> READONLY;
-- The type's key; the four old words are still kinds, so an old row reads on.
DEFINE FIELD OVERWRITE kind ON leave_request TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE leave_type ON leave_request TYPE option<string> READONLY;
-- `day` for a whole day, `hour` for a part of one (spec 178).
DEFINE FIELD OVERWRITE unit ON leave_request TYPE string DEFAULT 'day' READONLY
    ASSERT $value IN ['day', 'hour'];
DEFINE FIELD OVERWRITE from_time ON leave_request TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$');
DEFINE FIELD OVERWRITE to_time ON leave_request TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$');
DEFINE FIELD OVERWRITE hours ON leave_request TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value > 0dec AND $value <= 24dec);
-- How many approvals this request takes, copied from its type when it was
-- asked, and who gave the first.
DEFINE FIELD OVERWRITE steps ON leave_request TYPE int DEFAULT 1 READONLY
    ASSERT $value >= 1 AND $value <= 2;
DEFINE FIELD OVERWRITE first_by ON leave_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE first_at ON leave_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE from_day ON leave_request TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- Movable only by a shortening (spec 167): the rule below refuses any other
-- change.
DEFINE FIELD OVERWRITE to_day ON leave_request TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- Starting at noon on its first day, or ending at noon on its last.
DEFINE FIELD OVERWRITE half_first ON leave_request TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE half_last ON leave_request TYPE bool DEFAULT false READONLY;
-- Its working days, counted when it was asked (493 refused: never the
-- calendar's days), and counted again by a shortening.
DEFINE FIELD OVERWRITE days ON leave_request TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE note ON leave_request TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
-- The person whose approvals this leave lends while it runs (spec 167):
-- named when asking, another person of this workspace. The approval writes
-- the delegation row; a leave points at it, never the other way.
DEFINE FIELD OVERWRITE delegate ON leave_request TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE delegation ON leave_request TYPE option<record<approval_delegation>>
    ASSERT $value = NONE OR record::exists($value);
-- Asked when new (556); decided once (528).
DEFINE FIELD OVERWRITE state ON leave_request TYPE string DEFAULT 'asked'
    ASSERT $value IN ['asked', 'first_approved', 'approved', 'refused', 'withdrawn'];
DEFINE FIELD OVERWRITE reason ON leave_request TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- Who decided, and when (477).
DEFINE FIELD OVERWRITE decided_by ON leave_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE decided_at ON leave_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON leave_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON leave_request TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE leave_request_of ON leave_request FIELDS person, from_day;
DEFINE EVENT OVERWRITE leave_request_ends_after_it_starts ON TABLE leave_request
    WHEN $event = "CREATE" AND $after.to_day < $after.from_day
    THEN { THROW '{"code":"attendance.ends_before_it_starts","field":"to"}' };
DEFINE EVENT OVERWRITE leave_request_decided_once ON TABLE leave_request
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['asked', 'first_approved'], ['asked', 'approved'], ['asked', 'refused'],
             ['asked', 'withdrawn'], ['first_approved', 'approved'],
             ['first_approved', 'refused'], ['first_approved', 'withdrawn'],
             ['approved', 'withdrawn']]
    THEN { THROW '{"code":"attendance.decided","field":"state"}' };
-- A shortening is the only way the last day moves, and it moves it earlier
-- (spec 167): the leave stays approved, the new last day is before the old
-- one, and its counted days are fewer. Anything else that touches the last
-- day or the count is refused, however it got here.
DEFINE EVENT OVERWRITE leave_request_shortens_only_before_its_end ON TABLE leave_request
    WHEN $event = "UPDATE" AND ($after.to_day != $before.to_day OR $after.days != $before.days)
    THEN {
        IF $after.to_day = $before.to_day {
            THROW '{"code":"attendance.not_shorter","field":"to"}'
        };
        IF $before.state != "approved" OR $after.state != "approved" {
            THROW '{"code":"attendance.not_approved","field":"state"}'
        };
        IF $after.to_day >= $before.to_day {
            THROW '{"code":"attendance.not_shorter","field":"to"}'
        };
        IF $after.to_day < $after.from_day {
            THROW '{"code":"attendance.ends_before_it_starts","field":"to"}'
        };
        IF $after.days >= $before.days OR $after.days <= 0dec {
            THROW '{"code":"attendance.not_shorter","field":"to"}'
        };
    };
DEFINE EVENT OVERWRITE leave_request_version_moves ON TABLE leave_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };
DEFINE EVENT OVERWRITE leave_request_is_kept ON TABLE leave_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"attendance.kept"}' };

-- The days of annual leave a person is granted for a year, by a manager.
-- Keyed by the person and the year.
DEFINE TABLE OVERWRITE leave_balance SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON leave_balance TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE year ON leave_balance TYPE int READONLY ASSERT $value >= 2000 AND $value <= 2100;
DEFINE FIELD OVERWRITE manual ON leave_balance TYPE option<bool>;
DEFINE FIELD OVERWRITE days ON leave_balance TYPE decimal ASSERT $value >= 0dec AND $value <= 366dec;

-- One statutory annual-leave grant for a person and hire anniversary (spec 205).
-- Its calculation and author/source explain the additive allocation and balance
-- writes made in the same transaction. The birth date itself is never copied.
DEFINE TABLE OVERWRITE leave_accrual SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON leave_accrual TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE anniversary ON leave_accrual TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE completed_years ON leave_accrual TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE age_band ON leave_accrual TYPE string READONLY
    ASSERT $value IN ['18_or_younger', '19_to_49', '50_or_older'];
DEFINE FIELD OVERWRITE base_days ON leave_accrual TYPE int READONLY ASSERT $value IN [14, 20, 26];
DEFINE FIELD OVERWRITE age_minimum_days ON leave_accrual TYPE int READONLY ASSERT $value IN [0, 20];
DEFINE FIELD OVERWRITE days ON leave_accrual TYPE int READONLY ASSERT $value IN [14, 20, 26];
DEFINE FIELD OVERWRITE source ON leave_accrual TYPE string READONLY
    ASSERT $value IN ['daily', 'manual', 'catch_up'];
DEFINE FIELD OVERWRITE granted_by ON leave_accrual TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE created_at ON leave_accrual TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE leave_accrual_of ON leave_accrual FIELDS person, anniversary UNIQUE;
DEFINE EVENT OVERWRITE leave_accrual_is_kept ON TABLE leave_accrual
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"attendance.accrual_kept"}' };

-- One explicit correction or withdrawal per grant; the original stays intact.
DEFINE TABLE OVERWRITE leave_accrual_correction SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE accrual ON leave_accrual_correction TYPE record<leave_accrual> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE from_days ON leave_accrual_correction TYPE int READONLY ASSERT $value IN [14, 20, 26];
DEFINE FIELD OVERWRITE days ON leave_accrual_correction TYPE int READONLY ASSERT $value >= 0 AND $value <= 366;
DEFINE FIELD OVERWRITE reason ON leave_accrual_correction TYPE string READONLY
    ASSERT string::len(string::trim($value)) >= 1 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE corrected_by ON leave_accrual_correction TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON leave_accrual_correction TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE leave_accrual_correction_is_kept ON TABLE leave_accrual_correction
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"attendance.accrual_correction_kept"}' };

-- A shift: a name, the hour it starts and the hour it ends, which may be
-- the next day's.
DEFINE TABLE OVERWRITE shift SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON shift TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON shift VALUE string::lowercase(string::trim(name));
DEFINE INDEX OVERWRITE shift_name ON shift FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE starts ON shift TYPE string ASSERT string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$');
DEFINE FIELD OVERWRITE ends ON shift TYPE string ASSERT string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$');
DEFINE FIELD OVERWRITE active ON shift TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON shift TYPE int DEFAULT 1;

-- Who works which shift on which day: one shift a person a day, which the
-- row's own key holds ([person, day]).
DEFINE TABLE OVERWRITE roster SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON roster TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE day ON roster TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE shift ON roster TYPE record<shift> ASSERT record::exists($value);
DEFINE FIELD OVERWRITE by ON roster TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON roster TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE roster_day ON roster FIELDS day, shift;

-- What one shift hands the next: a note, read and acknowledged once.
DEFINE TABLE OVERWRITE handover SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE shift ON handover TYPE record<shift> READONLY ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON handover TYPE string READONLY;
DEFINE FIELD OVERWRITE note ON handover TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE by ON handover TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON handover TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE acknowledged_by ON handover TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE acknowledged_at ON handover TYPE option<datetime>;
DEFINE INDEX OVERWRITE handover_at ON handover FIELDS at;
DEFINE EVENT OVERWRITE handover_acknowledged_once ON TABLE handover
    WHEN $event = "UPDATE" AND $before.acknowledged_by != NONE
    THEN { THROW '{"code":"attendance.acknowledged","field":"id"}' };

-- The time clock: a person's in, break, back and out, at the server's
-- instant, each a line of its own and never changed; a manager's correction
-- is a new line naming the one it corrects, with the reason, both kept.
DEFINE TABLE OVERWRITE clock_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON clock_line TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE kind ON clock_line TYPE string READONLY
    ASSERT $value IN ['in', 'break', 'back', 'out'];
DEFINE FIELD OVERWRITE at ON clock_line TYPE datetime READONLY;
DEFINE FIELD OVERWRITE written_at ON clock_line TYPE option<datetime> READONLY;
DEFINE FIELD OVERWRITE at_ns ON clock_line TYPE int VALUE fn::at_ns(at);
DEFINE FIELD OVERWRITE day ON clock_line TYPE string READONLY;
-- Where the person was at check-in, when the device or the screen asked
-- (spec 178): a site, an office, a customer's address. Never required.
DEFINE FIELD OVERWRITE location ON clock_line TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 160;
DEFINE FIELD OVERWRITE by ON clock_line TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE corrects ON clock_line TYPE option<record<clock_line>> READONLY;
DEFINE INDEX OVERWRITE clock_line_corrected_once ON clock_line FIELDS corrects UNIQUE;
DEFINE FIELD OVERWRITE reason ON clock_line TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE INDEX OVERWRITE clock_line_of ON clock_line FIELDS person, at_ns;
-- A line is kept. The one fill of `at_ns` on a line written before it existed
-- is the exception, and only while the companion is absent (ADR 0043).
DEFINE EVENT OVERWRITE clock_line_is_kept ON TABLE clock_line
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.at_ns != NONE)
    THEN { THROW '{"code":"attendance.line_is_kept"}' };

-- A resource calendar (spec 178): the hours a person or a work centre works,
-- in that calendar's time zone. One is the workspace's own when it names
-- neither. A person and a work centre do not share a row. Spans are the
-- day's hours; the lunch is cut out of them. A flexible calendar counts
-- `hours_per_day` on each of those days instead of the clock.
DEFINE TABLE OVERWRITE resource_calendar SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON resource_calendar TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE tz ON resource_calendar TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;
DEFINE FIELD OVERWRITE flexible ON resource_calendar TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE hours_per_day ON resource_calendar TYPE decimal DEFAULT 8dec
    ASSERT $value > 0dec AND $value <= 24dec;
DEFINE FIELD OVERWRITE lunch_from ON resource_calendar TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$');
DEFINE FIELD OVERWRITE lunch_to ON resource_calendar TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$')
        OR $value = '24:00';
DEFINE FIELD OVERWRITE person ON resource_calendar TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE centre ON resource_calendar TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE version ON resource_calendar TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE resource_calendar_person ON resource_calendar FIELDS person UNIQUE;
DEFINE INDEX OVERWRITE resource_calendar_centre ON resource_calendar FIELDS centre UNIQUE;
DEFINE EVENT OVERWRITE resource_calendar_one_subject ON TABLE resource_calendar
    WHEN $event != "DELETE" AND $after.person != NONE AND $after.centre != NONE
    THEN { THROW '{"code":"attendance.calendar_one_subject","field":"centre"}' };
DEFINE EVENT OVERWRITE resource_calendar_lunch ON TABLE resource_calendar
    WHEN $event != "DELETE" AND (
        ($after.lunch_from = NONE AND $after.lunch_to != NONE)
        OR ($after.lunch_from != NONE AND $after.lunch_to = NONE)
        OR ($after.lunch_from != NONE AND $after.lunch_from >= $after.lunch_to))
    THEN { THROW '{"code":"attendance.bad_hour","field":"lunchFrom"}' };
DEFINE EVENT OVERWRITE resource_calendar_one_workspace ON TABLE resource_calendar
    WHEN $event = "CREATE" AND $after.person = NONE AND $after.centre = NONE
         AND count(SELECT VALUE id FROM resource_calendar
                   WHERE person = NONE AND centre = NONE) > 1
    THEN { THROW '{"code":"attendance.calendar_taken","field":"name"}' };
DEFINE EVENT OVERWRITE resource_calendar_version_moves ON TABLE resource_calendar
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };

-- One open range on one weekday. The end may be 24:00, the next midnight.
DEFINE TABLE OVERWRITE resource_calendar_span SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE calendar ON resource_calendar_span TYPE record<resource_calendar>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE weekday ON resource_calendar_span TYPE int
    ASSERT $value >= 1 AND $value <= 7;
DEFINE FIELD OVERWRITE hour_from ON resource_calendar_span TYPE string
    ASSERT string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$');
DEFINE FIELD OVERWRITE hour_to ON resource_calendar_span TYPE string
    ASSERT string::matches($value, '^([01][0-9]|2[0-3]):[0-5][0-9]$') OR $value = '24:00';
DEFINE EVENT OVERWRITE resource_calendar_span_ends_after_it_starts ON TABLE resource_calendar_span
    WHEN $event != "DELETE" AND $after.hour_to <= $after.hour_from
    THEN { THROW '{"code":"attendance.bad_hour","field":"hourTo"}' };

-- Time the calendar does not work: a closure, a public holiday kept here,
-- a person's leave mirrored onto the calendar. `working_hours` cuts it out.
DEFINE TABLE OVERWRITE resource_leave SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE calendar ON resource_leave TYPE record<resource_calendar>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE from_at ON resource_leave TYPE datetime;
DEFINE FIELD OVERWRITE to_at ON resource_leave TYPE datetime;
DEFINE EVENT OVERWRITE resource_leave_ends_after_it_starts ON TABLE resource_leave
    WHEN $event != "DELETE" AND $after.to_at <= $after.from_at
    THEN { THROW '{"code":"attendance.ends_before_it_starts","field":"to"}' };
DEFINE INDEX OVERWRITE resource_leave_of ON resource_leave FIELDS calendar, from_at;
-- ─────────────────────────── kiosk check-in ───────────────────────────
--
-- A shared device checks a person in and out with a badge barcode or a PIN
-- (spec 178). The PIN is never stored: only a keyed digest under the server's
-- secret, so nobody holding the database can try every PIN. The table is
-- private because of that digest; the badge is the public half.
DEFINE TABLE OVERWRITE kiosk_badge SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE person ON kiosk_badge TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE badge ON kiosk_badge TYPE option<string>
    VALUE IF $value = NONE THEN NONE ELSE string::trim($value) END
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE badge_key ON kiosk_badge TYPE option<string>
    VALUE IF badge = NONE THEN NONE ELSE fn::fold_key(badge) END;
DEFINE INDEX OVERWRITE kiosk_badge_code ON kiosk_badge FIELDS badge_key UNIQUE;
DEFINE INDEX OVERWRITE kiosk_badge_person ON kiosk_badge FIELDS person UNIQUE;
DEFINE FIELD OVERWRITE pin_digest ON kiosk_badge TYPE option<string>;
DEFINE FIELD OVERWRITE active ON kiosk_badge TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON kiosk_badge TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE kiosk_badge_version_moves ON TABLE kiosk_badge
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };

-- ─────────────────────── where a person works ───────────────────────
--
-- The default for a weekday: home or the office (spec 178). A day's own row
-- below is the exception that overrides it.
DEFINE TABLE OVERWRITE work_location_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON work_location_rule TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE weekday ON work_location_rule TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 7;
DEFINE FIELD OVERWRITE location ON work_location_rule TYPE string READONLY
    ASSERT $value IN ['office', 'home', 'other'];
DEFINE FIELD OVERWRITE note ON work_location_rule TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE version ON work_location_rule TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE work_location_rule_of ON work_location_rule FIELDS person, weekday UNIQUE;
DEFINE EVENT OVERWRITE work_location_rule_version_moves ON TABLE work_location_rule
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };

-- One person's location on one day, which overrides the weekday's rule. A row
-- with 'off' says they are not expected to work that day.
DEFINE TABLE OVERWRITE work_location SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON work_location TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON work_location TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE location ON work_location TYPE string READONLY
    ASSERT $value IN ['office', 'home', 'other', 'off'];
DEFINE FIELD OVERWRITE note ON work_location TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE by ON work_location TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON work_location TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE work_location_of ON work_location FIELDS person, day UNIQUE;
DEFINE EVENT OVERWRITE work_location_version_moves ON TABLE work_location
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };

-- A person's work on one day, of one kind: the shift they were put on, leave
-- that was approved, or hours logged on a project (spec 178, C43). Hours are
-- a quantity of time. There is no rate and no pay, and payroll does not read
-- this table. A refresh replaces the shift and leave rows; a logged line is
-- its own row, keyed by its source, and is removed when the line is.
DEFINE TABLE OVERWRITE work_entry SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON work_entry TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON work_entry TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE kind ON work_entry TYPE string
    ASSERT $value IN ['shift', 'timesheet', 'leave'];
DEFINE FIELD OVERWRITE hours ON work_entry TYPE decimal
    ASSERT $value > 0dec AND $value <= 24dec;
DEFINE FIELD OVERWRITE source ON work_entry TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE starts ON work_entry TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-2][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE ends ON work_entry TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-2][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE version ON work_entry TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE work_entry_source ON work_entry FIELDS source UNIQUE;
DEFINE INDEX OVERWRITE work_entry_of ON work_entry FIELDS person, day;
DEFINE EVENT OVERWRITE work_entry_version_moves ON TABLE work_entry
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };

-- attendance, schema version 5 (spec 178, C41): how overtime is counted.
--
-- A day's work over the daily minutes is overtime, and a week's over the
-- weekly minutes is too, each hour at the multiplier. The Turkish default is
-- forty-five hours a week and one and a half times the hourly wage. One row
-- per workspace.
DEFINE TABLE OVERWRITE overtime_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE daily_minutes ON overtime_rule TYPE int DEFAULT 480
    ASSERT $value >= 0 AND $value <= 1440;
DEFINE FIELD OVERWRITE weekly_minutes ON overtime_rule TYPE int DEFAULT 2700
    ASSERT $value >= 0 AND $value <= 10080;
DEFINE FIELD OVERWRITE multiplier ON overtime_rule TYPE decimal DEFAULT 1.5dec
    ASSERT $value >= 1dec AND $value <= 5dec;
DEFINE FIELD OVERWRITE version ON overtime_rule TYPE int DEFAULT 1;

-- recompute
-- Lines written before `at_ns` take it once. A later pass matches nothing,
-- and a line that already has it cannot be written again.
UPDATE clock_line WHERE at_ns = NONE;
