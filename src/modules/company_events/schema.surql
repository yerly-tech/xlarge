-- company_events, schema version 21: release paid seats and booths on refund.
-- events, schema version 20 (spec 111; spec 188; spec 190): the company's
-- events, for everybody, a department or a team, with who is coming; the
-- ticket types an event sells, who registered for one under its seat limit,
-- the waiting list behind it, each registration's ticket code on its own
-- table an alert rule cannot read, the company printed on that attendee's
-- badge, the sessions on its agenda, event types (a template) and stages
-- (a board), the questions a registration answers, and the mail schedules
-- sent once per registration. A paid seat's hold starts when the person
-- is asked to pay, not when they first joined the waiting list.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

DEFINE TABLE OVERWRITE event SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE title ON event TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE starts_at ON event TYPE datetime;
DEFINE FIELD OVERWRITE ends_at ON event TYPE datetime;
DEFINE FIELD OVERWRITE all_day ON event TYPE bool DEFAULT false;
-- The workspace's days it starts and ends on, written by the action (rule 15).
DEFINE FIELD OVERWRITE day ON event TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE last_day ON event TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE place ON event TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE note ON event TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE audience ON event TYPE string DEFAULT 'everybody'
    ASSERT $value IN ['everybody', 'department', 'team'];
DEFINE FIELD OVERWRITE department ON event TYPE option<string>;
DEFINE FIELD OVERWRITE team ON event TYPE option<string>;
DEFINE FIELD OVERWRITE organiser ON event TYPE record<app_user> READONLY;
-- A new event is `new` (spec 190); then booked, announced, done or cancelled.
-- `planned` is kept in the assert until the recompute below rewrites it, so
-- a workspace that still has those rows applies this version.
DEFINE FIELD OVERWRITE state ON event TYPE string DEFAULT 'new'
    ASSERT $value IN ['new', 'booked', 'announced', 'done', 'cancelled', 'planned'];
-- The type this event was made from, when it was. A string id, like team.
DEFINE FIELD OVERWRITE event_type ON event TYPE option<string>;
DEFINE FIELD OVERWRITE reason ON event TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE created_at ON event TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON event TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE event_days ON event FIELDS day, last_day;
DEFINE EVENT OVERWRITE event_ends_after_it_starts ON TABLE event
    WHEN $after.ends_at < $after.starts_at
    THEN { THROW '{"code":"company_events.ends_before_it_starts","field":"endsAt"}' };
DEFINE EVENT OVERWRITE event_a_move_is_one_of_its_ways ON TABLE event
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
            ['new', 'booked'], ['new', 'announced'], ['new', 'done'], ['new', 'cancelled'],
            ['booked', 'new'], ['booked', 'announced'], ['booked', 'done'], ['booked', 'cancelled'],
            ['announced', 'new'], ['announced', 'booked'], ['announced', 'done'], ['announced', 'cancelled'],
            ['planned', 'new'], ['planned', 'done'], ['planned', 'cancelled']
         ]
    THEN { THROW '{"code":"company_events.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE event_cancelled_is_final ON TABLE event
    WHEN $event = "UPDATE" AND $before.state = 'cancelled'
    THEN { THROW '{"code":"company_events.cancelled","field":"state"}' };
DEFINE EVENT OVERWRITE event_version_moves ON TABLE event
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"company_events.stale","field":"version"}' };
DEFINE EVENT OVERWRITE event_is_kept ON TABLE event
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.kept"}' };

-- Who answered whether they are coming: once a person an event, the answer
-- changed by answering again.
DEFINE TABLE OVERWRITE event_answer SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_answer TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON event_answer TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE coming ON event_answer TYPE bool;
DEFINE FIELD OVERWRITE at ON event_answer TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE INDEX OVERWRITE event_answer_once ON event_answer FIELDS event, person UNIQUE;

