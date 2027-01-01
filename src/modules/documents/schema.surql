-- documents, schema version 6: automatic terms and draft numbering.
--
-- documents, schema version 5 (spec 189): what was posted or printed belongs to
-- the company of what it is about.
--
-- documents, schema version 4: look up children, links and revisions by their parent.
--
-- documents, schema version 3: controlled documents with their files and
-- versions, folders, required reading, signature requests, and contracts
-- (spec 021). Version 3 checks a folder cycle inside the write.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ─────────────────────────── documents ───────────────────────────
--
-- A controlled document: its number from the `DOK-` series, a title, a
-- category, a partner it concerns, a note, and its content — a file (an
-- attachment of the platform's) and/or a reference to where the original is.
-- What it says changes only by publishing a new version, which keeps the one
-- before exactly as it was (docs/invariants.md 830). It is recalled once, with
-- a reason, and a recalled document takes no new version (842, 844). It is
-- never deleted.
DEFINE TABLE OVERWRITE document SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE number ON document TYPE string READONLY
    ASSERT string::matches($value, '^DOK-[0-9]{4}-[0-9]{4,}$');
DEFINE INDEX OVERWRITE document_number ON document FIELDS number UNIQUE;
DEFINE FIELD OVERWRITE title ON document TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE category ON document TYPE option<string>;
DEFINE FIELD OVERWRITE partner ON document TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE note ON document TYPE option<string>;
DEFINE FIELD OVERWRITE reference ON document TYPE option<string>;
-- The attachment that holds this version's file, and its name.
DEFINE FIELD OVERWRITE file ON document TYPE option<string>;
DEFINE FIELD OVERWRITE file_name ON document TYPE option<string>;
DEFINE FIELD OVERWRITE revision ON document TYPE int DEFAULT 1 ASSERT $value >= 1;
DEFINE FIELD OVERWRITE published_at ON document TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE published_by ON document TYPE record<app_user>;
DEFINE FIELD OVERWRITE state ON document TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'recalled'];
DEFINE FIELD OVERWRITE recalled_at ON document TYPE option<datetime>;
DEFINE FIELD OVERWRITE recalled_by ON document TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE recall_reason ON document TYPE option<string>;
-- The day it is next reviewed; the managers are told thirty days ahead (179).
DEFINE FIELD OVERWRITE review_on ON document TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_by ON document TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON document TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON document TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE document_version_moves ON TABLE document
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"documents.stale","field":"version"}' };
DEFINE EVENT OVERWRITE document_is_kept ON TABLE document
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"documents.kept"}' };
-- Recalled once, with a reason, and then nothing about it moves (842, 844).
DEFINE EVENT OVERWRITE document_is_recalled_once ON TABLE document
    WHEN $event = "UPDATE" AND $before.state = 'recalled'
    THEN { THROW '{"code":"documents.recalled","field":"state"}' };
DEFINE EVENT OVERWRITE document_recalled_with_a_reason ON TABLE document
    WHEN $event = "UPDATE" AND $after.state = 'recalled'
         AND ($after.recalled_at = NONE OR $after.recalled_by = NONE
              OR string::len(string::trim($after.recall_reason ?? '')) = 0)
    THEN { THROW '{"code":"documents.recall_needs_a_reason","field":"reason"}' };
-- What it says — its title, its file, its reference — changes only with a new
-- version, one more than the last, whose predecessor is in the history
-- exactly as it was (830).
DEFINE EVENT OVERWRITE document_changes_by_a_new_version ON TABLE document
    WHEN $event = "UPDATE"
         AND ($after.title != $before.title OR $after.file != $before.file
              OR $after.reference != $before.reference OR $after.revision != $before.revision)
    THEN {
        IF $after.revision != $before.revision + 1 {
            THROW '{"code":"documents.publish_a_version","field":"title"}'
        };
        LET $document = $after.id;
        IF count(SELECT id FROM document_revision
                 WHERE document = $document AND revision = $before.revision
                   AND title = $before.title AND file = $before.file
                   AND reference = $before.reference) != 1 {
            THROW '{"code":"documents.history_first","field":"revision"}'
        };
    };

