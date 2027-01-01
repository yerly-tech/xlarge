-- trainings, schema version 12: withdraw access when a course is refunded.
-- trainings, schema version 11: discard codes marked as spent before version 9.
-- trainings, schema version 10 (comments only): a note names the rule it
-- keeps, not an internal review id. Versions 1 to 9 stay.
--
-- trainings, schema version 9: a course sign-in code is deleted when it is
-- spent, and the sweeper takes the ones past their minutes
-- (2026-12-04). Versions 1 to 8 stay.
--
-- trainings, schema version 8: one address is mailed a bounded number of
-- course sign-in codes in a window, and a new code ends the ones before it.
-- Versions 1 to 7 stay.
--
-- trainings, schema version 7 (spec 120, spec 168, spec 179): the training catalogue;
-- who completed which training, or holds which certificate, and when it
-- expires; the workspace's badges; and a course whose published revision
-- is frozen. A lesson and a question belong to one revision and freeze
-- with it. An attempt is finished once. A pass may name that revision.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── catalogue ─────────────────────────────
DEFINE TABLE OVERWRITE training SCHEMAFULL PERMISSIONS FOR select FULL;
-- A short code, folded so `fire-1` and `FIRE-1` are one.
DEFINE FIELD OVERWRITE code ON training TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;
DEFINE INDEX OVERWRITE training_code ON training FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE title ON training TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE kind ON training TYPE string
    ASSERT $value IN ['internal', 'external', 'statutory'];
DEFINE FIELD OVERWRITE hours ON training TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 10000dec;
-- How long its certificate is good for; none for ever.
DEFINE FIELD OVERWRITE validity_months ON training TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 600);
DEFINE FIELD OVERWRITE archived ON training TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON training TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON training TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE training_version_moves ON TABLE training
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"trainings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE training_is_kept ON TABLE training
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- ────────────────────────────── records ──────────────────────────────
--
-- A training completed, or a certificate held that is no training's (a
-- licence, a forklift card): a staff card, the day, the expiry and the
-- certificate's file. Never changed: a wrong one is corrected by a new record
-- naming it, which marks the old one replaced, once.
DEFINE TABLE OVERWRITE training_record SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON training_record TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE training ON training_record TYPE option<record<training>> READONLY
    ASSERT $value = NONE OR record::exists($value);
-- A certification's own name, where it is no training's.
DEFINE FIELD OVERWRITE title ON training_record TYPE option<string> READONLY
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE completed_on ON training_record TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_on ON training_record TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- The certificate's file, an attachment about the staff card: cleared, never
-- changed, when the person is erased.
DEFINE FIELD OVERWRITE file ON training_record TYPE option<string>;
DEFINE FIELD OVERWRITE corrects ON training_record TYPE option<record<training_record>> READONLY;
DEFINE FIELD OVERWRITE replaced_by ON training_record TYPE option<record<training_record>>;
DEFINE FIELD OVERWRITE created_by ON training_record TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON training_record TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE training_record_employee ON training_record FIELDS employee;
DEFINE INDEX OVERWRITE training_record_expires ON training_record FIELDS expires_on;
-- One of the two, a training or a title of its own; never expiring before
-- it was completed.
DEFINE EVENT OVERWRITE training_record_names_what_it_is ON TABLE training_record
    WHEN $event = "CREATE"
    THEN {
        IF ($after.training = NONE) = ($after.title = NONE) {
            THROW '{"code":"trainings.training_or_title","field":"training"}'
        };
        IF $after.expires_on != NONE AND $after.expires_on < $after.completed_on {
            THROW '{"code":"trainings.expires_before","field":"expiresOn"}'
        };
    };
-- Replaced once; its file only cleared; nothing else of it ever changes.
DEFINE EVENT OVERWRITE training_record_is_replaced_once ON TABLE training_record
    WHEN $event = "UPDATE"
    THEN {
        IF $before.replaced_by != NONE AND $after.replaced_by != $before.replaced_by {
            THROW '{"code":"trainings.replaced_already","field":"corrects"}'
        };
        IF $after.file != $before.file AND $after.file != NONE {
            THROW '{"code":"trainings.kept","field":"file"}'
        };
    };