-- Ticket types (spec 188), schema version 2: what an event sells or gives.
-- The price is whole kuruş and never a float; nought is a free ticket. The
-- seat limit is how many people it may hold, and the sale window is two
-- moments it sells between, either one open.
DEFINE TABLE OVERWRITE event_ticket_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_ticket_type TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_ticket_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE price_kurus ON event_ticket_type TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE seat_limit ON event_ticket_type TYPE int
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE sale_from ON event_ticket_type TYPE option<datetime>;
DEFINE FIELD OVERWRITE sale_until ON event_ticket_type TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON event_ticket_type TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_ticket_type_of ON event_ticket_type FIELDS event;
DEFINE EVENT OVERWRITE event_ticket_type_sells_in_a_window ON TABLE event_ticket_type
    WHEN $after.sale_from != NONE AND $after.sale_until != NONE
         AND $after.sale_until <= $after.sale_from
    THEN { THROW '{"code":"company_events.bad_sale_window","field":"saleUntil"}' };
DEFINE EVENT OVERWRITE event_ticket_type_is_kept ON TABLE event_ticket_type
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.ticket_type_kept"}' };

-- One row per ticket type that two registrations both touch: written first in
-- the create, so two at once collide here, and the second, run again, counts
-- the first (ADR 0014, idiom 12).
DEFINE TABLE OVERWRITE event_ticket_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON event_ticket_key TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE event_ticket_key_stays ON TABLE event_ticket_key
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.ticket_key_stays"}' };

-- Registrations (spec 188), schema version 3: one person against one ticket
-- type. A free ticket confirms at once; a paid one waits for the payment
-- confirmation call. A full ticket puts the next person on the waiting list,
-- and a cancellation moves the first one in. The price is copied from the
-- ticket type when the person registers, so a later change to the price
-- leaves this one as it was sold.
DEFINE TABLE OVERWRITE event_registration SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_registration TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE ticket ON event_registration TYPE record<event_ticket_type> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_registration TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE email ON event_registration TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) <= 254 AND string::is_email($value);
-- The attendee's company, printed on the badge (spec 190). Empty until an
-- organiser writes it. A registration from before this field keeps none.
DEFINE FIELD OVERWRITE company ON event_registration TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 120);
DEFINE FIELD OVERWRITE price_kurus ON event_registration TYPE int READONLY
    ASSERT $value >= 0;
-- The code the ticket's QR carries lives on `event_pass`, not here
-- (spec 177, spec 188). This row is a registration an alert rule may read.
-- A row from before the move still has `ticket_code`. The value clause stores
-- nothing on the next write, and the recompute does that write after copying
-- the code. A module may not REMOVE a field, so the column stays and is empty.
DEFINE FIELD OVERWRITE ticket_code ON event_registration TYPE option<string>
    VALUE NONE;
-- The old "the code never changes" event would refuse that clear. It stays as
-- a no-op so the clear is the one this build defines.
DEFINE EVENT OVERWRITE event_registration_code_stays ON TABLE event_registration
    WHEN false
    THEN {};
DEFINE FIELD OVERWRITE state ON event_registration TYPE string DEFAULT 'pending_payment'
    ASSERT $value IN ['waiting', 'pending_payment', 'confirmed', 'cancelled', 'checked_in', 'refunded'];
DEFINE FIELD OVERWRITE registered_at ON event_registration TYPE datetime
    DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE confirmed_at ON event_registration TYPE option<datetime>;
DEFINE FIELD OVERWRITE cancelled_at ON event_registration TYPE option<datetime>;
-- When the door checked this ticket in (spec 188). Empty until then, and
-- once written it never moves: a second scan reads it and says when.
DEFINE FIELD OVERWRITE checked_in_at ON event_registration TYPE option<datetime>;
-- The payment attempt that holds a paid seat (spec 185, spec 188). Empty on
-- a free ticket and on a row from before the field existed. The ticket is
-- confirmed only when that attempt is done.
DEFINE FIELD OVERWRITE payment ON event_registration TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
-- When this paid seat's hold started (spec 188). A person pulled off the
-- waiting list is given a new hold here; `registered_at` stays the moment
-- they first asked, and the release job must not use that older moment.
-- Empty only on a row from before this field, which the recompute fills
-- from `registered_at`.
DEFINE FIELD OVERWRITE hold_from ON event_registration TYPE option<datetime>
    DEFAULT time::now();
