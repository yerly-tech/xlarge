-- The platform database: what belongs to no tenant.
--
-- One database holds the tenant registry, and each tenant holds everything
-- else. The previous system had no code path that created a real tenant at all;
-- customers were made by hand against the database, and a new one had no units,
-- no tax rates and no chart of accounts until somebody clicked three separate
-- buttons (the private legacy gaps notes, 2.6). This file is the answer to that.

DEFINE TABLE OVERWRITE tenant SCHEMAFULL;

-- The key is also the database name, so its shape is a rule rather than a
-- convention: anything else would put user input into an identifier.
DEFINE FIELD OVERWRITE key ON tenant TYPE string
    ASSERT $value = string::lowercase($value)
       AND string::len($value) > 0
       AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE name ON tenant TYPE string
    ASSERT string::len(string::trim($value)) > 0;

DEFINE FIELD OVERWRITE state ON tenant TYPE string
    ASSERT $value IN ["prospect", "trial", "active", "suspended", "exported", "deleted"]
    DEFAULT "prospect";

-- Every tenant has a place in time and a currency of record (ADR 0007). The
-- previous system had neither, and cast timestamps to Istanbul in 42 places
-- while using the server's clock in 16 others.
DEFINE FIELD OVERWRITE timezone ON tenant TYPE string DEFAULT "Europe/Istanbul";
DEFINE FIELD OVERWRITE base_currency ON tenant TYPE string
    ASSERT string::len($value) = 3
    DEFAULT "TRY";

-- The country package this workspace chose (spec 186). Empty until it
-- chooses. tr is the only package this build stores. The package follows
-- the country, not the base currency.
DEFINE FIELD OVERWRITE country ON tenant TYPE option<string>
    ASSERT $value = NONE OR $value = "tr";

DEFINE FIELD OVERWRITE created_at ON tenant TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON tenant TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON tenant TYPE int DEFAULT 1;
-- Where answers to the workspace's mail went before each company said its own
-- (spec 076): kept for the first company's mail until that
-- company says its own (`company.reply_to`), and cleared then. Nothing sets it.
DEFINE FIELD OVERWRITE reply_to ON tenant TYPE option<string>;

DEFINE INDEX OVERWRITE tenant_key_unique ON tenant FIELDS key UNIQUE;

-- A workspace with a last day: a sandbox somebody made to try the product
-- (ADR 0026). Absent for every workspace a business keeps. A sweep on the
-- server that serves it removes it once the day has passed.
-- An unclaimed demo has no visitor clock. Its marker survives a restart
-- so unfinished preparations can be discarded without touching live trials.
DEFINE FIELD OVERWRITE demo_pending ON tenant TYPE option<bool>;
DEFINE FIELD OVERWRITE demo_started_at ON tenant TYPE option<datetime>;
DEFINE FIELD OVERWRITE expires_at ON tenant TYPE option<datetime>;
-- Nanoseconds, written here rather than by `fn::at_ns`: that function lives
-- in the workspace database, and a name is defined in one file (ADR 0043).
DEFINE FIELD OVERWRITE expires_ns ON tenant TYPE option<int>
    VALUE IF expires_at = NONE THEN NONE ELSE time::nano(expires_at) END;
DEFINE INDEX OVERWRITE tenant_expires ON tenant FIELDS expires_ns;

-- The lifecycle, kept by the database. A tenant that can go from deleted back
-- to active is not a lifecycle, it is a column.
DEFINE EVENT OVERWRITE tenant_state_machine ON TABLE tenant
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            prospect: ["trial", "active", "deleted"],
            trial: ["active", "suspended", "exported", "deleted"],
            active: ["suspended", "exported", "deleted"],
            suspended: ["active", "exported", "deleted"],
            exported: ["deleted"],
            deleted: []
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"tenant.illegal_transition","field":"state"}'
        };
    };

-- Optimistic concurrency, as on every table (ADR 0009).
-- Filling `expires_ns` on a sandbox that already had a last day moves no
-- version and no `expires_at` (ADR 0043). A tenant with no last day, and every
-- other write, still moves the version.
DEFINE EVENT OVERWRITE tenant_version_moves ON TABLE tenant
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
        AND !($before.expires_ns = NONE AND $after.expires_ns != NONE
              AND $before.expires_at = $after.expires_at)
    THEN { THROW '{"code":"tenant.stale","field":"version"}' };