DEFINE EVENT OVERWRITE training_record_is_kept ON TABLE training_record
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- ─────────────────────────────── badges ───────────────────────────────
DEFINE TABLE OVERWRITE badge SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON badge TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE icon ON badge TYPE string;
DEFINE FIELD OVERWRITE archived ON badge TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON badge TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE badge_version_moves ON TABLE badge
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"trainings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE badge_is_kept ON TABLE badge
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- A badge awarded to a staff card with a note; revoked, kept with who and
-- when. A card holds a badge once while the award stands: the key the unique
-- index reads is cleared by the revocation, and an index skips NONE.
DEFINE TABLE OVERWRITE badge_award SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE badge ON badge_award TYPE record<badge> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE employee ON badge_award TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE note ON badge_award TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE held ON badge_award TYPE option<string>;
DEFINE INDEX OVERWRITE badge_award_held ON badge_award FIELDS held UNIQUE;
DEFINE FIELD OVERWRITE awarded_by ON badge_award TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE awarded_at ON badge_award TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE revoked_by ON badge_award TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE revoked_at ON badge_award TYPE option<datetime>;
DEFINE INDEX OVERWRITE badge_award_employee ON badge_award FIELDS employee;
DEFINE EVENT OVERWRITE badge_award_is_revoked_once ON TABLE badge_award
    WHEN $event = "UPDATE" AND $before.revoked_at != NONE
    THEN { THROW '{"code":"trainings.revoked_already"}' };
DEFINE EVENT OVERWRITE badge_award_is_kept ON TABLE badge_award
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- ─────────────────────────────── courses ──────────────────────────────
--
-- A course (spec 168). Its content is a numbered revision: one draft at a
-- time, and a published revision never changes. The course itself is put
-- away, never deleted. The pass mark lives on the course, not on a revision.

DEFINE TABLE OVERWRITE course SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON course TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;
DEFINE INDEX OVERWRITE course_code ON course FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE title ON course TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE summary ON course TYPE string DEFAULT ""
    ASSERT string::len($value) <= 2000;
DEFINE FIELD OVERWRITE training ON course TYPE option<record<training>>
    ASSERT $value = NONE OR record::exists($value);
-- A method, only where the laboratory's module is on. NONE is a course
-- that teaches something else, and it does not need that table.
DEFINE FIELD OVERWRITE method ON course TYPE option<record<test_method>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE iso ON course TYPE option<string>
    ASSERT $value = NONE OR $value IN ['iso-iec-17025', 'iso-15189'];
DEFINE FIELD OVERWRITE pass_mark ON course TYPE int DEFAULT 80
    ASSERT $value >= 1 AND $value <= 100;
DEFINE FIELD OVERWRITE archived ON course TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON course TYPE datetime DEFAULT time::now() READONLY;
-- The turn two writers take: a save, a publish and an archive each move it
-- by one, and a writer who read an older one is told.
DEFINE FIELD OVERWRITE version ON course TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE course_version_moves ON TABLE course
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"trainings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE course_is_kept ON TABLE course
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

DEFINE TABLE OVERWRITE course_revision SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE course ON course_revision TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON course_revision TYPE int READONLY
    ASSERT $value >= 1;
-- None on a draft. Set once, when the revision is published: the update that
-- sets it is allowed, and every later update finds it already set.
DEFINE FIELD OVERWRITE published_at ON course_revision TYPE option<datetime>;
DEFINE FIELD OVERWRITE published_by ON course_revision TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
-- One draft at a time. The key is the course while the revision is open and
-- NONE once it is published, and a unique index skips NONE.
DEFINE FIELD OVERWRITE live_key ON course_revision
    VALUE IF published_at = NONE THEN record::id(course) ELSE NONE END;
