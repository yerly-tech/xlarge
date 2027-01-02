-- What the platform owns inside every tenant database: the people, their
-- sessions, and the codes that let them in.
--
-- People live in the tenant, not above it. A tenant's export carries its
-- people, deleting a tenant deletes them, and a query cannot reach into
-- another tenant's user table because there is no such table in this database.
-- The cost is that the same person working for two tenants has two accounts;
-- the previous system paid the opposite price, with 243 hand-written isolation
-- predicates and 26 of them wrong.

DEFINE TABLE OVERWRITE app_user SCHEMAFULL PERMISSIONS NONE;

-- Stored lowercase so that "Ahmet@" and "ahmet@" cannot become two accounts.
DEFINE FIELD OVERWRITE email ON app_user TYPE string
    ASSERT string::is_email($value) AND $value = string::lowercase($value);
DEFINE FIELD OVERWRITE name ON app_user TYPE string
    ASSERT string::len(string::trim($value)) > 0;

-- The five roles of ADR 0007, unchanged from the previous system. A customer
-- reading their own results is not a sixth role; the portal is a token.
DEFINE FIELD OVERWRITE role ON app_user TYPE string
    ASSERT $value IN ["owner", "manager", "operator", "accountant", "staff"];

-- `deleted` is an account its person deleted (spec 014): no address, no name,
-- no password, never to sign in again, kept only as the id their records name.
DEFINE FIELD OVERWRITE state ON app_user TYPE string
    ASSERT $value IN ["invited", "active", "disabled", "deleted"]
    DEFAULT "invited";

-- An argon2id PHC string, or nothing at all: a person who only ever signs in
-- with an e-mail code never has a password to steal.
DEFINE FIELD OVERWRITE password_hash ON app_user TYPE option<string>;

-- The stable, opaque user handle shared by this account's passkeys (spec 206).
-- It is created on the first registration and erased with the account.
DEFINE FIELD OVERWRITE passkey_user_id ON app_user TYPE option<string>;

-- Brute force is counted in the database rather than in one process's memory.
-- The previous system's limiter was per process, so a second server doubled
-- every allowance and a restart cleared them all.
DEFINE FIELD OVERWRITE failed_attempts ON app_user TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE locked_until ON app_user TYPE option<datetime>;
-- How many of this account's passwords are being compared right now, and
-- when the last one started (spec 080). Read before a compare and written in
-- the same statement, so a burst at one account is cut at `AT_ONCE` rather
-- than all compared before the first mistake is counted; a count whose last
-- start is a minute old is a count of requests that are gone.
DEFINE FIELD OVERWRITE trying ON app_user TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE trying_at ON app_user TYPE option<datetime>;

DEFINE FIELD OVERWRITE created_at ON app_user TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON app_user TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON app_user TYPE int DEFAULT 1;

DEFINE INDEX OVERWRITE app_user_email_unique ON app_user FIELDS email UNIQUE;

-- The modules one person may open (spec 037), when an owner or a manager has
-- narrowed them: absent, they open what their role and the workspace allow;
-- a list, only those. The workspace's leaders are never narrowed, so nobody can
-- lock the workspace out of itself; a role change to one clears the list.
DEFINE FIELD OVERWRITE modules ON app_user TYPE option<array<string>>;
DEFINE EVENT OVERWRITE leaders_are_not_narrowed ON TABLE app_user
    WHEN $event IN ["CREATE", "UPDATE"] AND $after.modules != NONE
        AND $after.role IN ["owner", "manager"]
    THEN { THROW '{"code":"identity.leaders_are_not_narrowed","field":"modules"}' };

-- Permissions added on top of the role (spec 149). Empty is stored as none.
-- The strings are sorted and unique by the action that writes them. The table
-- refuses a platform permission, a guest, portal or public permission, and the
-- three permissions that are the workspace itself, so a write that skips the
-- action still cannot store them.
DEFINE FIELD OVERWRITE added ON app_user TYPE option<array<string>>;
DEFINE EVENT OVERWRITE added_is_a_permission ON TABLE app_user
    WHEN $event IN ["CREATE", "UPDATE"] AND $after.added != NONE
    THEN {
        FOR $permission IN $after.added {
            IF string::starts_with($permission, "platform.") {
                THROW '{"code":"identity.grant_not_platform","field":"added"}';
            };
            IF string::ends_with($permission, ".guest")
                OR string::ends_with($permission, ".portal")
                OR string::ends_with($permission, ".public")
                OR $permission IN ["identity.admin", "tenant.admin", "entitlement.admin"]
            {
                THROW '{"code":"identity.grant_above_owner","field":"added"}';
            };
        };
    };

-- A delegation beside `added` (spec 149): one value, on a manager, naming the
-- owner who gave it, until a moment or until an owner takes it back. It is
-- not a permission string and it is not an approval lending. A write that
-- skips the action still cannot store one the decision does not allow.
DEFINE FIELD OVERWRITE delegation ON app_user TYPE option<object>;
DEFINE FIELD OVERWRITE delegation.owner ON app_user TYPE option<string>;
DEFINE FIELD OVERWRITE delegation.until ON app_user TYPE option<datetime>;
DEFINE EVENT OVERWRITE delegation_names_an_owner ON TABLE app_user
    WHEN ($event = "CREATE" AND $after.delegation != NONE)
        OR ($event = "UPDATE" AND $after.delegation != NONE
            AND ($before.delegation != $after.delegation OR $before.role != $after.role))
    THEN {
        IF $after.role != "manager" {
            THROW '{"code":"identity.delegation_not_a_manager","field":"delegation"}';
        };
        LET $owner = $after.delegation.owner;
        IF $owner = NONE OR $owner = "" {
            THROW '{"code":"identity.delegation_not_an_owner","field":"delegation"}';
        };
        IF $owner = record::id($after.id) {
            THROW '{"code":"identity.grant_not_your_own","field":"delegation"}';
        };
        LET $role = (SELECT VALUE role FROM type::record('app_user', $owner))[0];
        IF $role != "owner" {
            THROW '{"code":"identity.delegation_not_an_owner","field":"delegation"}';
        };
    };

-- How often this person wants the figures mail (spec 178). Off until they
-- turn it on themselves. An account written before this field existed has
-- none, which is off: a later field on app_user stays option so an old row
-- still conforms (the same reason as view_only's note in the recompute).
-- The day it last went is a date, so the same day sends nothing again.
DEFINE FIELD OVERWRITE digest ON app_user TYPE option<string>
    ASSERT $value = NONE OR $value IN ['off', 'daily', 'weekly']
    DEFAULT 'off';
DEFINE FIELD OVERWRITE digest_sent_on ON app_user TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- The language this person reads in (spec 210, Design 3, schema 100): a
-- registry tag they chose themselves, or none, when their workspace's and
-- then their device's decide. Option, so every account written before it
-- conforms and reads as before. The action checks the tag against the
-- registry; the shape is checked here too, so a write that skips the action
-- still cannot store text that is no tag.
DEFINE FIELD OVERWRITE language ON app_user TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Za-z]{2,8}(-[A-Za-z0-9]{1,8})*$');

-- When an owner last stopped being one. One row, `last`, which every owner's
-- leaving writes: two who leave at the same moment write the same row, so the
-- second runs again and counts the owners the first one left (version 116).
DEFINE TABLE OVERWRITE owner_leaving SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE at ON owner_leaving TYPE datetime;

