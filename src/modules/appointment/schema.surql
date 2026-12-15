-- appointment, schema version 2: the offered weekdays are
-- checked without a closure, which SurrealDB 4 does not run in a definition.
-- The rule is the same. Version 1 stays.
--
-- appointment, schema version 1 (spec 125): the kinds of appointment a
-- workspace offers, with their length, how many at once and the hours they
-- are offered in; the appointments booked on their grid, by the staff or by
-- a customer in the portal; the slots' own rows that count what is taken;
-- and the owner's settings.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── types ─────────────────────────────
DEFINE TABLE OVERWRITE appointment_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON appointment_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE minutes ON appointment_type TYPE int ASSERT $value >= 5 AND $value <= 480;
DEFINE FIELD OVERWRITE capacity ON appointment_type TYPE int ASSERT $value >= 1 AND $value <= 100;
-- Whether a customer may book it in the portal; off until somebody says.
DEFINE FIELD OVERWRITE bookable ON appointment_type TYPE bool DEFAULT false;
-- The weekdays it is offered on, Monday 1 to Sunday 7, and its hours.
DEFINE FIELD OVERWRITE days ON appointment_type TYPE array<int> DEFAULT [1, 2, 3, 4, 5]
    ASSERT $value ALLINSIDE [1, 2, 3, 4, 5, 6, 7];
DEFINE FIELD OVERWRITE opens ON appointment_type TYPE string
    ASSERT string::matches($value, '^[0-2][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE closes ON appointment_type TYPE string
    ASSERT string::matches($value, '^[0-2][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE archived ON appointment_type TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON appointment_type TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE appointment_type_closes_after_it_opens ON TABLE appointment_type
    WHEN $event != "DELETE" AND $after.closes <= $after.opens
    THEN { THROW '{"code":"appointment.closes_before_it_opens","field":"closes"}' };
DEFINE EVENT OVERWRITE appointment_type_version_moves ON TABLE appointment_type
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"appointment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE appointment_type_is_kept ON TABLE appointment_type
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"appointment.kept"}' };

-- ───────────────────────────── appointments ─────────────────────────────
DEFINE TABLE OVERWRITE appointment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON appointment TYPE record<appointment_type> READONLY
    ASSERT record::exists($value);
-- The customer, a partner by its id, read through partners' door.
DEFINE FIELD OVERWRITE partner ON appointment TYPE string READONLY;
DEFINE FIELD OVERWRITE starts_at ON appointment TYPE datetime READONLY;
DEFINE FIELD OVERWRITE ends_at ON appointment TYPE datetime READONLY;
-- The workspace's day it is on, written by the action (rule 15).
DEFINE FIELD OVERWRITE day ON appointment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- Who takes it, where somebody is named.
DEFINE FIELD OVERWRITE taker ON appointment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE note ON appointment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
-- A new one is booked (1116); then done, cancelled or a no-show (1097).
DEFINE FIELD OVERWRITE state ON appointment TYPE string DEFAULT 'booked'
    ASSERT $value IN ['booked', 'done', 'cancelled', 'no_show'];
-- Who cancelled: the customer, or the staff by their account.
DEFINE FIELD OVERWRITE cancelled_by ON appointment TYPE option<string>
    ASSERT $value = NONE OR $value IN ['customer', 'staff'];
DEFINE FIELD OVERWRITE cancelled_by_user ON appointment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE reason ON appointment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE from_portal ON appointment TYPE bool DEFAULT false READONLY;
-- The kind, the start and the partner while it is booked: one customer
-- holds a slot once (867); a cancellation lets it go.
DEFINE FIELD OVERWRITE holds ON appointment TYPE option<string>;
DEFINE INDEX OVERWRITE appointment_holds ON appointment FIELDS holds UNIQUE;
DEFINE FIELD OVERWRITE created_by ON appointment TYPE option<record<app_user>> READONLY;
DEFINE FIELD OVERWRITE created_at ON appointment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON appointment TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE appointment_day ON appointment FIELDS day;
DEFINE INDEX OVERWRITE appointment_partner ON appointment FIELDS partner;
DEFINE INDEX OVERWRITE appointment_taker ON appointment FIELDS taker, day;
DEFINE EVENT OVERWRITE appointment_starts_booked ON TABLE appointment
    WHEN $event = "CREATE" AND $after.state != 'booked'
    THEN { THROW '{"code":"appointment.starts_booked","field":"state"}' };
DEFINE EVENT OVERWRITE appointment_a_move_is_one_of_its_ways ON TABLE appointment
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['booked', 'done'], ['booked', 'cancelled'], ['booked', 'no_show']]
    THEN { THROW '{"code":"appointment.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE appointment_holds_while_booked ON TABLE appointment
    WHEN $event != "DELETE" AND ($after.state = 'booked') != ($after.holds != NONE)
    THEN { THROW '{"code":"appointment.holds","field":"state"}' };
DEFINE EVENT OVERWRITE appointment_version_moves ON TABLE appointment
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"appointment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE appointment_is_kept ON TABLE appointment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"appointment.kept"}' };

-- ───────────────────────────── the guards ─────────────────────────────
--
-- A slot's own row, its id the type and the start, counting what is booked
-- in it: a booking takes a place where one is left in the same statement,
-- a cancellation gives it back (870, 874). Two bookings at once meet here.
DEFINE TABLE OVERWRITE appointment_slot SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE taken ON appointment_slot TYPE int DEFAULT 0 ASSERT $value >= 0;
-- A person's day, its id the account and the day, touched by every booking
-- that names them, so two at once for one person meet here and the second
-- sees the first (1061, 1062).
DEFINE TABLE OVERWRITE appointment_taker_day SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE touched ON appointment_taker_day TYPE int DEFAULT 0;

-- ───────────────────────────── settings ─────────────────────────────
--
-- Customers book nothing themselves until the owner turns it on; and how
-- many hours before a customer may still cancel.
DEFINE TABLE OVERWRITE appointment_settings SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE portal_on ON appointment_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE cancel_hours ON appointment_settings TYPE int DEFAULT 24
    ASSERT $value >= 0 AND $value <= 720;
DEFINE FIELD OVERWRITE version ON appointment_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE appointment_settings_version_moves ON TABLE appointment_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"appointment.stale","field":"version"}' };