-- A version as it was published, never changed (830).
DEFINE TABLE OVERWRITE document_revision SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON document_revision TYPE record<document> READONLY;
DEFINE FIELD OVERWRITE revision ON document_revision TYPE int READONLY;
DEFINE FIELD OVERWRITE title ON document_revision TYPE string READONLY;
DEFINE FIELD OVERWRITE reference ON document_revision TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE file ON document_revision TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE file_name ON document_revision TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE published_at ON document_revision TYPE datetime READONLY;
DEFINE FIELD OVERWRITE published_by ON document_revision TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE replaced_at ON document_revision TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE document_revision_document ON document_revision FIELDS document;
DEFINE INDEX OVERWRITE document_revision_of ON document_revision FIELDS document, revision UNIQUE;
DEFINE EVENT OVERWRITE document_revision_is_kept ON TABLE document_revision
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"documents.revision_kept"}' };

-- ─────────────────────────── folders ───────────────────────────
--
-- A folder tree; a document may be filed in several folders, once in each
-- (854), and only in a folder that exists (836). Filing it, or taking it out,
-- changes nothing about the document (833). A deleted folder's subfolders move
-- to the root (835), and a document filed only there is left with no folder —
-- on the "no folder" list, never lost (the yerly-tech session, 2026-10-03).
DEFINE TABLE OVERWRITE document_folder SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON document_folder TYPE string
    ASSERT string::len(string::trim($value)) > 0;
-- Its parent folder, which exists (837), and never itself.
DEFINE FIELD OVERWRITE parent ON document_folder TYPE option<record<document_folder>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE version ON document_folder TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE document_folder_parent ON document_folder FIELDS parent;
DEFINE EVENT OVERWRITE document_folder_version_moves ON TABLE document_folder
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"documents.stale","field":"version"}' };
-- A folder is never inside itself, and a longer cycle is the same rule.
-- A read before the write used to decide this, so two moves at once could
-- each pass and close a cycle. The walk follows `parent`
-- upwards from the new parent, inside the write, and stops at the top, at
-- a row it has already seen, or at 64. Past that bound it refuses: a cycle
-- must not slip through by being longer than the walk. Sixty-four levels
-- is the same bound the reporting line and the asset tree use.
--
-- The UPSERT is what holds the rule while two people write. SurrealDB
-- notices two transactions writing one key, never one reading what the
-- other wrote (ADR 0014, idiom 12). Moving A under B while somebody moves
-- B under A writes two different folders, so every change of parent also
-- writes `document_folder_lock:only`. The loser runs again (`Handle::guarded`)
-- and on its second run the walk sees the winner's edge.
DEFINE EVENT OVERWRITE document_folder_is_not_its_own_parent ON TABLE document_folder
    WHEN $event != "DELETE" AND $after.parent != NONE
         AND ($event = "CREATE" OR $before.parent != $after.parent)
    THEN {
        IF $after.parent = $after.id {
            THROW '{"code":"documents.folder_in_itself","field":"parent"}'
        };
        LET $above = array::complement(
            $after.parent.{..64+collect+inclusive}.parent, [NONE]);
        IF $after.id IN $above {
            THROW '{"code":"documents.folder_in_itself","field":"parent"}'
        };
        IF array::len($above) > 64 {
            THROW '{"code":"documents.folder_too_deep","field":"parent"}'
        };
        UPSERT document_folder_lock:only SET at = time::now();
    };
-- The key every change of parent writes. It holds nothing anybody reads.
-- The seed makes it, and the recompute below makes it for a workspace that
-- already had the module, so two first moves race on a key that exists.
DEFINE TABLE OVERWRITE document_folder_lock SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON document_folder_lock TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE document_folder_lock_stays ON TABLE document_folder_lock
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"documents.folder_kept"}' };
DEFINE EVENT OVERWRITE document_folder_leaves_its_children ON TABLE document_folder
    WHEN $event = "DELETE"
    THEN {
        LET $folder = $before.id;
        FOR $child IN (SELECT VALUE id FROM document_folder WHERE parent = $folder) {
            UPDATE type::record('document_folder', record::id($child))
                SET parent = NONE, version = version + 1;
        };
        FOR $row IN (SELECT VALUE id FROM document_in_folder WHERE folder = $folder) {
            DELETE type::record('document_in_folder', record::id($row));
        };
    };