-- What a tenant may use.
--
-- Fail-closed: no row means denied, so a module that nobody granted is a module
-- that cannot be called, however it is reached. The rows live here, in the
-- platform's own database, rather than inside the tenant: a hosted customer
-- owns their data and does not own the question of what they have paid for. A
-- self-hoster owns both, and grants themselves everything with one command.
DEFINE TABLE OVERWRITE entitlement SCHEMAFULL;

DEFINE FIELD OVERWRITE tenant ON entitlement TYPE string;
DEFINE FIELD OVERWRITE module ON entitlement TYPE string;
DEFINE FIELD OVERWRITE enabled ON entitlement TYPE bool DEFAULT true;
-- A module the trial left behind (spec 145): lists and records open, nothing
-- is written, and the row is still the row. The registry refuses every write.
DEFINE FIELD OVERWRITE read_only ON entitlement TYPE bool DEFAULT false;
-- Why, and until when. A trial that never ends is a trial nobody remembers to
-- close, and a grant nobody wrote a reason for is a grant nobody dares revoke.
DEFINE FIELD OVERWRITE note ON entitlement TYPE option<string>;
DEFINE FIELD OVERWRITE until ON entitlement TYPE option<datetime>;
DEFINE FIELD OVERWRITE granted_at ON entitlement TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON entitlement TYPE datetime
    DEFAULT time::now()
    VALUE time::now();

DEFINE INDEX OVERWRITE entitlement_unique ON entitlement FIELDS tenant, module UNIQUE;

-- One row per workspace that every switch of its modules by its owner writes
-- first, in the switch's own transaction (spec 081). Two people switching at
-- once write this one key, so one of them goes again and reads what the other
-- did: without it, one switching products off while the other switched stock
-- on would both read "nothing that is on needs it" and leave stock on with no
-- products under it.
DEFINE TABLE OVERWRITE entitlement_turn SCHEMAFULL;
DEFINE FIELD OVERWRITE turns ON entitlement_turn TYPE int DEFAULT 0;

-- The modules a workspace on this server has for nothing (spec 084): the list
-- the hosted server was started with, written at its boot, so every process
-- that makes or serves its workspaces, its operator's commands included,
-- reads the same one. No row is a server of one's own, where every community
-- module is free (R4). Only the server writes it.
DEFINE TABLE OVERWRITE entitlement_free SCHEMAFULL;
DEFINE FIELD OVERWRITE modules ON entitlement_free TYPE array<string>;

-- A workspace's plan (spec 145), kept for the trial: which shape it started
-- on, the one app it keeps, and the days. Users are unlimited (spec 146), so
-- there is no seat count. No row is a server of one's own: entitlements stay
-- as they were granted, and every community module is free. The hosted
-- service writes one at boot for each workspace that has none, marked
-- grandfathered, and does not touch what that workspace already uses.
-- `paid_until` is a day, `YYYY-MM-DD`.
-- `kept_app` is the one app the free plan keeps, beside the core.
-- `trial_started`, `trial_ends` and `readonly_until` are days, `YYYY-MM-DD`.
-- `language` is `tr`, `en` or `de`, for the trial's mail.
-- `warned_23` and `warned_28` remember that each reminder was queued once.
DEFINE TABLE OVERWRITE workspace_plan SCHEMAFULL;
DEFINE FIELD OVERWRITE plan ON workspace_plan TYPE string
    ASSERT $value IN ["ucretsiz", "standart", "kurumsal"];
DEFINE FIELD OVERWRITE paid_until ON workspace_plan TYPE option<string>;
DEFINE FIELD OVERWRITE kept_app ON workspace_plan TYPE option<string>;
DEFINE FIELD OVERWRITE grandfathered ON workspace_plan TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE trial_started ON workspace_plan TYPE option<string>;
DEFINE FIELD OVERWRITE trial_ends ON workspace_plan TYPE option<string>;
DEFINE FIELD OVERWRITE language ON workspace_plan TYPE option<string>;
DEFINE FIELD OVERWRITE readonly_until ON workspace_plan TYPE option<string>;
DEFINE FIELD OVERWRITE warned_23 ON workspace_plan TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE warned_28 ON workspace_plan TYPE bool DEFAULT false;
-- Seats were how many people could sign in (spec 145). Spec 146 removes them.
REMOVE FIELD IF EXISTS seats ON workspace_plan;