DEFINE INDEX OVERWRITE event_registration_ticket ON event_registration FIELDS ticket, registered_at;
DEFINE EVENT OVERWRITE event_registration_starts_where_it_should ON TABLE event_registration
    WHEN $event = "CREATE"
    THEN {
        -- The key first: two registrations at once collide on it and the
        -- second, run again, counts the first below.
        UPSERT type::record('event_ticket_key', record::id($after.ticket)) SET at = time::now();
        IF $after.state NOTINSIDE ['pending_payment', 'confirmed', 'waiting'] {
            THROW '{"code":"company_events.registration_not_now","field":"state"}' };
        IF $after.price_kurus = 0 AND $after.state = 'pending_payment' {
            THROW '{"code":"company_events.free_confirms_at_once","field":"state"}' };
        IF $after.price_kurus > 0 AND $after.state = 'confirmed' {
            THROW '{"code":"company_events.paid_waits_for_payment","field":"state"}' };
        -- The pass is written in the same transaction, before this row.
        IF count(SELECT id FROM event_pass WHERE registration = $after.id) = 0 {
            THROW '{"code":"company_events.ticket_code_needed","field":"ticketCode"}' };
        IF $after.state IN ['pending_payment', 'confirmed']
           AND count(SELECT id FROM event_registration
                     WHERE ticket = $after.ticket
                           AND state IN ['pending_payment', 'confirmed', 'checked_in']
                           AND id != $after.id) >= $after.ticket.seat_limit {
            THROW '{"code":"company_events.ticket_full","field":"ticket"}' };
    };
DEFINE EVENT OVERWRITE event_registration_moves ON TABLE event_registration
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF [$before.state, $after.state] NOTINSIDE [
            ['waiting', 'pending_payment'], ['waiting', 'confirmed'],
            ['waiting', 'cancelled'],
            ['pending_payment', 'confirmed'], ['pending_payment', 'cancelled'],
            ['confirmed', 'cancelled'], ['confirmed', 'checked_in'],
            ['pending_payment', 'refunded'], ['confirmed', 'refunded'], ['checked_in', 'refunded']
        ] {
            THROW '{"code":"company_events.registration_not_now","field":"state"}' };
    };
-- A cancelled registration stays as it is. The one write this allows is the
-- recompute clearing `ticket_code` after the code has moved to `event_pass`:
-- that column is empty, and a later update finds the two sides equal again.
DEFINE EVENT OVERWRITE event_registration_cancelled_is_final ON TABLE event_registration
    WHEN $event = "UPDATE" AND $before.state = 'cancelled'
         AND $after.ticket_code = $before.ticket_code
    THEN { THROW '{"code":"company_events.registration_cancelled","field":"state"}' };
DEFINE EVENT OVERWRITE event_registration_check_in_names_its_time ON TABLE event_registration
    WHEN $after.state = 'checked_in' AND $after.checked_in_at = NONE
    THEN { THROW '{"code":"company_events.checked_in_needs_a_time","field":"checkedInAt"}' };
DEFINE EVENT OVERWRITE event_registration_checked_in_at_stays ON TABLE event_registration
    WHEN $event = "UPDATE" AND $before.checked_in_at != NONE
         AND $after.checked_in_at != $before.checked_in_at
    THEN { THROW '{"code":"company_events.checked_in_at_stays","field":"checkedInAt"}' };
DEFINE EVENT OVERWRITE event_registration_is_kept ON TABLE event_registration
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.registration_kept"}' };

-- The QR code of one registration (spec 188, spec 177). `PERMISSIONS NONE`:
-- an alert rule that can read the registration cannot read the code. The
-- code is written once, in the same transaction as the registration, and
-- it never changes. A registration from before this table is given a code
-- by the recompute below.
DEFINE TABLE OVERWRITE event_pass SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE registration ON event_pass TYPE record<event_registration> READONLY;
DEFINE FIELD OVERWRITE code ON event_pass TYPE string
    ASSERT string::len($value) >= 16 AND string::len($value) <= 64;
