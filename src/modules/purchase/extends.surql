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
-- DEFINE FIELD OVERWRITE purchase_note ON partner TYPE option<string>;

-- A refusal and a withdrawal both end the wait. An old request must
-- never unlock a resubmission, or a document in a different company.
DEFINE EVENT OVERWRITE purchase_release_order ON TABLE approval_request
    WHEN $event = 'UPDATE' AND $before.state = 'pending' AND $after.state = 'rejected'
        AND $after.action = 'purchase.approve' AND $after.subject = 'purchase.order'
        AND $after.about != NONE
    THEN {
        UPDATE type::record('purchase_order', $after.about) SET
            state = 'draft', request = NONE, version += 1
        WHERE state = 'waiting' AND request = record::id($after.id)
            AND company = ($after.company ?? company:the)
    };