-- A price list is a version (spec 146, spec 171). Amounts are minor units:
-- turkish-on-purpose: the lira's minor unit is named by its own name.
-- cents, euro cents, kuruş. Never a float. The record's id is the version.
-- `state` moves draft, then published, then retired. One published at a time.
-- `cap_*` is the month's ceiling for ordinary apps, in that currency.
-- The quarter (2.5 months) and the year (9 months) are derived from the
-- month; they are not stored. Spec 146's period percentages are gone.
DEFINE TABLE OVERWRITE price_list SCHEMAFULL;
DEFINE FIELD OVERWRITE version ON price_list TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE state ON price_list TYPE string
    ASSERT $value IN ["draft", "published", "retired"];
DEFINE FIELD OVERWRITE currency_source ON price_list TYPE string;
DEFINE FIELD OVERWRITE cap_usd ON price_list TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE cap_lira ON price_list TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE cap_eur ON price_list TYPE int ASSERT $value >= 0;
REMOVE FIELD IF EXISTS discount_quarter ON price_list;
REMOVE FIELD IF EXISTS discount_year ON price_list;
DEFINE FIELD OVERWRITE published_at ON price_list TYPE option<datetime>;
DEFINE FIELD OVERWRITE published_by ON price_list TYPE option<string>;
DEFINE FIELD OVERWRITE proposed_by ON price_list TYPE string;
DEFINE FIELD OVERWRITE sources ON price_list TYPE option<string>;
DEFINE FIELD OVERWRITE note ON price_list TYPE option<string>;

-- One line of a version: a catalog app, or a declared bundle, and its price
-- a month in each currency. `outside_cap` is an enterprise line the ordinary
-- cap does not cover, unless this version says otherwise.
DEFINE TABLE OVERWRITE price_line SCHEMAFULL;
DEFINE FIELD OVERWRITE version ON price_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE app ON price_line TYPE option<string>;
DEFINE FIELD OVERWRITE bundle ON price_line TYPE option<string>;
DEFINE FIELD OVERWRITE usd ON price_line TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE lira ON price_line TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE eur ON price_line TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE outside_cap ON price_line TYPE bool DEFAULT false;
DEFINE INDEX OVERWRITE price_line_version ON price_line FIELDS version;

-- Who changed a list, when, and the list before and after (spec 146).
DEFINE TABLE OVERWRITE price_history SCHEMAFULL;
DEFINE FIELD OVERWRITE version ON price_history TYPE int;
DEFINE FIELD OVERWRITE who ON price_history TYPE string;
DEFINE FIELD OVERWRITE at ON price_history TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE before ON price_history TYPE option<string>;
DEFINE FIELD OVERWRITE after ON price_history TYPE string;

-- What a workspace pays (spec 146, spec 171), in place of the plan's name
-- and its seats. The record's id is the workspace's key. `apps` are the ones
-- it pays for, `bundles` a line like the whole laboratory, `free_app` the
-- one that is free forever. Amounts elsewhere are minor units. Spec 146's
-- per-workspace discount is gone. `price_version` is the list it bought.
-- `grandfathered` is the flag the plan already had. A migration keeps
-- `paid_until`.
DEFINE TABLE OVERWRITE workspace_billing SCHEMAFULL;
DEFINE FIELD OVERWRITE apps ON workspace_billing TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE bundles ON workspace_billing TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE free_app ON workspace_billing TYPE option<string>;
DEFINE FIELD OVERWRITE period ON workspace_billing TYPE string DEFAULT "month"
    ASSERT $value IN ["month", "quarter", "year"];