DEFINE INDEX OVERWRITE event_pass_registration ON event_pass FIELDS registration UNIQUE;
DEFINE INDEX OVERWRITE event_pass_code ON event_pass FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE event_pass_code_stays ON TABLE event_pass
    WHEN $event = "UPDATE" AND $before.code != $after.code
    THEN { THROW '{"code":"company_events.ticket_code_stays","field":"ticketCode"}' };
DEFINE EVENT OVERWRITE event_pass_is_kept ON TABLE event_pass
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.ticket_code_stays"}' };

-- Sessions (spec 188), schema version 9: one talk on an event's agenda. The
-- time, the room and the speakers are what the public page shows. `quiz` is
-- a course code, when this session is that course's quiz: the public page
-- links `/learn/<code>`. It is not a copy of the quiz. Empty on a session
-- that has none, and on every row from before this table existed.
DEFINE TABLE OVERWRITE event_session SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_session TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE title ON event_session TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE starts_at ON event_session TYPE datetime;
DEFINE FIELD OVERWRITE ends_at ON event_session TYPE datetime;
DEFINE FIELD OVERWRITE room ON event_session TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE speakers ON event_session TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE speakers.* ON event_session TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
-- Track tags (spec 190), schema version 18. Empty on a session that has
-- none, and on every row from before this field existed.
DEFINE FIELD OVERWRITE tags ON event_session TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE tags.* ON event_session TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE quiz ON event_session TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z0-9-]{1,24}$');
-- A link a visitor can open. Not a stream: nothing is broadcast from here.
DEFINE FIELD OVERWRITE live ON event_session TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE created_at ON event_session TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_session_of ON event_session FIELDS event, starts_at;
DEFINE EVENT OVERWRITE event_session_ends_after_it_starts ON TABLE event_session
    WHEN $after.ends_at <= $after.starts_at
    THEN { THROW '{"code":"company_events.ends_before_it_starts","field":"endsAt"}' };
DEFINE EVENT OVERWRITE event_session_is_kept ON TABLE event_session
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.session_kept"}' };

-- One speaker on a session (spec 190), schema version 18: a name, and a
-- biography and a photo address when the organiser wrote them. The photo is
-- an address, at most 500 characters, the same bound a sponsor logo uses.
-- Not a file. A session from before this table has its names on
-- `event_session.speakers` and no row here.
DEFINE TABLE OVERWRITE event_speaker SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE session ON event_speaker TYPE record<event_session> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_speaker TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE bio ON event_speaker TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE photo ON event_speaker TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE position ON event_speaker TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE created_at ON event_speaker TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_speaker_of ON event_speaker FIELDS session, position UNIQUE;
DEFINE EVENT OVERWRITE event_speaker_is_kept ON TABLE event_speaker
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.speaker_kept"}' };

-- Who was counted at a session's quiz (spec 190), schema version 19. One row
-- per session and e-mail, written only after the session has ended. The
-- questions stay in trainings; this row is only that the person was there.
-- A session from before this table has no attendance.
DEFINE TABLE OVERWRITE event_session_attendance SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE session ON event_session_attendance TYPE record<event_session> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_session_attendance TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE email ON event_session_attendance TYPE string
    VALUE string::lowercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE counted_at ON event_session_attendance TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_session_attendance_once ON event_session_attendance FIELDS session, email UNIQUE;
DEFINE EVENT OVERWRITE event_session_attendance_is_kept ON TABLE event_session_attendance
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.attendance_kept"}' };

-- Booth types (spec 188), schema version 10: what an exhibitor can rent. The
-- price is whole kuruş and never a float. `count` is how many of this type
-- the event has. A type is kept; it is not a booking of one booth.
DEFINE TABLE OVERWRITE event_booth_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_booth_type TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_booth_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE price_kurus ON event_booth_type TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE count ON event_booth_type TYPE int
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE created_at ON event_booth_type TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_booth_type_of ON event_booth_type FIELDS event, created_at;
DEFINE EVENT OVERWRITE event_booth_type_is_kept ON TABLE event_booth_type
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.booth_kept"}' };