DEFINE INDEX OVERWRITE course_revision_one_draft ON course_revision FIELDS live_key UNIQUE;
DEFINE INDEX OVERWRITE course_revision_number ON course_revision FIELDS course, number UNIQUE;
DEFINE EVENT OVERWRITE course_revision_is_frozen ON TABLE course_revision
    WHEN $event = "UPDATE" AND $before.published_at != NONE
    THEN { THROW '{"code":"trainings.revision_frozen"}' };
DEFINE EVENT OVERWRITE course_revision_is_kept ON TABLE course_revision
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- Pointed at from the course. The draft is written in the same transaction
-- as the revision it names, so it is not checked with record::exists: that
-- row is the next statement. The published one already exists.
DEFINE FIELD OVERWRITE draft ON course TYPE record<course_revision>;
DEFINE FIELD OVERWRITE published ON course TYPE option<record<course_revision>>
    ASSERT $value = NONE OR record::exists($value);

-- A lesson of one revision (spec 168). Text carries its words. A PDF or a
-- video carries a file, and a link carries an address. The position is the
-- order a person reads them in. A published revision's lessons do not
-- change and are not deleted; a draft's may be, and are numbered again.
DEFINE TABLE OVERWRITE lesson SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE revision ON lesson TYPE record<course_revision> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON lesson TYPE int
    ASSERT $value >= 1;
DEFINE INDEX OVERWRITE lesson_position ON lesson FIELDS revision, position UNIQUE;
DEFINE FIELD OVERWRITE title ON lesson TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE kind ON lesson TYPE string
    ASSERT $value IN ['text', 'pdf', 'video', 'link'];
DEFINE FIELD OVERWRITE body ON lesson TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 20000;
-- The attachment's id, the same shape a certificate's file has. What the
-- file is lives on the attachment, so a PDF lesson cannot be required here.
DEFINE FIELD OVERWRITE file ON lesson TYPE option<string>;
DEFINE EVENT OVERWRITE lesson_create_is_frozen ON TABLE lesson
    WHEN $event = "CREATE"
    THEN {
        LET $revision = (SELECT published_at FROM type::record('course_revision', record::id($after.revision)))[0];
        IF $revision.published_at != NONE {
            THROW '{"code":"trainings.revision_frozen"}';
        };
    };
DEFINE EVENT OVERWRITE lesson_change_is_frozen ON TABLE lesson
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN {
        LET $revision = (SELECT published_at FROM type::record('course_revision', record::id($before.revision)))[0];
        IF $revision.published_at != NONE {
            THROW '{"code":"trainings.revision_frozen"}';
        };
    };

-- A question of one revision (spec 168). Two to five choices, and the
-- correct one is an index into them: 0 is the first. A published revision's
-- questions do not change and are not deleted. The correct index is not a
-- field a learner's read selects.
DEFINE TABLE OVERWRITE question SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE revision ON question TYPE record<course_revision> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON question TYPE int
    ASSERT $value >= 1;
DEFINE INDEX OVERWRITE question_position ON question FIELDS revision, position UNIQUE;
DEFINE FIELD OVERWRITE prompt ON question TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE choices ON question TYPE array<string>
    ASSERT array::len($value) >= 2 AND array::len($value) <= 5
        AND array::all($value, |$choice| string::len($choice) >= 1 AND string::len($choice) <= 200);
DEFINE FIELD OVERWRITE correct ON question TYPE int
    ASSERT $value >= 0;
DEFINE EVENT OVERWRITE question_correct_is_a_choice ON TABLE question
    WHEN $event IN ["CREATE", "UPDATE"] AND $after.correct >= array::len($after.choices)
    THEN { THROW '{"code":"trainings.bad_correct","field":"correct"}' };
DEFINE EVENT OVERWRITE question_create_is_frozen ON TABLE question
    WHEN $event = "CREATE"
    THEN {
        LET $revision = (SELECT published_at FROM type::record('course_revision', record::id($after.revision)))[0];
        IF $revision.published_at != NONE {
            THROW '{"code":"trainings.revision_frozen"}';
        };
    };