-- A tenant without an owner is a tenant nobody can administer. The rule is
-- here rather than in a handler because there are already three ways to change
-- a role and there will be more.
DEFINE EVENT OVERWRITE last_owner_stays ON TABLE app_user
    WHEN ($event = "UPDATE"
            AND (($before.role = "owner" AND $after.role != "owner")
              OR ($before.state = "active" AND $after.state != "active" AND $after.role = "owner")))
        OR ($event = "DELETE" AND $before.role = "owner")
    THEN {
        UPSERT type::record('owner_leaving', 'last') SET at = time::now();
        LET $owners = count(SELECT id FROM app_user WHERE role = "owner" AND state = "active");
        -- Alone, the last owner may delete their own account (spec 014, the
        -- company's rule on closing an account): there is nobody left to administer the workspace
        -- for, and it closes with them. With anybody else still able to sign
        -- in, they hand it over first.
        LET $others = count(SELECT id FROM app_user WHERE state IN ["invited", "active"]);
        IF $owners < 1 AND !($after.state = "deleted" AND $others = 0) {
            THROW '{"code":"identity.last_owner","field":"role"}'
        };
    };

-- Sessions. The raw token is shown to its owner once and never stored; what
-- stays here is a SHA-256 digest, so a copy of this database is not a ring of
-- working keys.
DEFINE TABLE OVERWRITE session SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE token_hash ON session TYPE string
    ASSERT string::len($value) = 64;
-- The account behind it. A customer's portal session has none: it is held by
-- whoever has the link, for one subject — see `subject` below.
DEFINE FIELD OVERWRITE user ON session TYPE option<record<app_user>>;
-- What a portal session is about: the one customer whose rows it may read,
-- named by the module that issued the link. A plain string, because the
-- platform does not know modules' tables. A guest's pass (spec 032) names the
-- one record it is for the same way, and a guest's stream ticket names its
-- pass, as `guest:<pass>`. Every other kind has none, and a portal session or
-- a pass without one is not a session anybody can use.
DEFINE FIELD OVERWRITE subject ON session TYPE option<string>;
DEFINE EVENT OVERWRITE session_is_somebodys ON TABLE session
    WHEN $event = "CREATE"
    THEN {
        IF $after.kind = "portal" AND ($after.subject = NONE OR $after.user != NONE) {
            THROW '{"code":"identity.portal_session_needs_a_subject"}'
        };
        IF $after.kind = "guest" AND ($after.subject = NONE OR $after.user != NONE) {
            THROW '{"code":"identity.guest_pass_needs_a_record"}'
        };
        LET $a_guests_ticket = $after.kind = "stream" AND $after.user = NONE
            AND string::starts_with($after.subject ?? "", "guest:");
        -- A connector's access token (spec 036) is an agent's session for a
        -- person that names the connector it was issued to.
        LET $a_connectors = $after.kind = "agent" AND $after.user != NONE
            AND string::starts_with($after.subject ?? "", "connector:");
        IF !($after.kind IN ["portal", "guest"]) AND !$a_guests_ticket AND !$a_connectors
            AND ($after.user = NONE OR $after.subject != NONE) {
            THROW '{"code":"identity.session_needs_a_person"}'
        };
    };
-- Who is holding it: a person at a keyboard, an agent acting for that person,
-- or a customer following a link. The audit chain reads this, so it is a field
-- rather than a guess made from the shape of the request. `waiting` is a
-- sign-in that has taken its first step and waits for its second (spec 031):
-- it opens nothing, and the door alone answers it. `guest` is a guest's pass
-- for one record, a table's open session (spec 032).
DEFINE FIELD OVERWRITE kind ON session TYPE string
    ASSERT $value IN ["person", "agent", "portal", "stream", "waiting", "guest"]
    DEFAULT "person";
-- Wrong codes a waiting sign-in was given; the fifth ends it (spec 031). A
-- person's session counts the wrong codes typed to turn their app off the
-- same way, and the fifth ends it (spec 035).
DEFINE FIELD OVERWRITE wrong_codes ON session TYPE option<int>;
-- Whether the session was opened by a code from the person's app, or had one
-- typed into it when the app was set up (spec 035). A workspace that requires
-- the second step reads no other person's session.
DEFINE FIELD OVERWRITE stepped ON session TYPE option<bool>;
-- Version 87: when this session last proved it is still the person, by their
-- password or a code from their app (spec 178, task 3). A sensitive act more
-- than ten minutes after it asks again.
DEFINE FIELD OVERWRITE proven_at ON session TYPE option<datetime>;
-- The passkey that opened this person's session, if one did. Authentication
-- reads the key again on every request so revocation ends only its sessions.
DEFINE FIELD OVERWRITE passkey ON session TYPE option<record<passkey>>;
DEFINE FIELD OVERWRITE created_at ON session TYPE datetime DEFAULT time::now() READONLY;
-- Absolute, set once at sign-in. No refresh and no sliding window: at the end
-- of it a person signs in again, which is the behaviour the previous system
-- had and the one thing about its sessions that needed no repair.
DEFINE FIELD OVERWRITE expires_at ON session TYPE datetime;
DEFINE FIELD OVERWRITE last_used_at ON session TYPE option<datetime>;
-- The device it is used from, in two words of this product's own (spec 037):
-- a browser and a system, `safari/phone`, worked out once from what the
-- browser says it is, when the session is first used. Never the browser's
-- own string and never an address: a person's list of where they are signed
-- in needs no more, and a copy of this table should say no more.
DEFINE FIELD OVERWRITE device ON session TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[a-z]+/[a-z]+$');
DEFINE FIELD OVERWRITE revoked_at ON session TYPE option<datetime>;
-- Version 42 (spec 131): an owner looking without changing on this session:
-- every write refused but switching back, and no write drawn.
DEFINE FIELD OVERWRITE view_only ON session TYPE bool DEFAULT false;
-- Version 89 (spec 189): the company this session is working in. None until
-- somebody switches, and the person's first company is read in its place, so
-- a session written before companies existed keeps working unchanged. A portal
-- session stores the company its link was issued from (spec 199).
DEFINE FIELD OVERWRITE current_company ON session TYPE option<record<company>>;
-- Version 103: what asked for a stream's ticket — the session's id, or
-- `key:<id>` for an API key. The stream it opens ends with that one, not with
-- the last session its person holds. Only a stream
-- ticket has one; a ticket from before has none, and its stream ends at its
-- first pulse and is opened again.
DEFINE FIELD OVERWRITE opened_by ON session TYPE option<string>;

DEFINE INDEX OVERWRITE session_token_unique ON session FIELDS token_hash UNIQUE;
DEFINE INDEX OVERWRITE session_user ON session FIELDS user;

-- A one-time code sent by e-mail. Hashed like a token, because it is one.
DEFINE TABLE OVERWRITE login_code SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE code_hash ON login_code TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE user ON login_code TYPE record<app_user>;
DEFINE FIELD OVERWRITE created_at ON login_code TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON login_code TYPE datetime;
DEFINE FIELD OVERWRITE attempts ON login_code TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE used_at ON login_code TYPE option<datetime>;

DEFINE INDEX OVERWRITE login_code_user ON login_code FIELDS user;

-- A code for an address with no account yet, for a product whose door is open
-- to anybody (the company's rule on accounts, spec 014): the account is made only when the
-- code comes back, so asking makes nothing. The address is kept as the
-- workspace's pseudonym of it (`identity::pseudonym`), never as itself.
DEFINE TABLE OVERWRITE join_code SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE address ON join_code TYPE string
    ASSERT string::starts_with($value, "p_");
DEFINE FIELD OVERWRITE code_hash ON join_code TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE created_at ON join_code TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON join_code TYPE datetime;
DEFINE FIELD OVERWRITE attempts ON join_code TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE used_at ON join_code TYPE option<datetime>;

DEFINE INDEX OVERWRITE join_code_address ON join_code FIELDS address;

-- The workspace's own key for pseudonyms: what the chain writes where somebody
-- typed an address (spec 014). Made the first time it is needed, one row, never
-- shown; another workspace has another, so the same address is two strangers.
DEFINE TABLE OVERWRITE door_key SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE secret ON door_key TYPE string
    ASSERT string::len($value) = 64;

-- What the door turned away, per caller and quarter of an hour (`door.rs`).
-- The record's key is the window and an HMAC of the caller's address under a
-- secret the server never writes down and the day, never the address itself.
-- Windows gone by are cleared whenever the table is read or written, and no
-- takeout carries its rows.
DEFINE TABLE OVERWRITE door_count SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE since ON door_count TYPE datetime;
-- Nanoseconds of `since`, what `door_count_since` ranges over (ADR 0043).
DEFINE FIELD OVERWRITE since_ns ON door_count TYPE int VALUE fn::at_ns(since);
DEFINE FIELD OVERWRITE refused ON door_count TYPE int DEFAULT 0;

DEFINE INDEX OVERWRITE door_count_since ON door_count FIELDS since_ns;

-- How many letters one sender handed this hour (spec 195). The record's key
-- is the hour and an HMAC of the address, never the address. No takeout
-- carries the rows.
DEFINE TABLE OVERWRITE inbound_count SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE since ON inbound_count TYPE datetime;
DEFINE FIELD OVERWRITE sent ON inbound_count TYPE int DEFAULT 0;

-- Every call of a caller the door counts all of (spec 032): a stranger by
-- address, a guest by their pass. The same key as `door_count`: the window and
-- an HMAC, never the address. The next call clears windows gone by, and no
-- takeout carries its rows.
DEFINE TABLE OVERWRITE call_count SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE since ON call_count TYPE datetime;
DEFINE FIELD OVERWRITE since_ns ON call_count TYPE int VALUE fn::at_ns(since);
DEFINE FIELD OVERWRITE calls ON call_count TYPE int DEFAULT 0;

DEFINE INDEX OVERWRITE call_count_since ON call_count FIELDS since_ns;

-- The model a workspace's agent talks to (spec 033): a local one the server's
-- operator named, or a cloud provider at an https address. Never its key,
-- which lives below, apart. One row, 'the'.
DEFINE TABLE OVERWRITE agent_model SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE place ON agent_model TYPE string ASSERT $value IN ["local", "cloud"];
DEFINE FIELD OVERWRITE shape ON agent_model TYPE string ASSERT $value IN ["openai", "anthropic"];
DEFINE FIELD OVERWRITE endpoint ON agent_model TYPE string;
DEFINE FIELD OVERWRITE model ON agent_model TYPE string;
-- How much it is shown (ADR 0007): blind is the default.
DEFINE FIELD OVERWRITE level ON agent_model TYPE string DEFAULT "blind"
    ASSERT $value IN ["blind", "masked", "full"];
-- The owner's word that a cloud model may be shown records whole.
DEFINE FIELD OVERWRITE consent ON agent_model TYPE option<object>;
DEFINE FIELD OVERWRITE consent.by ON agent_model TYPE string;
DEFINE FIELD OVERWRITE consent.at ON agent_model TYPE datetime;
DEFINE FIELD OVERWRITE consent.wording ON agent_model TYPE string;
DEFINE FIELD OVERWRITE version ON agent_model TYPE int DEFAULT 1;
-- Full on a cloud model only with the owner's consent, whoever writes.
DEFINE EVENT OVERWRITE agent_model_full_needs_consent ON TABLE agent_model
    WHEN $event IN ["CREATE", "UPDATE"]
    THEN {
        IF $after.place = "cloud" AND $after.level = "full" AND $after.consent = NONE {
            THROW '{"code":"agents.needs_consent","field":"level"}'
        };
    };

-- The company model's counts (spec 148): how many asks, tokens each way and
-- refusals by a limit, a workspace a day, a person an hour. Shape only: no
-- words, no person in clear, and no takeout carries them.
DEFINE TABLE OVERWRITE company_model_usage SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE day ON company_model_usage TYPE string READONLY;
DEFINE FIELD OVERWRITE hour ON company_model_usage TYPE string READONLY;
DEFINE FIELD OVERWRITE person ON company_model_usage TYPE string READONLY;
DEFINE FIELD OVERWRITE asks ON company_model_usage TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE tokens_in ON company_model_usage TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE tokens_out ON company_model_usage TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE refusals ON company_model_usage TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE company_model_usage_day ON company_model_usage FIELDS day, person;
DEFINE INDEX OVERWRITE company_model_usage_hour ON company_model_usage FIELDS day, hour, person;

-- The leak guard's refusals (spec 148, part H): the shape of what was found
-- and the day, never the value. A workspace's own count, read by the company
-- console through the door; no takeout carries it.
DEFINE TABLE OVERWRITE agent_incident SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE kind ON agent_incident TYPE string
    ASSERT $value = 'tool_value' OR $value = 'name' OR string::starts_with($value, 'pattern:');
DEFINE FIELD OVERWRITE tool ON agent_incident TYPE option<string>;
DEFINE FIELD OVERWRITE day ON agent_incident TYPE string;
DEFINE INDEX OVERWRITE agent_incident_day ON agent_incident FIELDS day, kind;

-- A person's conversations with the assistant (spec 095): theirs alone,
-- kept for the workspace's days (ninety unless the owner says), and gone with
-- the person. Its turns are the person's words and the model's last words;
-- the steps a turn took by action and outcome, never what a tool answered,
-- so no record's values outlive the record's own erasure here; the version
-- of the workspace's instructions it ran under; and what the model was shown
-- then (its level and which model), so its words go back only to a model
-- shown as much.
DEFINE TABLE OVERWRITE agent_conversation SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON agent_conversation TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE title ON agent_conversation TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE created_at ON agent_conversation TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE last_at ON agent_conversation TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE agent_conversation_person ON agent_conversation FIELDS person, last_at;

DEFINE TABLE OVERWRITE agent_turn SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE conversation ON agent_turn TYPE record<agent_conversation> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE speaker ON agent_turn TYPE string READONLY ASSERT $value IN ["person", "model"];
DEFINE FIELD OVERWRITE words ON agent_turn TYPE string READONLY;
DEFINE FIELD OVERWRITE tool_steps ON agent_turn TYPE array DEFAULT [] READONLY;
DEFINE FIELD OVERWRITE tool_steps.* ON agent_turn TYPE object;
DEFINE FIELD OVERWRITE tool_steps.*.company ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE tool_steps.*.action ON agent_turn TYPE string;
DEFINE FIELD OVERWRITE tool_steps.*.outcome ON agent_turn TYPE string;
DEFINE FIELD OVERWRITE tool_steps.*.code ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE tool_steps.*.kind ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE tool_steps.*.record ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE instructions ON agent_turn TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE shown ON agent_turn TYPE option<string> READONLY;
-- The words the model was sent, and the whole record of the ask (spec 148,
-- part F). Not READONLY: the nightly sweep clears them after thirty days
-- while the conversation itself is kept longer.
DEFINE FIELD OVERWRITE sent ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE sent_record ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE at ON agent_turn TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE agent_turn_conversation ON agent_turn FIELDS conversation, at;

-- What the assistant remembers of a person between conversations (spec 095):
-- items the person sees in a list and deletes one by one.
DEFINE TABLE OVERWRITE agent_memory SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON agent_memory TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE text ON agent_memory TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE at ON agent_memory TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE agent_memory_person ON agent_memory FIELDS person;

-- The workspace's own instructions to the assistant, the owner's, every
-- version kept (spec 095): added after the product's own, never instead.
DEFINE TABLE OVERWRITE agent_instructions SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE number ON agent_instructions TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE text ON agent_instructions TYPE string READONLY
    ASSERT string::len($value) <= 4000;
DEFINE FIELD OVERWRITE by ON agent_instructions TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON agent_instructions TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE agent_instructions_number ON agent_instructions FIELDS number UNIQUE;

-- How many days a conversation is kept, the owner's (spec 095): one row,
-- 'the'; ninety where there is none.
DEFINE TABLE OVERWRITE agent_keeping SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE days ON agent_keeping TYPE int ASSERT $value >= 1 AND $value <= 3650;

-- A cloud provider's key, sealed under the server's key, whose id is kept to
-- tell a key this server can open from one sealed elsewhere. No takeout
-- carries these rows (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE agent_key SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE sealed ON agent_key TYPE string;
DEFINE FIELD OVERWRITE key_id ON agent_key TYPE string;
DEFINE FIELD OVERWRITE set_at ON agent_key TYPE datetime;

-- A person's rights lent to an agent (spec 033, ADR 0013): a set a module
-- names, for so many calls an hour, until a day. Taken back, the row stays
-- and says when, so "what had I lent, and when did I take it back" has an
-- answer.
DEFINE TABLE OVERWRITE lending SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE person ON lending TYPE string;
DEFINE FIELD OVERWRITE rights ON lending TYPE string;
DEFINE FIELD OVERWRITE rate ON lending TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE lent_at ON lending TYPE datetime;
DEFINE FIELD OVERWRITE until ON lending TYPE datetime;
DEFINE FIELD OVERWRITE taken_back_at ON lending TYPE option<datetime>;

DEFINE INDEX OVERWRITE lending_person ON lending FIELDS person, rights;

-- A person's slot for one set: the lending of it that holds, if one does.
-- Every lending of the set is written through it, so two at once collide
-- here rather than both making one (write skew, ADR 0014).
DEFINE TABLE OVERWRITE lending_slot SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE current ON lending_slot TYPE string;
DEFINE FIELD OVERWRITE at ON lending_slot TYPE datetime;

-- How many calls a lending spent in one hour: a row per lending and hour.
-- Counts, never what was called; no takeout carries them (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE lending_use SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE lending ON lending_use TYPE string;
DEFINE FIELD OVERWRITE hour ON lending_use TYPE datetime;
DEFINE FIELD OVERWRITE calls ON lending_use TYPE int DEFAULT 0;

-- A write's retry key (spec 032): the same key from the same caller within a
-- day lands once. The record's key is a digest of the caller and the key; it
-- keeps the action, when, and the id the first call wrote — never the request
-- or the answer. Rows a day old are cleared by the next key.
DEFINE TABLE OVERWRITE retry_key SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE action ON retry_key TYPE string;
DEFINE FIELD OVERWRITE at ON retry_key TYPE datetime;
DEFINE FIELD OVERWRITE at_ns ON retry_key TYPE int VALUE fn::at_ns(at);
DEFINE FIELD OVERWRITE done ON retry_key TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE approval ON retry_key TYPE option<string>;
DEFINE FIELD OVERWRITE written ON retry_key TYPE option<string>;
-- The approver's receipt, distinct from the request the original writer awaits.
DEFINE FIELD OVERWRITE decision ON retry_key TYPE option<object> FLEXIBLE PERMISSIONS NONE;

DEFINE INDEX OVERWRITE retry_key_at ON retry_key FIELDS at_ns;

-- The audit chain: what was done, by whom, and in what order.
--
-- Append-only in the database rather than by agreement, and hash-linked so that
-- removing or editing an entry is visible rather than silent. The previous
-- system wrote audit rows from 12 places and none of them were linked: an entry
-- could be deleted and nothing would ever say so.
DEFINE TABLE OVERWRITE audit SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE seq ON audit TYPE int READONLY;
DEFINE FIELD OVERWRITE at ON audit TYPE datetime DEFAULT time::now() READONLY;
-- Who is answerable. An agent is never an actor of its own: it carries the
-- session of the person it acts for, and `kind` says that it was an agent.
DEFINE FIELD OVERWRITE actor ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE actor_email ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE kind ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE action ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE tenant ON audit TYPE string READONLY;
-- What was asked, what it looked like before, and what it looked like after.
-- Flexible on purpose: an audit row that only fits the shapes we thought of
-- today is an audit row that stops being written tomorrow.
DEFINE FIELD OVERWRITE input ON audit TYPE option<object> FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE before ON audit TYPE option<object> FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE after ON audit TYPE option<object> FLEXIBLE READONLY;
-- Which record an entry is about, when the action names one (spec 008): the
-- kind of record and its id, both, because an id alone is ambiguous across
-- kinds. Covered by the hash when present; entries from before carry neither.
DEFINE FIELD OVERWRITE subject_kind ON audit TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE subject_id ON audit TYPE option<string> READONLY;
-- The lending an agent spent on the entry (spec 033, ADR 0013); in the hash
-- only when there is one.
DEFINE FIELD OVERWRITE lending ON audit TYPE option<string> READONLY;
-- The connector an agent called through, when it reached this workspace from
-- outside (spec 036); in the hash only when there is one.
DEFINE FIELD OVERWRITE connector ON audit TYPE option<string> READONLY;
-- The owner a delegation was held for (spec 149): the actor is the manager,
-- and this is that owner's account id. Hashed only when present. Rows written
-- before carry none.
DEFINE FIELD OVERWRITE acting_for ON audit TYPE option<string> READONLY;
-- Who asked for a write that ran as somebody else (version 119): account ids,
-- the first to ask first. Hashed only when present.
DEFINE FIELD OVERWRITE asked_by ON audit TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE prev_hash ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE hash ON audit TYPE string
    ASSERT string::len($value) = 64
    READONLY;

DEFINE INDEX OVERWRITE audit_seq_unique ON audit FIELDS seq UNIQUE;
DEFINE INDEX OVERWRITE audit_action ON audit FIELDS action;
-- A record's history is asked for by kind and id, newest first.
DEFINE INDEX OVERWRITE audit_subject ON audit FIELDS subject_kind, subject_id;

-- There is deliberately no SEQUENCE here. A sequence would hand two servers the
-- numbers 5 and 6 while both still saw 4 as the newest entry, and both would
-- link back to it: two chains, one table. The unique index below is what makes
-- the race visible, and the writer reads the head again and tries once more.

-- The table takes entries and gives none back. READONLY fields already refuse
-- a change field by field; this refuses the whole shape of the idea, including
-- a delete, and says so in the product's own error language.
DEFINE EVENT OVERWRITE audit_is_append_only ON TABLE audit
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"audit.append_only"}' };

-- A write the door has let in and the chain has not yet recorded (ADR 0011).
--
-- A handler writes in transactions of its own, so the change and its entry
-- cannot be one. This row is written before the handler runs, and the entry and
-- the end of this row are one transaction. A call that stops in between leaves
-- the row, and the chain takes it in as a write that began and was not seen to
-- end. It holds who, which action and which fields were sent, never their
-- values: nothing personal is known yet when it is written.
DEFINE TABLE OVERWRITE audit_open SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE at ON audit_open TYPE datetime;
DEFINE FIELD OVERWRITE actor ON audit_open TYPE string;
DEFINE FIELD OVERWRITE kind ON audit_open TYPE string;
DEFINE FIELD OVERWRITE action ON audit_open TYPE string;
DEFINE FIELD OVERWRITE tenant ON audit_open TYPE string;
DEFINE FIELD OVERWRITE input ON audit_open TYPE option<object> FLEXIBLE;
DEFINE FIELD OVERWRITE subject_kind ON audit_open TYPE option<string>;
DEFINE FIELD OVERWRITE subject_id ON audit_open TYPE option<string>;
DEFINE FIELD OVERWRITE lending ON audit_open TYPE option<string>;
DEFINE FIELD OVERWRITE connector ON audit_open TYPE option<string>;
DEFINE FIELD OVERWRITE acting_for ON audit_open TYPE option<string>;
DEFINE FIELD OVERWRITE asked_by ON audit_open TYPE option<array<string>>;

DEFINE INDEX OVERWRITE audit_open_at ON audit_open FIELDS at;

-- Numbers people read out loud: invoice numbers, sample codes, job references.
--
-- One row per series, and the number is taken by a single statement, so two
-- requests arriving together take two different numbers rather than the same
-- one twice. The previous system counted rows to find the next number, which is
-- correct exactly until two people click at once.
DEFINE TABLE OVERWRITE number_series SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE key ON number_series TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE prefix ON number_series TYPE string DEFAULT "";
DEFINE FIELD OVERWRITE padding ON number_series TYPE int
    ASSERT $value >= 0 AND $value <= 12
    DEFAULT 6;
-- When the count starts again: never, at the turn of the year, or each month.
DEFINE FIELD OVERWRITE reset ON number_series TYPE string
    ASSERT $value IN ["never", "yearly", "monthly"]
    DEFAULT "never";
-- Whether the period appears in the number itself: INV-2026-000001.
DEFINE FIELD OVERWRITE show_period ON number_series TYPE bool DEFAULT false;
-- The period the count belongs to, as the product wrote it.
DEFINE FIELD OVERWRITE period ON number_series TYPE string DEFAULT "";
DEFINE FIELD OVERWRITE next ON number_series TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE updated_at ON number_series TYPE datetime
    DEFAULT time::now()
    VALUE time::now();

DEFINE INDEX OVERWRITE number_series_key ON number_series FIELDS key UNIQUE;

-- Work that runs without anybody clicking.
--
-- A job is an action on a schedule, so there is no second way to run work: the
-- same registry, the same permission check, the same audit entry, with the
-- machine named as the actor. The lock is a record rather than a process-local
-- mutex, because two servers behind one address is the ordinary case and each
-- of them has its own memory.
DEFINE TABLE OVERWRITE job SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE key ON job TYPE string ASSERT string::len($value) > 0;
-- The action to call and what to pass it. A job that names an action nobody
-- wrote fails loudly on its first run rather than silently for ever.
DEFINE FIELD OVERWRITE action ON job TYPE string;
DEFINE FIELD OVERWRITE input ON job TYPE option<object> FLEXIBLE;
DEFINE FIELD OVERWRITE enabled ON job TYPE bool DEFAULT true;

-- How often: every so many seconds, or at a time of day in the tenant's own
-- timezone. "Daily at eight" means eight where the tenant is.
DEFINE FIELD OVERWRITE schedule ON job TYPE string
    ASSERT $value IN ["every", "daily", "manual"]
    DEFAULT "manual";
DEFINE FIELD OVERWRITE every_seconds ON job TYPE option<int>;
DEFINE FIELD OVERWRITE at_hour ON job TYPE option<int>;
DEFINE FIELD OVERWRITE at_minute ON job TYPE option<int>;

-- A manual press while a run holds the lease belongs to the next run.
DEFINE FIELD OVERWRITE asked_by ON job TYPE option<array<string>>;
DEFINE FIELD OVERWRITE running_askers ON job TYPE option<array<string>>;
DEFINE FIELD OVERWRITE next_run_at ON job TYPE option<datetime>;
DEFINE FIELD OVERWRITE next_run_ns ON job TYPE option<int> VALUE fn::at_ns(next_run_at);
DEFINE FIELD OVERWRITE last_run_at ON job TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON job TYPE option<string>;
DEFINE FIELD OVERWRITE runs ON job TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE failures ON job TYPE int DEFAULT 0;

-- The lock. `locked_until` is a lease rather than a flag: a server that dies
-- holding a job does not hold it for ever, and nobody has to clear it by hand.
DEFINE FIELD OVERWRITE locked_by ON job TYPE option<string>;
DEFINE FIELD OVERWRITE locked_until ON job TYPE option<datetime>;

DEFINE INDEX OVERWRITE job_key_unique ON job FIELDS key UNIQUE;
DEFINE INDEX OVERWRITE job_due ON job FIELDS next_run_ns;

-- Things a person should be told about.
--
-- A bell that fills by itself. The client is told over a stream rather than
-- asking every minute: the previous system polled every sixty seconds, had a
-- webhook registration form that never fired, and had no realtime transport
-- anywhere in its tree.
DEFINE TABLE OVERWRITE notification SCHEMAFULL PERMISSIONS NONE;

-- Who it is for. A person by id, or everybody holding a role.
DEFINE FIELD OVERWRITE user ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE role ON notification TYPE option<string>;
-- What to say, as a code and its parameters. Never a sentence: the client
-- turns it into words in the language the person reads.
DEFINE FIELD OVERWRITE code ON notification TYPE string;
DEFINE FIELD OVERWRITE params ON notification TYPE option<object> FLEXIBLE;
DEFINE FIELD OVERWRITE level ON notification TYPE string
    ASSERT $value IN ["info", "warning", "danger"]
    DEFAULT "info";
-- Where it points, as a screen name, so the bell can take somebody somewhere.
DEFINE FIELD OVERWRITE link ON notification TYPE option<string>;
-- What raised it, when a rule did.
DEFINE FIELD OVERWRITE rule ON notification TYPE option<string>;
-- What it is about, so the same alert about the same thing is raised once.
DEFINE FIELD OVERWRITE about ON notification TYPE option<string>;
-- Who did what it says, by account, when a person's act raised it rather than
-- a rule: the bell shows it, and so do the Messages of the person it is for.
DEFINE FIELD OVERWRITE sender ON notification TYPE option<string>;
-- The company it is about, by id: a notice to a role is read by those of the
-- role who are in it. With none it is read by everybody holding the role.
DEFINE FIELD OVERWRITE company ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON notification TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE FIELD OVERWRITE read_at ON notification TYPE option<datetime>;

DEFINE INDEX OVERWRITE notification_user ON notification FIELDS user;
DEFINE INDEX OVERWRITE notification_once ON notification FIELDS rule, about UNIQUE;

-- The rules that raise them.
--
-- Rows, not code. The previous system had nineteen blocks of SQL written into
-- its source, so changing a threshold meant a release. A rule here is a query
-- that returns rows and a code to say about each one; an owner can add, change
-- or switch one off without anybody rebuilding anything.
DEFINE TABLE OVERWRITE alert_rule SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD OVERWRITE key ON alert_rule TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON alert_rule TYPE string;
-- A read that returns rows. Each row becomes one notification, and the row's
-- own fields fill the parameters of the message.
DEFINE FIELD OVERWRITE query ON alert_rule TYPE string
    ASSERT string::starts_with(string::uppercase(string::trim($value)), "SELECT")
       AND !string::contains($value, ";");
DEFINE FIELD OVERWRITE code ON alert_rule TYPE string;
DEFINE FIELD OVERWRITE level ON alert_rule TYPE string
    ASSERT $value IN ["info", "warning", "danger"]
    DEFAULT "warning";
DEFINE FIELD OVERWRITE role ON alert_rule TYPE option<string>;
DEFINE FIELD OVERWRITE link ON alert_rule TYPE option<string>;
DEFINE FIELD OVERWRITE enabled ON alert_rule TYPE bool DEFAULT true;
-- Who wrote it (spec 189). None is a workspace rule: the alert reader is
-- given every company, because a module's overdue sweep is about the whole
-- workspace. A person is named, and the reader carries only their companies.
-- A rule from before this field has none, and stays a workspace rule.
DEFINE FIELD OVERWRITE author ON alert_rule TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON alert_rule TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON alert_rule TYPE datetime
    DEFAULT time::now()
    VALUE time::now();

DEFINE INDEX OVERWRITE alert_rule_key_unique ON alert_rule FIELDS key UNIQUE;

-- Files, and the rows that remember them.
--
-- The bytes live in a store (a folder, or a bucket); the row says what they
-- are, what they belong to and how long they have to be kept. A tenant's
-- export carries both, and deleting a tenant takes both, or neither promise is
-- true.
DEFINE TABLE OVERWRITE attachment SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;

DEFINE FIELD OVERWRITE key ON attachment TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON attachment TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE content_type ON attachment TYPE string DEFAULT "application/octet-stream";
DEFINE FIELD OVERWRITE size ON attachment TYPE int ASSERT $value >= 0;
-- What was written, so that what is read back can be checked against it.
DEFINE FIELD OVERWRITE checksum ON attachment TYPE string
    ASSERT string::len($value) = 64;
-- Words read out of a spreadsheet, a word document, an open document or a
-- PDF, so a search can find the file by what it says. At most 8000
-- characters; a file past the size or time limit keeps none (extract.rs).
DEFINE FIELD OVERWRITE words ON attachment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 8000;
DEFINE INDEX OVERWRITE attachment_words_search ON attachment FIELDS words
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE FIELD OVERWRITE about ON attachment TYPE option<string>;
-- How long it has to be kept (ADR 0007). A laboratory report is not a profile
-- picture, and the answer belongs to the file rather than to whoever is
-- clearing space in a hurry.
DEFINE FIELD OVERWRITE retention ON attachment TYPE string
    ASSERT $value IN ["ordinary", "regulated", "scratch"]
    DEFAULT "ordinary";
-- The module permission a session also needs to open this file. None leaves
-- the ordinary files.read rule unchanged.
DEFINE FIELD OVERWRITE read_permission ON attachment TYPE option<string> DEFAULT NONE;
DEFINE FIELD OVERWRITE created_at ON attachment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE created_by ON attachment TYPE string READONLY;
-- The company the file belongs to (spec 189; the security review of
-- 2026-11-27). The company of the record it is about, when that record is
-- company-tagged; otherwise the company the uploader was working in. Told what
-- it is about later, a file moves to that record's company. A row from before
-- this field is given one by the upgrade (files::assign_companies); a row that
-- still has none reads as company:the.
DEFINE FIELD OVERWRITE company ON attachment TYPE option<record<company>>
    DEFAULT type::record('company', 'the');

DEFINE INDEX OVERWRITE attachment_about ON attachment FIELDS about;
DEFINE INDEX OVERWRITE attachment_key_unique ON attachment FIELDS key UNIQUE;

-- How this workspace's printed pages look, and for now that is one thing: its
-- own logo.
--
-- One row, at a fixed id, so that "the workspace's logo" is a lookup and never
-- a search that can return two answers. The logo itself is an attachment like
-- any other — kept in this workspace's own file store, with its own retention —
-- and what is held here is the link to it.
DEFINE TABLE OVERWRITE branding SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE logo ON branding TYPE option<record<attachment>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE updated_at ON branding TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE updated_by ON branding TYPE option<string>;

-- Something that happened, waiting for whoever cares.
--
-- Defined here rather than by the code that writes to it. It used to be created
-- lazily by `publish`, and that left one door open: `event::statement()` goes
-- inside a module's own transaction and so cannot define anything first, and a
-- module following the contract on a workspace that had never published created
-- `_outbox` implicitly — which SurrealDB does **schemaless**. `IF NOT EXISTS`
-- then skipped it for ever and `FLEXIBLE` is illegal on a schemaless table, so
-- every later call failed and nothing in the product could repair it. An
-- infrastructure table belongs with the other infrastructure tables, made by the
-- migration, before anything can write to it.
DEFINE TABLE OVERWRITE _outbox SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE approval_chain ON _outbox TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE triggered_by ON _outbox TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE unknown_origin ON _outbox TYPE option<bool> READONLY;

-- `<module>.<what_happened>`, in the past tense: `stock.received`.
DEFINE FIELD OVERWRITE name ON _outbox TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE payload ON _outbox TYPE object FLEXIBLE;
DEFINE FIELD OVERWRITE at ON _outbox TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE attempts ON _outbox TYPE int DEFAULT 0;

-- Which subscribers have already had this one, by name.
--
-- Delivery used to be recorded per event, so one failing subscriber meant the
-- whole event was retried and every subscriber that had already succeeded was
-- asked again — five times, before the event was set aside. With a ledger
-- posting and a mail on one receipt, a mail server being down posted the
-- receipt five times. Nothing in the contract told a subscriber it had to be
-- idempotent, and money is the first thing this will carry.
DEFINE FIELD OVERWRITE delivered ON _outbox TYPE array<string> DEFAULT [];

DEFINE FIELD OVERWRITE delivered_at ON _outbox TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON _outbox TYPE option<string>;
-- How many script runs already sit behind this event (spec 136).
-- The raising call's accounts, including its actor when an account.
DEFINE FIELD OVERWRITE asked_by ON _outbox TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE script_depth ON _outbox TYPE int DEFAULT 0;

-- Who is delivering this event right now, and until when.
--
-- A lease rather than a flag, for the reason the `job` table gives: a server
-- that dies holding an event does not hold it for ever and nobody has to clear
-- it by hand. Without one, two drains running at once both selected the same
-- waiting rows and both delivered them — and `events.drain` is a registered
-- action, so a second drain needs no second server: an owner or an agent can
-- call it while the scheduled one is mid-pass.
DEFINE FIELD OVERWRITE claimed_by ON _outbox TYPE option<string>;
DEFINE FIELD OVERWRITE claimed_until ON _outbox TYPE option<datetime>;

DEFINE INDEX OVERWRITE outbox_waiting ON _outbox FIELDS delivered_at, at;

-- Folding a code so that two spellings of it are one code.
--
-- A function, so that there is exactly one answer to "what is this code's
-- key". A column computes it in its `VALUE` clause and a query asks with it, and
-- the two cannot drift: written out in both places, they did — the schema
-- folded the Turkish I and the scan that looked the row up did not, so a product
-- stored under one key was searched for under another and simply was not found.
--
-- What it does, and why each part:
--
-- * `string::lowercase` follows the rules of English, where there is one I.
--   Turkish has two, and lowercasing the dotted capital produces a plain `i`
--   and a **combining dot above** — a second character nobody typed. So the two
--   spellings of a capitalised Turkish code came out as two different keys.
-- * Mapping the two Turkish I's to the plain letters first gives one key per
--   spelling. It also folds together two codes that differ only by a dot, which
--   is deliberate: a code is a code, and refusing a near-duplicate is the safe
--   direction.
--
-- turkish-on-purpose: the dotted and dotless I are the rule this function is,
-- not a label somebody forgot to translate. Written in English it would fold
-- nothing.
--
-- What it deliberately does **not** do is normalise. Unicode can spell an
-- accented letter as one character or as a letter and a combining mark, and
-- SurrealDB has no `nfc` function — measured on 3.2.4. A column that must not
-- accept both spellings refuses the second by name; see `product` for the shape.
--
-- An instant as nanoseconds since 1970. A datetime index stores the text and
-- drops trailing zeros, so a whole millisecond sorts after a later instant in
-- that same millisecond and a range misses it (ADR 0043, measured on
-- surrealdb 3.3.4). An integer key keeps time order. None stays none:
-- `time::nano` with no argument means now.
DEFINE FUNCTION OVERWRITE fn::at_ns($at: option<datetime>) -> option<int> {
    IF $at = NONE { RETURN NONE };
    RETURN time::nano($at);
};
DEFINE FUNCTION OVERWRITE fn::fold_key($text: string) -> string {
    RETURN string::lowercase(string::replace(string::replace($text, 'İ', 'I'), 'ı', 'i'));
};

-- What a whole name is looked up by (issue 342). Two names a person would call
-- the same, in any of the product's languages, have one key; two different
-- names may share one, so whoever asks compares the names it is given.
--
-- turkish-on-purpose: the two Turkish I's are folded as fn::fold_key folds them.
-- An i with a combining dot is what English rules make of the dotted capital,
-- so it is an i here. The final sigma is a sigma. Runs of spaces are one.
--
-- An empty key says that the name cannot be told by a key: it may have a
-- second spelling in Unicode (a letter and a mark for one accented letter),
-- and the database has no `nfc` to make the two one. The ranges cover every
-- character that a composed text can lack or that composes with the one
-- before it, marks newer than the database's own Unicode tables included;
-- `the_database_and_rust_make_one_key` reads them all. A search by
-- key always asks for the empty one too (`names::NAMED`).
--
-- Never call this in a condition: the planner then reads the whole table
-- (measured on surrealdb 4.1.4). Compare the column with `names::key`.
DEFINE FUNCTION OVERWRITE fn::name_key($name: string) -> string {
    LET $plain = string::replace($name, 'i\u{307}', 'i');
    IF string::matches($plain, '[\\p{M}\\x{340}-\\x{345}\\x{374}\\x{37E}\\x{387}\\x{5C8}-\\x{5C9}\\x{1ACF}-\\x{1AF0}\\x{10ECB}-\\x{10ECF}\\x{10EF0}-\\x{10EFB}\\x{16D67}\\x{1D127}-\\x{1D128}\\x{1D250}-\\x{1D252}\\x{1D25B}-\\x{1D25C}\\x{1D25F}\\x{1D280}-\\x{1D281}\\x{1E6E3}\\x{1E6E6}\\x{1E6EE}-\\x{1E6EF}\\x{1E6F5}\\x{958}-\\x{95F}\\x{9DC}-\\x{9DF}\\x{A33}\\x{A36}\\x{A59}-\\x{A5E}\\x{B5C}\\x{B5D}\\x{F43}-\\x{F69}\\x{1160}-\\x{11FF}\\x{1F00}-\\x{1FFF}\\x{2000}\\x{2001}\\x{2126}\\x{212A}\\x{212B}\\x{2329}\\x{232A}\\x{2ADC}\\x{F900}-\\x{FAFF}\\x{FB1D}-\\x{FB4F}\\x{1D15E}-\\x{1D1C0}\\x{2F800}-\\x{2FA1F}]') {
        RETURN '';
    };
    RETURN string::replace(array::join(string::words(fn::fold_key($plain)), ' '), '\u{3C2}', '\u{3C3}');
};

-- Who a row names as having acted, as a person reads it (spec 029). A row
-- keeps the account's id, never its address, so deleting the account leaves
-- nothing that ties the id back to one; the address is the account's own,
-- read when the row is. A deleted account shows the placeholder its deletion
-- left (`deleted-…@deleted.invalid`). Whatever is not an account — the
-- machine, a customer's address in the portal, a row written before — shows
-- as it was written.
DEFINE FUNCTION OVERWRITE fn::who($id: option<string>) -> option<string> {
    IF $id = NONE { RETURN NONE };
    RETURN type::record('app_user', $id).email ?? $id;
};

-- The same for a link to an account on a row, as its screen reads it: a row
-- something other than a person wrote is linked to an id no account has, and
-- its address is then nothing, which a screen's text may not be. The machine,
-- whoever runs the server (from their console too), a script, a dealer's or a customer's own door have a name each, a code the
-- screen says in words. A link to none, and to an id that is no account and
-- none of these, is nothing.
DEFINE FUNCTION OVERWRITE fn::named($link: option<record<app_user>>) -> option<string> {
    IF $link = NONE { RETURN NONE };
    LET $email = $link.email;
    IF $email != NONE { RETURN $email };
    LET $id = <string> record::id($link);
    RETURN IF $id = 'system' { 'identity.the_machine' }
        ELSE IF $id = 'operator' OR string::starts_with($id, 'console:') { 'identity.the_operator' }
        ELSE IF string::starts_with($id, 'script:') { 'identity.a_script' }
        ELSE IF string::starts_with($id, 'dealer:') { 'identity.a_dealer' }
        ELSE IF $id = 'public' OR string::starts_with($id, 'portal:')
            OR string::starts_with($id, 'guest:') { 'identity.a_visitor' }
        ELSE { NONE };
};

-- Money as a document works it out (spec 026): an amount rounded half up — away
-- from nought — to a currency's places, as `money::Rounding::HalfUp` does, and
-- a line's gross: its net, the quantity times the price less its discount, at
-- those places, and the VAT on that net at the same places, the arithmetic
-- every document's screen draws (`sales`' `line_amounts`). A rule a module
-- keeps about what is owed, or an alert that asks it, reads it here: a module
-- defines no function of its own (contract rule 10), and two copies of one sum
-- are two answers. `invoice`'s `the_database_and_the_screen_agree` holds the
-- two together.
DEFINE FUNCTION OVERWRITE fn::money_half_up($value: decimal, $places: int) -> decimal {
    LET $scale = [1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec;
    LET $away = math::floor(math::abs($value) * $scale + 0.5dec) / $scale;
    RETURN IF $value < 0dec THEN 0dec - $away ELSE $away END;
};
-- A line's VAT alone, the second step of the gross: the rounded net times the
-- rate, half up at the same places. Withholding (spec 163) is a fraction of
-- this, rounded again the same way, so the screen and the amount owed cannot
-- disagree about one minor unit.
DEFINE FUNCTION OVERWRITE fn::money_line_vat($qty: decimal, $price: decimal, $discount: decimal, $rate: decimal, $places: int) -> decimal {
    LET $net = fn::money_half_up($qty * $price * ((100dec - $discount) / 100dec), $places);
    RETURN fn::money_half_up($net * $rate / 100dec, $places);
};
DEFINE FUNCTION OVERWRITE fn::money_line_gross($qty: decimal, $price: decimal, $discount: decimal, $rate: decimal, $places: int) -> decimal {
    LET $net = fn::money_half_up($qty * $price * ((100dec - $discount) / 100dec), $places);
    RETURN $net + fn::money_line_vat($qty, $price, $discount, $rate, $places);
};
-- The VAT a customer withholds on one line. A fraction of nought withholds
-- nothing. Whether the tax authority rounds withholding by another rule is
-- unverified; this is the rounding the invoice already uses for VAT.
DEFINE FUNCTION OVERWRITE fn::money_line_withheld($qty: decimal, $price: decimal, $discount: decimal, $rate: decimal, $fraction: decimal, $places: int) -> decimal {
    IF $fraction = 0dec {
        RETURN 0dec;
    };
    RETURN fn::money_half_up(fn::money_line_vat($qty, $price, $discount, $rate, $places) * $fraction, $places);
};

-- Text on its way into a thrown refusal, escaped so that it stays text.
--
-- A rule throws its refusal as JSON — a code, a field, and the parameters the
-- words are formatted with (`docs/module-contract.md`) — and it builds that
-- JSON by joining strings, because a `THROW` has nothing else to build it with.
-- The parameters are the person's own words: a place coded `A"B`, a supplier's
-- batch number `12"`, a path with a backslash. Joined raw, the quote closes the
-- string early and the whole refusal stops being JSON; the platform then cannot
-- read the code out of it and answers `db.unexpected` with status 500. So the
-- commonest refusal in a warehouse became the one nobody could act on, for
-- every move at that place, for ever — measured on 3.2.4, and found by the
-- audit of phase 2.
--
-- Backslash first, or the backslashes this adds would be escaped again.
-- Newline, carriage return and tab because a control character is not allowed
-- raw inside a JSON string either. What it deliberately does not do is escape
-- every control character there is: SurrealDB's `string::replace` takes a
-- literal, not a pattern, so the remaining ones would be a list rather than a
-- rule. They cannot be typed into a code the way a quote can.
DEFINE FUNCTION OVERWRITE fn::json_text($text: string) -> string {
    RETURN string::replace(
        string::replace(
            string::replace(
                string::replace(
                    string::replace($text, '\\', '\\\\'),
                    '"', '\\"'),
                '\n', '\\n'),
            '\r', '\\r'),
        '\t', '\\t');
};

-- ─────────────────────────── approvals ───────────────────────────
--
-- Somebody asks; somebody else decides. The whole primitive is here rather than
-- in a module because every module that ever needs it needs the same one, and
-- the previous system proved what happens when it lives in a handler: the rule
-- that stops a person approving their own request was one `if` in one route,
-- `approval_requests.requested_by` was nullable, and `NULL == Some(anybody)` is
-- false — so a request with no named asker could be approved by the person who
-- made it. Nothing in the schema encoded the rule at all, and the one approvals
-- row in `docs/invariants.md` marked *medium* confidence is precisely this one,
-- because the old test mirrored the handler's predicate instead of calling the
-- handler. The rule was never proved end to end.
--
-- So it is in the database, where a handler cannot be gone round.

-- What has to be approved, and by whom.
--
-- A policy names a **subject** — what kind of thing is gated — and may narrow
-- that to one transition of it: `stock.adjustment` everywhere, or only
-- `counted -> posted`. Several policies may share a subject, each with its own
-- `from_amount`; the one that applies is the highest whose minimum does not
-- exceed the amount (`docs/invariants.md` 135).
DEFINE TABLE OVERWRITE approval_policy SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE subject ON approval_policy TYPE string
    ASSERT string::len($value) > 0;
-- Absent means the whole subject, whatever it is doing.
DEFINE FIELD OVERWRITE transition ON approval_policy TYPE option<string>;
-- The tier. Zero is the policy that always applies.
DEFINE FIELD OVERWRITE from_amount ON approval_policy TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
-- The roles that have to decide, in order. One step is four eyes; three is
-- phase 3's release, configured rather than rebuilt.
DEFINE FIELD OVERWRITE steps ON approval_policy TYPE array<string>
    ASSERT array::len($value) > 0;
-- Whether one person may hold two of the steps. Off means N steps need N
-- people, which is what "three distinct approvers" means and what makes a
-- three-stage release worth having.
DEFINE FIELD OVERWRITE one_person_may_repeat ON approval_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON approval_policy TYPE datetime DEFAULT time::now() READONLY;

-- One tier per subject, transition and amount (docs/invariants.md 157), over
-- `scope` rather than `transition`: a unique index over several fields holds
-- nothing where one of them is empty (measured on surrealdb 3.3.0,
-- `a_unique_index_over_an_empty_field_holds_nothing`), so two tiers for one
-- subject at one amount with no transition — which is most of them — were
-- both let in. `scope` is the transition, or '' for the whole subject, and a
-- tier written before it existed takes it on its next write (the recompute).
DEFINE FIELD OVERWRITE scope ON approval_policy TYPE string
    VALUE $this.transition ?? '';
DEFINE INDEX OVERWRITE approval_policy_subject ON approval_policy
    FIELDS subject, scope, from_amount UNIQUE;

-- The version a tier was read at (spec 009, contract rule 5). A tier was only
-- ever written by a module's seed; since spec 009 the owner adds, changes and
-- removes tiers on a screen, and two people changing one must not both win in
-- silence. A tier written before this field existed has none, and the recompute
-- at the end of this file gives it its first; the event lets that one write
-- through and no other.
DEFINE FIELD OVERWRITE version ON approval_policy TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE approval_policy_version_moves ON TABLE approval_policy
    WHEN $event = "UPDATE" AND $before.version != NONE
         AND $after.version != $before.version + 1
    THEN { THROW '{"code":"approvals.tier_stale","field":"version"}' };

-- One thing waiting to be decided.
DEFINE TABLE OVERWRITE approval_request SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE approval_chain ON approval_request TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE triggered_by ON approval_request TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE automated ON approval_request TYPE option<bool> READONLY;
DEFINE FIELD OVERWRITE unknown_origin ON approval_request TYPE option<bool> READONLY;

DEFINE FIELD OVERWRITE subject ON approval_request TYPE string
    ASSERT string::len($value) > 0;
-- The row this is about, as text, because it belongs to a module this crate
-- cannot name. A refusal and an inbox both need to say what is waiting.
DEFINE FIELD OVERWRITE about ON approval_request TYPE option<string>;
DEFINE FIELD OVERWRITE transition ON approval_request TYPE option<string>;
DEFINE FIELD OVERWRITE amount ON approval_request TYPE option<decimal>;

-- **Never `option`.** This is the legacy's hole closed at the type: there is no
-- such thing as a request whose asker was not written down, so there is no
-- value for the separation-of-duties rule below to compare against and let
-- through.
DEFINE FIELD OVERWRITE requested_by ON approval_request TYPE record<app_user>;
-- Version 119: who asked for the write this request came out of, the first to
-- ask first, as deep as it goes. Since 122 an empty list is explicit.
-- NONE is an older request which may need link recovery.
-- Version 121. A pass retains its authority. Its caller is not an additional asker.
DEFINE FIELD OVERWRITE on_delivery ON approval_request TYPE option<bool> READONLY;
-- Version 120 adds missing legacy links without unlocking the original list.
DEFINE FIELD OVERWRITE recovered_askers ON approval_request TYPE option<array<record<app_user>>>
    ASSERT $before = NONE OR $value = $before;
DEFINE FIELD OVERWRITE asked_before ON approval_request
    TYPE option<array<record<app_user>>> READONLY;

-- What happens if it is approved: an action name and what to call it with. The
-- effect runs once, inside the decision's own transaction.
DEFINE FIELD OVERWRITE action ON approval_request TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE input ON approval_request TYPE object FLEXIBLE;

DEFINE FIELD OVERWRITE state ON approval_request TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'approved', 'rejected'];
DEFINE FIELD OVERWRITE created_at ON approval_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE resolved_at ON approval_request TYPE option<datetime>;
-- Version 102: the company the request belongs to (specs 189 and 199). The
-- company of the record it is about, when that record is company-tagged;
-- otherwise the company the asker was working in. Only that company's people
-- see it and decide it. A resolved row from before has none and is never
-- decided again; one read without a company reads as company:the.
DEFINE FIELD OVERWRITE company ON approval_request TYPE option<record<company>>
    DEFAULT type::record('company', 'the');

DEFINE INDEX OVERWRITE approval_request_waiting ON approval_request FIELDS state, created_at;

-- Decided once, and kept. The decision's own transaction moves a request from
-- pending to approved or rejected and never back; a write straight to the
-- table could have put a rejected request back in somebody's inbox, or taken
-- an approved one out of the record the effect it ran is answerable to. The
-- one write let by is `ran` set once on an approved request (spec 134), with
-- nothing else of it changed.
DEFINE EVENT OVERWRITE approval_request_is_resolved_once ON TABLE approval_request
    WHEN $event = "UPDATE" AND $before.state != 'pending'
         AND NOT ($before.state = 'approved' AND $before.ran = NONE AND $after.ran != NONE
                  AND $after.state = $before.state AND $after.subject = $before.subject
                  AND $after.action = $before.action AND $after.input = $before.input
                  AND $after.requested_by = $before.requested_by
                  AND $after.company = $before.company
                  AND $after.resolved_at = $before.resolved_at)
    THEN { THROW '{"code":"approvals.already_resolved"}' };
DEFINE EVENT OVERWRITE approval_requests_are_kept ON TABLE approval_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"approvals.kept"}' };

-- Whether this request was really approved, and for this work.
--
-- A module whose rule is "only an approved request may write this" has to be
-- able to ask that question **inside the write**, and it may not ask it by
-- reading `approval_request`: that table is the platform's, and a module reads
-- no table it does not own (contract rule 10). So the platform answers it,
-- once, for every module that ever gates a write this way — the same reason
-- the approvals primitive is here at all.
--
-- The reference is what the effect wrote on the row: `$request_id`, a bare id,
-- because a module's own column is its own shape and most of them are text a
-- person typed. Absent, empty, or naming nothing is `false`; so is a request
-- that is still pending, one that was rejected, and one approved for other
-- work. An empty string is checked rather than passed on, because
-- `type::record` refuses one with an error rather than an answer, and a rule
-- that throws where it meant to say no is a 500 where it meant a refusal.
DEFINE FUNCTION OVERWRITE fn::approved_for($reference: option<string>, $action: string) -> bool {
    RETURN IF ($reference ?? NONE) = NONE { false }
      ELSE IF string::len($reference) = 0 { false }
      ELSE {
          array::len((SELECT VALUE id FROM approval_request
                      WHERE id = type::record('approval_request', $reference)
                            AND state = 'approved'
                            AND action = $action)) > 0
      };
};

-- One step of one request: a role that has to decide, and what it decided.
DEFINE TABLE OVERWRITE approval_step SCHEMAFULL PERMISSIONS FOR select FULL;

DEFINE FIELD OVERWRITE request ON approval_step TYPE record<approval_request>;
-- Where in the order. Steps are decided in turn, lowest first.
DEFINE FIELD OVERWRITE position ON approval_step TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE needs_role ON approval_step TYPE string
    ASSERT $value IN ['owner', 'manager', 'operator', 'accountant', 'staff'];

-- A decision is made by somebody who is there.
--
-- `record<app_user>` types the link and does not check it points at anything,
-- so `app_user:system` — the machine's own principal, role owner, no row
-- behind it — was a decider the type accepted. What refused it was
-- `fn::role_rank` failing to coerce NONE, which is an accident: it reads as a
-- 500, and a later `role_rank` that took an option would open the door with
-- nobody noticing. An `ASSERT` on an `option` does not run when the value is
-- NONE (ADR 0014, idiom 13), which is what makes this the right shape: absent
-- is allowed, because a step nobody has decided yet has no decider, and
-- anything present has to exist.
DEFINE FIELD OVERWRITE decided_by ON approval_step TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE decision ON approval_step TYPE option<string>
    ASSERT $value = NONE OR $value IN ['approved', 'rejected'];
DEFINE FIELD OVERWRITE reason ON approval_step TYPE option<string>;
DEFINE FIELD OVERWRITE only_decider ON approval_step TYPE option<bool>;
DEFINE FIELD OVERWRITE decided_at ON approval_step TYPE option<datetime>;
-- Whose lent authority decided it, when the decider's own did not reach (spec
-- 025): the lender, named beside the delegate, never instead of them.
DEFINE FIELD OVERWRITE on_behalf_of ON approval_step TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);

