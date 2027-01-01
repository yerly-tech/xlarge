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
-- DEFINE FIELD OVERWRITE trainings_note ON partner TYPE option<string>;

DEFINE FIELD OVERWRITE trainings_refund ON payment_transaction COMPUTED {
    LET $payment = record::id($this.id);
    IF $this.document_kind = 'course' {
        LET $seat = (SELECT learner, course FROM course_payment WHERE payment = $payment LIMIT 1)[0];
        IF $seat = NONE { NONE } ELSE IF array::len(SELECT id FROM course_attempt
            WHERE learner = $seat.learner AND course = $seat.course AND passed = true LIMIT 1) > 0 {
            'finished'
        } ELSE IF array::len(SELECT id FROM course_progress
            WHERE learner = $seat.learner AND course = $seat.course LIMIT 1) > 0 {
            'progress'
        } ELSE { 'unused' }
    } ELSE { NONE }
};
DEFINE EVENT OVERWRITE trainings_return ON TABLE payment_transaction
    WHEN $event = 'UPDATE' AND $after.document_kind = 'course'
        AND $after.taken_back = true AND $before.taken_back != true
    THEN {
        LET $payment = record::id($after.id);
        LET $seats = (SELECT VALUE id FROM course_payment WHERE payment = $payment);
        FOR $seat IN $seats {
            UPDATE type::record('course_payment', record::id($seat))
                SET admitted = false, version += 1 WHERE admitted = true;
        };
    };
DEFINE FIELD OVERWRITE trainings_refund_mail ON payment_transaction COMPUTED {
    LET $payment = record::id($this.id);
    IF $this.document_kind = 'course' {
        (SELECT VALUE learner.email FROM course_payment WHERE payment = $payment LIMIT 1)[0]
    } ELSE { NONE }
} PERMISSIONS NONE;