DEFINE EVENT OVERWRITE question_change_is_frozen ON TABLE question
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN {
        LET $revision = (SELECT published_at FROM type::record('course_revision', record::id($before.revision)))[0];
        IF $revision.published_at != NONE {
            THROW '{"code":"trainings.revision_frozen"}';
        };
    };

-- Publishing a revision freezes a quiz of five to ten questions (spec 168).
-- There is no override: the owner set the size, and a shorter paper is a
-- different product. The same check runs in the publish action, before the
-- chain is told, so a refusal there names the course.
DEFINE EVENT OVERWRITE course_revision_quiz_is_sized ON TABLE course_revision
    WHEN $event = "UPDATE" AND $before.published_at = NONE AND $after.published_at != NONE
    THEN {
        LET $n = (SELECT count() AS n FROM question
            WHERE revision = type::record('course_revision', record::id($after.id))
            GROUP ALL)[0].n ?? 0;
        IF $n < 5 OR $n > 10 {
            THROW '{"code":"trainings.quiz_size"}';
        };
    };

-- One sitting of a published revision (spec 168). Finished once: a retake is
-- a new row. One open sitting per person and revision, cleared when it is
-- handed in, so a second click does not open a second paper.
DEFINE TABLE OVERWRITE attempt SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE revision ON attempt TYPE record<course_revision> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE employee ON attempt TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE started_at ON attempt TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE finished_at ON attempt TYPE option<datetime>;
DEFINE FIELD OVERWRITE answers ON attempt TYPE option<array<int>>;
DEFINE FIELD OVERWRITE score ON attempt TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 100);
DEFINE FIELD OVERWRITE passed ON attempt TYPE option<bool>;
DEFINE FIELD OVERWRITE open_key ON attempt
    VALUE IF finished_at = NONE
        THEN string::concat(record::id(revision), ':', record::id(employee))
        ELSE NONE END;
DEFINE INDEX OVERWRITE attempt_one_open ON attempt FIELDS open_key UNIQUE;
DEFINE INDEX OVERWRITE attempt_person ON attempt FIELDS employee, revision;
DEFINE EVENT OVERWRITE attempt_only_on_a_published_revision ON TABLE attempt
    WHEN $event = "CREATE"
    THEN {
        LET $revision = (SELECT published_at FROM type::record('course_revision', record::id($after.revision)))[0];
        IF $revision.published_at = NONE {
            THROW '{"code":"trainings.course_not_published"}';
        };
    };
DEFINE EVENT OVERWRITE attempt_is_finished_once ON TABLE attempt
    WHEN $event = "UPDATE" AND $before.finished_at != NONE
    THEN { THROW '{"code":"trainings.attempt_finished"}' };
DEFINE EVENT OVERWRITE attempt_is_kept ON TABLE attempt
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- Set only when a pass writes the record. Old rows have neither. Read-only,
-- like the rest of what the row is. One standing pass per person and
-- revision: the key is cleared once the record is replaced.
DEFINE FIELD OVERWRITE course_revision ON training_record TYPE option<record<course_revision>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE attempt ON training_record TYPE option<record<attempt>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE course_pass ON training_record
    VALUE IF course_revision = NONE OR replaced_by != NONE THEN NONE
        ELSE string::concat(record::id(employee), ':', record::id(course_revision)) END;
DEFINE INDEX OVERWRITE training_record_one_course_pass ON training_record FIELDS course_pass UNIQUE;

-- Evidence that a person was assessed, written with a pass when the course
-- names a method, or later by hand with a title. Never deleted. Corrected
-- once, by a new row. A pass does not authorise the method.
DEFINE TABLE OVERWRITE competence_record SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE employee ON competence_record TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE method ON competence_record TYPE option<record<test_method>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE title ON competence_record TYPE option<string> READONLY
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE course_revision ON competence_record TYPE option<record<course_revision>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE attempt ON competence_record TYPE option<record<attempt>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE file ON competence_record TYPE option<string>;
DEFINE FIELD OVERWRITE assessor ON competence_record TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE assessed_on ON competence_record TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_on ON competence_record TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE iso ON competence_record TYPE option<string> READONLY
    ASSERT $value = NONE OR $value IN ['iso-iec-17025', 'iso-15189'];