-- Version 136: the record whose own write ended this request, and what became of
-- it. Whoever may change a record may take it back, and its request ends
-- because of that: neither a refusal nor the asker's withdrawal.
DEFINE FIELD OVERWRITE taken_back ON approval_step TYPE option<record>;
DEFINE FIELD OVERWRITE taken_back_as ON approval_step TYPE option<string>
    ASSERT $value = NONE OR $value IN ['taken_back', 'cancelled'];

DEFINE INDEX OVERWRITE approval_step_order ON approval_step FIELDS request, position UNIQUE;

-- A decision is given once, and a step is kept. Nothing in the product changes
-- a decided step; this is what says so to everything else — a rejection
-- rewritten as an approval afterwards is a signature nobody gave.
DEFINE EVENT OVERWRITE approval_step_decision_is_final ON TABLE approval_step
    WHEN $event = "UPDATE" AND $before.decision != NONE
    THEN { THROW '{"code":"approvals.decision_is_final"}' };
DEFINE EVENT OVERWRITE approval_steps_are_kept ON TABLE approval_step
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"approvals.kept"}' };

-- How far a role reaches, as a number, so that "meets or exceeds" is a
-- comparison the database can make.
--
-- The previous system had this in Rust (`role_rank`) and the invariant list
-- says so in as many words: *no DB constraint enforces role rank*. So the rule
-- that a step is decided by somebody senior enough held only on the path
-- through that one function.
DEFINE FUNCTION OVERWRITE fn::role_rank($role: string) -> int {
    RETURN IF $role = 'owner' { 5 }
      ELSE IF $role = 'manager' { 4 }
      ELSE IF $role = 'operator' { 3 }
      ELSE IF $role = 'accountant' { 2 }
      ELSE IF $role = 'staff' { 1 }
      ELSE { 0 };
};

-- Whether a person belongs to a company, as `identity::companies_of` reads it:
-- by their membership, and with none written, when the workspace has one
-- company alone.
DEFINE FUNCTION OVERWRITE fn::in_company($person: record<app_user>, $company: record<company>) -> bool {
    LET $mine = (SELECT VALUE company FROM company_member WHERE user = $person);
    RETURN IF array::len($mine) > 0 { $company IN $mine }
      ELSE { array::len((SELECT VALUE id FROM company)) <= 1 };
};

-- Roles are nested. At each rank there must be at least as many people
-- at or above it as there are steps at or above it. A loan cannot add a
-- person: the lender could sign in person and both signatures are spent.
DEFINE FUNCTION OVERWRITE fn::missing_rank($people: array, $needs: array, $spent: array) -> int {
    FOR $rank IN array::sort::desc(array::distinct($needs)) {
        IF array::len(array::filter($people, |$p| $p.rank >= $rank AND $p.id NOT IN $spent))
            < array::len(array::filter($needs, |$n| $n >= $rank)) { RETURN $rank };
    };
    RETURN 0;
};

-- Identity migration supplies entitlement::PLATFORM when applying this file.
DEFINE FUNCTION OVERWRITE fn::platform_apps() -> array {
    RETURN /* PLATFORM */ [];
};

-- One snapshot per inbox read. No membership means the sole company
-- only, just as in fn::in_company. A decision takes a fresh snapshot.
DEFINE FUNCTION OVERWRITE fn::approval_roster() -> object {
    LET $companies = (SELECT VALUE id FROM company LIMIT 2);
    LET $fallback = IF array::len($companies) = 1 THEN $companies ELSE [] END;
    LET $members = (SELECT user, array::group(company) AS companies FROM company_member GROUP BY user);
    LET $by_user = object::from_entries($members.map(|$m| [record::id($m.user), $m.companies]));
    LET $people = (SELECT id, fn::role_rank(role) AS rank, email, modules,
            $by_user[record::id(id)] ?? $fallback AS companies FROM app_user
        WHERE state = 'active' AND (locked_until = NONE OR locked_until <= time::now()) ORDER BY email);
    LET $loans = (SELECT delegate AS person, lender, created_at FROM approval_delegation
        WHERE ended_at = NONE AND starts_at <= time::now() AND ends_at > time::now()
        ORDER BY created_at);
    RETURN { people: $people, loans: $loans };
};

-- A refusal can only use the viewer's own rank or a loan to them.
-- Reserve the full roster for cards that actually make the page.
DEFINE FUNCTION OVERWRITE fn::viewer_authority($roster: object, $viewer: record<app_user>) -> object {
    LET $loans = array::filter($roster.loans, |$loan| $loan.person = $viewer);
    LET $people = array::filter($roster.people, |$p| $p.id = $viewer OR $p.id IN $loans.lender);
    RETURN { people: $people, loans: $loans };
};

-- Each choice consumes a person and, when needed, the authority lent
-- to them. Keep the direct requester out even when no choice remains.
DEFINE FUNCTION OVERWRITE fn::approval_choices($company: record<company>, $action: string,
    $roles: array, $held: array, $direct: option<record<app_user>>, $behind: array, $refuse: bool, $continuing: bool, $roster: object) -> object {
    LET $needs = $roles.map(|$role| fn::role_rank($role));
    LET $later = array::slice($needs, 1);
    LET $app = string::split($action, '.')[0];
    LET $platform = $app IN fn::platform_apps();
    -- Stopping one's own work needs neither app access nor an unused signature.
    -- This personal right cannot be lent.
    LET $participants = array::union($behind, $held);
    LET $eligible = array::filter($roster.people, |$p| $company IN $p.companies AND (
        ($refuse AND $p.id IN $participants)
        OR ($p.rank > 1 AND ($platform OR $p.modules = NONE OR $app IN $p.modules)
            AND $p.id NOT IN $held)));
    -- A signer running an approved write is the next request's nominal
    -- asker. Prefer anyone else, even the first asker, before that signer.
    LET $without = array::filter($eligible, |$p| $p.id != $direct);
    LET $people = IF $refuse OR ($continuing AND fn::missing_rank($without, $needs, []) > 0)
        THEN $eligible ELSE $without END;
    -- A refusal ends the whole request. Any one outstanding role suffices.
    LET $missing = IF $refuse THEN 0 ELSE fn::missing_rank($people, $needs, []) END;
    IF $missing > 0 {
        RETURN { choices: [], missing: array::filter($roles, |$role| fn::role_rank($role) = $missing)[0] }
    };
    LET $others = array::filter($people, |$p| $p.id NOT IN $behind);
    LET $pool = IF $refuse OR fn::missing_rank($others, $needs, []) != 0 THEN $people ELSE $others END;
    LET $rank = IF $refuse THEN math::min($needs) ELSE $needs[0] END;
    LET $own = array::filter($pool, |$p| $p.rank >= $rank OR ($refuse AND $p.id IN $participants));
    LET $lower = array::filter($pool, |$p| $p.rank < $rank AND ($refuse = false OR $p.id NOT IN $participants));
    LET $loans = array::filter($roster.loans, |$loan| $loan.person IN $lower.id
        AND $loan.lender IN $own.id AND $loan.lender NOT IN $participants);
    LET $possible = array::concat($own.map(|$p| { person: $p.id }), $loans);
    IF $refuse OR array::len($later) = 0 { RETURN { choices: $possible } };
    LET $safe = array::filter($possible, |$c| fn::missing_rank($pool, $later, [$c.person, $c.lender]) = 0);
    LET $independent = array::filter($safe, |$c| $c.person NOT IN $behind);
    RETURN { choices: IF array::len($independent) > 0 THEN $independent ELSE $safe END };
};

DEFINE FUNCTION OVERWRITE fn::held_steps($r: record<approval_request>, $step: record<approval_step>) -> array {
    LET $done = (SELECT decided_by, on_behalf_of FROM approval_step
        WHERE request = $r AND id != $step AND decided_by != NONE);
    RETURN array::concat($done.decided_by, $done.on_behalf_of);
};

DEFINE FUNCTION OVERWRITE fn::behind($r: record<approval_request>) -> array {
    IF $r.automated = NONE { RETURN IF $r.on_delivery = true THEN [] ELSE [$r.requested_by] END };
    LET $prior = ($r.approval_chain ?? []).map(|$who| type::record('app_user', $who));
    RETURN IF $r.triggered_by = NONE THEN $prior
        ELSE array::union($prior, [type::record('app_user', $r.triggered_by)]) END;
};

-- A later request inherits earlier askers and signatures, independently
-- of the wider list that credits rule authors and script setup.
DEFINE FUNCTION OVERWRITE fn::prior_signers($r: record<approval_request>) -> array {
    RETURN SELECT VALUE decided_by FROM approval_step
        WHERE request = $r AND decision = 'approved' ORDER BY position;
};

DEFINE FUNCTION OVERWRITE fn::approval_chain($r: record<approval_request>) -> array {
    RETURN array::union(fn::behind($r), fn::prior_signers($r)).map(|$p| record::id($p));
};

-- Accepting one's own proposal or loading one's own import is still
-- a direct request. The exception needs another participant in the chain.
DEFINE FUNCTION OVERWRITE fn::continuing_approval($person: string, $chain: array) -> bool {
    RETURN $person IN $chain AND array::len(array::distinct($chain)) > 1;
};

DEFINE FUNCTION OVERWRITE fn::step_choices($r: record<approval_request>, $step: record<approval_step>, $refuse: bool, $roster: object) -> object {
    -- A decision event sees the row after the write. Include that step in
    -- the work still to do and omit it from signatures already spent.
    LET $open = (SELECT id, needs_role, position FROM approval_step
        WHERE request = $r AND (decision = NONE OR id = $step) ORDER BY position);
    IF $open[0].id != $step { RETURN { choices: [] } };
    LET $direct = IF $r.automated = true OR $r.on_delivery = true THEN NONE ELSE $r.requested_by END;
    RETURN fn::approval_choices($r.company ?? company:the, $r.action, $open.needs_role,
        fn::held_steps($r, $step), $direct, fn::behind($r), $refuse,
        $direct != NONE AND fn::continuing_approval(record::id($direct), $r.approval_chain ?? []), $roster);
};