DEFINE TABLE OVERWRITE document_in_folder SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON document_in_folder TYPE record<document> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE folder ON document_in_folder TYPE record<document_folder> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE document_in_folder_once ON document_in_folder FIELDS folder, document UNIQUE;
DEFINE INDEX OVERWRITE document_in_folder_folder ON document_in_folder FIELDS folder;
DEFINE INDEX OVERWRITE document_in_folder_of ON document_in_folder FIELDS document;

-- ─────────────────────────── required reading ───────────────────────────
--
-- One version of a document handed to one person, once (824), and
-- acknowledged by that person and nobody else (818), once (843). Handed only
-- for the version in force of a document that stands.
DEFINE TABLE OVERWRITE document_reading SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON document_reading TYPE record<document> READONLY;
DEFINE FIELD OVERWRITE revision ON document_reading TYPE int READONLY;
DEFINE FIELD OVERWRITE person ON document_reading TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE handed_by ON document_reading TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE handed_at ON document_reading TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE acknowledged_at ON document_reading TYPE option<datetime>;
DEFINE FIELD OVERWRITE acknowledged_by ON document_reading TYPE option<record<app_user>>;
DEFINE INDEX OVERWRITE document_reading_once ON document_reading FIELDS document, revision, person UNIQUE;
DEFINE INDEX OVERWRITE document_reading_of ON document_reading FIELDS person, acknowledged_at;
DEFINE EVENT OVERWRITE document_reading_of_what_is_in_force ON TABLE document_reading
    WHEN $event = "CREATE"
    THEN {
        IF $after.document.state != 'active' OR $after.document.revision != $after.revision {
            THROW '{"code":"documents.not_in_force","field":"document"}'
        };
    };
DEFINE EVENT OVERWRITE document_reading_acknowledged_once_by_its_reader ON TABLE document_reading
    WHEN $event = "UPDATE"
    THEN {
        IF $before.acknowledged_at != NONE {
            THROW '{"code":"documents.acknowledged_once","field":"id"}'
        };
        IF $after.acknowledged_at = NONE OR $after.acknowledged_by != $after.person {
            THROW '{"code":"documents.not_yours_to_acknowledge","field":"id"}'
        };
    };
DEFINE EVENT OVERWRITE document_reading_is_kept ON TABLE document_reading
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"documents.reading_kept"}' };

-- ─────────────────────────── signature requests ───────────────────────────
--
-- A plain request for somebody to sign a document that exists (838): pending
-- with no time, then signed with the time or declined, each only from pending
-- (848, 849). A tracker: the enterprise e-signature (P5) signs on top of it.
DEFINE TABLE OVERWRITE signature_request SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON signature_request TYPE record<document> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE signer_name ON signature_request TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE signer_email ON signature_request TYPE string READONLY
    ASSERT string::is_email($value);