DEFINE FIELD OVERWRITE note ON competence_record TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE corrects ON competence_record TYPE option<record<competence_record>> READONLY;
DEFINE FIELD OVERWRITE replaced_by ON competence_record TYPE option<record<competence_record>>;
DEFINE FIELD OVERWRITE created_by ON competence_record TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON competence_record TYPE datetime DEFAULT time::now() READONLY;
-- One standing row per person and method. A free title has no key. Cleared
-- once the row is replaced, and a unique index skips NONE.
DEFINE FIELD OVERWRITE held ON competence_record
    VALUE IF method = NONE OR replaced_by != NONE THEN NONE
        ELSE string::concat(record::id(employee), ':', record::id(method)) END;
DEFINE INDEX OVERWRITE competence_one_method ON competence_record FIELDS held UNIQUE;
DEFINE EVENT OVERWRITE competence_names_what ON TABLE competence_record
    WHEN $event = "CREATE"
    THEN {
        IF ($after.method = NONE) = ($after.title = NONE) {
            THROW '{"code":"trainings.competence_names_what"}';
        };
    };
DEFINE EVENT OVERWRITE competence_is_replaced_once ON TABLE competence_record
    WHEN $event = "UPDATE"
    THEN {
        IF $before.replaced_by != NONE AND $after.replaced_by != $before.replaced_by {
            THROW '{"code":"trainings.replaced_already","field":"corrects"}';
        };
        IF $after.file != $before.file AND $after.file != NONE {
            THROW '{"code":"trainings.kept","field":"file"}';
        };
    };
DEFINE EVENT OVERWRITE competence_is_kept ON TABLE competence_record
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- A course handed to one role or one staff card (spec 168). Archived, never
-- deleted. One per course and target for as long as the row exists, so a
-- second save reuses it and enrols only the people who were not there.
DEFINE TABLE OVERWRITE course_assignment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE course ON course_assignment TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE role ON course_assignment TYPE option<string> READONLY
    ASSERT $value = NONE OR $value IN ['owner', 'manager', 'operator', 'accountant', 'staff'];
DEFINE FIELD OVERWRITE employee ON course_assignment TYPE option<record<employees>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE due_on ON course_assignment TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON course_assignment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- How many active accounts of a role had no staff card on the last save.
-- A fact of that save, not a standing of the accounts now.
DEFINE FIELD OVERWRITE skipped ON course_assignment TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON course_assignment TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON course_assignment TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON course_assignment TYPE datetime DEFAULT time::now() READONLY;
-- Kept while the row exists, archived or not, so the target cannot be
-- assigned twice. NONE is not unique, and a row with no target has no key.
DEFINE FIELD OVERWRITE target_key ON course_assignment
    VALUE IF role = NONE AND employee = NONE THEN NONE
        ELSE IF role != NONE THEN string::concat(record::id(course), ':role:', role)
        ELSE string::concat(record::id(course), ':person:', record::id(employee)) END;
DEFINE INDEX OVERWRITE assignment_one_target ON course_assignment FIELDS target_key UNIQUE;
DEFINE EVENT OVERWRITE assignment_names_one_target ON TABLE course_assignment
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        IF ($after.role = NONE) = ($after.employee = NONE) {
            THROW '{"code":"trainings.assignment_target","field":"target"}';
        };
    };
DEFINE EVENT OVERWRITE assignment_is_kept ON TABLE course_assignment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- Who the assignment reached on the day it was saved. A person who joins
-- the role later is not here until an admin assigns again.
DEFINE TABLE OVERWRITE course_enrolment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE assignment ON course_enrolment TYPE record<course_assignment> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE employee ON course_enrolment TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE enrolled_at ON course_enrolment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE seat ON course_enrolment
    VALUE string::concat(record::id(assignment), ':', record::id(employee));