DEFINE FUNCTION OVERWRITE fn::approval_card($r: record<approval_request>, $step: record<approval_step>, $viewer: record<app_user>, $roster: object) -> object {
    LET $yes = fn::step_choices($r, $step, false, $roster);
    LET $names = IF $viewer IN fn::behind($r)
        AND ($r.automated = true OR $r.requested_by != $viewer OR fn::continuing_approval(record::id($viewer), $r.approval_chain ?? []))
        THEN array::filter($yes.choices.person, |$one| $one != $viewer).map(|$one| fn::named($one))
        ELSE NONE END;
    RETURN { allowed: $viewer IN $yes.choices.person, missing: $yes.missing, alternatives: $names };
};

-- The step and its notices commit together, including a withdrawal made
-- from the document itself. Reconstruct the current choices before the
-- decision just as the authority check does.
DEFINE EVENT OVERWRITE approval_stopped ON TABLE approval_step
    WHEN $event = 'UPDATE' AND $before.decision = NONE AND $after.decision = 'rejected'
    THEN {
        LET $r = $after.request;
        LET $company = $r.company ?? company:the;
        LET $behind = fn::behind($r);
        LET $record = $after.taken_back_as;
        LET $withdrawn = $record = NONE AND $after.decided_by IN $behind;
        LET $waited = IF $withdrawn OR $record != NONE THEN array::union(fn::prior_signers($r),
            fn::step_choices($r, $after.id, false, fn::approval_roster()).choices.person)
            ELSE [] END;
        -- A record taken back concerns both sides: whoever asked, and
        -- whoever had signed or was waited for.
        LET $people = IF $record != NONE THEN array::union($behind, $waited)
            ELSE IF $withdrawn THEN $waited ELSE $behind END;
        FOR $person IN array::distinct($people) {
            IF $person != $after.decided_by AND record::exists($person) AND fn::in_company($person, $company) {
                CREATE type::record('notification', record::id($after.id) + '-' + record::id($person)) SET
                    user = record::id($person), sender = record::id($after.decided_by),
                    company = record::id($company), link = 'approvals.waiting',
                    code = IF $record = 'cancelled' THEN 'approvals.notice.cancelled'
                        ELSE IF $record != NONE THEN 'approvals.notice.taken_back'
                        ELSE IF $withdrawn THEN 'approvals.notice.withdrawn'
                        ELSE IF $after.reason != NONE THEN 'approvals.notice.refused'
                        ELSE 'approvals.notice.rejected' END,
                    params = { reason: $after.reason ?? '', subject: $r.subject }
            }
        }
    };

-- The rule the previous system kept in one `if`, kept here instead.
--
-- An event rather than an `ASSERT`, for two reasons. An `ASSERT` sees only
-- `$value`, so it can never compare one column with a column of another table
-- (`ADR 0014` idiom 12). And an `ASSERT` on an `option` does not run at all
-- when the value is NONE (idiom 13), which is exactly the shape the legacy's
-- NULL slipped through.
--
-- A step that says its record was taken back is held to that instead, below.
DEFINE EVENT OVERWRITE approval_step_is_not_decided_by_whoever_asked ON TABLE approval_step
    WHEN $event != "DELETE" AND $after.decided_by != NONE
        AND $after.taken_back = NONE AND $after.taken_back_as = NONE
    THEN {
        -- Segregation of duties (docs/invariants.md 128). The asker cannot be
        -- the decider, whatever their role would otherwise allow.
        LET $behind = fn::behind($after.request);
        LET $choices = fn::step_choices($after.request, $after.id, $after.decision = 'rejected', fn::approval_roster()).choices;
        LET $valid = array::filter($choices, |$c| $c.person = $after.decided_by
            AND $c.lender = $after.on_behalf_of);
        IF $after.decided_by IN $behind AND array::len($valid) = 0 {
            THROW '{"code":"approvals.asker_cannot_decide","field":"decidedBy","params":{"role":"'
                + 'identity.role.' + $after.needs_role + '"}}'
        };
        -- Somebody of the request's own company (specs 189 and 199).
        LET $company = $after.request.company ?? type::record('company', 'the');
        IF fn::in_company($after.decided_by, $company) = false {
            THROW '{"code":"approvals.of_another_company","field":"decidedBy"}'
        };
        -- A refusal has already proved authority over one open role or
        -- ownership of the trigger. It spends no further signature.
        IF $after.decision = 'rejected' {
            IF array::len($valid) = 0 {
                THROW '{"code":"approvals.not_senior_enough","field":"decidedBy"}'
            };
            RETURN NONE
        };
        -- Senior enough for this step (docs/invariants.md 127). In Rust in the
        -- previous system, and the invariant list says plainly that no database
        -- constraint enforced it — so it held only on the path through one
        -- function, and any other way to the row was not checked at all.
        LET $decider = (SELECT * FROM $after.decided_by)[0];
        IF $after.on_behalf_of = NONE {
            IF fn::role_rank($decider.role) < fn::role_rank($after.needs_role) {
                THROW '{"code":"approvals.not_senior_enough","field":"decidedBy"}'
            };
        } ELSE {
            -- Lent authority (spec 025; docs/invariants.md 131, 132, 133):
            -- only where one's own does not reach, only a lender's whose own
            -- does, only while a delegation from them to the decider runs —
            -- read now, so a request asked before it began is one it may take
            -- (161) — and never the asker's own, lent or not.
            IF fn::role_rank($decider.role) >= fn::role_rank($after.needs_role) {
                THROW '{"code":"approvals.no_lent_authority_needed","field":"onBehalfOf"}'
            };
            IF $after.on_behalf_of IN $behind {
                THROW '{"code":"approvals.asker_cannot_decide","field":"onBehalfOf","params":{"role":"'
                    + 'identity.role.' + $after.needs_role + '"}}'
            };
            -- Authority held in another company is none in this one.
            IF fn::in_company($after.on_behalf_of, $company) = false {
                THROW '{"code":"approvals.of_another_company","field":"onBehalfOf"}'
            };
            LET $lender = (SELECT * FROM $after.on_behalf_of)[0];
            IF $lender.state IN ['disabled', 'deleted']
                OR fn::role_rank($lender.role) < fn::role_rank($after.needs_role) {
                THROW '{"code":"approvals.not_senior_enough","field":"onBehalfOf"}'
            };
            LET $running = (SELECT VALUE id FROM approval_delegation
                            WHERE lender = $after.on_behalf_of
                                  AND delegate = $after.decided_by
                                  AND ended_at = NONE
                                  AND starts_at <= time::now()
                                  AND ends_at > time::now());
            IF array::len($running) = 0 {
                THROW '{"code":"approvals.no_delegation_running","field":"onBehalfOf"}'
            };
        };
        -- And nobody holds two steps of one request: not in person, not
        -- through what they lent.
        LET $held = fn::held_steps($after.request, $after.id);
        LET $mine = IF $after.on_behalf_of = NONE THEN [$after.decided_by]
                    ELSE [$after.decided_by, $after.on_behalf_of] END;
        IF array::len(array::intersect($held, $mine)) > 0 {
            THROW '{"code":"approvals.one_person_one_step","field":"decidedBy"}'
        };
        IF array::len($valid) = 0 {
            THROW '{"code":"approvals.not_senior_enough","field":"decidedBy"}'
        };
    };

-- Whoever may change a record may take it back, and its waiting request ends
-- with it. One road for every module: the record's table carries
-- `taken_back` ({ request, by, how }), the module's write sets it as the record
-- leaves its wait, and the event the platform puts on that table
-- (`[[taken_back]]` in its module.toml, docs/module-contract.md) asks this function which step
-- ends, and ends it with its request in the same transaction. The function
-- judges and writes nothing, as every function here.
--
-- `$left` says that this write took the record out of its wait.
-- The mark is refused in any other write, so a mark that names a request is the
-- proof that the request ended where the mark was written. That is why a mark
-- naming a request still open is never left behind: one this function cannot
-- end is refused.
DEFINE FUNCTION OVERWRITE fn::record_taken_back($before: option<object>, $after: object, $left: bool,
    $action: string, $permission: string) -> option<record<approval_step>> {
    LET $mark = $after.taken_back;
    IF $left != true OR $mark.request = NONE OR $mark.request != $before.request
        OR $mark.how NOT IN ['taken_back', 'cancelled'] {
        THROW '{"code":"approvals.not_taken_back"}'
    };
    -- Somebody of the record's company who may change it: by their role, or by
    -- this very permission added to their account, in an app they may open.
    LET $who = (SELECT role, state, added, modules FROM $mark.by)[0];
    LET $app = string::split($permission, '.')[0];
    IF $who = NONE OR $who.state != 'active'
        OR fn::in_company($mark.by, $before.company ?? company:the) = false
        OR (fn::role_rank($who.role) <= 1 AND $permission NOT IN ($who.added ?? []))
        OR ($who.modules != NONE AND $app NOT IN $who.modules) {
        THROW '{"code":"approvals.cannot_take_back"}'
    };
    LET $r = (SELECT id, state, action, about FROM type::record('approval_request', $mark.request))[0];
    -- A record may wait on a request that is gone or already ended. It is taken
    -- back all the same, and nothing is left to end.
    IF $r = NONE OR $r.state != 'pending' { RETURN NONE };
    IF $r.action != $action OR $r.about != record::id($after.id) {
        THROW '{"code":"approvals.not_taken_back"}'
    };
    RETURN (SELECT VALUE id FROM approval_step
        WHERE request = $r.id AND decision = NONE ORDER BY position LIMIT 1)[0];
};

-- A step ends this way only while its request waits and only when the record the
-- request is about carries the mark of it: who, how, and this very request.
-- The step is written before its request is resolved, so a mark from an earlier
-- write finds its request ended and opens nothing.
DEFINE EVENT OVERWRITE approval_step_ends_with_its_record ON TABLE approval_step
    WHEN $event != "DELETE" AND ($after.taken_back != NONE OR $after.taken_back_as != NONE)
    THEN {
        LET $r = (SELECT id, state, about, company FROM $after.request)[0];
        LET $mark = IF $after.taken_back = NONE THEN NONE
            ELSE (SELECT VALUE taken_back FROM $after.taken_back)[0] END;
        IF $mark = NONE OR $r.state != 'pending' OR $after.decision != 'rejected'
            OR $after.on_behalf_of != NONE
            OR record::id($after.taken_back) != $r.about
            OR $mark.request != record::id($r.id)
            OR $mark.by != $after.decided_by OR $mark.how != $after.taken_back_as {
            THROW '{"code":"approvals.not_taken_back"}'
        };
        IF fn::in_company($after.decided_by, $r.company ?? company:the) = false {
            THROW '{"code":"approvals.of_another_company","field":"decidedBy"}'
        };
    };

-- Lent approval authority (spec 025): a person lends theirs to another person
-- of this workspace for a range of the workspace's days, with a reason. While
-- the range runs and it has not been ended, the delegate may decide a step at
-- the lender's role (the step names both). Its instants are the first of its
-- first day and the end of its last, in the workspace's time. Kept: ended,
-- never removed.
DEFINE TABLE OVERWRITE approval_delegation SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE lender ON approval_delegation TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE delegate ON approval_delegation TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE starts_on ON approval_delegation TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE ends_on ON approval_delegation TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE starts_at ON approval_delegation TYPE datetime READONLY;
DEFINE FIELD OVERWRITE ends_at ON approval_delegation TYPE datetime READONLY;
DEFINE FIELD OVERWRITE reason ON approval_delegation TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE ended_at ON approval_delegation TYPE option<datetime>;
DEFINE FIELD OVERWRITE ended_by ON approval_delegation TYPE option<record<app_user>>;
-- Who else could have been in the session it was lent in (version 116), as
-- `api_key.given` says it: it ends with that session's password.
DEFINE FIELD OVERWRITE given ON approval_delegation TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_at ON approval_delegation TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE approval_delegation_delegate ON approval_delegation FIELDS delegate;
DEFINE EVENT OVERWRITE approval_delegation_is_lent_to_another ON TABLE approval_delegation
    WHEN $event = "CREATE"
    THEN {
        IF $after.lender = $after.delegate {
            THROW '{"code":"approvals.lend_to_oneself","field":"delegate"}'
        };
        IF $after.ends_on < $after.starts_on OR $after.ends_at <= $after.starts_at {
            THROW '{"code":"approvals.ends_before_it_starts","field":"endsOn"}'
        };
    };
DEFINE EVENT OVERWRITE approval_delegation_ends_once ON TABLE approval_delegation
    WHEN $event = "UPDATE" AND $before.ended_at != NONE
    THEN { THROW '{"code":"approvals.delegation_ended","field":"id"}' };
DEFINE EVENT OVERWRITE approval_delegations_are_kept ON TABLE approval_delegation
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"approvals.kept"}' };

-- Who else could have been in the session a leave was asked in, when the leave
-- names somebody to approve meanwhile (version 117). Its id is the leave's. It
-- lends nothing: the approval moves `given` and `ended_at` to the delegation it
-- writes, and a refusal or a withdrawal removes the row.
DEFINE TABLE OVERWRITE delegation_asked SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE lender ON delegation_asked TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE given ON delegation_asked TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE ended_at ON delegation_asked TYPE option<datetime>;

-- ─────────────────────────── imports ───────────────────────────
--
-- One job per file, one status row per spreadsheet row (src/platform/src/
-- import.rs says the rest). The job keeps what it was — which action, which
-- file, how its columns were read — and never a count: counts are worked out
-- from the rows when read. A row keeps its number and its state and the
-- reason it did not go in, and never a cell of the file.

-- Starts with overlapping company scopes can write different claims. Write
-- one key per action and checksum so concurrent transactions conflict and
-- retry against the winning job. Finishing the job removes this temporary key.
DEFINE TABLE OVERWRITE import_claim SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE at ON import_claim TYPE datetime DEFAULT time::now();

DEFINE TABLE OVERWRITE import_job SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE unknown_origin ON import_job TYPE option<bool> READONLY;
DEFINE FIELD OVERWRITE action ON import_job TYPE string READONLY
    ASSERT string::len($value) > 0;
-- The file, until the job has nothing left to send or is given up; then NONE,
-- and the attachment is removed with it. It never comes back.
DEFINE FIELD OVERWRITE file ON import_job TYPE option<record<attachment>>;
DEFINE FIELD OVERWRITE file_name ON import_job TYPE string READONLY;
DEFINE FIELD OVERWRITE checksum ON import_job TYPE string READONLY;
-- Header → field, as the check resolved it: the mapping profile a later file
-- of the same kind is read with.
DEFINE FIELD OVERWRITE mapping ON import_job TYPE object FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE encoding ON import_job TYPE string READONLY
    ASSERT $value IN ['utf-8', 'windows-1254', 'xlsx'];
-- Version 86: the workbook sheet that was read, when one was named. A later
-- step reads the same sheet from the same file.
DEFINE FIELD OVERWRITE sheet ON import_job TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 100;
-- A person: an import acts as whoever started it, never as the machine.
DEFINE FIELD OVERWRITE started_by ON import_job TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE cancelled ON import_job TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON import_job TYPE datetime DEFAULT time::now() READONLY;
-- Action and checksum, followed by the company for a single company's
-- records. Older claims without a company still hold the file everywhere.
-- A job that made nothing releases its claim (the index skips NONE, ADR 0014).
DEFINE FIELD OVERWRITE claim ON import_job TYPE option<string>;
-- Version 119: who asked for the start, when it waited for a yes and so ran
-- as somebody else. They asked for every row of the job.
-- Version 121. A pass retains its authority. Its caller is not an additional asker.
-- Last legacy row checked. A negative cursor means the job is complete.
DEFINE FIELD OVERWRITE ancestry_after ON import_job TYPE option<int>;
DEFINE FIELD OVERWRITE on_delivery ON import_job TYPE option<bool> READONLY;
-- Version 120 adds missing legacy links without unlocking the original list.
DEFINE FIELD OVERWRITE recovered_askers ON import_job TYPE option<array<record<app_user>>>
    ASSERT $before = NONE OR $value = $before;
DEFINE FIELD OVERWRITE approval_chain ON import_job TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE asked_before ON import_job TYPE option<array<record<app_user>>> READONLY;
-- Version 109: the companies the start resolved, the ones whose people see
-- and handle the job: a person sees it when they may read every one. Empty for
-- shared records, which belong to no company. NONE on a job from before, which
-- is read by its claim (src/platform/src/import/job.rs, `SEEN`).
DEFINE FIELD OVERWRITE companies ON import_job TYPE option<array<string>>;
-- The file's headers that fed no field, kept with the job and shown where it
-- is listed, so a column that was not read is not a value silently lost.
DEFINE FIELD OVERWRITE ignored ON import_job TYPE option<array<string>> READONLY;
DEFINE INDEX OVERWRITE import_job_file ON import_job FIELDS action, checksum;
DEFINE INDEX OVERWRITE import_job_claim ON import_job FIELDS claim UNIQUE;

DEFINE EVENT OVERWRITE import_job_keeps_what_it_was ON TABLE import_job
    WHEN $event = "UPDATE"
    THEN {
        IF $before.file = NONE AND $after.file != NONE {
            THROW '{"code":"imports.file_gone","field":"file"}'
        };
        IF $before.cancelled = true AND $after.cancelled = false {
            THROW '{"code":"imports.cancelled","field":"cancelled"}'
        };
        -- A legacy job may copy its company from the original claim once.
        IF $before.companies != $after.companies AND !(
            $before.companies = NONE AND $before.claim != NONE
            AND array::len(string::split($before.claim, ':')) = 3
            AND $after.companies = [array::last(string::split($before.claim, ':'))]
        ) {
            THROW '{"code":"imports.kept","field":"companies"}'
        };
        IF $before.claim = NONE AND $after.claim != NONE {
            THROW '{"code":"imports.already_loaded","field":"file"}'
        };
    };
DEFINE EVENT OVERWRITE import_jobs_are_kept ON TABLE import_job
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"imports.kept"}' };

-- A row's id is [job, n], so the same row cannot be written twice and a claim
-- is a write on the row's own key.
DEFINE TABLE OVERWRITE import_row SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE job ON import_row TYPE record<import_job> READONLY
    ASSERT record::exists($value);
-- The spreadsheet's row number: the header is 1.
DEFINE FIELD OVERWRITE n ON import_row TYPE int READONLY ASSERT $value >= 2;
DEFINE FIELD OVERWRITE state ON import_row TYPE string
    ASSERT $value IN ['waiting', 'sent', 'done', 'failed', 'unknown', 'dropped'];
DEFINE FIELD OVERWRITE code ON import_row TYPE option<string>;
DEFINE FIELD OVERWRITE field ON import_row TYPE option<string>;
-- The box it was about as the form labels it — a dictionary code — so the
-- problems table names a box a person saw rather than `minValue` (the phase-3
-- audit). What the refusal said besides its code is not kept: those are cells
-- of the file, and a row is kept for ever while the file goes within the hour.
DEFINE FIELD OVERWRITE field_label ON import_row TYPE option<string>;
-- The id the action answered with, once it is done.
DEFINE FIELD OVERWRITE made ON import_row TYPE option<string>;
-- When it was claimed, by the context's clock, bound in rather than read here.
DEFINE FIELD OVERWRITE sent_at ON import_row TYPE option<datetime>;
DEFINE INDEX OVERWRITE import_row_state ON import_row FIELDS job, state;

-- A row only moves forward: made waiting or failed; waiting to sent or
-- dropped; sent to done, failed or unknown. A settled row never changes. A
-- reason is there exactly when the row did not go in, and an id only when it
-- did. Written out as pairs rather than as one array test, which is an idiom
-- nobody here has measured.
DEFINE EVENT OVERWRITE import_row_only_moves_forward ON TABLE import_row
    WHEN $event != "DELETE"
    THEN {
        LET $from = IF $event = "CREATE" THEN 'new' ELSE $before.state END;
        LET $to = $after.state;
        IF !(($from = 'new' AND ($to = 'waiting' OR $to = 'failed'))
             OR ($from = 'waiting' AND ($to = 'sent' OR $to = 'dropped'))
             OR ($from = 'sent' AND ($to = 'done' OR $to = 'failed' OR $to = 'unknown'))) {
            THROW '{"code":"imports.row_settled","field":"state"}'
        };
        IF $to = 'sent' AND $after.sent_at = NONE {
            THROW '{"code":"imports.row_settled","field":"sentAt"}'
        };
        IF ($after.code != NONE) != ($to = 'failed' OR $to = 'unknown' OR $to = 'dropped') {
            THROW '{"code":"imports.row_settled","field":"code"}'
        };
        IF $after.made != NONE AND $to != 'done' {
            THROW '{"code":"imports.row_settled","field":"made"}'
        };
    };
DEFINE EVENT OVERWRITE import_rows_are_kept ON TABLE import_row
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"imports.kept"}' };

-- ─────────────────────────── webhooks (spec 023) ───────────────────────────
--
-- An endpoint the owner registers: an https address the egress guard has
-- checked, the events it wants, and the secret its deliveries are signed
-- with — kept here because a signature is made with it, shown to the owner
-- once and never sent anywhere else. Paused by hand, or by itself after a day
-- of nothing but dead letters.
DEFINE TABLE OVERWRITE webhook_endpoint SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE url ON webhook_endpoint TYPE string
    ASSERT string::starts_with($value, 'https://');
DEFINE FIELD OVERWRITE events ON webhook_endpoint TYPE array<string>
    ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE secret ON webhook_endpoint TYPE string READONLY;
DEFINE FIELD OVERWRITE paused ON webhook_endpoint TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE paused_reason ON webhook_endpoint TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON webhook_endpoint TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON webhook_endpoint TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON webhook_endpoint TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE webhook_endpoint_version_moves ON TABLE webhook_endpoint
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"webhooks.stale","field":"version"}' };

-- One event for one endpoint, once: pending, tried on a ladder — a minute,
-- ten, an hour, six hours — and delivered, or dead after the fifth failure.
DEFINE TABLE OVERWRITE webhook_delivery SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE endpoint ON webhook_delivery TYPE record<webhook_endpoint> READONLY;
DEFINE FIELD OVERWRITE event ON webhook_delivery TYPE string READONLY;
DEFINE FIELD OVERWRITE event_name ON webhook_delivery TYPE string READONLY;
DEFINE FIELD OVERWRITE payload ON webhook_delivery TYPE object FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE event_at ON webhook_delivery TYPE datetime READONLY;
DEFINE FIELD OVERWRITE state ON webhook_delivery TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'delivered', 'dead'];
DEFINE FIELD OVERWRITE attempts ON webhook_delivery TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE next_at ON webhook_delivery TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE next_ns ON webhook_delivery TYPE int VALUE fn::at_ns(next_at);
DEFINE FIELD OVERWRITE last_status ON webhook_delivery TYPE option<int>;
DEFINE FIELD OVERWRITE last_error ON webhook_delivery TYPE option<string>;
DEFINE FIELD OVERWRITE delivered_at ON webhook_delivery TYPE option<datetime>;
DEFINE FIELD OVERWRITE died_at ON webhook_delivery TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON webhook_delivery TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE webhook_delivery_once ON webhook_delivery FIELDS endpoint, event UNIQUE;
DEFINE INDEX OVERWRITE webhook_delivery_due ON webhook_delivery FIELDS state, next_ns;

-- ─────────────────────────── API keys (spec 023) ───────────────────────────
--
-- A key acts as one person, with the role they hold at each use. Its secret
-- is shown once and kept only as a digest; it may carry a last day, and once
-- revoked it stays revoked.
DEFINE TABLE OVERWRITE api_key SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE name ON api_key TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE user ON api_key TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE secret_hash ON api_key TYPE string READONLY;
-- Its last day, in the workspace's time, and the instant that day ends.
DEFINE FIELD OVERWRITE expires_on ON api_key TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_at ON api_key TYPE option<datetime> READONLY;
DEFINE FIELD OVERWRITE revoked_at ON api_key TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_used_at ON api_key TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_by ON api_key TYPE record<app_user> READONLY;
-- Version 114: who may hold it beside its person, as every other way in says it
-- (`identity/users.rs`). None is nobody but whoever made it.
DEFINE FIELD OVERWRITE given ON api_key TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_at ON api_key TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE api_key_stays_revoked ON TABLE api_key
    WHEN $event = "UPDATE" AND $before.revoked_at != NONE AND $after.revoked_at != $before.revoked_at
    THEN { THROW '{"code":"apikeys.already_revoked","field":"id"}' };