-- Sponsors (spec 188), schema version 10: a name, a level and an optional
-- logo address, shown on the event's public page. The logo is an address,
-- at most 500 characters, the same bound a site logo uses. Not a file.
DEFINE TABLE OVERWRITE event_sponsor SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_sponsor TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_sponsor TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE level ON event_sponsor TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE logo ON event_sponsor TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
-- An exhibitor's page (spec 190), schema version 17. A description, a
-- website link and one booth of this event. Empty on a sponsor from before.
DEFINE FIELD OVERWRITE description ON event_sponsor TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE website ON event_sponsor TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE booth ON event_sponsor TYPE option<record<event_booth>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE created_at ON event_sponsor TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_sponsor_of ON event_sponsor FIELDS event, created_at;
DEFINE EVENT OVERWRITE event_sponsor_booth_is_on_the_event ON TABLE event_sponsor
    WHEN ($event = "CREATE" OR $event = "UPDATE") AND $after.booth != NONE
    THEN {
        IF $after.booth.event != $after.event {
            THROW '{"code":"company_events.booth_not_on_event","field":"booth"}' };
    };
DEFINE EVENT OVERWRITE event_sponsor_is_kept ON TABLE event_sponsor
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.sponsor_kept"}' };

-- Event types (spec 190), schema version 12: a template an event is made
-- from. Default tickets, seats, questions and mails live on the type and
-- are copied onto a new event. A type is kept.
DEFINE TABLE OVERWRITE event_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON event_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE seat_limit ON event_type TYPE int
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE created_at ON event_type TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_type_name ON event_type FIELDS name;
DEFINE EVENT OVERWRITE event_type_is_kept ON TABLE event_type
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.type_kept"}' };

-- Default tickets on a type. The price is whole kuruş. Copied onto an event
-- made from this type.
DEFINE TABLE OVERWRITE event_type_ticket SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event_type ON event_type_ticket TYPE record<event_type> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_type_ticket TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE price_kurus ON event_type_ticket TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE seat_limit ON event_type_ticket TYPE int
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE created_at ON event_type_ticket TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_type_ticket_of ON event_type_ticket FIELDS event_type, created_at;
DEFINE EVENT OVERWRITE event_type_ticket_is_kept ON TABLE event_type_ticket
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.type_ticket_kept"}' };

-- Default questions on a type (spec 190). Copied onto an event made from it.
-- `kind` is text, one choice or several; `scope` is per registration or per
-- attendee.
DEFINE TABLE OVERWRITE event_type_question SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event_type ON event_type_question TYPE record<event_type> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE prompt ON event_type_question TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE kind ON event_type_question TYPE string
    ASSERT $value IN ['text', 'one', 'several'];
DEFINE FIELD OVERWRITE scope ON event_type_question TYPE string
    ASSERT $value IN ['registration', 'attendee'];
DEFINE FIELD OVERWRITE choices ON event_type_question TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE choices.* ON event_type_question TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE created_at ON event_type_question TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_type_question_of ON event_type_question FIELDS event_type, created_at;
DEFINE EVENT OVERWRITE event_type_question_is_kept ON TABLE event_type_question
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.type_question_kept"}' };

-- Default mails on a type (spec 190). Copied onto an event made from it.
-- `moment` is after registration, N hours/days before the event, or after
-- it. `template` is a mail_templates id.
DEFINE TABLE OVERWRITE event_type_mail SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event_type ON event_type_mail TYPE record<event_type> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE moment ON event_type_mail TYPE string
    ASSERT $value IN ['after_registration', 'before_event', 'after_event'];
DEFINE FIELD OVERWRITE offset_n ON event_type_mail TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE offset_unit ON event_type_mail TYPE string
    ASSERT $value IN ['hours', 'days'];
DEFINE FIELD OVERWRITE template ON event_type_mail TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;
DEFINE FIELD OVERWRITE created_at ON event_type_mail TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_type_mail_of ON event_type_mail FIELDS event_type, created_at;
DEFINE EVENT OVERWRITE event_type_mail_is_kept ON TABLE event_type_mail
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.type_mail_kept"}' };

