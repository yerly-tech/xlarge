-- esign, schema version 5 (spec 189): a signature belongs to the company of the
-- record it is on. One from before is given it by `src/company.rs`.
--
-- esign, schema version 1 (spec 098): one signing key for the workspace,
-- and a signature that is never changed or deleted. The private half is
-- sealed; this table holds the ciphertext. `kind = 'qualified'` is reserved
-- and unused. Applying this twice must change nothing.

DEFINE TABLE OVERWRITE signing_key SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE public_key ON signing_key TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE private_sealed ON signing_key TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE key_id ON signing_key TYPE string
    ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE algorithm ON signing_key TYPE string
    ASSERT $value = 'ed25519';
DEFINE FIELD OVERWRITE created_at ON signing_key TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE signing_key_is_not_rewritten ON TABLE signing_key
    WHEN $event = "UPDATE"
    THEN { THROW '{"code":"esign.kept"}' };
DEFINE EVENT OVERWRITE signing_key_is_not_removed ON TABLE signing_key
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"esign.kept"}' };

DEFINE TABLE OVERWRITE signature SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON signature TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE document_kind ON signature TYPE string
    ASSERT $value INSIDE ['report', 'certificate', 'review', 'validation', 'calibration', 'notebook'];
DEFINE FIELD OVERWRITE document_id ON signature TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
-- The issuer printed on the signed document, absent on older signatures.
DEFINE FIELD OVERWRITE company_name ON signature TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE digest ON signature TYPE string
    ASSERT string::matches($value, '^[0-9a-f]{64}$');
DEFINE FIELD OVERWRITE sig ON signature TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE signer ON signature TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE signer_name ON signature TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE meaning ON signature TYPE string
    ASSERT $value INSIDE ['authored', 'reviewed', 'approved'];
DEFINE FIELD OVERWRITE at ON signature TYPE datetime READONLY;
DEFINE FIELD OVERWRITE chain ON signature TYPE string
    ASSERT string::matches($value, '^[0-9a-f]{64}$');
-- Ordinary, until a qualified signature has a provider. The place is here
-- so a later spec does not rewrite the table.
DEFINE FIELD OVERWRITE kind ON signature TYPE string DEFAULT 'ordinary'
    ASSERT $value INSIDE ['ordinary', 'qualified'];
DEFINE INDEX OVERWRITE signature_document ON signature FIELDS document_kind, document_id;
-- Only the company of a signature from before version 5 is filled in, once.
DEFINE EVENT OVERWRITE signature_is_not_rewritten ON TABLE signature
    WHEN $event = "UPDATE" AND NOT ($before.company = NONE
        AND object::remove($before, 'company') = object::remove($after, 'company'))
    THEN { THROW '{"code":"esign.kept"}' };
DEFINE EVENT OVERWRITE signature_is_not_removed ON TABLE signature
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"esign.kept"}' };

-- How many times signing was refused, and until when. This row may change.
-- It is not a signature.
DEFINE TABLE OVERWRITE signing_lock SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE failures ON signing_lock TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE locked_until ON signing_lock TYPE option<datetime>;

-- Who may sign which kind with which meaning (spec 098, decision 3).
-- One row is a role or a person, never both. A signature outside this
-- table is refused. A row may be removed; that is the revocation.
DEFINE TABLE OVERWRITE signing_right SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document_kind ON signing_right TYPE string
    ASSERT $value INSIDE ['report', 'certificate', 'review', 'validation', 'calibration', 'notebook'];
DEFINE FIELD OVERWRITE meaning ON signing_right TYPE string
    ASSERT $value INSIDE ['authored', 'reviewed', 'approved'];
DEFINE FIELD OVERWRITE holder ON signing_right TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE role ON signing_right TYPE option<string>
    ASSERT $value = NONE OR $value INSIDE ['owner', 'manager', 'operator', 'accountant', 'staff'];
DEFINE FIELD OVERWRITE person ON signing_right TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE INDEX OVERWRITE signing_right_once ON signing_right
    FIELDS document_kind, meaning, holder UNIQUE;
DEFINE EVENT OVERWRITE signing_right_names_one ON TABLE signing_right
    WHEN $event != "DELETE" AND (
        ($after.role = NONE AND $after.person = NONE)
        OR ($after.role != NONE AND $after.person != NONE)
    )
    THEN { THROW '{"code":"esign.one_holder"}' };