DEFINE FIELD OVERWRITE paid_until ON workspace_billing TYPE option<string>;
DEFINE FIELD OVERWRITE price_version ON workspace_billing TYPE option<int>;
REMOVE FIELD IF EXISTS discount_kind ON workspace_billing;
REMOVE FIELD IF EXISTS discount_value ON workspace_billing;
REMOVE FIELD IF EXISTS discount_reason ON workspace_billing;
REMOVE FIELD IF EXISTS discount_ends ON workspace_billing;
DEFINE FIELD OVERWRITE country ON workspace_billing TYPE option<string>;
DEFINE FIELD OVERWRITE currency ON workspace_billing TYPE option<string>;
DEFINE FIELD OVERWRITE grandfathered ON workspace_billing TYPE bool DEFAULT false;

-- The day an app was turned on, so its own 30 free days can be counted.
-- The first day stays: turning it on again does not start the days over.
DEFINE TABLE OVERWRITE workspace_app SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON workspace_app TYPE string;
DEFINE FIELD OVERWRITE app ON workspace_app TYPE string;
DEFINE FIELD OVERWRITE since ON workspace_app TYPE string;
DEFINE INDEX OVERWRITE workspace_app_once ON workspace_app FIELDS tenant, app UNIQUE;

-- A card payment for the hosted service (spec 171). `conversation_id` is
-- our order id. `amount_kurus` is the month that was started. `state` is
-- started until a retrieve of SUCCESS for this id and this amount applies
-- it, once.
DEFINE TABLE OVERWRITE hosted_payment SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON hosted_payment TYPE string;
DEFINE FIELD OVERWRITE conversation_id ON hosted_payment TYPE string;
DEFINE FIELD OVERWRITE checkout_token ON hosted_payment TYPE option<string> DEFAULT NONE;
DEFINE FIELD OVERWRITE amount_kurus ON hosted_payment TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE period ON hosted_payment TYPE string
    ASSERT $value IN ["month"];
DEFINE FIELD OVERWRITE state ON hosted_payment TYPE string
    ASSERT $value IN ["started", "applied"];
-- The pre-information form, the distance contract, and the withdrawal
-- statement, each ticked before this order (spec 171). `consent_version`
-- is the wording. A row from before a field has none; a new order always
-- sets all three, the version and when.
DEFINE FIELD OVERWRITE pre_information ON hosted_payment TYPE option<bool> DEFAULT NONE;
DEFINE FIELD OVERWRITE distance_contract ON hosted_payment TYPE option<bool> DEFAULT NONE;
DEFINE FIELD OVERWRITE no_withdrawal ON hosted_payment TYPE option<bool> DEFAULT NONE;
DEFINE FIELD OVERWRITE consent_version ON hosted_payment TYPE option<string> DEFAULT NONE;
DEFINE FIELD OVERWRITE consent_at ON hosted_payment TYPE option<datetime> DEFAULT NONE;
DEFINE INDEX OVERWRITE hosted_payment_once ON hosted_payment FIELDS conversation_id UNIQUE;

-- A transfer the owner asked for (spec 171). `reference` is what the bank
-- memo carries. `amount_kurus` is the quarter (2.5 months) or the year (9
-- months). `state` is asked until the operator marks it received, or until
-- `expires_on` (seven days) lapses it. Receiving extends `paid_until` once.
DEFINE TABLE OVERWRITE transfer_request SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON transfer_request TYPE string;
DEFINE FIELD OVERWRITE reference ON transfer_request TYPE string;
DEFINE FIELD OVERWRITE period ON transfer_request TYPE string
    ASSERT $value IN ["quarter", "year"];
DEFINE FIELD OVERWRITE amount_kurus ON transfer_request TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE state ON transfer_request TYPE string
    ASSERT $value IN ["asked", "received", "lapsed"];
DEFINE FIELD OVERWRITE asked_on ON transfer_request TYPE string;
DEFINE FIELD OVERWRITE expires_on ON transfer_request TYPE string;
-- The same three boxes as a card order, kept with this request.
DEFINE FIELD OVERWRITE pre_information ON transfer_request TYPE option<bool> DEFAULT NONE;
DEFINE FIELD OVERWRITE distance_contract ON transfer_request TYPE option<bool> DEFAULT NONE;
DEFINE FIELD OVERWRITE no_withdrawal ON transfer_request TYPE option<bool> DEFAULT NONE;
DEFINE FIELD OVERWRITE consent_version ON transfer_request TYPE option<string> DEFAULT NONE;
DEFINE FIELD OVERWRITE consent_at ON transfer_request TYPE option<datetime> DEFAULT NONE;
-- The IBAN and the account holder this request showed, kept when it is asked,
-- so a later change of the box's account never reaches a
-- request already open. NONE only on a request asked before they were kept.
DEFINE FIELD OVERWRITE iban ON transfer_request TYPE option<string> READONLY DEFAULT NONE
    ASSERT $value = NONE OR (string::len($value) >= 15 AND string::len($value) <= 34);