-- ──────────────────────────── the second step (spec 031) ────────────────────────────
--
-- A person's authenticator app, for a product whose people sign in with a
-- code from one after their password or e-mailed code. The secret is sealed
-- with the server's own key, which is never here; what is here opens nothing
-- without it.
DEFINE TABLE OVERWRITE authenticator SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE user ON authenticator TYPE record<app_user> READONLY;
-- The secret, sealed: a nonce and the ciphertext with its tag, in base64.
DEFINE FIELD OVERWRITE sealed ON authenticator TYPE string ASSERT string::len($value) > 0;
-- Which key sealed it: sixteen hex digits of the key's SHA-256. A restore
-- under another key finds what it cannot open by this.
DEFINE FIELD OVERWRITE key_id ON authenticator TYPE string ASSERT string::len($value) = 16;
-- When its first right code kept it. Until then it is only being set up.
DEFINE FIELD OVERWRITE confirmed_at ON authenticator TYPE option<datetime>;
-- The last thirty-second step a code was taken for: a code is taken once.
DEFINE FIELD OVERWRITE last_step ON authenticator TYPE option<int>;
DEFINE FIELD OVERWRITE created_at ON authenticator TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE authenticator_user ON authenticator FIELDS user UNIQUE;
-- An app that is set up is never replaced, whoever writes: a stranger with
-- the mailbox would otherwise put an app of their own in its place. It is
-- taken away by the operator's command, which deletes it; its step only ever
-- moves on.
DEFINE EVENT OVERWRITE authenticator_is_kept ON TABLE authenticator
    WHEN $event = "UPDATE"
    THEN {
        IF $before.confirmed_at != NONE AND ($after.sealed != $before.sealed
            OR $after.key_id != $before.key_id OR $after.confirmed_at != $before.confirmed_at) {
            THROW '{"code":"identity.second_step_set_up_already"}'
        };
        IF $before.last_step != NONE AND ($after.last_step ?? -1) <= $before.last_step {
            THROW '{"code":"identity.wrong_second_step_code","field":"code"}'
        };
    };

-- A secret being set up (spec 080), kept with the session that showed it: a
-- sign-in waiting for its second step, or a person's own session turning
-- their app on. Another sign-in of the same account is shown a secret of its
-- own, so somebody with the password cannot copy a secret in one window and
-- wait for the rightful person to scan the same one in another (yerly-tech's
-- audit, 2026-10-11). The first right code keeps its own as the account's
-- `authenticator` and removes the rest; one whose session ended opens
-- nothing, and is removed whenever the account sets one up again. No takeout
-- carries them (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE authenticator_setup SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE session ON authenticator_setup TYPE record<session> READONLY;
DEFINE FIELD OVERWRITE user ON authenticator_setup TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE sealed ON authenticator_setup TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON authenticator_setup TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE created_at ON authenticator_setup TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE authenticator_setup_session ON authenticator_setup FIELDS session UNIQUE;
DEFINE INDEX OVERWRITE authenticator_setup_user ON authenticator_setup FIELDS user;

-- Whether the workspace requires the second step of all its people (spec
-- 035): its owner's switch. One row, at a fixed id, read at every request a
-- person's session makes.
DEFINE TABLE OVERWRITE second_step_setting SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE required ON second_step_setting TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE by ON second_step_setting TYPE string;
DEFINE FIELD OVERWRITE at ON second_step_setting TYPE datetime;
DEFINE FIELD OVERWRITE version ON second_step_setting TYPE int DEFAULT 1;

-- ───────────────────────────── erasure (spec 030) ─────────────────────────────
--
-- What was erased: when, which record, which fields, who asked and who
-- decided, and whose decision it was — never a value. The destruction
-- regulation asks for this record; an entry is kept at least three years, and
-- nothing removes a younger one, whoever writes. An entry is never changed.
-- A copy of each lives outside the workspace (`erasure_copy`, the server's own
-- namespace), so a workspace put back from an older takeout has its erasures
-- put back too.
DEFINE TABLE OVERWRITE erasure_log SCHEMAFULL PERMISSIONS FOR select FULL;
-- The erasure's number, which is also what an erased name reads: `Erased #12`.
DEFINE FIELD OVERWRITE number ON erasure_log TYPE int READONLY ASSERT $value > 0;
DEFINE FIELD OVERWRITE at ON erasure_log TYPE datetime DEFAULT time::now() READONLY;
-- The table and the id, as text: the record belongs to a module this crate
-- cannot name.
DEFINE FIELD OVERWRITE kind ON erasure_log TYPE string READONLY;
DEFINE FIELD OVERWRITE record ON erasure_log TYPE string READONLY;
DEFINE FIELD OVERWRITE fields ON erasure_log TYPE array<string> READONLY;
DEFINE FIELD OVERWRITE reason ON erasure_log TYPE string READONLY
    ASSERT $value IN ['asked', 'retention'];
-- The approval request that decided it; none on an entry a restore put back.
DEFINE FIELD OVERWRITE request ON erasure_log TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE requested_by ON erasure_log TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE decided_by ON erasure_log TYPE record<app_user> READONLY;
-- The company whose decision it was, by its name that day: in the hosted
-- service the company is the data controller and XL the tool.
DEFINE FIELD OVERWRITE controller ON erasure_log TYPE string READONLY;
DEFINE INDEX OVERWRITE erasure_log_number ON erasure_log FIELDS number UNIQUE;
DEFINE INDEX OVERWRITE erasure_log_record ON erasure_log FIELDS kind, record;
DEFINE EVENT OVERWRITE erasure_log_is_kept ON TABLE erasure_log
    WHEN $event = "UPDATE" OR ($event = "DELETE" AND $before.at > time::now() - 3y)
    THEN { THROW '{"code":"erasure.log_kept"}' };

-- The last erasure's number. One row every erasure writes, so two decided at
-- once collide here and one of them is run again, rather than both taking the
-- same number.
DEFINE TABLE OVERWRITE erasure_counter SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE last ON erasure_counter TYPE int DEFAULT 0;

-- How many years this workspace keeps a kind of person, by table: the
-- monthly job's measure. A table with no row keeps the default, ten.
DEFINE TABLE OVERWRITE erasure_retention SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE years ON erasure_retention TYPE int
    ASSERT $value >= 1 AND $value <= 50;

-- A file an erasure marked: gone from every list at once, its bytes and then
-- its row removed by the sweep that follows the erasure.
DEFINE FIELD OVERWRITE removed_at ON attachment TYPE option<datetime>;

-- Writing to the team (spec 036): a person's conversations with yerly.tech's
-- team, kept in the workspace and nowhere else. The console reads them through
-- the company door and answers there; in the workspace only the person who
-- wrote reads them. An account deleted takes its conversations with it.
DEFINE TABLE OVERWRITE support_thread SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE author ON support_thread TYPE record<app_user> READONLY;
-- The screen the first message was written on, by name.
DEFINE FIELD OVERWRITE screen ON support_thread TYPE option<string>;
-- Waiting for the team, or answered by it; the person writing again opens it.
DEFINE FIELD OVERWRITE state ON support_thread TYPE string
    ASSERT $value IN ["open", "answered"]
    DEFAULT "open";
DEFINE FIELD OVERWRITE created_at ON support_thread TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE FIELD OVERWRITE updated_at ON support_thread TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE support_thread_author ON support_thread FIELDS author;
DEFINE INDEX OVERWRITE support_thread_state ON support_thread FIELDS state, updated_at;

DEFINE TABLE OVERWRITE support_message SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE thread ON support_message TYPE record<support_thread> READONLY;
-- Whose side wrote it: the person, or the team.
DEFINE FIELD OVERWRITE side ON support_message TYPE string
    ASSERT $value IN ["person", "team"]
    READONLY;
-- Who: the person's account, or the console's account as `console:<id>`.
-- Never an address.
DEFINE FIELD OVERWRITE by ON support_message TYPE string READONLY;
DEFINE FIELD OVERWRITE text ON support_message TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE at ON support_message TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE INDEX OVERWRITE support_message_thread ON support_message FIELDS thread, at;

-- A workspace as a connector (spec 036): an agent outside, such as Claude at
-- claude.ai, signs a person in through OAuth and calls the workspace's
-- actions as that person, under a lending of theirs. The owner turns it on.
DEFINE TABLE OVERWRITE connector_setting SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE open ON connector_setting TYPE bool DEFAULT false;
-- How much of an answer reaches the agent: what a read policy guards and
-- every personal field masked, or the answer whole.
DEFINE FIELD OVERWRITE level ON connector_setting TYPE string
    ASSERT $value IN ["masked", "full"]
    DEFAULT "masked";
DEFINE FIELD OVERWRITE by ON connector_setting TYPE string;
DEFINE FIELD OVERWRITE at ON connector_setting TYPE datetime;
DEFINE FIELD OVERWRITE version ON connector_setting TYPE int DEFAULT 1;

-- A program that registered itself to ask people for their consent (RFC
-- 7591). It holds no secret: it proves itself with PKCE at every code.
DEFINE TABLE OVERWRITE oauth_client SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON oauth_client TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE redirect_uris ON oauth_client TYPE array<string>
    ASSERT array::len($value) >= 1 AND array::len($value) <= 5;
DEFINE FIELD OVERWRITE created_at ON oauth_client TYPE datetime
    DEFAULT time::now()
    READONLY;
-- When a person last consented to it; a client nobody consented to within a
-- day is removed by the next one that registers.
DEFINE FIELD OVERWRITE used_at ON oauth_client TYPE option<datetime>;

-- A request for a person's consent, waiting for them for ten minutes. What it
-- asked for is kept here, so the address the browser carries holds only its
-- id.
DEFINE TABLE OVERWRITE oauth_request SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE client ON oauth_request TYPE string READONLY;
DEFINE FIELD OVERWRITE redirect_uri ON oauth_request TYPE string READONLY;
DEFINE FIELD OVERWRITE state ON oauth_request TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE challenge ON oauth_request TYPE string READONLY;
-- The origin the request reached the workspace at: who the program is told
-- answered (RFC 9207).
DEFINE FIELD OVERWRITE issuer ON oauth_request TYPE string READONLY;
-- The scopes it asked for (spec 211), checked; none on a request kept before
-- scopes, which asked for reading.
DEFINE FIELD OVERWRITE scopes ON oauth_request TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE expires_at ON oauth_request TYPE datetime READONLY;
DEFINE FIELD OVERWRITE answered_at ON oauth_request TYPE option<datetime>;

-- A person's consent to one program, under lendings of theirs: `lending` and
-- `rights` the first, `lendings` all of them (spec 211: reading and each
-- module it may write). A connector agreed before scopes has no `lendings`
-- and holds its one.
DEFINE TABLE OVERWRITE connector SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE client ON connector TYPE string READONLY;
-- The program's name and where it sends the person back, as they were when
-- the person agreed.
DEFINE FIELD OVERWRITE name ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE redirect_host ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE lending ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE rights ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE lendings ON connector TYPE option<array<object>> READONLY;
DEFINE FIELD OVERWRITE lendings.* ON connector TYPE object;
DEFINE FIELD OVERWRITE lendings.*.id ON connector TYPE string;
DEFINE FIELD OVERWRITE lendings.*.rights ON connector TYPE string;
DEFINE FIELD OVERWRITE connected_at ON connector TYPE datetime READONLY;
DEFINE FIELD OVERWRITE disconnected_at ON connector TYPE option<datetime>;
DEFINE FIELD OVERWRITE used_at ON connector TYPE option<datetime>;
DEFINE INDEX OVERWRITE connector_person ON connector FIELDS person;

-- A code handed back through the browser: a minute to live, spent once, and
-- only with the verifier its challenge was made from.
DEFINE TABLE OVERWRITE oauth_code SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE code_hash ON oauth_code TYPE string
    ASSERT string::len($value) = 64
    READONLY;
DEFINE FIELD OVERWRITE client ON oauth_code TYPE string READONLY;
DEFINE FIELD OVERWRITE redirect_uri ON oauth_code TYPE string READONLY;
DEFINE FIELD OVERWRITE challenge ON oauth_code TYPE string READONLY;
DEFINE FIELD OVERWRITE connector ON oauth_code TYPE string READONLY;
DEFINE FIELD OVERWRITE expires_at ON oauth_code TYPE datetime READONLY;
DEFINE FIELD OVERWRITE spent_at ON oauth_code TYPE option<datetime>;
DEFINE INDEX OVERWRITE oauth_code_hash ON oauth_code FIELDS code_hash UNIQUE;

-- A refresh token: spent at its first use, which hands out the next one.
DEFINE TABLE OVERWRITE oauth_refresh SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE token_hash ON oauth_refresh TYPE string
    ASSERT string::len($value) = 64
    READONLY;
DEFINE FIELD OVERWRITE connector ON oauth_refresh TYPE string READONLY;
DEFINE FIELD OVERWRITE client ON oauth_refresh TYPE string READONLY;
DEFINE FIELD OVERWRITE expires_at ON oauth_refresh TYPE datetime READONLY;
DEFINE FIELD OVERWRITE spent_at ON oauth_refresh TYPE option<datetime>;
DEFINE INDEX OVERWRITE oauth_refresh_hash ON oauth_refresh FIELDS token_hash UNIQUE;
DEFINE INDEX OVERWRITE oauth_refresh_connector ON oauth_refresh FIELDS connector;

-- ──────────────────────── single sign-on (spec 074) ────────────────────────
--
-- The workspace's provider: one, which the owner connects. What the
-- provider's published configuration said is kept beside what the owner
-- typed, read once when it was connected.
DEFINE TABLE OVERWRITE sso_provider SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE issuer ON sso_provider TYPE string ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE client_id ON sso_provider TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON sso_provider TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE domains ON sso_provider TYPE array<string> ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE authorization_endpoint ON sso_provider TYPE string
    ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE token_endpoint ON sso_provider TYPE string
    ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE jwks_uri ON sso_provider TYPE string ASSERT string::starts_with($value, "https://");
-- How the server proves itself at the token endpoint: `basic`, the
-- standard's default, or `post` where the provider takes only that.
DEFINE FIELD OVERWRITE auth_method ON sso_provider TYPE string ASSERT $value IN ["basic", "post"];
DEFINE FIELD OVERWRITE connected_at ON sso_provider TYPE datetime;
DEFINE FIELD OVERWRITE version ON sso_provider TYPE int DEFAULT 1;

-- The client secret, sealed under the server's key as an authenticator's
-- secret is. No takeout carries these rows (`door::KEPT_OUT`): a restore
-- elsewhere asks the owner for it again.
DEFINE TABLE OVERWRITE sso_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON sso_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON sso_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON sso_secret TYPE datetime;

-- A sign-in that came back, keyed by a digest of its `state`, kept until the
-- sign-in would have ended: a `state` is spent once. Until it comes back a
-- sign-in is kept by the tab that started it, sealed, and nowhere here.
-- Nothing a takeout carries.
DEFINE TABLE OVERWRITE sso_spent SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE expires_at ON sso_spent TYPE datetime READONLY;

-- An account bound to the provider's subject at its first single sign-on,
-- keyed by a digest of the issuer and the subject, so the same subject binds
-- one account only; and one binding an account. From then on that subject,
-- and no address, opens it.
DEFINE TABLE OVERWRITE sso_binding SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON sso_binding TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE issuer ON sso_binding TYPE string READONLY;
DEFINE FIELD OVERWRITE subject ON sso_binding TYPE string READONLY;
DEFINE FIELD OVERWRITE bound_at ON sso_binding TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE sso_binding_user ON sso_binding FIELDS user UNIQUE;


-- A report somebody asked for (spec 038): what they need in their own words,
-- kept as written; and, once a leader decides, the answer beside it — a note,
-- a file, or both — or why it was refused. Decided once, at the version read:
-- an answer is never written over another one, or over the request.
DEFINE TABLE OVERWRITE report_request SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE title ON report_request TYPE string
    ASSERT string::len(string::trim($value)) > 0 READONLY;
DEFINE FIELD OVERWRITE need ON report_request TYPE string
    ASSERT string::len(string::trim($value)) > 0 READONLY;
DEFINE FIELD OVERWRITE asked_by ON report_request TYPE record<app_user>
    ASSERT record::exists($value) READONLY;
DEFINE FIELD OVERWRITE asked_at ON report_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE report_request_by_asker ON report_request FIELDS asked_by;
DEFINE INDEX OVERWRITE report_request_by_day ON report_request FIELDS asked_at;
DEFINE FIELD OVERWRITE state ON report_request TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'fulfilled', 'refused'];
DEFINE FIELD OVERWRITE answer ON report_request TYPE option<string>;
DEFINE FIELD OVERWRITE file ON report_request TYPE option<string>;
DEFINE FIELD OVERWRITE reason ON report_request TYPE option<string>;
DEFINE FIELD OVERWRITE decided_by ON report_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE decided_at ON report_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON report_request TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE report_request_version_moves ON TABLE report_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"reports.stale","field":"version"}' };
-- Decided once: a fulfilled or refused request is not decided again.
DEFINE EVENT OVERWRITE report_request_decided_once ON TABLE report_request
    WHEN $event = "UPDATE" AND $before.state != 'pending'
    THEN { THROW '{"code":"reports.decided","field":"state"}' };
-- Fulfilled with something, refused with a reason.
DEFINE EVENT OVERWRITE report_request_says_how ON TABLE report_request
    WHEN $event = "UPDATE" AND (
        ($after.state = 'fulfilled' AND $after.answer = NONE AND $after.file = NONE)
        OR ($after.state = 'refused' AND $after.reason = NONE))
    THEN { THROW '{"code":"reports.nothing_given","field":"answer"}' };
DEFINE EVENT OVERWRITE report_request_is_kept ON TABLE report_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"reports.kept"}' };

-- Outgoing mail (spec 076): every mail this workspace sends to somebody
-- outside it, one row each, from the moment it is queued to the moment the
-- mail server took it or it was given up. A person's own sign-in code, an
-- invitation and a customer's decision code are sent at once and are not here.
-- A mail belongs to one company: its words carry links
-- that open without signing in, and a draft's files go to whatever address it
-- is corrected to. Read and changed only by that company's people.
DEFINE TABLE OVERWRITE mail SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- What it is (`invoice.sheet`) and what it is about (`invoice:…`).
DEFINE FIELD OVERWRITE kind ON mail TYPE string ASSERT string::len($value) > 0 READONLY;
DEFINE FIELD OVERWRITE about ON mail TYPE string READONLY;
-- Read for each report run whose files are cleared: whether a mail about it
-- still waits. Up to 200 runs a pass, each over every mail the workspace ever
-- sent without it (spec 138).
DEFINE INDEX OVERWRITE mail_about ON mail FIELDS about;
-- The address. Cleared 90 days after the mail was sent or given up: the row
-- stays, for the counts, and `once` keeps it from being queued again.
DEFINE FIELD OVERWRITE address ON mail TYPE option<string>;
-- The same kind, about the same thing, to the same address: once. A draft
-- corrected to another address takes that address's.
DEFINE FIELD OVERWRITE once ON mail TYPE string ASSERT string::len($value) = 64;
DEFINE INDEX OVERWRITE mail_once ON mail FIELDS once UNIQUE;
DEFINE FIELD OVERWRITE subject ON mail TYPE string;
DEFINE FIELD OVERWRITE body ON mail TYPE string;
-- The files it carries, by their ids in this workspace's store.
DEFINE FIELD OVERWRITE files ON mail TYPE array<string> DEFAULT [];
-- A draft waits for a person; waiting mail for the worker, which claims it
-- (sending) before it hands it over; held back when its address cannot receive.
DEFINE FIELD OVERWRITE state ON mail TYPE string DEFAULT 'waiting'
    ASSERT $value IN ['draft', 'waiting', 'sending', 'sent', 'given_up', 'held'];
DEFINE FIELD OVERWRITE attempts ON mail TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE next_at ON mail TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE next_ns ON mail TYPE int VALUE fn::at_ns(next_at);
DEFINE FIELD OVERWRITE claimed_at ON mail TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON mail TYPE option<string>;
DEFINE FIELD OVERWRITE sent_at ON mail TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON mail TYPE datetime DEFAULT time::now() READONLY;
-- The account that queued it, when a person did; none when a rule did.
DEFINE FIELD OVERWRITE created_by ON mail TYPE option<string> READONLY;
-- The person it is for, as `table:id`, when there is one: erasing them clears
-- the address at once (spec 030), as their files are marked.
DEFINE FIELD OVERWRITE for_whom ON mail TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE mail_for_whom ON mail FIELDS for_whom;
-- The company the mail belongs to: the company of the record it is about, when
-- that record is company-tagged; otherwise the company its sender was working
-- in. A row from before this field keeps none and reads as company:the.
DEFINE FIELD OVERWRITE company ON mail TYPE option<record<company>>
    DEFAULT type::record('company', 'the') READONLY;
DEFINE FIELD OVERWRITE version ON mail TYPE int DEFAULT 1;
-- The one fill of `next_ns` on a row written before it existed moves no
-- version and no `next_at` (ADR 0043). Any other write still moves the version.
DEFINE EVENT OVERWRITE mail_version_moves ON TABLE mail
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
        AND !($before.next_ns = NONE AND $after.next_ns != NONE AND $before.next_at = $after.next_at)
    THEN { THROW '{"code":"mail.stale","field":"version"}' };
DEFINE INDEX OVERWRITE mail_due ON mail FIELDS state, next_ns;

-- An address the mail server said for good cannot receive, held back in this
-- workspace until a manager allows it again. Its id is the address's digest.
DEFINE TABLE OVERWRITE mail_held SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE address ON mail_held TYPE string;
DEFINE FIELD OVERWRITE why ON mail_held TYPE option<string>;
DEFINE FIELD OVERWRITE held_at ON mail_held TYPE datetime DEFAULT time::now();

-- How many mails went this hour (`h2026100915`) and this month (`m202610`),
-- one row each, taken one at a time by a statement that refuses past the
-- limit: writers racing for the last one write the same row.
DEFINE TABLE OVERWRITE mail_count SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE sent ON mail_count TYPE int DEFAULT 0 ASSERT $value >= 0;

-- A mail server of the workspace's own, which its owner entered, on a server
-- of one's own where the operator named none (spec 076): one row. Where the
-- operator names one (`XLARGE_SMTP_URL`), that one is used and this is not.
DEFINE TABLE OVERWRITE mail_server SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE host ON mail_server TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE port ON mail_server TYPE int ASSERT $value > 0 AND $value < 65536;
DEFINE FIELD OVERWRITE security ON mail_server TYPE string ASSERT $value IN ["tls", "starttls", "none"];
DEFINE FIELD OVERWRITE account ON mail_server TYPE option<string>;
DEFINE FIELD OVERWRITE from_address ON mail_server TYPE string ASSERT string::is_email($value);
-- `password` is the account's password. `xoauth2` is a Gmail or Outlook
-- grant (spec 178, B45); the secret itself is `mail_oauth`.
DEFINE FIELD OVERWRITE auth ON mail_server TYPE string DEFAULT "password" ASSERT $value IN ["password", "xoauth2"];
DEFINE FIELD OVERWRITE provider ON mail_server TYPE option<string> ASSERT $value = NONE OR $value IN ["gmail", "outlook"];
DEFINE FIELD OVERWRITE client_id ON mail_server TYPE option<string>;
DEFINE FIELD OVERWRITE set_at ON mail_server TYPE datetime;
DEFINE FIELD OVERWRITE version ON mail_server TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mail_server_version_moves ON TABLE mail_server
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"mail.server_stale","field":"version"}' };