DEFINE INDEX OVERWRITE enrolment_one_seat ON course_enrolment FIELDS seat UNIQUE;
-- Passed the revision published now. Worked out on read, never stored: a
-- new published revision, or a pass, changes it without a write here.
DEFINE FIELD OVERWRITE passed_now ON course_enrolment COMPUTED {
    LET $person = $this.employee;
    LET $revision = $this.assignment.course.published;
    IF $revision = NONE THEN
        false
    ELSE
        array::len(SELECT VALUE id FROM attempt
            WHERE employee = $person AND revision = $revision AND passed = true) > 0
    END
};
DEFINE EVENT OVERWRITE enrolment_is_kept ON TABLE course_enrolment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- A published course opened on the site (spec 179). The price is whole
-- kurus, or none when the course is free. The course row itself is unchanged.
DEFINE TABLE OVERWRITE course_offer SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE course ON course_offer TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE course_offer_course ON course_offer FIELDS course UNIQUE;
DEFINE FIELD OVERWRITE price_kurus ON course_offer TYPE option<int>
    ASSERT $value = NONE OR $value > 0;
DEFINE FIELD OVERWRITE open ON course_offer TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_at ON course_offer TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON course_offer TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE course_offer_version_moves ON TABLE course_offer
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"trainings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE course_offer_is_kept ON TABLE course_offer
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- An outside learner. An e-mail, not a staff card, and not an enrolment.
DEFINE TABLE OVERWRITE course_learner SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE email ON course_learner TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 254;
DEFINE FIELD OVERWRITE email_key ON course_learner TYPE string VALUE fn::fold_key(email);
DEFINE INDEX OVERWRITE course_learner_email ON course_learner FIELDS email_key UNIQUE;
DEFINE FIELD OVERWRITE created_at ON course_learner TYPE datetime DEFAULT time::now() READONLY;
-- The name the certificate prints. Asked at sign-up, so a learner who signed up
-- before certificates existed has none until they give one at the quiz.
DEFINE FIELD OVERWRITE name ON course_learner TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 120);

-- The outside learner's session. The cookie carries a secret; this row keeps
-- the digest and when it stops. The record id is the learner's, so one
-- learner has one session, and that id is not the cookie. The table is
-- private because of the digest.
DEFINE TABLE OVERWRITE course_learner_session SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE learner ON course_learner_session TYPE record<course_learner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE secret_hash ON course_learner_session TYPE option<string>
    ASSERT $value = NONE OR string::len($value) = 64;
DEFINE FIELD OVERWRITE expires_at ON course_learner_session TYPE datetime;
DEFINE INDEX OVERWRITE course_learner_session_hash ON course_learner_session FIELDS secret_hash UNIQUE;
DEFINE INDEX OVERWRITE course_learner_session_learner ON course_learner_session FIELDS learner UNIQUE;

-- The code mailed to an address that asks to sign in to the courses. The
-- session opens only when it comes back, for a learner who exists and for one
-- who does not yet. The address is kept as the workspace's pseudonym of it
-- (`identity::pseudonym`), never as itself, and the code as its digest.
-- A code is deleted when it is spent, and the sweeper takes the ones past
-- their minutes, so nobody grows this table by asking.
DEFINE TABLE OVERWRITE course_learner_code SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE address ON course_learner_code TYPE string
    ASSERT string::starts_with($value, "p_");
DEFINE FIELD OVERWRITE code_hash ON course_learner_code TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE created_at ON course_learner_code TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON course_learner_code TYPE datetime;
DEFINE FIELD OVERWRITE attempts ON course_learner_code TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE course_learner_code_address ON course_learner_code FIELDS address;