DEFINE FIELD OVERWRITE holder ON transfer_request TYPE option<string> READONLY DEFAULT NONE;
DEFINE INDEX OVERWRITE transfer_request_once ON transfer_request FIELDS reference UNIQUE;

-- A billing change, the same shape as a list's history.
DEFINE TABLE OVERWRITE billing_history SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON billing_history TYPE string;
DEFINE FIELD OVERWRITE who ON billing_history TYPE string;
DEFINE FIELD OVERWRITE at ON billing_history TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE before ON billing_history TYPE option<string>;
DEFINE FIELD OVERWRITE after ON billing_history TYPE string;

-- A workspace made by signing up for the hosted service (spec 084): its key,
-- the company's domain, the terms and privacy notice its owner accepted, by
-- version, and when. The address is kept only as a pseudonym keyed with this
-- database's own secret (`sign_up_key`), enough to say "one workspace per
-- address"; the address itself is the workspace's owner's account. The row
-- of a workspace that is deleted stops counting for its address and domain at
-- once, counts for the day it was made in, and is removed by the sweep two
-- days on. Every reservation writes `sign_up_turn` first, in its own
-- transaction, so two at once cannot both take the last place
-- (`xlarge_platform::sign_up`).
DEFINE TABLE OVERWRITE sign_up SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON sign_up TYPE string;
DEFINE FIELD OVERWRITE address ON sign_up TYPE string;
DEFINE FIELD OVERWRITE domain ON sign_up TYPE string
    ASSERT string::len($value) > 2 AND string::len($value) <= 253;
DEFINE FIELD OVERWRITE tax_number ON sign_up TYPE option<string>;
DEFINE FIELD OVERWRITE terms ON sign_up TYPE string;
DEFINE FIELD OVERWRITE at ON sign_up TYPE datetime READONLY;
DEFINE INDEX OVERWRITE sign_up_tenant ON sign_up FIELDS tenant UNIQUE;
DEFINE INDEX OVERWRITE sign_up_address ON sign_up FIELDS address;
DEFINE INDEX OVERWRITE sign_up_domain ON sign_up FIELDS domain;

-- Trial claims survive the sweep of deleted sign-ups. Keep only a keyed
-- digest of the number here and omit shared mail domains.
DEFINE TABLE OVERWRITE business_trial SCHEMAFULL;
DEFINE FIELD OVERWRITE tax_key ON business_trial TYPE option<string>;
DEFINE FIELD OVERWRITE domain ON business_trial TYPE option<string>;
DEFINE INDEX OVERWRITE trial_tax ON business_trial FIELDS tax_key;
DEFINE INDEX OVERWRITE trial_domain ON business_trial FIELDS domain;

DEFINE TABLE OVERWRITE sign_up_turn SCHEMAFULL;
DEFINE FIELD OVERWRITE turns ON sign_up_turn TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE sign_up_key SCHEMAFULL;
DEFINE FIELD OVERWRITE secret ON sign_up_key TYPE string;

-- A workspace owner's own takeout (spec 082): asked for from a screen, made by
-- the server in the background, kept seven days in the file store under
-- `takeouts/<workspace>/`, outside the workspace's own files, so no takeout
-- carries another and a restore brings none back. One a workspace a day: the
-- unique index on the workspace and its day refuses the second in the one
-- statement that writes it, however many ask at once. Who asked is their
-- account's id, never their address. `lease_until` is how long the server
-- that is making it holds it; past it, another may take it over, and only
-- the server still holding it may finish or remove the file. `told_at` is
-- when the bell and the mail went, so a restart says so at its next round.
DEFINE TABLE OVERWRITE owner_takeout SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON owner_takeout TYPE string;
DEFINE FIELD OVERWRITE day ON owner_takeout TYPE string;
DEFINE FIELD OVERWRITE asked_by ON owner_takeout TYPE string;
DEFINE FIELD OVERWRITE asked_at ON owner_takeout TYPE datetime READONLY;
DEFINE FIELD OVERWRITE state ON owner_takeout TYPE string
    ASSERT $value IN ['waiting', 'making', 'ready', 'failed', 'gone'];