-- A link the workspace handed out to one screen's file about one record (spec
-- 076): a test report its customer opens without signing in. Kept by a digest
-- of the whole link, so nothing here opens anything; a link opens only while
-- its row is here, so deleting it takes the link back. With the person it is
-- for, as `table:id`: erasing them takes their links back. No takeout carries
-- these rows (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE shared_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE surface ON shared_link TYPE string READONLY;
DEFINE FIELD OVERWRITE about ON shared_link TYPE string READONLY;
DEFINE FIELD OVERWRITE until ON shared_link TYPE datetime READONLY;
DEFINE FIELD OVERWRITE for_whom ON shared_link TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE shared_link_about ON shared_link FIELDS surface, about;
DEFINE INDEX OVERWRITE shared_link_for_whom ON shared_link FIELDS for_whom;

-- Its account's password, sealed under the server's key as a single sign-on
-- secret is. No takeout carries it (`door::KEPT_OUT`): a restore elsewhere
-- asks the owner for it again.
DEFINE TABLE OVERWRITE mail_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON mail_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON mail_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON mail_secret TYPE datetime;

-- A Gmail or Outlook grant (spec 178, B45): the refresh token and the
-- client secret, sealed as the password is, plus the access token and when
-- it expires so it is refreshed before then. No takeout carries it
-- (`door::KEPT_OUT`). A password server has no row here.
DEFINE TABLE OVERWRITE mail_oauth SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON mail_oauth TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON mail_oauth TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON mail_oauth TYPE datetime;

-- A calendar the workspace shares with Google Calendar or Microsoft Graph
-- (spec 178, B44). The grant is the mail server's (`mail_oauth`); nothing
-- here is a secret. `cursor` is the provider's sync mark, so the next read
-- is only the changes. One link ties one local event to one remote event.
DEFINE TABLE OVERWRITE calendar_item SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE title ON calendar_item TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE starts_at ON calendar_item TYPE datetime;
DEFINE FIELD OVERWRITE ends_at ON calendar_item TYPE datetime;
DEFINE FIELD OVERWRITE updated_at ON calendar_item TYPE datetime;

DEFINE TABLE OVERWRITE calendar_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE item ON calendar_link TYPE record<calendar_item>;
DEFINE FIELD OVERWRITE provider ON calendar_link TYPE string
    ASSERT $value IN ["gmail", "outlook"];
DEFINE FIELD OVERWRITE remote_id ON calendar_link TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE remote_at ON calendar_link TYPE datetime;
DEFINE FIELD OVERWRITE local_at ON calendar_link TYPE datetime;
DEFINE INDEX OVERWRITE calendar_link_remote ON calendar_link FIELDS provider, remote_id UNIQUE;
DEFINE INDEX OVERWRITE calendar_link_item ON calendar_link FIELDS item UNIQUE;

DEFINE TABLE OVERWRITE calendar_cursor SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE provider ON calendar_cursor TYPE string
    ASSERT $value IN ["gmail", "outlook"];
DEFINE FIELD OVERWRITE cursor ON calendar_cursor TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE taken_at ON calendar_cursor TYPE datetime;

-- People talking (spec 077): a conversation on a record (`talk`), whoever
-- may read the record's history reads it; or between two people (`chat`),
-- theirs alone. Kept apart because the law keeps them apart (A33): a
-- record's goes in the takeout and is kept as long as the record must be;
-- two people's never goes in a takeout (`door::KEPT_OUT`), is kept two years
-- at most, and goes with either person's account. An id is worked out from
-- what it is about (`talk::on_record`, `talk::between`), so there is one per
-- record and one per pair whoever writes first. A message's words and writer
-- are personal; the night's sweep deletes a message past its years, and a
-- conversation left with none.
DEFINE TABLE OVERWRITE talk SCHEMAFULL PERMISSIONS FOR select FULL;
-- The record, as `kind:id`.
DEFINE FIELD OVERWRITE about ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE one ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE other ON talk TYPE option<string>;
-- The screen a record's conversation is on and what that screen calls the
-- record, for the notice that tells somebody of it.
DEFINE FIELD OVERWRITE screen ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE label ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE last_at ON talk TYPE datetime DEFAULT time::now();

DEFINE TABLE OVERWRITE talk_message SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE talk ON talk_message TYPE record<talk> READONLY;
-- The writer's account; none once the account is deleted.
DEFINE FIELD OVERWRITE by ON talk_message TYPE option<string>;
-- Its words; none once its writer took it back.
DEFINE FIELD OVERWRITE text ON talk_message TYPE option<string>
    ASSERT $value IS NONE OR (string::len($value) >= 1 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE taken_back_at ON talk_message TYPE option<datetime>;
DEFINE FIELD OVERWRITE at ON talk_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE at_ns ON talk_message TYPE int VALUE fn::at_ns(at);
DEFINE INDEX OVERWRITE talk_message_talk ON talk_message FIELDS talk;
DEFINE INDEX OVERWRITE talk_message_by ON talk_message FIELDS by;
DEFINE INDEX OVERWRITE talk_message_at ON talk_message FIELDS at_ns;

-- Who takes part in a conversation (its writers and the people named) and
-- up to when each has read it, keyed [talk, person].
DEFINE TABLE OVERWRITE talk_reader SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE talk ON talk_reader TYPE record<talk> READONLY;
DEFINE FIELD OVERWRITE person ON talk_reader TYPE string READONLY;
DEFINE FIELD OVERWRITE read_at ON talk_reader TYPE option<datetime>;
DEFINE INDEX OVERWRITE talk_reader_talk ON talk_reader FIELDS talk;
DEFINE INDEX OVERWRITE talk_reader_person ON talk_reader FIELDS person;

-- Two people's conversation, its messages and its two readers: the same
-- shapes as a record's, in tables of their own.
DEFINE TABLE OVERWRITE chat SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE about ON chat TYPE option<string>;
-- The two people, in order.
DEFINE FIELD OVERWRITE one ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE other ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE screen ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE label ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE last_at ON chat TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE chat_one ON chat FIELDS one;
DEFINE INDEX OVERWRITE chat_other ON chat FIELDS other;

DEFINE TABLE OVERWRITE chat_message SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE talk ON chat_message TYPE record<chat> READONLY;
DEFINE FIELD OVERWRITE by ON chat_message TYPE option<string>;
DEFINE FIELD OVERWRITE text ON chat_message TYPE option<string>
    ASSERT $value IS NONE OR (string::len($value) >= 1 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE taken_back_at ON chat_message TYPE option<datetime>;
DEFINE FIELD OVERWRITE at ON chat_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE at_ns ON chat_message TYPE int VALUE fn::at_ns(at);
DEFINE INDEX OVERWRITE chat_message_talk ON chat_message FIELDS talk;
DEFINE INDEX OVERWRITE chat_message_at ON chat_message FIELDS at_ns;

DEFINE TABLE OVERWRITE chat_reader SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE talk ON chat_reader TYPE record<chat> READONLY;
DEFINE FIELD OVERWRITE person ON chat_reader TYPE string READONLY;
DEFINE FIELD OVERWRITE read_at ON chat_reader TYPE option<datetime>;
DEFINE INDEX OVERWRITE chat_reader_talk ON chat_reader FIELDS talk;
DEFINE INDEX OVERWRITE chat_reader_person ON chat_reader FIELDS person;

-- The rule a person accepts before writing to another (A33): one-to-one
-- messages are for work alone. Which wording, and when, keyed by the person;
-- a rule of use, not a consent.
-- Group channels (spec 178, B41): a team's or a subject's conversation, its
-- members and what each has read. A message may name members it mentions.
-- Messages are kept with no end unless a workspace admin sets a retention;
-- the night's sweep then deletes those older than it. Not an announcement:
-- an announcement is one-way, a channel is people talking.
DEFINE TABLE OVERWRITE channel SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON channel TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE topic ON channel TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- `team`: everybody may see it and join; `topic`: only its members do.
DEFINE FIELD OVERWRITE kind ON channel TYPE string
    ASSERT $value IN ['team', 'topic'] DEFAULT 'team';
DEFINE FIELD OVERWRITE created_by ON channel TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON channel TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE last_at ON channel TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE channel_last ON channel FIELDS last_at;
DEFINE INDEX OVERWRITE channel_name ON channel FIELDS name;

DEFINE TABLE OVERWRITE channel_member SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE channel ON channel_member TYPE record<channel> READONLY;
DEFINE FIELD OVERWRITE person ON channel_member TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE read_at ON channel_member TYPE option<datetime>;
DEFINE FIELD OVERWRITE at ON channel_member TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE channel_member_once ON channel_member FIELDS channel, person UNIQUE;
DEFINE INDEX OVERWRITE channel_member_person ON channel_member FIELDS person;

DEFINE TABLE OVERWRITE channel_message SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE channel ON channel_message TYPE record<channel> READONLY;
DEFINE FIELD OVERWRITE by ON channel_message TYPE option<string>;
DEFINE FIELD OVERWRITE text ON channel_message TYPE option<string>
    ASSERT $value IS NONE OR (string::len($value) >= 1 AND string::len($value) <= 2000);
-- The members this message names, by their accounts.
DEFINE FIELD OVERWRITE mentions ON channel_message TYPE array<record<app_user>>
    DEFAULT [];
DEFINE FIELD OVERWRITE taken_back_at ON channel_message TYPE option<datetime>;
DEFINE FIELD OVERWRITE at ON channel_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE at_ns ON channel_message TYPE int VALUE fn::at_ns(at);
DEFINE INDEX OVERWRITE channel_message_channel ON channel_message FIELDS channel;
DEFINE INDEX OVERWRITE channel_message_by ON channel_message FIELDS by;
DEFINE INDEX OVERWRITE channel_message_at ON channel_message FIELDS at_ns;

DEFINE TABLE OVERWRITE chat_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON chat_rule TYPE string READONLY;
DEFINE FIELD OVERWRITE version ON chat_rule TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE accepted_at ON chat_rule TYPE datetime;

-- How many years each kind is kept, where the owner said:
-- `talk_setting:pairs` (one or two) and `talk_setting:records` (never fewer
-- than the workspace keeps its records, checked where it is set).
DEFINE TABLE OVERWRITE talk_setting SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE years ON talk_setting TYPE int ASSERT $value >= 1 AND $value <= 50;

-- The menu's order for everybody in the workspace (spec 081): its groups, and
-- the screens inside them, as the owner arranged them. One row, `current`,
-- written at a version in the statement that checks it; none, or empty lists,
-- is the product's own order. A group or a screen not named comes after those
-- named, in the product's order, so a module switched on later comes in at
-- the end of its group. Who arranged it is the chain's to say.
DEFINE TABLE OVERWRITE menu_order SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE groups ON menu_order TYPE array<string>;
DEFINE FIELD OVERWRITE screens ON menu_order TYPE array<string>;
DEFINE FIELD OVERWRITE version ON menu_order TYPE int ASSERT $value > 0;

-- Version 42 (spec 131): the owner's note on a module's screens, one a
-- module (its id the module's key): a reminder rather than a record, shown at
-- the top of every screen of that module to everybody, the managers, or only
-- the owner; changed at the version read.
DEFINE TABLE OVERWRITE module_note SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE text ON module_note TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE audience ON module_note TYPE string DEFAULT 'everybody'
    ASSERT $value IN ['everybody', 'managers', 'owner'];
DEFINE FIELD OVERWRITE written_by ON module_note TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON module_note TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE module_note_version_moves ON TABLE module_note
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"module_notes.stale","field":"version"}' };

-- Version 43 (spec 133): a series changed by the owner at the version read
-- (its prefix and its padding; its count raised, never lowered), and one
-- whose shape a law sets (an e-invoice's sixteen characters) marked by its
-- module, so its prefix and padding stay. Taking a number leaves the version
-- where it is: it moves by one or not at all.
DEFINE FIELD OVERWRITE version ON number_series TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE fixed ON number_series TYPE bool DEFAULT false;
DEFINE EVENT OVERWRITE number_series_version_moves ON TABLE number_series
    WHEN $event = "UPDATE" AND $before.version != NONE
        AND $after.version != $before.version
        AND $after.version != $before.version + 1
    THEN { THROW '{"code":"series.stale","field":"version"}' };

-- Version 44 (spec 133): a report sent on a schedule. A leader names a
-- screen (and its period), the addresses it goes to, how often and at what
-- hour; at its time the screen is drawn as that person is then, its PDF and,
-- where it has rows, its CSV kept as files and queued in the outbox within
-- the mail's limits, or, past what a mail carries, a link of the
-- workspace's own to each file for seven days. Changed at the version read.
DEFINE TABLE OVERWRITE report_schedule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE title ON report_schedule TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE surface ON report_schedule TYPE string
    ASSERT string::len($value) > 0;
-- The screen's own title, a code, as the list says it.
DEFINE FIELD OVERWRITE screen ON report_schedule TYPE string;
DEFINE FIELD OVERWRITE period ON report_schedule TYPE option<string>
    ASSERT $value = NONE OR $value IN ['today', 'this_week', 'this_month', 'last_month', 'this_quarter', 'this_year'];
DEFINE FIELD OVERWRITE language ON report_schedule TYPE string
    ASSERT $value IN ['en', 'tr', 'de'];
DEFINE FIELD OVERWRITE recipients ON report_schedule TYPE array<string>
    ASSERT array::len($value) > 0 AND array::len($value) <= 10;
DEFINE FIELD OVERWRITE every ON report_schedule TYPE string
    ASSERT $value IN ['day', 'week', 'month'];
DEFINE FIELD OVERWRITE hour ON report_schedule TYPE int
    ASSERT $value >= 0 AND $value <= 23;
-- Monday is 1 (a week's), and the first to the 28th (a month's).
DEFINE FIELD OVERWRITE weekday ON report_schedule TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 7);
DEFINE FIELD OVERWRITE day ON report_schedule TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 28);
DEFINE FIELD OVERWRITE active ON report_schedule TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE next_at ON report_schedule TYPE datetime;
DEFINE FIELD OVERWRITE next_ns ON report_schedule TYPE int VALUE fn::at_ns(next_at);
DEFINE FIELD OVERWRITE last_at ON report_schedule TYPE option<datetime>;
DEFINE FIELD OVERWRITE made_by ON report_schedule TYPE record<app_user>;
DEFINE FIELD OVERWRITE created_at ON report_schedule TYPE datetime
    DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON report_schedule TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE report_schedule_version_moves ON TABLE report_schedule
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
        AND !($before.next_ns = NONE AND $after.next_ns != NONE AND $before.next_at = $after.next_at)
    THEN { THROW '{"code":"reports.schedule_stale","field":"version"}' };
DEFINE INDEX OVERWRITE report_schedule_due ON report_schedule FIELDS active, next_ns;

-- One time a schedule ran: what it did, the files it kept and until when a
-- link opens them. The files go after seven days; the row, after a year.
DEFINE TABLE OVERWRITE report_run SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE schedule ON report_run TYPE record<report_schedule>;
DEFINE FIELD OVERWRITE at ON report_run TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE state ON report_run TYPE string
    ASSERT $value IN ['attached', 'linked', 'not_allowed', 'not_made'];
DEFINE FIELD OVERWRITE why ON report_run TYPE option<string>;
DEFINE FIELD OVERWRITE bytes ON report_run TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE files ON report_run TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE until ON report_run TYPE option<datetime>;
DEFINE INDEX OVERWRITE report_run_schedule ON report_run FIELDS schedule, at;

-- Version 44 (spec 133), the import: a job asked to hand back the rows that
-- did not go in keeps, once it is over, a file of them with their reasons, in
-- the language it was started with. Read from the file before the file goes.
DEFINE FIELD OVERWRITE partial ON import_job TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE language ON import_job TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE rejected ON import_job TYPE option<record<attachment>>;

-- Version 44 (spec 133): a quote's and an invoice's own opening and closing
-- words, the workspace's, for each language a page is printed in; its id the
-- kind and the language. Changed at the version read.
DEFINE TABLE OVERWRITE document_words SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON document_words TYPE string READONLY
    ASSERT $value IN ['quote', 'invoice'];
DEFINE FIELD OVERWRITE language ON document_words TYPE string READONLY
    ASSERT $value IN ['en', 'tr', 'de'];
DEFINE FIELD OVERWRITE opening ON document_words TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE closing ON document_words TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE changed_by ON document_words TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON document_words TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE document_words_version_moves ON TABLE document_words
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"branding.words_stale","field":"version"}' };

-- Version 45 (spec 134): fields of the workspace's own on a kind of record —
-- a partner, a product, a sample — defined by the owner. The platform's
-- tables, so no workspace's schema changes for them: a definition here, and
-- one row of values per record below.
DEFINE TABLE OVERWRITE custom_field SCHEMAFULL PERMISSIONS FOR select FULL;
-- The kind of record, as the chain names it (`partner`), and the field's own
-- key, both plain words and both what the field is: a field for something
-- else is another field.
DEFINE FIELD OVERWRITE kind ON custom_field TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE key ON custom_field TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
-- What a person reads beside it, in the workspace's own words.
DEFINE FIELD OVERWRITE label ON custom_field TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE type ON custom_field TYPE string READONLY
    ASSERT $value IN ['text', 'number', 'day', 'choice', 'html'];
-- A choice's options, in order; none for any other type.
DEFINE FIELD OVERWRITE choices ON custom_field TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE choices.* ON custom_field TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
-- Whether a list of its kind finds a record by it.
DEFINE FIELD OVERWRITE searched ON custom_field TYPE bool DEFAULT false;
-- Whether it is somebody's personal data: its values go with the record's
-- person when they are erased, and never into the chain.
DEFINE FIELD OVERWRITE personal ON custom_field TYPE bool DEFAULT false;
-- A rule table that answers its value from the record's other fields of the
-- workspace's own (decision 3): read, never typed.
DEFINE FIELD OVERWRITE rule ON custom_field TYPE option<string>;
-- Where it stands among its kind's fields, lowest first.
DEFINE FIELD OVERWRITE position ON custom_field TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE created_at ON custom_field TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON custom_field TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE custom_field_version_moves ON TABLE custom_field
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"fields.stale","field":"version"}' };
DEFINE INDEX OVERWRITE custom_field_key ON custom_field FIELDS kind, key UNIQUE;
-- A choice holds one of its options, and a field that answers from a rule is
-- not a choice of the person's.
DEFINE EVENT OVERWRITE custom_field_holds_together ON TABLE custom_field
    WHEN $event IN ["CREATE", "UPDATE"] AND (
        ($after.type = 'choice' AND array::len($after.choices) = 0)
        OR ($after.type != 'choice' AND array::len($after.choices) > 0))
    THEN { THROW '{"code":"fields.choices_are_for_a_choice","field":"choices"}' };

-- A record's values of the workspace's own fields: one row per record, its
-- values by key, read and corrected at one version as every record is. Its id
-- is the kind and the record's id, so there is never a second row for one.
DEFINE TABLE OVERWRITE custom_value SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON custom_value TYPE string READONLY;
DEFINE FIELD OVERWRITE record ON custom_value TYPE string READONLY;
DEFINE FIELD OVERWRITE values ON custom_value TYPE object FLEXIBLE DEFAULT {};
DEFINE FIELD OVERWRITE changed_at ON custom_value TYPE datetime VALUE time::now();
DEFINE FIELD OVERWRITE version ON custom_value TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE custom_value_version_moves ON TABLE custom_value
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"fields.values_stale","field":"version"}' };
DEFINE INDEX OVERWRITE custom_value_record ON custom_value FIELDS kind, record UNIQUE;

-- A table of the owner's that answers a value from conditions (spec 134,
-- decision 3): a customer's group and an amount give a discount, an amount
-- gives who approves. The first row whose conditions all hold answers; none
-- does, and the table's default does.
DEFINE TABLE OVERWRITE rule_table SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE key ON rule_table TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE name ON rule_table TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
-- The inputs its conditions read, by name.
DEFINE FIELD OVERWRITE inputs ON rule_table TYPE array<string>
    ASSERT array::len($value) > 0 AND array::len($value) <= 8;
DEFINE FIELD OVERWRITE inputs.* ON rule_table TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE default ON rule_table TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON rule_table TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON rule_table TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE rule_table_version_moves ON TABLE rule_table
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"rules.stale","field":"version"}' };
DEFINE INDEX OVERWRITE rule_table_key ON rule_table FIELDS key UNIQUE;

-- One row of a rule table: its conditions, each on one input (equal, in,
-- between), and its answer. `when` is the conditions as the owner wrote them,
-- read back on the screen; `conditions` is what the server made of them.
DEFINE TABLE OVERWRITE rule_row SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE table ON rule_row TYPE record<rule_table> READONLY;
DEFINE FIELD OVERWRITE position ON rule_row TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE when ON rule_row TYPE string;
DEFINE FIELD OVERWRITE conditions ON rule_row TYPE array<object> FLEXIBLE;
DEFINE FIELD OVERWRITE answer ON rule_row TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE version ON rule_row TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE rule_row_version_moves ON TABLE rule_row
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"rules.row_stale","field":"version"}' };
DEFINE INDEX OVERWRITE rule_row_table ON rule_row FIELDS table, position;

-- A tier's first step may be answered by a rule table (decision 3): the table
-- is asked with the request's amount, subject and transition, and its answer
-- is the role that decides first.
DEFINE FIELD OVERWRITE first_step_from ON approval_policy TYPE option<string>;

-- Approval on any write (decision 4): a request under `action:<name>` runs the
-- write itself once it is approved, after the decision, and says here how
-- that went — `done`, or the code it was refused with: written once, on a
-- request already approved, and nothing else of it changes with it (the
-- event `approval_request_is_resolved_once` above lets that one write by).
DEFINE FIELD OVERWRITE written ON approval_request TYPE option<string>;
-- A digest of what the asker's card showed, when an assistant's card asked:
-- the approved write is refused when it would write something else.
DEFINE FIELD OVERWRITE reviewed ON approval_request TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE ran ON approval_request TYPE option<string>;

-- Version 46 (spec 135): a workspace's own scripts. The engine is a crate;
-- these rows are the platform's, so no module builds Rhai.
DEFINE TABLE OVERWRITE script SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON script TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE created_by ON script TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON script TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON script TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE script_version_moves ON TABLE script
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"scripts.stale","field":"version"}' };

DEFINE TABLE OVERWRITE script_version SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE script ON script_version TYPE string READONLY;
DEFINE FIELD OVERWRITE n ON script_version TYPE int READONLY;
DEFINE FIELD OVERWRITE text ON script_version TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 20000;
-- The server rewrites this when a draft's text or grants change, so it is
-- not readonly. A run still refuses a row whose digest is not that hash.
DEFINE FIELD OVERWRITE digest ON script_version TYPE string;
DEFINE FIELD OVERWRITE grants ON script_version TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE grants.* ON script_version TYPE string;
DEFINE FIELD OVERWRITE status ON script_version TYPE string
    ASSERT $value IN ['draft', 'approved', 'retired']
    DEFAULT 'draft';
DEFINE FIELD OVERWRITE operations ON script_version TYPE int DEFAULT 100000
    ASSERT $value > 0 AND $value <= 100000;
DEFINE FIELD OVERWRITE wall_ms ON script_version TYPE int DEFAULT 2000
    ASSERT $value > 0 AND $value <= 2000;
DEFINE FIELD OVERWRITE calls ON script_version TYPE int DEFAULT 50
    ASSERT $value > 0 AND $value <= 50;
DEFINE FIELD OVERWRITE authors ON script_version TYPE option<array<string>>;
DEFINE FIELD OVERWRITE approved_by ON script_version TYPE option<string>;
DEFINE FIELD OVERWRITE approved_at ON script_version TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON script_version TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE script_version_n ON script_version FIELDS script, n UNIQUE;

DEFINE TABLE OVERWRITE script_run SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE script ON script_run TYPE string READONLY;
DEFINE FIELD OVERWRITE n ON script_run TYPE int READONLY;
DEFINE FIELD OVERWRITE who ON script_run TYPE string READONLY;
DEFINE FIELD OVERWRITE at ON script_run TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE input ON script_run TYPE object FLEXIBLE DEFAULT {};
DEFINE FIELD OVERWRITE answer ON script_run TYPE object FLEXIBLE DEFAULT {};
DEFINE FIELD OVERWRITE log ON script_run TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE elapsed_ms ON script_run TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE ended ON script_run TYPE string
    ASSERT $value IN ['ok', 'operations', 'time', 'memory', 'depth', 'calls', 'refused', 'error'];
DEFINE FIELD OVERWRITE personal ON script_run TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE event ON script_run TYPE option<string>;

DEFINE TABLE OVERWRITE script_subscription SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE asked_by ON script_subscription TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE script ON script_subscription TYPE string READONLY;
DEFINE FIELD OVERWRITE event ON script_subscription TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$/;
DEFINE FIELD OVERWRITE created_at ON script_subscription TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE script_subscription_once ON script_subscription FIELDS script, event UNIQUE;