-- How many codes an address was mailed since `since`, whoever asked (audit
-- M2, 2026-12-06). The id is the address's pseudonym, never the address, so
-- the asks for one address write one row and many callers at once cannot pass
-- the cap. A row a window old is swept by the next ask.
DEFINE TABLE OVERWRITE course_learner_mailed SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE mails ON course_learner_mailed TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE since ON course_learner_mailed TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE course_learner_mailed_since ON course_learner_mailed FIELDS since;

-- One lesson reached, kept. A second visit of the same lesson is the same row.
DEFINE TABLE OVERWRITE course_progress SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE learner ON course_progress TYPE record<course_learner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lesson ON course_progress TYPE record<lesson> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE course ON course_progress TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE seat ON course_progress
    VALUE string::concat(record::id(learner), ':', record::id(lesson));
DEFINE INDEX OVERWRITE course_progress_seat ON course_progress FIELDS seat UNIQUE;
DEFINE FIELD OVERWRITE reached_at ON course_progress TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE course_progress_is_kept ON TABLE course_progress
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- The pay-link attempt for one learner and one course. Access is `admitted`,
-- set when the payment is done or a transfer is chosen. A free course is
-- admitted with no payment. The document id on the payment is `learner:course`.
DEFINE TABLE OVERWRITE course_payment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE learner ON course_payment TYPE record<course_learner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE course ON course_payment TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE pair ON course_payment
    VALUE string::concat(record::id(learner), ':', record::id(course));
DEFINE INDEX OVERWRITE course_payment_pair ON course_payment FIELDS pair UNIQUE;
DEFINE FIELD OVERWRITE payment ON course_payment TYPE option<string>;
DEFINE FIELD OVERWRITE provider ON course_payment TYPE option<string>
    ASSERT $value = NONE OR $value IN ['demo', 'transfer', 'iyzico'];
DEFINE FIELD OVERWRITE amount_kurus ON course_payment TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE admitted ON course_payment TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON course_payment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON course_payment TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE course_payment_version_moves ON TABLE course_payment
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"trainings.stale","field":"version"}' };

-- One sitting of a published revision by an outside learner (spec 178,
-- website_slides). It is the staff `attempt` engine with another person on it:
-- the learner signs in with an e-mail and has no staff card. Handed in once;
-- a retake is a new revision, worked out by the same rule as the staff one.
DEFINE TABLE OVERWRITE course_attempt SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE learner ON course_attempt TYPE record<course_learner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE revision ON course_attempt TYPE record<course_revision> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE course ON course_attempt TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE answers ON course_attempt TYPE option<array<int>>;
DEFINE FIELD OVERWRITE score ON course_attempt TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 100);
DEFINE FIELD OVERWRITE passed ON course_attempt TYPE option<bool>;
DEFINE FIELD OVERWRITE taken_at ON course_attempt TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE course_attempt_learner ON course_attempt FIELDS learner, revision;
DEFINE EVENT OVERWRITE course_attempt_is_kept ON TABLE course_attempt
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- A pass, and the page that proves it (spec 178, website_slides). The name,
-- the course's title and the day are copied here when it is issued: the
-- certificate says what was true that day, not what the catalogue says now.
-- The code is what a stranger may look up; it names nothing else about the
-- learner, and the public page shows only the name, the course and the day.
DEFINE TABLE OVERWRITE course_certificate SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE attempt ON course_certificate TYPE record<course_attempt> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE learner ON course_certificate TYPE record<course_learner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE course ON course_certificate TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON course_certificate TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE course_title ON course_certificate TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE code ON course_certificate TYPE string READONLY
    ASSERT string::len($value) >= 16 AND string::len($value) <= 64;
DEFINE INDEX OVERWRITE course_certificate_code ON course_certificate FIELDS code UNIQUE;
DEFINE INDEX OVERWRITE course_certificate_attempt ON course_certificate FIELDS attempt UNIQUE;
DEFINE FIELD OVERWRITE issued_at ON course_certificate TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE course_certificate_is_kept ON TABLE course_certificate
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

-- recompute
DELETE course_learner_code WHERE used_at != NONE;