DEFINE FIELD OVERWRITE state ON signature_request TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'signed', 'declined'];
DEFINE FIELD OVERWRITE decided_at ON signature_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE decided_by ON signature_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE requested_by ON signature_request TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE requested_at ON signature_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON signature_request TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE signature_request_of ON signature_request FIELDS document;
DEFINE EVENT OVERWRITE signature_request_version_moves ON TABLE signature_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"documents.stale","field":"version"}' };
DEFINE EVENT OVERWRITE signature_request_is_decided_once ON TABLE signature_request
    WHEN $event != "DELETE"
    THEN {
        IF $event = "CREATE" AND $after.state != 'pending' {
            THROW '{"code":"documents.signature_starts_pending","field":"state"}'
        };
        IF $event = "UPDATE" AND $before.state != 'pending' {
            THROW '{"code":"documents.signature_decided","field":"state"}'
        };
        IF ($after.state = 'pending') != ($after.decided_at = NONE) {
            THROW '{"code":"documents.signature_decided","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE signature_request_is_kept ON TABLE signature_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"documents.signature_kept"}' };

-- ─────────────────────────── contracts ───────────────────────────
--
-- A customer's or a supplier's agreement: its number from the `SZL-` series,
-- the partner it is with (834), its kind, its dates, value and renewal, the
-- document that holds its wording. It starts as a draft (847) and moves only
-- draft → active → expired or terminated, expired → active (846), and a step
-- moves nothing else (845). Once it is no longer a draft, a change to its terms
-- keeps the terms before in its amendment trail. Terminated, it is closed.
-- Expiring soon is worked out when asked, never stored (821).
DEFINE TABLE OVERWRITE contract SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE number ON contract TYPE string
    ASSERT string::matches($value, '[0-9]{4}-[0-9]+$');
-- Only a draft moving between years may exchange its number.
DEFINE EVENT OVERWRITE contract_number_follows_year ON TABLE contract
    WHEN $event = "UPDATE"
    THEN {
        LET $year = string::slice($after.starts_on, 0, 4);
        LET $moving = $before.state = 'draft' AND $after.state = 'draft'
            AND $year != string::slice($before.starts_on, 0, 4);
        IF ($moving AND ($before.number = $after.number
            OR !string::matches($after.number, $year + '-[0-9]+$')))
            OR (!$moving AND $before.number != $after.number) {
            THROW '{"code":"documents.stale","field":"version"}'
        };
    };
DEFINE INDEX OVERWRITE contract_number ON contract FIELDS number UNIQUE;
DEFINE FIELD OVERWRITE title ON contract TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE partner ON contract TYPE record<partner> ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON contract TYPE string DEFAULT 'customer'
    ASSERT $value IN ['customer', 'supplier', 'other'];
DEFINE FIELD OVERWRITE starts_on ON contract TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE ends_on ON contract TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE value ON contract TYPE option<decimal> ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE currency ON contract TYPE option<string>;
DEFINE FIELD OVERWRITE renewal_months ON contract TYPE option<int>
    ASSERT $value = NONE OR ($value > 0 AND $value <= 120000);
DEFINE FIELD OVERWRITE renewal_anchor ON contract TYPE option<string>;
DEFINE FIELD OVERWRITE renewal ON contract TYPE string DEFAULT 'none'
    ASSERT $value IN ['none', 'automatic', 'notice'];
DEFINE FIELD OVERWRITE document ON contract TYPE option<record<document>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE note ON contract TYPE option<string>;
DEFINE FIELD OVERWRITE state ON contract TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'active', 'expired', 'terminated'];
DEFINE FIELD OVERWRITE created_by ON contract TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON contract TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON contract TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE contract_partner ON contract FIELDS partner;
DEFINE INDEX OVERWRITE contract_ending ON contract FIELDS state, ends_on;
DEFINE EVENT OVERWRITE contract_version_moves ON TABLE contract
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"documents.stale","field":"version"}' };
DEFINE EVENT OVERWRITE contract_starts_as_a_draft ON TABLE contract
    WHEN $event = "CREATE" AND $after.state != 'draft'
    THEN { THROW '{"code":"documents.contract_starts_as_a_draft","field":"state"}' };
DEFINE EVENT OVERWRITE contract_ends_after_it_starts ON TABLE contract
    WHEN $event != "DELETE" AND $after.ends_on != NONE AND $after.ends_on < $after.starts_on
    THEN { THROW '{"code":"documents.ends_before_it_starts","field":"endsOn"}' };
DEFINE EVENT OVERWRITE contract_moves_along_its_steps ON TABLE contract
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { draft: ['active'], active: ['expired', 'terminated'],
                         expired: ['active'], terminated: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"documents.contract_cannot_move","field":"state"}'
        };
        IF $after.title != $before.title OR $after.partner != $before.partner
           OR $after.kind != $before.kind OR $after.starts_on != $before.starts_on
           OR $after.ends_on != $before.ends_on OR $after.value != $before.value
           OR $after.currency != $before.currency OR $after.renewal != $before.renewal OR $after.renewal_months != $before.renewal_months
           OR $after.document != $before.document OR $after.note != $before.note {
            THROW '{"code":"documents.a_step_moves_alone","field":"state"}'
        };
    };