DEFINE FIELD OVERWRITE lease_until ON owner_takeout TYPE option<datetime>;
DEFINE FIELD OVERWRITE told_at ON owner_takeout TYPE option<datetime>;
DEFINE FIELD OVERWRITE made_at ON owner_takeout TYPE option<datetime>;
DEFINE FIELD OVERWRITE until ON owner_takeout TYPE option<datetime>;
DEFINE FIELD OVERWRITE bytes ON owner_takeout TYPE option<int>;
DEFINE FIELD OVERWRITE files ON owner_takeout TYPE option<int>;
DEFINE FIELD OVERWRITE downloads ON owner_takeout TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE owner_takeout_day ON owner_takeout FIELDS tenant, day UNIQUE;
DEFINE INDEX OVERWRITE owner_takeout_state ON owner_takeout FIELDS state;

-- A group of workspaces on one server (spec 083): a head whose owner reads
-- the members' figures together. The group's record is keyed by its head's
-- key. A workspace is in one group at most, asked or a member: the unique
-- index on `tenant` refuses a second row in the statement that writes it. A
-- member joins only by its own owner's word, from inside it
-- (`xlarge_platform::group`). The head is a member of its own group.
DEFINE TABLE OVERWRITE workspace_group SCHEMAFULL;
DEFINE FIELD OVERWRITE head ON workspace_group TYPE string;
DEFINE FIELD OVERWRITE name ON workspace_group TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE at ON workspace_group TYPE datetime READONLY;

DEFINE TABLE OVERWRITE group_member SCHEMAFULL;
DEFINE FIELD OVERWRITE head ON group_member TYPE string;
DEFINE FIELD OVERWRITE tenant ON group_member TYPE string;
DEFINE FIELD OVERWRITE state ON group_member TYPE string ASSERT $value IN ['asked', 'member'];
DEFINE FIELD OVERWRITE asked_at ON group_member TYPE datetime;
DEFINE FIELD OVERWRITE joined_at ON group_member TYPE option<datetime>;
DEFINE INDEX OVERWRITE group_member_tenant ON group_member FIELDS tenant UNIQUE;
DEFINE INDEX OVERWRITE group_member_head ON group_member FIELDS head;

-- An address a visitor gave to keep a demo laboratory open (spec 011): the
-- code went there, and news about XL goes there only when `news` was ticked.
-- Personal data, kept here and nowhere else — never in a log, never in the
-- sandbox, which is gone within the hour. Kept a year from `at`, then
-- removed by the demo's sweep; removed at once when the visitor asks
-- (`xlarge admin demo forget`).
DEFINE TABLE OVERWRITE demo_lead SCHEMAFULL;

DEFINE FIELD OVERWRITE email ON demo_lead TYPE string
    ASSERT string::len($value) > 3 AND string::len($value) <= 254;
DEFINE FIELD OVERWRITE news ON demo_lead TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE at ON demo_lead TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE at_ns ON demo_lead TYPE int VALUE time::nano(at);

DEFINE INDEX OVERWRITE demo_lead_at ON demo_lead FIELDS at_ns;
DEFINE INDEX OVERWRITE demo_lead_email ON demo_lead FIELDS email;