-- Version 48: written before a script runs for an event, so a second
-- delivery of that event finds the claim and does not run the script again.
-- `run` and `ended` are filled in after the run, including a run refused
-- for depth, which is why they are not readonly. A claim that still has
-- no run after ten minutes is shown as did not finish; the screen says
-- that, and this row does not store a new ended value for it.
DEFINE TABLE OVERWRITE script_claim SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE script ON script_claim TYPE string READONLY;
DEFINE FIELD OVERWRITE event ON script_claim TYPE string READONLY;
DEFINE FIELD OVERWRITE run ON script_claim TYPE option<string>;
DEFINE FIELD OVERWRITE ended ON script_claim TYPE option<string>;
DEFINE FIELD OVERWRITE at ON script_claim TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE script_claim_once ON script_claim FIELDS script, event UNIQUE;

-- Version 54 (spec 153): the workspace's starting menu, and one person's own
-- choice of it. No `menu_default` row means advanced, so a workspace that
-- already exists keeps today's menu when this is applied. A workspace being
-- born is given simple by `identity::migrate`, not by this file, because this
-- file is also what an old workspace reads. A person's choice is keyed by
-- their account. Erasure deletes it with the account.
DEFINE TABLE OVERWRITE menu_default SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE mode ON menu_default TYPE string
    ASSERT $value IN ['simple', 'advanced'];

DEFINE TABLE OVERWRITE menu_choice SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE mode ON menu_choice TYPE string
    ASSERT $value IN ['simple', 'advanced'];

-- Version 55 (spec 153): one number per person per screen, how many times
-- they opened it. Not a log of when, and not a row of the audit chain. The
-- id is a hash of the person and the screen, so a second opening updates the
-- same row. Erasure deletes the person's rows with the account. A sandbox
-- ending drops the workspace, and these rows with it.
DEFINE TABLE OVERWRITE screen_open SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON screen_open TYPE string
    ASSERT string::len($value) = 26;
DEFINE FIELD OVERWRITE screen ON screen_open TYPE string
    ASSERT string::len($value) <= 80
        AND $value = /^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)+$/;
DEFINE FIELD OVERWRITE times ON screen_open TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE screen_open_once ON screen_open FIELDS person, screen UNIQUE;

-- Version 56 (spec 153): the screens one person starred, newest last. One row,
-- keyed by the account. No row means they have none yet, so the first sign-in
-- can copy this browser's stars once and a later sign-in does not do it again.
-- A screen is a surface id. Erasure deletes the row with the account. A
-- sandbox ending drops the workspace, and this row with it.
DEFINE TABLE OVERWRITE menu_star SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE screens ON menu_star TYPE array<string> DEFAULT []
    ASSERT array::len($value) <= 200;
DEFINE FIELD OVERWRITE screens.* ON menu_star TYPE string
    ASSERT $value = /^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)+$/;

-- Version 57 (spec 153): that this person has been shown the short tour.
-- One row, keyed by the account. No row means they have not, so a new person
-- and a demo visitor are shown it once. People already in a workspace are
-- marked when the schema moves to this version, in identity::migrate, so
-- shipping this does not interrupt them. Erasure deletes the row with the
-- account. A sandbox ending drops the workspace, and this row with it.
DEFINE TABLE OVERWRITE menu_tour SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE seen ON menu_tour TYPE bool DEFAULT true;

-- A short link (spec 178): a code that opens a page, and how many times it
-- was opened. The count is one number on this row. The opener is not stored.
DEFINE TABLE OVERWRITE short_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON short_link TYPE string
    ASSERT $value = /^[a-z0-9]{8}$/;
DEFINE FIELD OVERWRITE url ON short_link TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE title ON short_link TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE clicks ON short_link TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE created_at ON short_link TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE short_link_code ON short_link FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE source ON short_link TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE medium ON short_link TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE campaign ON short_link TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);

-- Where a lead, a quote or an order came from (spec 178): source, medium and
-- campaign. One row per record. Nothing of who arrived is stored.
DEFINE TABLE OVERWRITE record_utm SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON record_utm TYPE string
    ASSERT $value INSIDE ['lead', 'quote', 'order'];
DEFINE FIELD OVERWRITE ref ON record_utm TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE source ON record_utm TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE medium ON record_utm TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE campaign ON record_utm TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE INDEX OVERWRITE record_utm_once ON record_utm FIELDS kind, ref UNIQUE;

-- A rating of one record (spec 178). The score is a number from 1 to 5.
-- The link secret is kept only as a digest. Who gave the score is not stored.
-- The mail address stays on the mail row.
DEFINE TABLE OVERWRITE rating_invite SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE token_hash ON rating_invite TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE kind ON rating_invite TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE ref ON rating_invite TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE used ON rating_invite TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON rating_invite TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE rating_invite_token ON rating_invite FIELDS token_hash UNIQUE;

DEFINE TABLE OVERWRITE rating SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON rating TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE ref ON rating TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE score ON rating TYPE int
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE created_at ON rating TYPE datetime DEFAULT time::now() READONLY;

-- An activity on a record, or a person's own to-do with no record (spec 178).
-- The state a screen shows (planned, today, overdue, done) is worked out from
-- done and the due day, not stored, so a night passing does not leave a row
-- saying yesterday was still planned.
DEFINE TABLE OVERWRITE activity_type SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON activity_type TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE name ON activity_type TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE icon ON activity_type TYPE string
    ASSERT $value = /^[a-z0-9-]{1,40}$/;
DEFINE FIELD OVERWRITE default_days ON activity_type TYPE int
    ASSERT $value >= 0 AND $value <= 3650;
DEFINE FIELD OVERWRITE default_assignee ON activity_type TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE created_at ON activity_type TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE activity_type_code ON activity_type FIELDS code UNIQUE;

DEFINE TABLE OVERWRITE activity SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE record_table ON activity TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_.]{0,60}$/;
DEFINE FIELD OVERWRITE record_id ON activity TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE type ON activity TYPE record<activity_type>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE summary ON activity TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE note ON activity TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE due_on ON activity TYPE string
    ASSERT $value = /^[0-9]{4}-[0-9]{2}-[0-9]{2}$/;
DEFINE FIELD OVERWRITE assignee ON activity TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE done ON activity TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE done_at ON activity TYPE option<datetime>;
DEFINE FIELD OVERWRITE feedback ON activity TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE created_at ON activity TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON activity TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE activity_assignee ON activity FIELDS assignee, done, due_on;
DEFINE INDEX OVERWRITE activity_record ON activity FIELDS record_table, record_id;
DEFINE EVENT OVERWRITE activity_record_is_whole ON TABLE activity
    WHEN $event != "DELETE"
        AND (($after.record_table = NONE) != ($after.record_id = NONE))
    THEN { THROW '{"code":"activities.record_half","field":"record"}' };
DEFINE EVENT OVERWRITE activity_version_moves ON TABLE activity
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"activities.stale","field":"version"}' };

-- A named list of activity types, each due a number of days after the plan
-- is launched on a record (spec 178). The activities themselves are ordinary
-- rows; the plan only remembers the steps.
DEFINE TABLE OVERWRITE activity_plan SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON activity_plan TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE created_at ON activity_plan TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON activity_plan TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE activity_plan_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE plan ON activity_plan_line TYPE record<activity_plan>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE type ON activity_plan_line TYPE record<activity_type>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE offset_days ON activity_plan_line TYPE int
    ASSERT $value >= -365 AND $value <= 3650;
DEFINE FIELD OVERWRITE summary ON activity_plan_line TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE position ON activity_plan_line TYPE int
    ASSERT $value >= 0;
DEFINE INDEX OVERWRITE activity_plan_line_plan ON activity_plan_line FIELDS plan, position;

-- A filter one person saved for one screen, or one a manager has shared
-- (spec 178). The spec is the search, the equals and the grouping. It is
-- not a query.
DEFINE TABLE OVERWRITE saved_filter SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON saved_filter TYPE string
    ASSERT string::len($value) = 26;
DEFINE FIELD OVERWRITE surface ON saved_filter TYPE string
    ASSERT string::len($value) <= 80
        AND $value = /^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$/;
DEFINE FIELD OVERWRITE name ON saved_filter TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE shared ON saved_filter TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE spec ON saved_filter TYPE object FLEXIBLE;
DEFINE FIELD OVERWRITE version ON saved_filter TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE created_at ON saved_filter TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE saved_filter_named ON saved_filter FIELDS user, surface, name UNIQUE;

-- A workspace's password policy (spec 178). One row. Absent, a password is
-- at least twelve characters and nothing else is asked: no letter, no digit,
-- no symbol, no lock for a quiet session, no two-step invitation, no mail
-- when a new device signs in. The owner or a manager writes the row.
DEFINE TABLE OVERWRITE password_policy SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE least ON password_policy TYPE int DEFAULT 12
    ASSERT $value >= 8 AND $value <= 128;
DEFINE FIELD OVERWRITE letter ON password_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE digit ON password_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE symbol ON password_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE idle_minutes ON password_policy TYPE option<int>
    ASSERT $value = NONE OR ($value >= 5 AND $value <= 1440);
DEFINE FIELD OVERWRITE invite_second_step ON password_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE tell_new_device ON password_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON password_policy TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE password_policy_version_moves ON TABLE password_policy
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"identity.password_policy_stale","field":"version"}' };

-- One invitation to two-step sign-in per account, so a second sign-in does
-- not mail it again.
DEFINE TABLE OVERWRITE second_step_invite SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON second_step_invite TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sent_at ON second_step_invite TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE second_step_invite_user ON second_step_invite FIELDS user UNIQUE;

-- A device an account has already signed in from (`safari/phone`). The
-- first time is a new device and may be mailed.
DEFINE TABLE OVERWRITE known_device SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON known_device TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE device ON known_device TYPE string
    ASSERT string::matches($value, '^[a-z]+/[a-z]+$');
DEFINE FIELD OVERWRITE seen_at ON known_device TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE known_device_once ON known_device FIELDS user, device UNIQUE;

-- A dashboard one person built from cards (spec 178). The spec is the cards.
-- It is not a query. A ready dashboard is not a row.
DEFINE TABLE OVERWRITE saved_dashboard SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON saved_dashboard TYPE string
    ASSERT string::len($value) = 26;
DEFINE FIELD OVERWRITE name ON saved_dashboard TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE spec ON saved_dashboard TYPE object FLEXIBLE;
DEFINE FIELD OVERWRITE version ON saved_dashboard TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE created_at ON saved_dashboard TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE saved_dashboard_named ON saved_dashboard FIELDS user, name UNIQUE;

-- The country package this workspace chose (spec 186). No row means the
-- country was never chosen, and the old seeds still run. tr is the only
-- package this build stores. The id is `chosen`: one workspace, one package.
DEFINE TABLE OVERWRITE workspace_country SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE package ON workspace_country TYPE string
    ASSERT $value = "tr";

-- The workspace's own settings (spec 210, schema 100). One row, `the`,
-- written by the owner; no row is a workspace that chose nothing. `language`
-- is the language its people read in until they choose their own, before
-- their device's: a registry tag, or none. The action checks the tag against
-- the registry; the shape is checked here as on `app_user.language`.
DEFINE TABLE OVERWRITE workspace_setting SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE language ON workspace_setting TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Za-z]{2,8}(-[A-Za-z0-9]{1,8})*$');
DEFINE FIELD OVERWRITE updated_at ON workspace_setting TYPE datetime
    DEFAULT time::now()
    VALUE time::now();

-- A company in the workspace (spec 189). A group keeps one row per company
-- here, and every record of a company-tagged table names one. A one-company
-- workspace has exactly one row, `company:the`, written when this schema is
-- applied, so every record it already held belongs to it by that default.
DEFINE TABLE OVERWRITE company SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON company TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE tax_number ON company TYPE option<string>;
DEFINE FIELD OVERWRITE tax_office ON company TYPE option<string>;
DEFINE FIELD OVERWRITE address ON company TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON company TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON company TYPE int DEFAULT 1;
-- The partner that is this company (spec 189, schema 92). None until the
-- books are brought up to date, which writes one. `record<partner>` types
-- the link and does not require the partner table while this schema is
-- applied, and it does not check the row: a company can exist before its
-- partner is written.
DEFINE FIELD OVERWRITE partner ON company TYPE option<record<partner>>;
-- Where answers to this company's mail go (spec 076), set
-- by an owner or a manager who belongs to this company; none, and its mail
-- carries no Reply-To. Until the first company says its own, its mail keeps
-- the workspace's address from before (`tenant.reply_to`).
DEFINE FIELD OVERWRITE reply_to ON company TYPE option<string>;

-- A person's membership in a company (spec 189). A person may be a member of
-- one or several; a company with no row for them is not theirs to read or
-- write. The pair is unique, so adding somebody twice changes nothing.
DEFINE TABLE OVERWRITE company_member SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE company ON company_member TYPE record<company>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE user ON company_member TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON company_member TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE company_member_once ON company_member FIELDS company, user UNIQUE;
DEFINE INDEX OVERWRITE company_member_user ON company_member FIELDS user;
-- Company lists contain names from the books even after acknowledgement.
DEFINE EVENT OVERWRITE company_member_leaves_lists ON TABLE company_member
    WHEN $event = 'DELETE' OR ($event = 'UPDATE' AND
        ($before.company != $after.company OR $before.user != $after.user))
    THEN {
        LET $company = record::id($before.company);
        LET $member = record::id($before.user);
        DELETE (SELECT VALUE id FROM notification WHERE company = $company AND user = $member
            AND params.active != NONE);
    };

-- The record a person's company session signs in as (spec 189). The id is
-- the person's id. `companies` is what `$auth.companies` reads, so a
-- company-tagged table can refuse another company's row in the database.
-- The membership rows already say the same thing, so this is not a secret.
DEFINE TABLE OVERWRITE company_actor SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON company_actor TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE companies ON company_actor TYPE array<record<company>>;
DEFINE INDEX OVERWRITE company_actor_user ON company_actor FIELDS user UNIQUE;

-- A directory people sign in with (spec 178, B53). The address and how a
-- person is found are the workspace's. The service password is `ldap_secret`.
-- A person is remembered only as their distinguished name and the lasting id
-- the directory keeps for them (`ldap_person`). A group name maps to a role
-- (`ldap_group`). An owner's word that the next sign-in with an address opens
-- an account is `ldap_link`.
DEFINE TABLE OVERWRITE ldap_server SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE url ON ldap_server TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE starttls ON ldap_server TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE mode ON ldap_server TYPE string ASSERT $value IN ["dn", "search"];
DEFINE FIELD OVERWRITE base ON ldap_server TYPE option<string>;
DEFINE FIELD OVERWRITE filter ON ldap_server TYPE option<string>;
DEFINE FIELD OVERWRITE bind_dn ON ldap_server TYPE option<string>;
DEFINE FIELD OVERWRITE user_dn ON ldap_server TYPE option<string>;
DEFINE FIELD OVERWRITE set_at ON ldap_server TYPE datetime;
DEFINE FIELD OVERWRITE version ON ldap_server TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE ldap_server_version_moves ON TABLE ldap_server
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"auth.ldap_stale","field":"version"}' };

DEFINE TABLE OVERWRITE ldap_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON ldap_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON ldap_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON ldap_secret TYPE datetime;

DEFINE TABLE OVERWRITE ldap_group SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE dn ON ldap_group TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE role ON ldap_group TYPE string
    ASSERT $value IN ["owner", "manager", "operator", "accountant", "staff"];
DEFINE INDEX OVERWRITE ldap_group_dn ON ldap_group FIELDS dn UNIQUE;

DEFINE TABLE OVERWRITE ldap_person SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON ldap_person TYPE record<app_user>;
DEFINE FIELD OVERWRITE dn ON ldap_person TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
-- The directory's lasting id (`entryUUID`, or `objectGUID` in Active
-- Directory) when it gives one: that id, and not the address or the name,
-- opens the account. A name moves with an address in the name mode, so it is
-- the person only where the directory gives no id, and two rows may hold one
-- name when one of them has an id.
DEFINE FIELD OVERWRITE uid ON ldap_person TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
DEFINE INDEX OVERWRITE ldap_person_user ON ldap_person FIELDS user UNIQUE;
DEFINE INDEX OVERWRITE ldap_person_dn ON ldap_person FIELDS dn;
DEFINE INDEX OVERWRITE ldap_person_uid ON ldap_person FIELDS uid UNIQUE;

-- An owner's word (spec 178, B53): the next directory sign-in with `address`
-- links `user`, which the directory would not link alone — an owner's
-- account, or one another person in the directory holds. Spent on that
-- sign-in.
DEFINE TABLE OVERWRITE ldap_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON ldap_link TYPE record<app_user>;
DEFINE FIELD OVERWRITE address ON ldap_link TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE at ON ldap_link TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE ldap_link_user ON ldap_link FIELDS user UNIQUE;
DEFINE INDEX OVERWRITE ldap_link_address ON ldap_link FIELDS address UNIQUE;

-- Web Push (spec 178, B47). The signing key and a browser's auth secret are
-- sealed. The endpoint and the browser's public key are the subscription.
-- WebRTC is not stored here.
DEFINE TABLE OVERWRITE push_vapid SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE public ON push_vapid TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE set_at ON push_vapid TYPE datetime;

DEFINE TABLE OVERWRITE push_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON push_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON push_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON push_secret TYPE datetime;

DEFINE TABLE OVERWRITE push_subscription SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE user ON push_subscription TYPE record<app_user>;
DEFINE FIELD OVERWRITE endpoint ON push_subscription TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE p256dh ON push_subscription TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE set_at ON push_subscription TYPE datetime;
DEFINE INDEX OVERWRITE push_subscription_endpoint ON push_subscription FIELDS endpoint UNIQUE;
DEFINE INDEX OVERWRITE push_subscription_user ON push_subscription FIELDS user;

DEFINE TABLE OVERWRITE push_auth SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE endpoint ON push_auth TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE sealed ON push_auth TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON push_auth TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON push_auth TYPE datetime;
DEFINE INDEX OVERWRITE push_auth_endpoint ON push_auth FIELDS endpoint UNIQUE;

-- An automation rule (spec 178): when a record is created, a field changes
-- to a value, a date field is reached, or a schedule is due, and a filter
-- matches, its actions run once. The webhook secret is `automation_secret`.
-- A rule's own writes do not trigger it again.
DEFINE TABLE OVERWRITE automation_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON automation_rule TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE asked_before ON automation_rule TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE owner ON automation_rule TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE model ON automation_rule TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE trigger ON automation_rule TYPE string
    ASSERT $value IN ["created", "field", "date", "schedule"];
DEFINE FIELD OVERWRITE field ON automation_rule TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE to_value ON automation_rule TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE filter_field ON automation_rule TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE filter_equals ON automation_rule TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE enabled ON automation_rule TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE next_at ON automation_rule TYPE option<datetime>;
DEFINE FIELD OVERWRITE every_seconds ON automation_rule TYPE option<int>
    ASSERT $value = NONE OR ($value >= 60 AND $value <= 31622400);
DEFINE FIELD OVERWRITE at_hour ON automation_rule TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 23);
-- Version 114. A rule from before has none, and is older than any with one.
DEFINE FIELD OVERWRITE created_at ON automation_rule TYPE option<datetime>
    DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON automation_rule TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE automation_rule_version_moves ON TABLE automation_rule
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"automation.stale","field":"version"}' };
DEFINE INDEX OVERWRITE automation_rule_model ON automation_rule FIELDS model, trigger, enabled;

DEFINE TABLE OVERWRITE automation_action SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE rule ON automation_action TYPE record<automation_rule>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON automation_action TYPE string
    ASSERT $value IN ["write", "mail", "activity", "webhook", "sms"];
DEFINE FIELD OVERWRITE field ON automation_action TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE written ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE address ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
-- A ready text the mail is written from (spec 178); its subject and body take
-- the place of the two below, filled from the record the rule fired on.
DEFINE FIELD OVERWRITE template ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 80;
DEFINE FIELD OVERWRITE subject ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE activity_type ON automation_action TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE activity_summary ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE webhook_url ON automation_action TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE position ON automation_action TYPE int ASSERT $value >= 0;
DEFINE INDEX OVERWRITE automation_action_rule ON automation_action FIELDS rule, position;

DEFINE TABLE OVERWRITE automation_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE action ON automation_secret TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE sealed ON automation_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON automation_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON automation_secret TYPE datetime;
DEFINE INDEX OVERWRITE automation_secret_action ON automation_secret FIELDS action UNIQUE;

DEFINE TABLE OVERWRITE automation_run SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE rule ON automation_run TYPE record<automation_rule>;
DEFINE FIELD OVERWRITE event_key ON automation_run TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 1200;
DEFINE FIELD OVERWRITE model ON automation_run TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE record_id ON automation_run TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE outcome ON automation_run TYPE string
    ASSERT $value IN ["started", "done", "refused"];
DEFINE FIELD OVERWRITE detail ON automation_run TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE at ON automation_run TYPE datetime;
DEFINE INDEX OVERWRITE automation_run_once ON automation_run FIELDS rule, event_key UNIQUE;

-- A write whose rules were not run because the chain was already eight deep.
-- The next pass of `automation.due` runs them. The record is JSON, bounded,
-- and the row is deleted once that pass has considered it.
DEFINE TABLE OVERWRITE automation_wait SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE approval_chain ON automation_wait TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE triggered_by ON automation_wait TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE unknown_origin ON automation_wait TYPE option<bool> READONLY;
DEFINE FIELD OVERWRITE model ON automation_wait TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE record_id ON automation_wait TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE before_json ON automation_wait TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 100000;
DEFINE FIELD OVERWRITE after_json ON automation_wait TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 100000;
DEFINE FIELD OVERWRITE at ON automation_wait TYPE datetime;
-- Whose write it was and who asked for it (version 119).
DEFINE FIELD OVERWRITE asked_by ON automation_wait TYPE option<array<string>>;

-- A goal, a challenge and a badge (spec 178). A score is a whole number,
-- written by the scheduled job while today sits inside the challenge.
-- Nothing measured yet is zero, not a failure. A badge is given once.
-- The badge table is goal_badge: `badge` already belongs to trainings.
-- The measured rows are whatever the member may read.
DEFINE TABLE OVERWRITE goal SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON goal TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE model ON goal TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE measure ON goal TYPE string
    ASSERT $value IN ["count", "sum"];
DEFINE FIELD OVERWRITE sum_field ON goal TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE who_field ON goal TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE who_record ON goal TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE on_field ON goal TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE filter_field ON goal TYPE option<string>
    ASSERT $value = NONE OR $value = /^[a-z][a-z0-9_]{0,40}$/;
DEFINE FIELD OVERWRITE filter_equals ON goal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE target ON goal TYPE int ASSERT $value > 0;

DEFINE TABLE OVERWRITE goal_badge SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON goal_badge TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;

DEFINE TABLE OVERWRITE challenge SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON challenge TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE goal ON challenge TYPE record<goal>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE starts ON challenge TYPE string
    ASSERT $value = /^[0-9]{4}-[0-9]{2}-[0-9]{2}$/;
DEFINE FIELD OVERWRITE ends ON challenge TYPE string
    ASSERT $value = /^[0-9]{4}-[0-9]{2}-[0-9]{2}$/;
-- `earned` is the link. The table is `goal_badge`, and a field of that name
-- would make `record::id` read the table when the link is empty.
DEFINE FIELD OVERWRITE earned ON challenge TYPE option<record<goal_badge>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE TABLE OVERWRITE challenge_member SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE challenge ON challenge_member TYPE record<challenge>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON challenge_member TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE challenge_member_once ON challenge_member FIELDS challenge, person UNIQUE;

DEFINE TABLE OVERWRITE score SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE challenge ON score TYPE record<challenge>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON score TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE value ON score TYPE int;
DEFINE INDEX OVERWRITE score_once ON score FIELDS challenge, person UNIQUE;

DEFINE TABLE OVERWRITE goal_award SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE earned ON goal_award TYPE record<goal_badge>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON goal_award TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE person ON goal_award TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE challenge ON goal_award TYPE record<challenge>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE at ON goal_award TYPE datetime;
DEFINE INDEX OVERWRITE goal_award_once ON goal_award FIELDS earned, person, challenge UNIQUE;