-- Questions on an event (spec 190). Copied from its type, or added while the
-- event is open. `kind` is text, one choice or several. `scope` is once for
-- the registration, or once for each attendee named on it.
DEFINE TABLE OVERWRITE event_question SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_question TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE prompt ON event_question TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE kind ON event_question TYPE string
    ASSERT $value IN ['text', 'one', 'several'];
DEFINE FIELD OVERWRITE scope ON event_question TYPE string
    ASSERT $value IN ['registration', 'attendee'];
DEFINE FIELD OVERWRITE choices ON event_question TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE choices.* ON event_question TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE created_at ON event_question TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_question_of ON event_question FIELDS event, created_at;
DEFINE EVENT OVERWRITE event_question_shape ON TABLE event_question
    WHEN ($after.kind = 'text' AND array::len($after.choices) > 0)
         OR ($after.kind != 'text' AND array::len($after.choices) < 2)
         OR array::len(array::distinct($after.choices)) != array::len($after.choices)
    THEN { THROW '{"code":"company_events.question_does_not_fit","field":"choices"}' };
DEFINE EVENT OVERWRITE event_question_is_kept ON TABLE event_question
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.question_kept"}' };

-- One answer on a registration (spec 190). `attendee` is empty when the
-- question is asked once for the registration, and the person's name when it
-- is asked of each attendee. Erased, that name becomes "Erased #n", which
-- the shape rule still accepts. The text, the one choice and the several
-- choices are the answer; the kind decides which of them is filled.
DEFINE TABLE OVERWRITE event_question_answer SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_question_answer TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE registration ON event_question_answer TYPE record<event_registration> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE question ON event_question_answer TYPE record<event_question> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE attendee ON event_question_answer TYPE string DEFAULT ''
    VALUE string::trim($value)
    ASSERT string::len($value) <= 120;
DEFINE FIELD OVERWRITE text ON event_question_answer TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE picked ON event_question_answer TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 120);
DEFINE FIELD OVERWRITE picked_many ON event_question_answer TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE picked_many.* ON event_question_answer TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE answered_at ON event_question_answer TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_question_answer_once ON event_question_answer
    FIELDS registration, question, attendee UNIQUE;
DEFINE INDEX OVERWRITE event_question_answer_of ON event_question_answer FIELDS event, registration;
DEFINE EVENT OVERWRITE event_question_answer_fits ON TABLE event_question_answer
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        IF $after.event != $after.registration.event OR $after.event != $after.question.event {
            THROW '{"code":"company_events.question_not_on_event","field":"question"}' };
        LET $kind = $after.question.kind;
        LET $scope = $after.question.scope;
        LET $choices = $after.question.choices;
        -- "Erased #n" is what erasure writes into a name (spec 030). A
        -- registration-scoped answer has no attendee until then.
        IF $scope = 'registration' AND string::len($after.attendee) > 0
           AND !string::starts_with($after.attendee, 'Erased #') {
            THROW '{"code":"company_events.answer_does_not_fit","field":"attendee"}' };
        IF $scope = 'attendee' AND string::len($after.attendee) = 0 {
            THROW '{"code":"company_events.attendee_needed","field":"attendee"}' };
        IF $kind = 'text' AND ($after.text = NONE OR $after.picked != NONE OR array::len($after.picked_many) > 0) {
            THROW '{"code":"company_events.answer_does_not_fit","field":"text"}' };
        IF $kind = 'one' AND ($after.picked = NONE OR $after.picked NOTINSIDE $choices
                              OR $after.text != NONE OR array::len($after.picked_many) > 0) {
            THROW '{"code":"company_events.answer_not_a_choice","field":"choice"}' };
        IF $kind = 'several' AND ($after.text != NONE OR $after.picked != NONE
            OR array::len($after.picked_many) = 0
            OR array::len(array::distinct($after.picked_many)) != array::len($after.picked_many)
            OR array::len(array::complement($after.picked_many, $choices)) > 0) {
            THROW '{"code":"company_events.answer_not_a_choice","field":"choices"}' };
    };