-- Terms changed after the draft: closed once terminated, and otherwise the
-- terms before are kept, written here so no write can skip it.
DEFINE EVENT OVERWRITE contract_keeps_its_amendments ON TABLE contract
    WHEN $event = "UPDATE" AND $before.state = $after.state AND $before.state != 'draft'
         AND ($after.title != $before.title OR $after.partner != $before.partner
              OR $after.kind != $before.kind OR $after.starts_on != $before.starts_on
              OR $after.ends_on != $before.ends_on OR $after.value != $before.value
              OR $after.currency != $before.currency OR $after.renewal != $before.renewal OR $after.renewal_months != $before.renewal_months
              OR $after.document != $before.document OR $after.note != $before.note)
    THEN {
        IF $before.state = 'terminated' {
            THROW '{"code":"documents.contract_closed","field":"state"}'
        };
        CREATE contract_amendment SET contract = $before.id, title = $before.title,
            partner = $before.partner, kind = $before.kind, starts_on = $before.starts_on,
            ends_on = $before.ends_on, value = $before.value, currency = $before.currency,
            renewal = $before.renewal, renewal_months = $before.renewal_months, document = $before.document, note = $before.note,
            replaced_in_version = $before.version;
    };
DEFINE EVENT OVERWRITE contract_only_a_draft_goes ON TABLE contract
    WHEN $event = "DELETE" AND $before.state != 'draft'
    THEN { THROW '{"code":"documents.contract_kept","field":"state"}' };

-- The terms a contract had before a change, never changed.
DEFINE TABLE OVERWRITE contract_amendment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE contract ON contract_amendment TYPE record<contract> READONLY;
DEFINE FIELD OVERWRITE title ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE partner ON contract_amendment TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE kind ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE starts_on ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE ends_on ON contract_amendment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE value ON contract_amendment TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE currency ON contract_amendment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE renewal_months ON contract_amendment TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE renewal ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE document ON contract_amendment TYPE option<record<document>> READONLY;
DEFINE FIELD OVERWRITE note ON contract_amendment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE replaced_in_version ON contract_amendment TYPE int READONLY;
DEFINE FIELD OVERWRITE replaced_at ON contract_amendment TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE contract_amendment_of ON contract_amendment FIELDS contract;
DEFINE EVENT OVERWRITE contract_amendment_is_kept ON TABLE contract_amendment
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"documents.amendment_kept"}' };

-- ─────────────────────────── dispatch ───────────────────────────
--
-- What left this workspace for an outside service (spec 192, group E): a
-- letter posted to a postal provider, or a confirmed sales order forwarded to
-- a print-on-demand service. The row keeps the provider's reference and its
-- state, beside the file or the order it was about. It is written by the
-- module's own code; nothing a screen says writes it directly.
DEFINE TABLE OVERWRITE dispatch SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- The company of the order printed, or of the record or the file posted. One
-- from before version 5 is given it by `post.rs`.
DEFINE FIELD OVERWRITE company ON dispatch TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE kind ON dispatch TYPE string
    ASSERT $value IN ['letter', 'print'];
DEFINE FIELD OVERWRITE subject ON dispatch TYPE option<string>;
DEFINE FIELD OVERWRITE reference ON dispatch TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE state ON dispatch TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE service ON dispatch TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON dispatch TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE created_by ON dispatch TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON dispatch TYPE int DEFAULT 1 ASSERT $value >= 1;
DEFINE INDEX OVERWRITE dispatch_reference ON dispatch FIELDS reference;

-- recompute
-- One lock row, made once (spec 198). A later apply leaves its clock: two
-- folder moves still meet on this row, and a schema pass is not a move.
-- Setting `at` to now on every apply would move the row each time an index
-- was still building and the file was offered again.
IF array::len(SELECT VALUE id FROM document_folder_lock:only) = 0 {
    CREATE document_folder_lock:only SET at = time::now();
};