-- Incoming mail (spec 178, schema 76): one mailbox the workspace reads over
-- IMAP, the aliases a message is filed by, and which message already landed
-- so a second fetch does not land it twice. The password is sealed and no
-- takeout carries it (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE mail_box SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE host ON mail_box TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 253;
DEFINE FIELD OVERWRITE port ON mail_box TYPE int ASSERT $value > 0 AND $value < 65536;
DEFINE FIELD OVERWRITE security ON mail_box TYPE string
    ASSERT $value IN ["tls", "starttls", "none"];
DEFINE FIELD OVERWRITE account ON mail_box TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE folder ON mail_box TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200 DEFAULT "INBOX";
DEFINE FIELD OVERWRITE set_at ON mail_box TYPE datetime;
DEFINE FIELD OVERWRITE version ON mail_box TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mail_box_version_moves ON TABLE mail_box
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"mail.box_stale","field":"version"}' };

DEFINE TABLE OVERWRITE mail_box_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON mail_box_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON mail_box_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON mail_box_secret TYPE datetime;

DEFINE TABLE OVERWRITE mail_alias SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE local ON mail_alias TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;
DEFINE FIELD OVERWRITE target ON mail_alias TYPE string
    ASSERT $value IN ["channel", "lead", "ticket", "opening"];
DEFINE FIELD OVERWRITE record ON mail_alias TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE INDEX OVERWRITE mail_alias_local ON mail_alias FIELDS local UNIQUE;

DEFINE TABLE OVERWRITE mail_fetched SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE message_id ON mail_fetched TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE alias ON mail_fetched TYPE option<string>;
DEFINE FIELD OVERWRITE landed ON mail_fetched TYPE option<string>;
DEFINE FIELD OVERWRITE target ON mail_fetched TYPE string
    ASSERT $value IN ["channel", "lead", "ticket", "opening", "reply", "none", "unreadable"];
DEFINE FIELD OVERWRITE at ON mail_fetched TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE mail_fetched_message ON mail_fetched FIELDS message_id UNIQUE;
-- Version 104: a letter waits until its work is
-- written. `done` is false while its record or its files are still to be
-- written; a row from before is done, as it was read. `record` is the id the
-- new record is written under, drawn once and kept for every later try.
-- `claim` and `claimed_at` say which reader holds a waiting letter and since
-- when: an old claim, or none, is taken over by the next read.
DEFINE FIELD OVERWRITE done ON mail_fetched TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE record ON mail_fetched TYPE option<string>;
DEFINE FIELD OVERWRITE claim ON mail_fetched TYPE option<string>;
DEFINE FIELD OVERWRITE claimed_at ON mail_fetched TYPE option<datetime>;
-- Version 105: a waiting letter a reader cannot land on its own waits for
-- the owner instead (`review`): `unsure` when a reader stopped before 104 and
-- nothing says whether its record was written; `moved` when its address
-- lands somewhere else now than when it was claimed; `gone` when no address
-- of the workspace takes it now. The owner's word is `approved` (land it at
-- the next read, where its address lands now) or `left` (it is done,
-- unlanded). `alias_record` is the channel or opening its address named when
-- it was claimed.
DEFINE FIELD OVERWRITE review ON mail_fetched TYPE option<string>
    ASSERT $value = NONE OR $value IN ["unsure", "moved", "gone", "refused", "approved", "left"];
-- Version 110: the refusal code for the owner and, for a letter without
-- a Message-ID, its key in the mailbox listing.
DEFINE FIELD OVERWRITE refusal ON mail_fetched TYPE option<string>;
DEFINE FIELD OVERWRITE listing ON mail_fetched TYPE option<string>;
DEFINE FIELD OVERWRITE alias_record ON mail_fetched TYPE option<string>;
-- Version 107: compare moves against the last claimed route. Once a record
-- exists, target keeps naming its table even if the owner approves a move.
DEFINE FIELD OVERWRITE alias_target ON mail_fetched TYPE option<string>;

-- One row per person per emoji on a channel message (spec 195, schema 93).
-- The same emoji again clears that one. Another emoji stays beside it.
-- A row written when one person held one emoji still fits: the unique key
-- is wider, and the row is not rewritten.
DEFINE TABLE OVERWRITE channel_reaction SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE message ON channel_reaction TYPE record<channel_message>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON channel_reaction TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE emoji ON channel_reaction TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 32;
DEFINE INDEX OVERWRITE channel_reaction_once ON channel_reaction FIELDS message, person, emoji UNIQUE;

-- The same on a record's message (spec 195). A record's conversation goes
-- in the takeout, so these rows do too.
DEFINE TABLE OVERWRITE talk_reaction SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE message ON talk_reaction TYPE record<talk_message>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON talk_reaction TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE emoji ON talk_reaction TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 32;
DEFINE INDEX OVERWRITE talk_reaction_once ON talk_reaction FIELDS message, person, emoji UNIQUE;

-- A mailing list (spec 178, schema 78). Each address on it receives every post.
-- Schema 84: a moderated list holds a post until a named moderator approves
-- or rejects it. A list that accepts outside posts still holds a non-member's
-- post. A banned address is refused.
DEFINE TABLE OVERWRITE mail_group SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON mail_group TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE moderated ON mail_group TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE accepts_outside ON mail_group TYPE bool DEFAULT false;

DEFINE TABLE OVERWRITE mail_group_member SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE group ON mail_group_member TYPE record<mail_group>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE address ON mail_group_member TYPE string
    ASSERT string::is_email($value);
DEFINE INDEX OVERWRITE mail_group_member_once ON mail_group_member FIELDS group, address UNIQUE;

DEFINE TABLE OVERWRITE mail_group_moderator SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE group ON mail_group_moderator TYPE record<mail_group>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE address ON mail_group_moderator TYPE string
    ASSERT string::is_email($value);
DEFINE INDEX OVERWRITE mail_group_moderator_once ON mail_group_moderator FIELDS group, address UNIQUE;

DEFINE TABLE OVERWRITE mail_group_ban SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE group ON mail_group_ban TYPE record<mail_group>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE address ON mail_group_ban TYPE string
    ASSERT string::is_email($value);
DEFINE INDEX OVERWRITE mail_group_ban_once ON mail_group_ban FIELDS group, address UNIQUE;

DEFINE TABLE OVERWRITE mail_group_post SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE group ON mail_group_post TYPE record<mail_group>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sender ON mail_group_post TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE subject ON mail_group_post TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON mail_group_post TYPE string
    ASSERT string::len($value) <= 8000;
DEFINE FIELD OVERWRITE state ON mail_group_post TYPE string
    ASSERT $value IN ["waiting", "approved", "rejected"];
DEFINE FIELD OVERWRITE note ON mail_group_post TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE decided_by ON mail_group_post TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE INDEX OVERWRITE mail_group_post_state ON mail_group_post FIELDS state;

-- A rule that archives or deletes old rows (spec 178, schema 79). A preview
-- reads the same rows and writes nothing. A table that holds a secret is
-- refused before a query is built.
DEFINE TABLE OVERWRITE recycle_rule SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE table ON recycle_rule TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 41;
DEFINE FIELD OVERWRITE time_field ON recycle_rule TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 41;
DEFINE FIELD OVERWRITE days ON recycle_rule TYPE int
    ASSERT $value >= 1 AND $value <= 36500;
DEFINE FIELD OVERWRITE filter_field ON recycle_rule TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 41);
DEFINE FIELD OVERWRITE filter_value ON recycle_rule TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE mode ON recycle_rule TYPE string
    ASSERT $value IN ["archive", "delete"];
DEFINE FIELD OVERWRITE enabled ON recycle_rule TYPE bool DEFAULT true;

-- Passkey public credentials and their one-time ceremony state (spec 206,
-- schema 97). The credential id is unique in the workspace but is never returned
-- as metadata. No private key or biometric data leaves the authenticator.
DEFINE TABLE OVERWRITE passkey SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE user ON passkey TYPE record<app_user>;
DEFINE FIELD OVERWRITE credential_key ON passkey TYPE string;
DEFINE FIELD OVERWRITE credential ON passkey TYPE string;
DEFINE FIELD OVERWRITE counter ON passkey TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE name ON passkey TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 100;
DEFINE FIELD OVERWRITE created_at ON passkey TYPE datetime READONLY;
DEFINE FIELD OVERWRITE last_used_at ON passkey TYPE option<datetime>;
DEFINE FIELD OVERWRITE revoked_at ON passkey TYPE option<datetime>;
DEFINE INDEX OVERWRITE passkey_credential_unique ON passkey FIELDS credential_key UNIQUE;
DEFINE INDEX OVERWRITE passkey_user ON passkey FIELDS user;

-- Registration is bound to this workspace, account and session; authentication
-- only to this workspace and one short-lived sign-in flow. Both carry the
-- canonical origin and RP ID. Finish deletes the row before verification, so
-- no response or challenge can be spent twice. Takeouts exclude this state.
DEFINE TABLE OVERWRITE passkey_ceremony SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE user ON passkey_ceremony TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE session ON passkey_ceremony TYPE option<record<session>>;
DEFINE FIELD OVERWRITE kind ON passkey_ceremony TYPE string
    ASSERT $value IN ['registration', 'authentication'];
DEFINE FIELD OVERWRITE name ON passkey_ceremony TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 100);
DEFINE FIELD OVERWRITE origin ON passkey_ceremony TYPE string;
DEFINE FIELD OVERWRITE rp_id ON passkey_ceremony TYPE string;
DEFINE FIELD OVERWRITE state ON passkey_ceremony TYPE string;
DEFINE FIELD OVERWRITE created_at ON passkey_ceremony TYPE datetime READONLY;
DEFINE FIELD OVERWRITE expires_at ON passkey_ceremony TYPE datetime;
DEFINE INDEX OVERWRITE passkey_ceremony_user ON passkey_ceremony FIELDS user;
DEFINE INDEX OVERWRITE passkey_ceremony_expiry ON passkey_ceremony FIELDS expires_at;

-- A forgotten password (spec 178, schema 80). The token is random and stored
-- only as a hash. It lasts thirty minutes, works once, and asking again
-- cancels every older one for that person. No takeout carries the rows.
DEFINE TABLE OVERWRITE password_reset SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE token_hash ON password_reset TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE user ON password_reset TYPE record<app_user>;
DEFINE FIELD OVERWRITE created_at ON password_reset TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON password_reset TYPE datetime;
DEFINE FIELD OVERWRITE used_at ON password_reset TYPE option<datetime>;
DEFINE INDEX OVERWRITE password_reset_token ON password_reset FIELDS token_hash UNIQUE;
DEFINE INDEX OVERWRITE password_reset_user ON password_reset FIELDS user;

-- How often a forgotten password was asked for, per address and per caller,
-- in one hour. The record's key is the window and an HMAC, never the address
-- and never the caller's. The same shape as `door_count`.
DEFINE TABLE OVERWRITE password_reset_count SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE since ON password_reset_count TYPE datetime;
DEFINE FIELD OVERWRITE since_ns ON password_reset_count TYPE int VALUE fn::at_ns(since);
DEFINE FIELD OVERWRITE count ON password_reset_count TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE password_reset_count_since ON password_reset_count FIELDS since_ns;

-- A member asks a manager to turn a module on (spec 178, schema 81).
-- The ask does not turn it on. Granting does; refusing leaves it off.
DEFINE TABLE OVERWRITE install_request SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE module ON install_request TYPE string
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE asked_by ON install_request TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON install_request TYPE string
    ASSERT $value IN ["open", "granted", "refused"];
DEFINE FIELD OVERWRITE decided_by ON install_request TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE decided_at ON install_request TYPE option<datetime>;
DEFINE INDEX OVERWRITE install_request_open ON install_request FIELDS module, state;

-- A person's own Google or Microsoft grant (spec 178, schema 82), beside the
-- workspace grant on `mail_oauth`. One person, one grant. The secret is sealed
-- and no takeout carries it (`door::KEPT_OUT`). `owner_key` is empty for the
-- workspace calendar and the person's id for theirs, so two people do not
-- share a cursor or a remote event. An empty string is a value, which a
-- missing one is not, so the unique link still holds the workspace's events.
DEFINE TABLE OVERWRITE person_account SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE person ON person_account TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE provider ON person_account TYPE string
    ASSERT $value IN ["gmail", "outlook"];
DEFINE FIELD OVERWRITE client_id ON person_account TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE account ON person_account TYPE string
    ASSERT string::is_email($value);
DEFINE FIELD OVERWRITE set_at ON person_account TYPE datetime;

DEFINE TABLE OVERWRITE person_oauth SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE person ON person_oauth TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sealed ON person_oauth TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON person_oauth TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON person_oauth TYPE datetime;

DEFINE FIELD OVERWRITE owner_key ON calendar_item TYPE string DEFAULT ""
    ASSERT string::len($value) <= 80;
DEFINE FIELD OVERWRITE owner_key ON calendar_link TYPE string DEFAULT ""
    ASSERT string::len($value) <= 80;
DEFINE FIELD OVERWRITE owner_key ON calendar_cursor TYPE string DEFAULT ""
    ASSERT string::len($value) <= 80;
DEFINE INDEX OVERWRITE calendar_link_remote ON calendar_link FIELDS provider, remote_id, owner_key UNIQUE;

-- Incoming IMAP may sign in with the workspace grant (spec 178). `password`
-- keeps the sealed password. `xoauth2` uses `mail_oauth` and keeps none.
DEFINE FIELD OVERWRITE auth ON mail_box TYPE string DEFAULT "password"
    ASSERT $value IN ["password", "xoauth2"];

-- A workspace signing certificate (spec 178, schema 83). PEM only: the
-- subject, the issuer and the two dates are what a person sees. The private
-- key is sealed on `signing_certificate_secret`, which no takeout carries.
-- PKCS#12 is not stored; nothing in this build reads it.
DEFINE TABLE OVERWRITE signing_certificate SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE label ON signing_certificate TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE subject ON signing_certificate TYPE string
    ASSERT string::len($value) <= 500;
DEFINE FIELD OVERWRITE issuer ON signing_certificate TYPE string
    ASSERT string::len($value) <= 500;
DEFINE FIELD OVERWRITE not_before ON signing_certificate TYPE datetime;
DEFINE FIELD OVERWRITE not_after ON signing_certificate TYPE datetime;
DEFINE FIELD OVERWRITE stored_by ON signing_certificate TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE stored_at ON signing_certificate TYPE datetime;

DEFINE TABLE OVERWRITE signing_certificate_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed ON signing_certificate_secret TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON signing_certificate_secret TYPE string
    ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE stored_at ON signing_certificate_secret TYPE datetime;

-- An agent's call to a gated action, kept for a person to decide (spec 211
-- §3). Nothing of the action ran: what would run is the action and its
-- input, once, as the person who approves it. Not spec 134's
-- approval_request: there the asker never decides, and here the person the
-- agent acts for may approve their own agent's proposal (question 2).
-- PERMISSIONS NONE: the input is what the action will be called with, a
-- secret included, and only the server reads it.
DEFINE TABLE OVERWRITE proposal SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE action ON proposal TYPE string READONLY
    ASSERT string::len($value) > 0;
-- The gated action's own permission, which whoever decides it must hold.
DEFINE FIELD OVERWRITE permission ON proposal TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE gate ON proposal TYPE string READONLY
    ASSERT $value IN ['money', 'legal', 'outgoing', 'confirm'];
DEFINE FIELD OVERWRITE input ON proposal TYPE object FLEXIBLE READONLY;
-- The agent's one line: no line break, at most 300 characters.
DEFINE FIELD OVERWRITE reason ON proposal TYPE string READONLY
    ASSERT string::len($value) <= 300 AND !string::contains($value, "\n");
-- Whose agent asked. Never option: there is no proposal nobody made.
DEFINE FIELD OVERWRITE proposed_by ON proposal TYPE record<app_user> READONLY
    ASSERT record::exists($value);
-- Who asked for the work the agent was carrying out (version 119).
DEFINE FIELD OVERWRITE approval_chain ON proposal TYPE option<array<string>> READONLY;
DEFINE FIELD OVERWRITE asked_before ON proposal TYPE option<array<record<app_user>>> READONLY;
DEFINE FIELD OVERWRITE lending ON proposal TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE connector ON proposal TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE workspace ON proposal TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE company ON proposal TYPE option<string> READONLY;
-- Written by the server from the workspace's clock, so a test's clock and the
-- rule below agree (ADR 0014, idiom 19).
DEFINE FIELD OVERWRITE created_at ON proposal TYPE datetime READONLY;
DEFINE FIELD OVERWRITE expires_at ON proposal TYPE datetime READONLY;
DEFINE FIELD OVERWRITE state ON proposal TYPE string DEFAULT 'waiting'
    ASSERT $value IN ['waiting', 'approved', 'rejected', 'expired'];
DEFINE FIELD OVERWRITE decided_by ON proposal TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE resolved_at ON proposal TYPE option<datetime>;
-- The proposal's own chain entry, by its number: the decision's entry names
-- it, so the two are linked by id.
DEFINE FIELD OVERWRITE entry ON proposal TYPE option<int>;
-- How the approved action's run went: done, waiting, or the code it was
-- refused with.
DEFINE FIELD OVERWRITE ran ON proposal TYPE option<string>;

-- Identical calls share one card until it is decided or expires.
DEFINE FIELD OVERWRITE pending_key ON proposal TYPE option<string>;
DEFINE INDEX OVERWRITE proposal_pending ON proposal FIELDS pending_key UNIQUE;
DEFINE INDEX OVERWRITE proposal_waiting ON proposal FIELDS state, created_at;

-- A proposal starts waiting, with seven days and not one more (question 7).
DEFINE EVENT OVERWRITE proposal_starts_waiting_for_seven_days ON TABLE proposal
    WHEN $event = "CREATE"
    THEN {
        IF $after.expires_at != $after.created_at + 7d {
            THROW '{"code":"agents.proposal_seven_days"}'
        };
        IF $after.state != 'waiting' OR $after.decided_by != NONE
            OR $after.resolved_at != NONE OR $after.ran != NONE {
            THROW '{"code":"agents.proposal_starts_waiting"}'
        };
    };

-- Decided once, and kept. Approved or rejected by somebody, inside its days;
-- expired only past them, by nobody. The one write let by afterwards is ran,
-- set once on an approved proposal. Its entry is named once.
DEFINE EVENT OVERWRITE proposal_is_decided_once ON TABLE proposal
    WHEN $event = "UPDATE"
    THEN {
        IF $before.entry != NONE AND $after.entry != $before.entry {
            THROW '{"code":"agents.proposal_kept"}'
        };
        IF $before.state = 'waiting' {
            IF $after.state = 'waiting' {
                IF $after.decided_by != NONE OR $after.resolved_at != NONE
                    OR $after.ran != NONE {
                    THROW '{"code":"agents.proposal_starts_waiting"}'
                };
            } ELSE IF $after.state = 'expired' {
                IF $after.decided_by != NONE OR $after.resolved_at = NONE
                    OR $after.resolved_at < $before.expires_at OR $after.ran != NONE {
                    THROW '{"code":"agents.proposal_not_yet_expired"}'
                };
            } ELSE {
                IF $after.decided_by = NONE OR $after.resolved_at = NONE
                    OR $after.ran != NONE {
                    THROW '{"code":"agents.proposal_decided_by_nobody"}'
                };
                IF $after.resolved_at >= $before.expires_at {
                    THROW '{"code":"agents.proposal_expired"}'
                };
            };
        } ELSE IF NOT ($before.state = 'approved' AND $before.ran = NONE
                       AND $after.ran != NONE AND $after.state = $before.state
                       AND $after.decided_by = $before.decided_by
                       AND $after.resolved_at = $before.resolved_at
                       AND $after.entry = $before.entry) {
            THROW '{"code":"agents.proposal_decided"}'
        };
    };
DEFINE EVENT OVERWRITE proposals_are_kept ON TABLE proposal
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"agents.proposal_kept"}' };

-- A document and its approval can both ask the books about a workspace
-- month, even when accounting has never been enabled.
DEFINE FUNCTION OVERWRITE fn::books_closed($day: string) -> bool {
    LET $month = type::record('fiscal_period', string::slice($day, 0, 7));
    RETURN IF record::exists($month) THEN $month.state = 'closed' ELSE false END;
};

-- An opening balance carries through months with no movements, too.
DEFINE FUNCTION OVERWRITE fn::books_closed_between($day: string, $today: string) -> bool {
    LET $first = string::slice($day, 0, 7);
    LET $last = string::slice($today, 0, 7);
    IF $first = $last { RETURN fn::books_closed($day) };
    IF !schema::table::exists('fiscal_period') { RETURN false };
    RETURN array::len(SELECT VALUE id FROM fiscal_period WHERE state = 'closed'
        AND record::id(id) >= $first AND record::id(id) <= $last LIMIT 1) > 0;
};

-- recompute
-- A secret being set up was the account's until spec 080, shown to every
-- sign-in of it: removed. Whoever was setting one up is shown a fresh one at
-- their next screen, and no app that is set up is touched.
DELETE authenticator WHERE confirmed_at = NONE;
-- Counts written before their keys were an HMAC held a plain SHA-256 of an
-- address, which is undone in minutes (yerly, 2026-10-05): removed. A count
-- is a quarter of an hour's, so removing them at any later upgrade loses
-- nothing either.
DELETE door_count;
DELETE call_count;
-- A tier written before tiers carried a version (spec 009) takes its first,
-- and with that write the scope its unique index reads. Two tiers already the
-- same would stop here and say which, rather than stay two.
UPDATE approval_policy SET version = 1 WHERE version = NONE;
-- A series written before series carried a version (spec 133) takes its
-- first, and says its shape is its own until its module says otherwise.
UPDATE number_series SET version = 1, fixed = false WHERE version = NONE;
-- Version 49: a session written before view_only existed holds NONE, and so
-- does an account written before trying existed. A bool or an int cannot be
-- NONE, so ending the session — or any other update of the row — was refused
-- (the company console, 2026-10-23). Both fields already default on a new
-- row. The other fields added to session, app_user and tenant after the
-- first schema are option and may stay empty: subject, wrong_codes, stepped,
-- device, trying_at, modules, reply_to, expires_at.
UPDATE session SET view_only = false WHERE view_only = NONE;
UPDATE app_user SET trying = 0 WHERE trying = NONE;
-- ADR 0043. A datetime index dropped trailing zeros, so a range missed a row
-- on a whole millisecond. The companion is nanoseconds, computed on write;
-- a row from before takes it here. The second time, nothing matches.
UPDATE job WHERE next_run_at != NONE AND next_run_ns = NONE;
UPDATE retry_key WHERE at_ns = NONE;
UPDATE webhook_delivery WHERE next_ns = NONE;
UPDATE mail WHERE next_ns = NONE;
UPDATE talk_message WHERE at_ns = NONE;
UPDATE chat_message WHERE at_ns = NONE;
UPDATE report_schedule WHERE next_ns = NONE;
-- Version 84: a list written before moderation has neither flag. A bool
-- cannot be NONE, so a later write of the row was refused.
UPDATE mail_group SET moderated = false WHERE moderated = NONE;
UPDATE mail_group SET accepts_outside = false WHERE accepts_outside = NONE;
-- Version 104: a letter remembered before it could wait is done. A bool
-- cannot be NONE, so a later write of the row would be refused.
UPDATE mail_fetched SET done = true WHERE done = NONE;
-- Version 105: a reader stopped before version 104 left a landing letter's
-- row with nothing landed, and the line above took it for done, so the
-- letter was skipped for ever. It stopped before its lander ran, or after
-- the lander wrote the record under an id of its own and before the row
-- said so: the row is the same, and a record from before 104 does not name
-- its letter. Landing it again could open a second record, so such a row
-- waits for the owner (`mail.waiting`). Since 104 every landing row has a
-- `record`, and one the owner decided has a `review`: this whole file runs
-- again at every later version, and holds neither again. A webhook letter
-- is not delivered again.
UPDATE mail_fetched SET done = false, review = 'unsure'
    WHERE done = true AND landed = NONE AND claim = NONE AND record = NONE
        AND review = NONE AND target IN ["channel", "lead", "ticket", "opening"];

-- Version 106 (ADR 0043): write the companion explicitly on old messages
-- so the unread range can see them. Later upgrades skip the filled rows.
UPDATE channel_message SET at_ns = fn::at_ns(at) WHERE at_ns = NONE;