DEFINE EVENT OVERWRITE event_question_answer_is_kept ON TABLE event_question_answer
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.answer_kept"}' };

-- A mail schedule on an event (spec 190), schema version 14. Copied from the
-- type, or added while the event is open. `moment` is after registration, N
-- hours or days before the event starts, or after it ends. `template` is a
-- mail_templates id. The schedule is kept.
DEFINE TABLE OVERWRITE event_mail SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_mail TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE moment ON event_mail TYPE string
    ASSERT $value IN ['after_registration', 'before_event', 'after_event'];
DEFINE FIELD OVERWRITE offset_n ON event_mail TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE offset_unit ON event_mail TYPE string
    ASSERT $value IN ['hours', 'days'];
DEFINE FIELD OVERWRITE template ON event_mail TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;
DEFINE FIELD OVERWRITE created_at ON event_mail TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_mail_of ON event_mail FIELDS event, created_at;
DEFINE EVENT OVERWRITE event_mail_is_kept ON TABLE event_mail
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.mail_kept"}' };

-- One row per schedule and registration, once the mail has been queued
-- (spec 190). The unique index is what a second pass collides on, so the
-- same registration is never written twice for the same schedule. The mail
-- id is the outbox row, when the queue returned one.
DEFINE TABLE OVERWRITE event_mail_sent SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_mail_sent TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE schedule ON event_mail_sent TYPE record<event_mail> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE registration ON event_mail_sent TYPE record<event_registration> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE mail ON event_mail_sent TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 64);
DEFINE FIELD OVERWRITE sent_at ON event_mail_sent TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_mail_sent_once ON event_mail_sent FIELDS schedule, registration UNIQUE;
DEFINE EVENT OVERWRITE event_mail_sent_matches ON TABLE event_mail_sent
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        IF $after.event != $after.schedule.event OR $after.event != $after.registration.event {
            THROW '{"code":"company_events.mail_not_on_event","field":"registration"}' };
    };
DEFINE EVENT OVERWRITE event_mail_sent_is_kept ON TABLE event_mail_sent
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.mail_sent_kept"}' };

-- One booth an exhibitor can book (spec 190), schema version 16. `booth_type`
-- is the kind from spec 188. The price is copied from that kind, in whole
-- kuruş, and does not follow a later change. `state` is free, reserved while
-- a payment holds it, or booked.
DEFINE TABLE OVERWRITE event_booth SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_booth TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE booth_type ON event_booth TYPE record<event_booth_type> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_booth TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE price_kurus ON event_booth TYPE int READONLY
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE state ON event_booth TYPE string DEFAULT 'free'
    ASSERT $value IN ['free', 'reserved', 'booked'];
DEFINE FIELD OVERWRITE created_at ON event_booth TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_booth_of ON event_booth FIELDS event, created_at;
DEFINE INDEX OVERWRITE event_booth_name ON event_booth FIELDS event, name UNIQUE;
DEFINE EVENT OVERWRITE event_booth_matches_its_type ON TABLE event_booth
    WHEN $event = "CREATE"
    THEN {
        IF $after.event != $after.booth_type.event {
            THROW '{"code":"company_events.booth_not_on_event","field":"boothType"}' };
        IF $after.price_kurus != $after.booth_type.price_kurus {
            THROW '{"code":"company_events.bad_price","field":"priceKurus"}' };
    };
DEFINE EVENT OVERWRITE event_booth_moves ON TABLE event_booth
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF [$before.state, $after.state] NOTINSIDE [
            ['free', 'reserved'], ['free', 'booked'],
            ['reserved', 'booked'], ['reserved', 'free'], ['booked', 'free']
        ] {
            THROW '{"code":"company_events.booth_not_now","field":"state"}' };
    };
DEFINE EVENT OVERWRITE event_booth_is_kept ON TABLE event_booth
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.booth_spot_kept"}' };

-- The hold key (idiom 12). One row per booth, written before the booking is
-- counted, so two bookings at once collide and the second sees the first.
DEFINE TABLE OVERWRITE event_booth_hold SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON event_booth_hold TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE event_booth_hold_stays ON TABLE event_booth_hold
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.booth_hold_stays"}' };