-- Every erasure's log entry, copied out of its workspace (spec 030): what a
-- restore of that workspace reads to put the erasures made after its takeout
-- back before anybody signs in. Never a value. Kept at least three years, like
-- the entry, and never changed.
DEFINE TABLE OVERWRITE erasure_copy SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON erasure_copy TYPE string READONLY;
-- The entry's id in its workspace.
DEFINE FIELD OVERWRITE entry ON erasure_copy TYPE string READONLY;
DEFINE FIELD OVERWRITE number ON erasure_copy TYPE int READONLY;
DEFINE FIELD OVERWRITE at ON erasure_copy TYPE datetime READONLY;
DEFINE FIELD OVERWRITE at_ns ON erasure_copy TYPE int VALUE time::nano(at);
DEFINE FIELD OVERWRITE kind ON erasure_copy TYPE string READONLY;
DEFINE FIELD OVERWRITE record ON erasure_copy TYPE string READONLY;
DEFINE FIELD OVERWRITE fields ON erasure_copy TYPE array<string> READONLY;
DEFINE FIELD OVERWRITE reason ON erasure_copy TYPE string READONLY;
DEFINE FIELD OVERWRITE request ON erasure_copy TYPE option<string> READONLY;
-- Account ids, as the workspace keeps them: who asked and who decided.
DEFINE FIELD OVERWRITE requested_by ON erasure_copy TYPE string READONLY;
DEFINE FIELD OVERWRITE decided_by ON erasure_copy TYPE string READONLY;
DEFINE FIELD OVERWRITE controller ON erasure_copy TYPE string READONLY;

DEFINE INDEX OVERWRITE erasure_copy_tenant ON erasure_copy FIELDS tenant, at_ns;
-- One fill of `at_ns` on a copy written before it existed; after that the row
-- is kept, as a copy inside three years is kept against deletion (ADR 0043).
DEFINE EVENT OVERWRITE erasure_copy_is_kept ON TABLE erasure_copy
    WHEN ($event = "UPDATE" AND $before.at_ns != NONE)
         OR ($event = "DELETE" AND $before.at > time::now() - 3y)
    THEN { THROW '{"code":"erasure.log_kept"}' };

-- How many mails the whole server sent on a day (spec 076), by its date in
-- UTC: the hosted service's sender is shared with other products' sign-in
-- codes, so every workspace's outbox together stops at a ceiling and leaves
-- the rest of the day to the codes. Taken one at a time, like a workspace's.
DEFINE TABLE OVERWRITE mail_day SCHEMAFULL;
DEFINE FIELD OVERWRITE sent ON mail_day TYPE int DEFAULT 0 ASSERT $value >= 0;

-- The one row `/health` overwrites. A database that answers a read and
-- refuses this write is down: full, read-only, or refusing. The row holds
-- a clock reading and nothing else, and it does not grow.
DEFINE TABLE OVERWRITE health_scratch SCHEMAFULL;
DEFINE FIELD OVERWRITE beat ON health_scratch TYPE datetime;

-- Which public host is a workspace's site (spec 179). The id is the host.
-- A subdomain of the site base is decided without this table. A custom
-- domain is a site only when its row says it has been proved.
DEFINE TABLE OVERWRITE site_host SCHEMAFULL;
DEFINE FIELD OVERWRITE tenant ON site_host TYPE string;
DEFINE FIELD OVERWRITE verified ON site_host TYPE bool DEFAULT false;
-- When this server saw the domain's proof. `verified` was the caller's word and
-- is kept only for an older binary.
DEFINE FIELD OVERWRITE proved_at ON site_host TYPE option<datetime>;
-- A proved host never changes hands: its holder lets go of it first.
DEFINE EVENT OVERWRITE site_host_stays ON TABLE site_host
    WHEN $event = "UPDATE" AND $before.proved_at != NONE AND $before.tenant != $after.tenant
    THEN { THROW '{"code":"site_host.taken","field":"domain"}' };

-- recompute
-- A workspace that already had a plan, or a grant, grew these fields when
-- the trial arrived (spec 145). A first apply has nothing to bring forward.
UPDATE workspace_plan SET warned_23 = warned_23 ?? false, warned_28 = warned_28 ?? false;
UPDATE entitlement SET read_only = read_only ?? false;
-- ADR 0043. Nanoseconds for the ranges that used to scan a datetime index.
UPDATE tenant WHERE expires_at != NONE AND expires_ns = NONE;
UPDATE demo_lead WHERE at_ns = NONE;
UPDATE erasure_copy WHERE at_ns = NONE;
-- Before version 21 only company domains could sign up.
FOR $signup IN (SELECT tenant, domain FROM sign_up WHERE tax_number = NONE) {
    IF (SELECT VALUE trial_started FROM type::record('workspace_plan', $signup.tenant))[0] != NONE {
        UPSERT type::record('business_trial', $signup.tenant) SET domain = $signup.domain;
    };
};
