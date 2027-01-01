-- What this module adds to another module's tables.
--
-- The one way to put a field, an index or a rule on a table this module does
-- not own. Everything here is `OVERWRITE`, like `schema.surql`, and it is
-- applied after every module's own schema — so the owner's
-- `DEFINE TABLE OVERWRITE` has already run and cannot take these away.
-- `src/platform/tests/extension_points.rs` is the measurement that says so.
--
-- Two rules, both checked:
--   - every table named here is listed in `module.toml` under
--     `[extends] schema`, so a reader sees the reach without reading this file;
--   - none of them is a table this module owns. A module adding to its own
--     table writes in `schema.surql`, where the version that re-applies it is
--     the version of the thing it is part of.
--
-- Empty is the usual answer. A module that needs nothing from anybody else is
-- the easiest kind to move.
--
-- DEFINE FIELD OVERWRITE events_note ON partner TYPE option<string>;

-- An older booth may also be identified as an event.
DEFINE FIELD OVERWRITE company_events_refund ON payment_transaction COMPUTED {
    LET $seat = type::record('event_registration', $this.document_id);
    LET $booking = type::record('event_booth_booking', $this.document_id);
    LET $payment = record::id($this.id);
    IF $this.document_kind = 'event' AND $seat.payment = $payment {
        IF $seat.checked_in_at != NONE { 'scanned' } ELSE { 'unused' }
    } ELSE IF $this.document_kind IN ['event','event_booth'] AND $booking.payment = $payment { 'unused' } ELSE { NONE }
};
DEFINE EVENT OVERWRITE company_events_return ON TABLE payment_transaction
    WHEN $event = 'UPDATE' AND $after.document_kind IN ['event','event_booth']
        AND $after.taken_back = true AND $before.taken_back != true
    THEN {
        LET $payment = record::id($after.id);
        LET $seat = type::record('event_registration', $after.document_id);
        IF $after.document_kind = 'event' AND $seat.payment = $payment {
            LET $ticket = $seat.ticket;
            UPSERT type::record('event_ticket_key', record::id($ticket)) SET at = time::now();
            LET $freed = (UPDATE type::record('event_registration',$after.document_id) SET state = 'refunded', cancelled_at = time::now()
                WHERE state IN ['pending_payment', 'confirmed', 'checked_in'] RETURN VALUE id);
            IF array::len($freed) > 0 {
                LET $next = (SELECT VALUE id FROM event_registration
                    WHERE ticket = $ticket AND state = 'waiting' ORDER BY registered_at, id LIMIT 1);
                IF array::len($next) > 0 {
                    UPDATE type::record('event_registration',record::id($next[0])) SET state = 'pending_payment', hold_from = time::now() WHERE state = 'waiting';
                };
            };
        } ELSE {
            LET $released = (UPDATE type::record('event_booth_booking', $after.document_id)
                SET state = 'cancelled' WHERE payment = $payment AND state IN ['pending_payment','booked']
                RETURN VALUE booth);
            IF array::len($released) > 0 {
                UPDATE type::record('event_booth',record::id($released[0])) SET state = 'free' WHERE state IN ['reserved','booked'];
            };
        };
    };
DEFINE FIELD OVERWRITE company_events_refund_mail ON payment_transaction COMPUTED {
    LET $seat = type::record('event_registration', $this.document_id);
    LET $booking = type::record('event_booth_booking', $this.document_id);
    IF $this.document_kind = 'event' AND $seat.payment = record::id($this.id) { $seat.email }
    ELSE IF $this.document_kind IN ['event','event_booth'] AND $booking.payment = record::id($this.id) { $booking.email }
    ELSE { NONE }
} PERMISSIONS NONE;