-- One booking of one booth. A second active booking (pending payment or
-- booked) is refused here, whatever way the row arrived.
DEFINE TABLE OVERWRITE event_booth_booking SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE event ON event_booth_booking TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE booth ON event_booth_booking TYPE record<event_booth> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON event_booth_booking TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE email ON event_booth_booking TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) <= 254 AND string::is_email($value);
DEFINE FIELD OVERWRITE price_kurus ON event_booth_booking TYPE int READONLY
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE state ON event_booth_booking TYPE string DEFAULT 'pending_payment'
    ASSERT $value IN ['pending_payment', 'booked', 'cancelled'];
DEFINE FIELD OVERWRITE payment ON event_booth_booking TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE booked_at ON event_booth_booking TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE event_booth_booking_of ON event_booth_booking FIELDS booth, booked_at;
DEFINE EVENT OVERWRITE event_booth_booking_one ON TABLE event_booth_booking
    WHEN $event = "CREATE"
    THEN {
        UPSERT type::record('event_booth_hold', record::id($after.booth)) SET at = time::now();
        IF $after.event != $after.booth.event {
            THROW '{"code":"company_events.booth_not_on_event","field":"booth"}' };
        IF $after.price_kurus != $after.booth.price_kurus {
            THROW '{"code":"company_events.bad_price","field":"priceKurus"}' };
        IF $after.price_kurus = 0 AND $after.state != 'booked' {
            THROW '{"code":"company_events.free_booth_books_at_once","field":"state"}' };
        IF $after.price_kurus > 0 AND $after.state != 'pending_payment' {
            THROW '{"code":"company_events.paid_booth_waits","field":"state"}' };
        IF count(SELECT id FROM event_booth_booking
                 WHERE booth = $after.booth
                       AND state IN ['pending_payment', 'booked']
                       AND id != $after.id) > 0 {
            THROW '{"code":"company_events.booth_held","field":"booth"}' };
    };
DEFINE EVENT OVERWRITE event_booth_booking_moves ON TABLE event_booth_booking
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF [$before.state, $after.state] NOTINSIDE [
            ['pending_payment', 'booked'], ['pending_payment', 'cancelled'], ['booked', 'cancelled']
        ] {
            THROW '{"code":"company_events.booth_not_now","field":"state"}' };
    };
DEFINE EVENT OVERWRITE event_booth_booking_is_kept ON TABLE event_booth_booking
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"company_events.booth_booking_kept"}' };

-- recompute
-- A code that still sits on the registration moves onto `event_pass`, once.
-- Selecting `*` keeps this statement safe after the field is gone: a missing
-- `ticket_code` is NONE, and the row is skipped. A registration with no code
-- at all, including one from before the code existed, is given one here.
-- `rand::ulid()` is the database's own source for that old row; a registration
-- made now carries a 64-character secret from the platform.
FOR $row IN (SELECT * FROM event_registration) {
    IF $row.ticket_code IS NOT NONE {
        UPSERT type::record('event_pass', record::id($row.id)) SET
            registration = $row.id, code = $row.ticket_code;
    };
};
FOR $row IN (SELECT id FROM event_registration) {
    LET $have = (SELECT VALUE id FROM event_pass WHERE registration = $row.id LIMIT 1);
    IF array::len($have) = 0 {
        CREATE type::record('event_pass', record::id($row.id)) SET
            registration = $row.id, code = rand::ulid();
    };
};
-- The readable column no longer holds the code. A unique index that ignored
-- NONE still holds, and an empty value is not a ticket.
UPDATE event_registration SET ticket_code = NONE WHERE ticket_code != NONE;
-- A paid hold from before this field uses the moment they registered, which
-- is what the release job used to read. A later promotion writes a new one.
UPDATE event_registration SET hold_from = registered_at WHERE hold_from = NONE;
-- Spec 190: a planned event becomes new, the first column of the board.
-- The version moves by one, which the table's event requires of every change.
UPDATE event SET state = 'new', version = version + 1 WHERE state = 'planned';
