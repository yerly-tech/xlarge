-- FROZEN: the workspace schema of commit bce99de (2026-11-10), the build the
-- hosted servers ran when this was taken: the platform's tenant file and every
-- community module's schema and extends file, in that build's order, with their
-- comment lines left out. The laboratory modules of that build live outside this
-- repository now and are not here. It is a fixture, not a file this build
-- applies: `main_walks::old_rows` puts a workspace on it, writes rows the way
-- that build could, and runs this build's boot over them. It stays as it is when
-- the schema moves on; that move is what it is here to catch.
--
-- Each section starts with a line `-- @@ <key> <version>`: `identity` is the
-- platform's tenant file, `<module>` a module's schema at its manifest's version,
-- `<module>__extends` its additions to the others' tables.

-- @@ identity 57
DEFINE TABLE OVERWRITE app_user SCHEMAFULL;

DEFINE FIELD OVERWRITE email ON app_user TYPE string
    ASSERT string::is_email($value) AND $value = string::lowercase($value);
DEFINE FIELD OVERWRITE name ON app_user TYPE string
    ASSERT string::len(string::trim($value)) > 0;

DEFINE FIELD OVERWRITE role ON app_user TYPE string
    ASSERT $value IN ["owner", "manager", "operator", "accountant", "staff"];

DEFINE FIELD OVERWRITE state ON app_user TYPE string
    ASSERT $value IN ["invited", "active", "disabled", "deleted"]
    DEFAULT "invited";

DEFINE FIELD OVERWRITE password_hash ON app_user TYPE option<string>;

DEFINE FIELD OVERWRITE failed_attempts ON app_user TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE locked_until ON app_user TYPE option<datetime>;
DEFINE FIELD OVERWRITE trying ON app_user TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE trying_at ON app_user TYPE option<datetime>;

DEFINE FIELD OVERWRITE created_at ON app_user TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON app_user TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON app_user TYPE int DEFAULT 1;

DEFINE INDEX OVERWRITE app_user_email_unique ON app_user FIELDS email UNIQUE;

DEFINE FIELD OVERWRITE modules ON app_user TYPE option<array<string>>;
DEFINE EVENT OVERWRITE leaders_are_not_narrowed ON TABLE app_user
    WHEN $event IN ["CREATE", "UPDATE"] AND $after.modules != NONE
        AND $after.role IN ["owner", "manager"]
    THEN { THROW '{"code":"identity.leaders_are_not_narrowed","field":"modules"}' };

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

DEFINE EVENT OVERWRITE last_owner_stays ON TABLE app_user
    WHEN ($event = "UPDATE"
            AND (($before.role = "owner" AND $after.role != "owner")
              OR ($before.state = "active" AND $after.state != "active" AND $after.role = "owner")))
        OR ($event = "DELETE" AND $before.role = "owner")
    THEN {
        LET $owners = count(SELECT id FROM app_user WHERE role = "owner" AND state = "active");
        LET $others = count(SELECT id FROM app_user WHERE state IN ["invited", "active"]);
        IF $owners < 1 AND !($after.state = "deleted" AND $others = 0) {
            THROW '{"code":"identity.last_owner","field":"role"}'
        };
    };

DEFINE TABLE OVERWRITE session SCHEMAFULL;

DEFINE FIELD OVERWRITE token_hash ON session TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE user ON session TYPE option<record<app_user>>;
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
        LET $a_connectors = $after.kind = "agent" AND $after.user != NONE
            AND string::starts_with($after.subject ?? "", "connector:");
        IF !($after.kind IN ["portal", "guest"]) AND !$a_guests_ticket AND !$a_connectors
            AND ($after.user = NONE OR $after.subject != NONE) {
            THROW '{"code":"identity.session_needs_a_person"}'
        };
    };
DEFINE FIELD OVERWRITE kind ON session TYPE string
    ASSERT $value IN ["person", "agent", "portal", "stream", "waiting", "guest"]
    DEFAULT "person";
DEFINE FIELD OVERWRITE wrong_codes ON session TYPE option<int>;
DEFINE FIELD OVERWRITE stepped ON session TYPE option<bool>;
DEFINE FIELD OVERWRITE created_at ON session TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON session TYPE datetime;
DEFINE FIELD OVERWRITE last_used_at ON session TYPE option<datetime>;
DEFINE FIELD OVERWRITE device ON session TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[a-z]+/[a-z]+$');
DEFINE FIELD OVERWRITE revoked_at ON session TYPE option<datetime>;
DEFINE FIELD OVERWRITE view_only ON session TYPE bool DEFAULT false;

DEFINE INDEX OVERWRITE session_token_unique ON session FIELDS token_hash UNIQUE;
DEFINE INDEX OVERWRITE session_user ON session FIELDS user;

DEFINE TABLE OVERWRITE login_code SCHEMAFULL;

DEFINE FIELD OVERWRITE code_hash ON login_code TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE user ON login_code TYPE record<app_user>;
DEFINE FIELD OVERWRITE created_at ON login_code TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON login_code TYPE datetime;
DEFINE FIELD OVERWRITE attempts ON login_code TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE used_at ON login_code TYPE option<datetime>;

DEFINE INDEX OVERWRITE login_code_user ON login_code FIELDS user;

DEFINE TABLE OVERWRITE join_code SCHEMAFULL;

DEFINE FIELD OVERWRITE address ON join_code TYPE string
    ASSERT string::starts_with($value, "p_");
DEFINE FIELD OVERWRITE code_hash ON join_code TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE created_at ON join_code TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE expires_at ON join_code TYPE datetime;
DEFINE FIELD OVERWRITE attempts ON join_code TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE used_at ON join_code TYPE option<datetime>;

DEFINE INDEX OVERWRITE join_code_address ON join_code FIELDS address;

DEFINE TABLE OVERWRITE door_key SCHEMAFULL;

DEFINE FIELD OVERWRITE secret ON door_key TYPE string
    ASSERT string::len($value) = 64;

DEFINE TABLE OVERWRITE door_count SCHEMAFULL;

DEFINE FIELD OVERWRITE since ON door_count TYPE datetime;
DEFINE FIELD OVERWRITE since_ns ON door_count TYPE int VALUE fn::at_ns(since);
DEFINE FIELD OVERWRITE refused ON door_count TYPE int DEFAULT 0;

DEFINE INDEX OVERWRITE door_count_since ON door_count FIELDS since_ns;

DEFINE TABLE OVERWRITE call_count SCHEMAFULL;

DEFINE FIELD OVERWRITE since ON call_count TYPE datetime;
DEFINE FIELD OVERWRITE since_ns ON call_count TYPE int VALUE fn::at_ns(since);
DEFINE FIELD OVERWRITE calls ON call_count TYPE int DEFAULT 0;

DEFINE INDEX OVERWRITE call_count_since ON call_count FIELDS since_ns;

DEFINE TABLE OVERWRITE agent_model SCHEMAFULL;

DEFINE FIELD OVERWRITE place ON agent_model TYPE string ASSERT $value IN ["local", "cloud"];
DEFINE FIELD OVERWRITE shape ON agent_model TYPE string ASSERT $value IN ["openai", "anthropic"];
DEFINE FIELD OVERWRITE endpoint ON agent_model TYPE string;
DEFINE FIELD OVERWRITE model ON agent_model TYPE string;
DEFINE FIELD OVERWRITE level ON agent_model TYPE string DEFAULT "blind"
    ASSERT $value IN ["blind", "masked", "full"];
DEFINE FIELD OVERWRITE consent ON agent_model TYPE option<object>;
DEFINE FIELD OVERWRITE consent.by ON agent_model TYPE string;
DEFINE FIELD OVERWRITE consent.at ON agent_model TYPE datetime;
DEFINE FIELD OVERWRITE consent.wording ON agent_model TYPE string;
DEFINE FIELD OVERWRITE version ON agent_model TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE agent_model_full_needs_consent ON TABLE agent_model
    WHEN $event IN ["CREATE", "UPDATE"]
    THEN {
        IF $after.place = "cloud" AND $after.level = "full" AND $after.consent = NONE {
            THROW '{"code":"agents.needs_consent","field":"level"}'
        };
    };

DEFINE TABLE OVERWRITE company_model_usage SCHEMAFULL;

DEFINE FIELD OVERWRITE day ON company_model_usage TYPE string READONLY;
DEFINE FIELD OVERWRITE hour ON company_model_usage TYPE string READONLY;
DEFINE FIELD OVERWRITE person ON company_model_usage TYPE string READONLY;
DEFINE FIELD OVERWRITE asks ON company_model_usage TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE tokens_in ON company_model_usage TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE tokens_out ON company_model_usage TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE refusals ON company_model_usage TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE company_model_usage_day ON company_model_usage FIELDS day, person;
DEFINE INDEX OVERWRITE company_model_usage_hour ON company_model_usage FIELDS day, hour, person;

DEFINE TABLE OVERWRITE agent_incident SCHEMAFULL;

DEFINE FIELD OVERWRITE kind ON agent_incident TYPE string
    ASSERT $value = 'tool_value' OR $value = 'name' OR string::starts_with($value, 'pattern:');
DEFINE FIELD OVERWRITE tool ON agent_incident TYPE option<string>;
DEFINE FIELD OVERWRITE day ON agent_incident TYPE string;
DEFINE INDEX OVERWRITE agent_incident_day ON agent_incident FIELDS day, kind;

DEFINE TABLE OVERWRITE agent_conversation SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON agent_conversation TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE title ON agent_conversation TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE created_at ON agent_conversation TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE last_at ON agent_conversation TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE agent_conversation_person ON agent_conversation FIELDS person, last_at;

DEFINE TABLE OVERWRITE agent_turn SCHEMAFULL;
DEFINE FIELD OVERWRITE conversation ON agent_turn TYPE record<agent_conversation> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE speaker ON agent_turn TYPE string READONLY ASSERT $value IN ["person", "model"];
DEFINE FIELD OVERWRITE words ON agent_turn TYPE string READONLY;
DEFINE FIELD OVERWRITE tool_steps ON agent_turn TYPE array DEFAULT [] READONLY;
DEFINE FIELD OVERWRITE tool_steps.* ON agent_turn TYPE object;
DEFINE FIELD OVERWRITE tool_steps.*.action ON agent_turn TYPE string;
DEFINE FIELD OVERWRITE tool_steps.*.outcome ON agent_turn TYPE string;
DEFINE FIELD OVERWRITE tool_steps.*.code ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE tool_steps.*.kind ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE tool_steps.*.record ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE instructions ON agent_turn TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE shown ON agent_turn TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE sent ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE sent_record ON agent_turn TYPE option<string>;
DEFINE FIELD OVERWRITE at ON agent_turn TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE agent_turn_conversation ON agent_turn FIELDS conversation, at;

DEFINE TABLE OVERWRITE agent_memory SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON agent_memory TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE text ON agent_memory TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE at ON agent_memory TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE agent_memory_person ON agent_memory FIELDS person;

DEFINE TABLE OVERWRITE agent_instructions SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON agent_instructions TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE text ON agent_instructions TYPE string READONLY
    ASSERT string::len($value) <= 4000;
DEFINE FIELD OVERWRITE by ON agent_instructions TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON agent_instructions TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE agent_instructions_number ON agent_instructions FIELDS number UNIQUE;

DEFINE TABLE OVERWRITE agent_keeping SCHEMAFULL;
DEFINE FIELD OVERWRITE days ON agent_keeping TYPE int ASSERT $value >= 1 AND $value <= 3650;

DEFINE TABLE OVERWRITE agent_key SCHEMAFULL;

DEFINE FIELD OVERWRITE sealed ON agent_key TYPE string;
DEFINE FIELD OVERWRITE key_id ON agent_key TYPE string;
DEFINE FIELD OVERWRITE set_at ON agent_key TYPE datetime;

DEFINE TABLE OVERWRITE lending SCHEMAFULL;

DEFINE FIELD OVERWRITE person ON lending TYPE string;
DEFINE FIELD OVERWRITE rights ON lending TYPE string;
DEFINE FIELD OVERWRITE rate ON lending TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE lent_at ON lending TYPE datetime;
DEFINE FIELD OVERWRITE until ON lending TYPE datetime;
DEFINE FIELD OVERWRITE taken_back_at ON lending TYPE option<datetime>;

DEFINE INDEX OVERWRITE lending_person ON lending FIELDS person, rights;

DEFINE TABLE OVERWRITE lending_slot SCHEMAFULL;

DEFINE FIELD OVERWRITE current ON lending_slot TYPE string;
DEFINE FIELD OVERWRITE at ON lending_slot TYPE datetime;

DEFINE TABLE OVERWRITE lending_use SCHEMAFULL;

DEFINE FIELD OVERWRITE lending ON lending_use TYPE string;
DEFINE FIELD OVERWRITE hour ON lending_use TYPE datetime;
DEFINE FIELD OVERWRITE calls ON lending_use TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE retry_key SCHEMAFULL;

DEFINE FIELD OVERWRITE action ON retry_key TYPE string;
DEFINE FIELD OVERWRITE at ON retry_key TYPE datetime;
DEFINE FIELD OVERWRITE at_ns ON retry_key TYPE int VALUE fn::at_ns(at);
DEFINE FIELD OVERWRITE done ON retry_key TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE written ON retry_key TYPE option<string>;

DEFINE INDEX OVERWRITE retry_key_at ON retry_key FIELDS at_ns;

DEFINE TABLE OVERWRITE audit SCHEMAFULL;

DEFINE FIELD OVERWRITE seq ON audit TYPE int READONLY;
DEFINE FIELD OVERWRITE at ON audit TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE actor ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE actor_email ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE kind ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE action ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE tenant ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE input ON audit TYPE option<object> FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE before ON audit TYPE option<object> FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE after ON audit TYPE option<object> FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE subject_kind ON audit TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE subject_id ON audit TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE lending ON audit TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE connector ON audit TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE acting_for ON audit TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE prev_hash ON audit TYPE string READONLY;
DEFINE FIELD OVERWRITE hash ON audit TYPE string
    ASSERT string::len($value) = 64
    READONLY;

DEFINE INDEX OVERWRITE audit_seq_unique ON audit FIELDS seq UNIQUE;
DEFINE INDEX OVERWRITE audit_action ON audit FIELDS action;
DEFINE INDEX OVERWRITE audit_subject ON audit FIELDS subject_kind, subject_id;

DEFINE EVENT OVERWRITE audit_is_append_only ON TABLE audit
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"audit.append_only"}' };

DEFINE TABLE OVERWRITE number_series SCHEMAFULL;

DEFINE FIELD OVERWRITE key ON number_series TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE prefix ON number_series TYPE string DEFAULT "";
DEFINE FIELD OVERWRITE padding ON number_series TYPE int
    ASSERT $value >= 0 AND $value <= 12
    DEFAULT 6;
DEFINE FIELD OVERWRITE reset ON number_series TYPE string
    ASSERT $value IN ["never", "yearly", "monthly"]
    DEFAULT "never";
DEFINE FIELD OVERWRITE show_period ON number_series TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE period ON number_series TYPE string DEFAULT "";
DEFINE FIELD OVERWRITE next ON number_series TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE updated_at ON number_series TYPE datetime
    DEFAULT time::now()
    VALUE time::now();

DEFINE INDEX OVERWRITE number_series_key ON number_series FIELDS key UNIQUE;

DEFINE TABLE OVERWRITE job SCHEMAFULL;

DEFINE FIELD OVERWRITE key ON job TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE action ON job TYPE string;
DEFINE FIELD OVERWRITE input ON job TYPE option<object> FLEXIBLE;
DEFINE FIELD OVERWRITE enabled ON job TYPE bool DEFAULT true;

DEFINE FIELD OVERWRITE schedule ON job TYPE string
    ASSERT $value IN ["every", "daily", "manual"]
    DEFAULT "manual";
DEFINE FIELD OVERWRITE every_seconds ON job TYPE option<int>;
DEFINE FIELD OVERWRITE at_hour ON job TYPE option<int>;
DEFINE FIELD OVERWRITE at_minute ON job TYPE option<int>;

DEFINE FIELD OVERWRITE next_run_at ON job TYPE option<datetime>;
DEFINE FIELD OVERWRITE next_run_ns ON job TYPE option<int> VALUE fn::at_ns(next_run_at);
DEFINE FIELD OVERWRITE last_run_at ON job TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON job TYPE option<string>;
DEFINE FIELD OVERWRITE runs ON job TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE failures ON job TYPE int DEFAULT 0;

DEFINE FIELD OVERWRITE locked_by ON job TYPE option<string>;
DEFINE FIELD OVERWRITE locked_until ON job TYPE option<datetime>;

DEFINE INDEX OVERWRITE job_key_unique ON job FIELDS key UNIQUE;
DEFINE INDEX OVERWRITE job_due ON job FIELDS next_run_ns;

DEFINE TABLE OVERWRITE notification SCHEMAFULL;

DEFINE FIELD OVERWRITE user ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE role ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE code ON notification TYPE string;
DEFINE FIELD OVERWRITE params ON notification TYPE option<object> FLEXIBLE;
DEFINE FIELD OVERWRITE level ON notification TYPE string
    ASSERT $value IN ["info", "warning", "danger"]
    DEFAULT "info";
DEFINE FIELD OVERWRITE link ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE rule ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE about ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE sender ON notification TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON notification TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE FIELD OVERWRITE read_at ON notification TYPE option<datetime>;

DEFINE INDEX OVERWRITE notification_user ON notification FIELDS user;
DEFINE INDEX OVERWRITE notification_once ON notification FIELDS rule, about UNIQUE;

DEFINE TABLE OVERWRITE alert_rule SCHEMAFULL;

DEFINE FIELD OVERWRITE key ON alert_rule TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON alert_rule TYPE string;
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
DEFINE FIELD OVERWRITE created_at ON alert_rule TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON alert_rule TYPE datetime
    DEFAULT time::now()
    VALUE time::now();

DEFINE INDEX OVERWRITE alert_rule_key_unique ON alert_rule FIELDS key UNIQUE;

DEFINE TABLE OVERWRITE attachment SCHEMAFULL;

DEFINE FIELD OVERWRITE key ON attachment TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON attachment TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE content_type ON attachment TYPE string DEFAULT "application/octet-stream";
DEFINE FIELD OVERWRITE size ON attachment TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE checksum ON attachment TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE about ON attachment TYPE option<string>;
DEFINE FIELD OVERWRITE retention ON attachment TYPE string
    ASSERT $value IN ["ordinary", "regulated", "scratch"]
    DEFAULT "ordinary";
DEFINE FIELD OVERWRITE created_at ON attachment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE created_by ON attachment TYPE string READONLY;

DEFINE INDEX OVERWRITE attachment_about ON attachment FIELDS about;
DEFINE INDEX OVERWRITE attachment_key_unique ON attachment FIELDS key UNIQUE;

DEFINE TABLE OVERWRITE branding SCHEMAFULL;

DEFINE FIELD OVERWRITE logo ON branding TYPE option<record<attachment>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE updated_at ON branding TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE updated_by ON branding TYPE option<string>;

DEFINE TABLE OVERWRITE _outbox SCHEMAFULL;

DEFINE FIELD OVERWRITE name ON _outbox TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE payload ON _outbox TYPE object FLEXIBLE;
DEFINE FIELD OVERWRITE at ON _outbox TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE attempts ON _outbox TYPE int DEFAULT 0;

DEFINE FIELD OVERWRITE delivered ON _outbox TYPE array<string> DEFAULT [];

DEFINE FIELD OVERWRITE delivered_at ON _outbox TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON _outbox TYPE option<string>;
DEFINE FIELD OVERWRITE script_depth ON _outbox TYPE int DEFAULT 0;

DEFINE FIELD OVERWRITE claimed_by ON _outbox TYPE option<string>;
DEFINE FIELD OVERWRITE claimed_until ON _outbox TYPE option<datetime>;

DEFINE INDEX OVERWRITE outbox_waiting ON _outbox FIELDS delivered_at, at;

-- turkish-on-purpose: the dotted and dotless I are the rule this function is,
DEFINE FUNCTION OVERWRITE fn::at_ns($at: option<datetime>) -> option<int> {
    IF $at = NONE { RETURN NONE };
    RETURN time::nano($at);
};
DEFINE FUNCTION OVERWRITE fn::fold_key($text: string) -> string {
    RETURN string::lowercase(string::replace(string::replace($text, 'İ', 'I'), 'ı', 'i'));
};

DEFINE FUNCTION OVERWRITE fn::who($id: option<string>) -> option<string> {
    IF $id = NONE { RETURN NONE };
    RETURN type::record('app_user', $id).email ?? $id;
};

DEFINE FUNCTION OVERWRITE fn::money_half_up($value: decimal, $places: int) -> decimal {
    LET $scale = [1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec;
    LET $away = math::floor(math::abs($value) * $scale + 0.5dec) / $scale;
    RETURN IF $value < 0dec THEN 0dec - $away ELSE $away END;
};
DEFINE FUNCTION OVERWRITE fn::money_line_vat($qty: decimal, $price: decimal, $discount: decimal, $rate: decimal, $places: int) -> decimal {
    LET $net = fn::money_half_up($qty * $price * ((100dec - $discount) / 100dec), $places);
    RETURN fn::money_half_up($net * $rate / 100dec, $places);
};
DEFINE FUNCTION OVERWRITE fn::money_line_gross($qty: decimal, $price: decimal, $discount: decimal, $rate: decimal, $places: int) -> decimal {
    LET $net = fn::money_half_up($qty * $price * ((100dec - $discount) / 100dec), $places);
    RETURN $net + fn::money_line_vat($qty, $price, $discount, $rate, $places);
};
DEFINE FUNCTION OVERWRITE fn::money_line_withheld($qty: decimal, $price: decimal, $discount: decimal, $rate: decimal, $fraction: decimal, $places: int) -> decimal {
    IF $fraction = 0dec {
        RETURN 0dec;
    };
    RETURN fn::money_half_up(fn::money_line_vat($qty, $price, $discount, $rate, $places) * $fraction, $places);
};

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

DEFINE TABLE OVERWRITE approval_policy SCHEMAFULL;

DEFINE FIELD OVERWRITE subject ON approval_policy TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE transition ON approval_policy TYPE option<string>;
DEFINE FIELD OVERWRITE from_amount ON approval_policy TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE steps ON approval_policy TYPE array<string>
    ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE one_person_may_repeat ON approval_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON approval_policy TYPE datetime DEFAULT time::now() READONLY;

DEFINE FIELD OVERWRITE scope ON approval_policy TYPE string
    VALUE $this.transition ?? '';
DEFINE INDEX OVERWRITE approval_policy_subject ON approval_policy
    FIELDS subject, scope, from_amount UNIQUE;

DEFINE FIELD OVERWRITE version ON approval_policy TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE approval_policy_version_moves ON TABLE approval_policy
    WHEN $event = "UPDATE" AND $before.version != NONE
         AND $after.version != $before.version + 1
    THEN { THROW '{"code":"approvals.tier_stale","field":"version"}' };

DEFINE TABLE OVERWRITE approval_request SCHEMAFULL;

DEFINE FIELD OVERWRITE subject ON approval_request TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE about ON approval_request TYPE option<string>;
DEFINE FIELD OVERWRITE transition ON approval_request TYPE option<string>;
DEFINE FIELD OVERWRITE amount ON approval_request TYPE option<decimal>;

DEFINE FIELD OVERWRITE requested_by ON approval_request TYPE record<app_user>;

DEFINE FIELD OVERWRITE action ON approval_request TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE input ON approval_request TYPE object FLEXIBLE;

DEFINE FIELD OVERWRITE state ON approval_request TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'approved', 'rejected'];
DEFINE FIELD OVERWRITE created_at ON approval_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE resolved_at ON approval_request TYPE option<datetime>;

DEFINE INDEX OVERWRITE approval_request_waiting ON approval_request FIELDS state, created_at;

DEFINE EVENT OVERWRITE approval_request_is_resolved_once ON TABLE approval_request
    WHEN $event = "UPDATE" AND $before.state != 'pending'
         AND NOT ($before.state = 'approved' AND $before.ran = NONE AND $after.ran != NONE
                  AND $after.state = $before.state AND $after.subject = $before.subject
                  AND $after.action = $before.action AND $after.input = $before.input
                  AND $after.requested_by = $before.requested_by
                  AND $after.resolved_at = $before.resolved_at)
    THEN { THROW '{"code":"approvals.already_resolved"}' };
DEFINE EVENT OVERWRITE approval_requests_are_kept ON TABLE approval_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"approvals.kept"}' };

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

DEFINE TABLE OVERWRITE approval_step SCHEMAFULL;

DEFINE FIELD OVERWRITE request ON approval_step TYPE record<approval_request>;
DEFINE FIELD OVERWRITE position ON approval_step TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE needs_role ON approval_step TYPE string
    ASSERT $value IN ['owner', 'manager', 'operator', 'accountant', 'staff'];

DEFINE FIELD OVERWRITE decided_by ON approval_step TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE decision ON approval_step TYPE option<string>
    ASSERT $value = NONE OR $value IN ['approved', 'rejected'];
DEFINE FIELD OVERWRITE decided_at ON approval_step TYPE option<datetime>;
DEFINE FIELD OVERWRITE on_behalf_of ON approval_step TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE INDEX OVERWRITE approval_step_order ON approval_step FIELDS request, position UNIQUE;

DEFINE EVENT OVERWRITE approval_step_decision_is_final ON TABLE approval_step
    WHEN $event = "UPDATE" AND $before.decision != NONE
    THEN { THROW '{"code":"approvals.decision_is_final"}' };
DEFINE EVENT OVERWRITE approval_steps_are_kept ON TABLE approval_step
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"approvals.kept"}' };

DEFINE FUNCTION OVERWRITE fn::role_rank($role: string) -> int {
    RETURN IF $role = 'owner' { 5 }
      ELSE IF $role = 'manager' { 4 }
      ELSE IF $role = 'operator' { 3 }
      ELSE IF $role = 'accountant' { 2 }
      ELSE IF $role = 'staff' { 1 }
      ELSE { 0 };
};

DEFINE EVENT OVERWRITE approval_step_is_not_decided_by_whoever_asked ON TABLE approval_step
    WHEN $event != "DELETE" AND $after.decided_by != NONE
    THEN {
        IF $after.decided_by = $after.request.requested_by {
            THROW '{"code":"approvals.asker_cannot_decide","field":"decidedBy","params":{"role":"'
                + 'identity.role.' + $after.needs_role + '"}}'
        };
        LET $decider = (SELECT * FROM $after.decided_by)[0];
        IF $after.on_behalf_of = NONE {
            IF fn::role_rank($decider.role) < fn::role_rank($after.needs_role) {
                THROW '{"code":"approvals.not_senior_enough","field":"decidedBy"}'
            };
        } ELSE {
            IF fn::role_rank($decider.role) >= fn::role_rank($after.needs_role) {
                THROW '{"code":"approvals.no_lent_authority_needed","field":"onBehalfOf"}'
            };
            IF $after.on_behalf_of = $after.request.requested_by {
                THROW '{"code":"approvals.asker_cannot_decide","field":"onBehalfOf","params":{"role":"'
                    + 'identity.role.' + $after.needs_role + '"}}'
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
        LET $held = array::concat(
            (SELECT VALUE decided_by FROM approval_step
             WHERE request = $after.request AND id != $after.id AND decided_by != NONE),
            (SELECT VALUE on_behalf_of FROM approval_step
             WHERE request = $after.request AND id != $after.id AND on_behalf_of != NONE)
        );
        LET $mine = IF $after.on_behalf_of = NONE THEN [$after.decided_by]
                    ELSE [$after.decided_by, $after.on_behalf_of] END;
        IF array::len(array::intersect($held, $mine)) > 0 {
            THROW '{"code":"approvals.one_person_one_step","field":"decidedBy"}'
        };
    };

DEFINE TABLE OVERWRITE approval_delegation SCHEMAFULL;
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

DEFINE TABLE OVERWRITE import_job SCHEMAFULL;
DEFINE FIELD OVERWRITE action ON import_job TYPE string READONLY
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE file ON import_job TYPE option<record<attachment>>;
DEFINE FIELD OVERWRITE file_name ON import_job TYPE string READONLY;
DEFINE FIELD OVERWRITE checksum ON import_job TYPE string READONLY;
DEFINE FIELD OVERWRITE mapping ON import_job TYPE object FLEXIBLE READONLY;
DEFINE FIELD OVERWRITE encoding ON import_job TYPE string READONLY
    ASSERT $value IN ['utf-8', 'windows-1254'];
DEFINE FIELD OVERWRITE started_by ON import_job TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE cancelled ON import_job TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON import_job TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE claim ON import_job TYPE option<string>;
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
        IF $before.claim = NONE AND $after.claim != NONE {
            THROW '{"code":"imports.already_loaded","field":"file"}'
        };
    };
DEFINE EVENT OVERWRITE import_jobs_are_kept ON TABLE import_job
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"imports.kept"}' };

DEFINE TABLE OVERWRITE import_row SCHEMAFULL;
DEFINE FIELD OVERWRITE job ON import_row TYPE record<import_job> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE n ON import_row TYPE int READONLY ASSERT $value >= 2;
DEFINE FIELD OVERWRITE state ON import_row TYPE string
    ASSERT $value IN ['waiting', 'sent', 'done', 'failed', 'unknown', 'dropped'];
DEFINE FIELD OVERWRITE code ON import_row TYPE option<string>;
DEFINE FIELD OVERWRITE field ON import_row TYPE option<string>;
DEFINE FIELD OVERWRITE field_label ON import_row TYPE option<string>;
DEFINE FIELD OVERWRITE made ON import_row TYPE option<string>;
DEFINE FIELD OVERWRITE sent_at ON import_row TYPE option<datetime>;
DEFINE INDEX OVERWRITE import_row_state ON import_row FIELDS job, state;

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

DEFINE TABLE OVERWRITE webhook_endpoint SCHEMAFULL;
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

DEFINE TABLE OVERWRITE webhook_delivery SCHEMAFULL;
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

DEFINE TABLE OVERWRITE api_key SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON api_key TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE user ON api_key TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE secret_hash ON api_key TYPE string READONLY;
DEFINE FIELD OVERWRITE expires_on ON api_key TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_at ON api_key TYPE option<datetime> READONLY;
DEFINE FIELD OVERWRITE revoked_at ON api_key TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_used_at ON api_key TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_by ON api_key TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON api_key TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE api_key_stays_revoked ON TABLE api_key
    WHEN $event = "UPDATE" AND $before.revoked_at != NONE AND $after.revoked_at != $before.revoked_at
    THEN { THROW '{"code":"apikeys.already_revoked","field":"id"}' };

DEFINE TABLE OVERWRITE authenticator SCHEMAFULL;
DEFINE FIELD OVERWRITE user ON authenticator TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE sealed ON authenticator TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON authenticator TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE confirmed_at ON authenticator TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_step ON authenticator TYPE option<int>;
DEFINE FIELD OVERWRITE created_at ON authenticator TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE authenticator_user ON authenticator FIELDS user UNIQUE;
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

DEFINE TABLE OVERWRITE authenticator_setup SCHEMAFULL;
DEFINE FIELD OVERWRITE session ON authenticator_setup TYPE record<session> READONLY;
DEFINE FIELD OVERWRITE user ON authenticator_setup TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE sealed ON authenticator_setup TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON authenticator_setup TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE created_at ON authenticator_setup TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE authenticator_setup_session ON authenticator_setup FIELDS session UNIQUE;
DEFINE INDEX OVERWRITE authenticator_setup_user ON authenticator_setup FIELDS user;

DEFINE TABLE OVERWRITE second_step_setting SCHEMAFULL;
DEFINE FIELD OVERWRITE required ON second_step_setting TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE by ON second_step_setting TYPE string;
DEFINE FIELD OVERWRITE at ON second_step_setting TYPE datetime;
DEFINE FIELD OVERWRITE version ON second_step_setting TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE erasure_log SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON erasure_log TYPE int READONLY ASSERT $value > 0;
DEFINE FIELD OVERWRITE at ON erasure_log TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE kind ON erasure_log TYPE string READONLY;
DEFINE FIELD OVERWRITE record ON erasure_log TYPE string READONLY;
DEFINE FIELD OVERWRITE fields ON erasure_log TYPE array<string> READONLY;
DEFINE FIELD OVERWRITE reason ON erasure_log TYPE string READONLY
    ASSERT $value IN ['asked', 'retention'];
DEFINE FIELD OVERWRITE request ON erasure_log TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE requested_by ON erasure_log TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE decided_by ON erasure_log TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE controller ON erasure_log TYPE string READONLY;
DEFINE INDEX OVERWRITE erasure_log_number ON erasure_log FIELDS number UNIQUE;
DEFINE INDEX OVERWRITE erasure_log_record ON erasure_log FIELDS kind, record;
DEFINE EVENT OVERWRITE erasure_log_is_kept ON TABLE erasure_log
    WHEN $event = "UPDATE" OR ($event = "DELETE" AND $before.at > time::now() - 3y)
    THEN { THROW '{"code":"erasure.log_kept"}' };

DEFINE TABLE OVERWRITE erasure_counter SCHEMAFULL;
DEFINE FIELD OVERWRITE last ON erasure_counter TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE erasure_retention SCHEMAFULL;
DEFINE FIELD OVERWRITE years ON erasure_retention TYPE int
    ASSERT $value >= 1 AND $value <= 50;

DEFINE FIELD OVERWRITE removed_at ON attachment TYPE option<datetime>;

DEFINE TABLE OVERWRITE support_thread SCHEMAFULL;
DEFINE FIELD OVERWRITE author ON support_thread TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE screen ON support_thread TYPE option<string>;
DEFINE FIELD OVERWRITE state ON support_thread TYPE string
    ASSERT $value IN ["open", "answered"]
    DEFAULT "open";
DEFINE FIELD OVERWRITE created_at ON support_thread TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE FIELD OVERWRITE updated_at ON support_thread TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE support_thread_author ON support_thread FIELDS author;
DEFINE INDEX OVERWRITE support_thread_state ON support_thread FIELDS state, updated_at;

DEFINE TABLE OVERWRITE support_message SCHEMAFULL;
DEFINE FIELD OVERWRITE thread ON support_message TYPE record<support_thread> READONLY;
DEFINE FIELD OVERWRITE side ON support_message TYPE string
    ASSERT $value IN ["person", "team"]
    READONLY;
DEFINE FIELD OVERWRITE by ON support_message TYPE string READONLY;
DEFINE FIELD OVERWRITE text ON support_message TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE at ON support_message TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE INDEX OVERWRITE support_message_thread ON support_message FIELDS thread, at;

DEFINE TABLE OVERWRITE connector_setting SCHEMAFULL;
DEFINE FIELD OVERWRITE open ON connector_setting TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE level ON connector_setting TYPE string
    ASSERT $value IN ["masked", "full"]
    DEFAULT "masked";
DEFINE FIELD OVERWRITE by ON connector_setting TYPE string;
DEFINE FIELD OVERWRITE at ON connector_setting TYPE datetime;
DEFINE FIELD OVERWRITE version ON connector_setting TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE oauth_client SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON oauth_client TYPE string
    ASSERT string::len($value) >= 1 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE redirect_uris ON oauth_client TYPE array<string>
    ASSERT array::len($value) >= 1 AND array::len($value) <= 5;
DEFINE FIELD OVERWRITE created_at ON oauth_client TYPE datetime
    DEFAULT time::now()
    READONLY;
DEFINE FIELD OVERWRITE used_at ON oauth_client TYPE option<datetime>;

DEFINE TABLE OVERWRITE oauth_request SCHEMAFULL;
DEFINE FIELD OVERWRITE client ON oauth_request TYPE string READONLY;
DEFINE FIELD OVERWRITE redirect_uri ON oauth_request TYPE string READONLY;
DEFINE FIELD OVERWRITE state ON oauth_request TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE challenge ON oauth_request TYPE string READONLY;
DEFINE FIELD OVERWRITE issuer ON oauth_request TYPE string READONLY;
DEFINE FIELD OVERWRITE expires_at ON oauth_request TYPE datetime READONLY;
DEFINE FIELD OVERWRITE answered_at ON oauth_request TYPE option<datetime>;

DEFINE TABLE OVERWRITE connector SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE client ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE name ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE redirect_host ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE lending ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE rights ON connector TYPE string READONLY;
DEFINE FIELD OVERWRITE connected_at ON connector TYPE datetime READONLY;
DEFINE FIELD OVERWRITE disconnected_at ON connector TYPE option<datetime>;
DEFINE FIELD OVERWRITE used_at ON connector TYPE option<datetime>;
DEFINE INDEX OVERWRITE connector_person ON connector FIELDS person;

DEFINE TABLE OVERWRITE oauth_code SCHEMAFULL;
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

DEFINE TABLE OVERWRITE oauth_refresh SCHEMAFULL;
DEFINE FIELD OVERWRITE token_hash ON oauth_refresh TYPE string
    ASSERT string::len($value) = 64
    READONLY;
DEFINE FIELD OVERWRITE connector ON oauth_refresh TYPE string READONLY;
DEFINE FIELD OVERWRITE client ON oauth_refresh TYPE string READONLY;
DEFINE FIELD OVERWRITE expires_at ON oauth_refresh TYPE datetime READONLY;
DEFINE FIELD OVERWRITE spent_at ON oauth_refresh TYPE option<datetime>;
DEFINE INDEX OVERWRITE oauth_refresh_hash ON oauth_refresh FIELDS token_hash UNIQUE;
DEFINE INDEX OVERWRITE oauth_refresh_connector ON oauth_refresh FIELDS connector;

DEFINE TABLE OVERWRITE sso_provider SCHEMAFULL;
DEFINE FIELD OVERWRITE issuer ON sso_provider TYPE string ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE client_id ON sso_provider TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON sso_provider TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE domains ON sso_provider TYPE array<string> ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE authorization_endpoint ON sso_provider TYPE string
    ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE token_endpoint ON sso_provider TYPE string
    ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE jwks_uri ON sso_provider TYPE string ASSERT string::starts_with($value, "https://");
DEFINE FIELD OVERWRITE auth_method ON sso_provider TYPE string ASSERT $value IN ["basic", "post"];
DEFINE FIELD OVERWRITE connected_at ON sso_provider TYPE datetime;
DEFINE FIELD OVERWRITE version ON sso_provider TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE sso_secret SCHEMAFULL;
DEFINE FIELD OVERWRITE sealed ON sso_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON sso_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON sso_secret TYPE datetime;

DEFINE TABLE OVERWRITE sso_spent SCHEMAFULL;
DEFINE FIELD OVERWRITE expires_at ON sso_spent TYPE datetime READONLY;

DEFINE TABLE OVERWRITE sso_binding SCHEMAFULL;
DEFINE FIELD OVERWRITE user ON sso_binding TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE issuer ON sso_binding TYPE string READONLY;
DEFINE FIELD OVERWRITE subject ON sso_binding TYPE string READONLY;
DEFINE FIELD OVERWRITE bound_at ON sso_binding TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE sso_binding_user ON sso_binding FIELDS user UNIQUE;

DEFINE TABLE OVERWRITE report_request SCHEMAFULL;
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
DEFINE EVENT OVERWRITE report_request_decided_once ON TABLE report_request
    WHEN $event = "UPDATE" AND $before.state != 'pending'
    THEN { THROW '{"code":"reports.decided","field":"state"}' };
DEFINE EVENT OVERWRITE report_request_says_how ON TABLE report_request
    WHEN $event = "UPDATE" AND (
        ($after.state = 'fulfilled' AND $after.answer = NONE AND $after.file = NONE)
        OR ($after.state = 'refused' AND $after.reason = NONE))
    THEN { THROW '{"code":"reports.nothing_given","field":"answer"}' };
DEFINE EVENT OVERWRITE report_request_is_kept ON TABLE report_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"reports.kept"}' };

DEFINE TABLE OVERWRITE mail SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON mail TYPE string ASSERT string::len($value) > 0 READONLY;
DEFINE FIELD OVERWRITE about ON mail TYPE string READONLY;
DEFINE INDEX OVERWRITE mail_about ON mail FIELDS about;
DEFINE FIELD OVERWRITE address ON mail TYPE option<string>;
DEFINE FIELD OVERWRITE once ON mail TYPE string ASSERT string::len($value) = 64;
DEFINE INDEX OVERWRITE mail_once ON mail FIELDS once UNIQUE;
DEFINE FIELD OVERWRITE subject ON mail TYPE string;
DEFINE FIELD OVERWRITE body ON mail TYPE string;
DEFINE FIELD OVERWRITE files ON mail TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE state ON mail TYPE string DEFAULT 'waiting'
    ASSERT $value IN ['draft', 'waiting', 'sending', 'sent', 'given_up', 'held'];
DEFINE FIELD OVERWRITE attempts ON mail TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE next_at ON mail TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE next_ns ON mail TYPE int VALUE fn::at_ns(next_at);
DEFINE FIELD OVERWRITE claimed_at ON mail TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON mail TYPE option<string>;
DEFINE FIELD OVERWRITE sent_at ON mail TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON mail TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE created_by ON mail TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE for_whom ON mail TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE mail_for_whom ON mail FIELDS for_whom;
DEFINE FIELD OVERWRITE version ON mail TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mail_version_moves ON TABLE mail
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
        AND !($before.next_ns = NONE AND $after.next_ns != NONE AND $before.next_at = $after.next_at)
    THEN { THROW '{"code":"mail.stale","field":"version"}' };
DEFINE INDEX OVERWRITE mail_due ON mail FIELDS state, next_ns;

DEFINE TABLE OVERWRITE mail_held SCHEMAFULL;
DEFINE FIELD OVERWRITE address ON mail_held TYPE string;
DEFINE FIELD OVERWRITE why ON mail_held TYPE option<string>;
DEFINE FIELD OVERWRITE held_at ON mail_held TYPE datetime DEFAULT time::now();

DEFINE TABLE OVERWRITE mail_count SCHEMAFULL;
DEFINE FIELD OVERWRITE sent ON mail_count TYPE int DEFAULT 0 ASSERT $value >= 0;

DEFINE TABLE OVERWRITE mail_server SCHEMAFULL;
DEFINE FIELD OVERWRITE host ON mail_server TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE port ON mail_server TYPE int ASSERT $value > 0 AND $value < 65536;
DEFINE FIELD OVERWRITE security ON mail_server TYPE string ASSERT $value IN ["tls", "starttls", "none"];
DEFINE FIELD OVERWRITE account ON mail_server TYPE option<string>;
DEFINE FIELD OVERWRITE from_address ON mail_server TYPE string ASSERT string::is_email($value);
DEFINE FIELD OVERWRITE set_at ON mail_server TYPE datetime;
DEFINE FIELD OVERWRITE version ON mail_server TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mail_server_version_moves ON TABLE mail_server
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"mail.server_stale","field":"version"}' };

DEFINE TABLE OVERWRITE shared_link SCHEMAFULL;
DEFINE FIELD OVERWRITE surface ON shared_link TYPE string READONLY;
DEFINE FIELD OVERWRITE about ON shared_link TYPE string READONLY;
DEFINE FIELD OVERWRITE until ON shared_link TYPE datetime READONLY;
DEFINE FIELD OVERWRITE for_whom ON shared_link TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE shared_link_about ON shared_link FIELDS surface, about;
DEFINE INDEX OVERWRITE shared_link_for_whom ON shared_link FIELDS for_whom;

DEFINE TABLE OVERWRITE mail_secret SCHEMAFULL;
DEFINE FIELD OVERWRITE sealed ON mail_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON mail_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON mail_secret TYPE datetime;

DEFINE TABLE OVERWRITE talk SCHEMAFULL;
DEFINE FIELD OVERWRITE about ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE one ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE other ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE screen ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE label ON talk TYPE option<string>;
DEFINE FIELD OVERWRITE last_at ON talk TYPE datetime DEFAULT time::now();

DEFINE TABLE OVERWRITE talk_message SCHEMAFULL;
DEFINE FIELD OVERWRITE talk ON talk_message TYPE record<talk> READONLY;
DEFINE FIELD OVERWRITE by ON talk_message TYPE option<string>;
DEFINE FIELD OVERWRITE text ON talk_message TYPE option<string>
    ASSERT $value IS NONE OR (string::len($value) >= 1 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE taken_back_at ON talk_message TYPE option<datetime>;
DEFINE FIELD OVERWRITE at ON talk_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE at_ns ON talk_message TYPE int VALUE fn::at_ns(at);
DEFINE INDEX OVERWRITE talk_message_talk ON talk_message FIELDS talk;
DEFINE INDEX OVERWRITE talk_message_by ON talk_message FIELDS by;
DEFINE INDEX OVERWRITE talk_message_at ON talk_message FIELDS at_ns;

DEFINE TABLE OVERWRITE talk_reader SCHEMAFULL;
DEFINE FIELD OVERWRITE talk ON talk_reader TYPE record<talk> READONLY;
DEFINE FIELD OVERWRITE person ON talk_reader TYPE string READONLY;
DEFINE FIELD OVERWRITE read_at ON talk_reader TYPE option<datetime>;
DEFINE INDEX OVERWRITE talk_reader_talk ON talk_reader FIELDS talk;
DEFINE INDEX OVERWRITE talk_reader_person ON talk_reader FIELDS person;

DEFINE TABLE OVERWRITE chat SCHEMAFULL;
DEFINE FIELD OVERWRITE about ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE one ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE other ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE screen ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE label ON chat TYPE option<string>;
DEFINE FIELD OVERWRITE last_at ON chat TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE chat_one ON chat FIELDS one;
DEFINE INDEX OVERWRITE chat_other ON chat FIELDS other;

DEFINE TABLE OVERWRITE chat_message SCHEMAFULL;
DEFINE FIELD OVERWRITE talk ON chat_message TYPE record<chat> READONLY;
DEFINE FIELD OVERWRITE by ON chat_message TYPE option<string>;
DEFINE FIELD OVERWRITE text ON chat_message TYPE option<string>
    ASSERT $value IS NONE OR (string::len($value) >= 1 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE taken_back_at ON chat_message TYPE option<datetime>;
DEFINE FIELD OVERWRITE at ON chat_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE at_ns ON chat_message TYPE int VALUE fn::at_ns(at);
DEFINE INDEX OVERWRITE chat_message_talk ON chat_message FIELDS talk;
DEFINE INDEX OVERWRITE chat_message_at ON chat_message FIELDS at_ns;

DEFINE TABLE OVERWRITE chat_reader SCHEMAFULL;
DEFINE FIELD OVERWRITE talk ON chat_reader TYPE record<chat> READONLY;
DEFINE FIELD OVERWRITE person ON chat_reader TYPE string READONLY;
DEFINE FIELD OVERWRITE read_at ON chat_reader TYPE option<datetime>;
DEFINE INDEX OVERWRITE chat_reader_talk ON chat_reader FIELDS talk;
DEFINE INDEX OVERWRITE chat_reader_person ON chat_reader FIELDS person;

DEFINE TABLE OVERWRITE chat_rule SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON chat_rule TYPE string READONLY;
DEFINE FIELD OVERWRITE version ON chat_rule TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE accepted_at ON chat_rule TYPE datetime;

DEFINE TABLE OVERWRITE talk_setting SCHEMAFULL;
DEFINE FIELD OVERWRITE years ON talk_setting TYPE int ASSERT $value >= 1 AND $value <= 50;

DEFINE TABLE OVERWRITE menu_order SCHEMAFULL;
DEFINE FIELD OVERWRITE groups ON menu_order TYPE array<string>;
DEFINE FIELD OVERWRITE screens ON menu_order TYPE array<string>;
DEFINE FIELD OVERWRITE version ON menu_order TYPE int ASSERT $value > 0;

DEFINE TABLE OVERWRITE module_note SCHEMAFULL;
DEFINE FIELD OVERWRITE text ON module_note TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE audience ON module_note TYPE string DEFAULT 'everybody'
    ASSERT $value IN ['everybody', 'managers', 'owner'];
DEFINE FIELD OVERWRITE written_by ON module_note TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON module_note TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE module_note_version_moves ON TABLE module_note
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"module_notes.stale","field":"version"}' };

DEFINE FIELD OVERWRITE version ON number_series TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE fixed ON number_series TYPE bool DEFAULT false;
DEFINE EVENT OVERWRITE number_series_version_moves ON TABLE number_series
    WHEN $event = "UPDATE" AND $before.version != NONE
        AND $after.version != $before.version
        AND $after.version != $before.version + 1
    THEN { THROW '{"code":"series.stale","field":"version"}' };

DEFINE TABLE OVERWRITE report_schedule SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON report_schedule TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE surface ON report_schedule TYPE string
    ASSERT string::len($value) > 0;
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

DEFINE TABLE OVERWRITE report_run SCHEMAFULL;
DEFINE FIELD OVERWRITE schedule ON report_run TYPE record<report_schedule>;
DEFINE FIELD OVERWRITE at ON report_run TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE state ON report_run TYPE string
    ASSERT $value IN ['attached', 'linked', 'not_allowed', 'not_made'];
DEFINE FIELD OVERWRITE why ON report_run TYPE option<string>;
DEFINE FIELD OVERWRITE bytes ON report_run TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE files ON report_run TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE until ON report_run TYPE option<datetime>;
DEFINE INDEX OVERWRITE report_run_schedule ON report_run FIELDS schedule, at;

DEFINE FIELD OVERWRITE partial ON import_job TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE language ON import_job TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE rejected ON import_job TYPE option<record<attachment>>;

DEFINE TABLE OVERWRITE document_words SCHEMAFULL;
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

DEFINE TABLE OVERWRITE custom_field SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON custom_field TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE key ON custom_field TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE label ON custom_field TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE type ON custom_field TYPE string READONLY
    ASSERT $value IN ['text', 'number', 'day', 'choice'];
DEFINE FIELD OVERWRITE choices ON custom_field TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE choices.* ON custom_field TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE searched ON custom_field TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE personal ON custom_field TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE rule ON custom_field TYPE option<string>;
DEFINE FIELD OVERWRITE position ON custom_field TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE created_at ON custom_field TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON custom_field TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE custom_field_version_moves ON TABLE custom_field
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"fields.stale","field":"version"}' };
DEFINE INDEX OVERWRITE custom_field_key ON custom_field FIELDS kind, key UNIQUE;
DEFINE EVENT OVERWRITE custom_field_holds_together ON TABLE custom_field
    WHEN $event IN ["CREATE", "UPDATE"] AND (
        ($after.type = 'choice' AND array::len($after.choices) = 0)
        OR ($after.type != 'choice' AND array::len($after.choices) > 0))
    THEN { THROW '{"code":"fields.choices_are_for_a_choice","field":"choices"}' };

DEFINE TABLE OVERWRITE custom_value SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON custom_value TYPE string READONLY;
DEFINE FIELD OVERWRITE record ON custom_value TYPE string READONLY;
DEFINE FIELD OVERWRITE values ON custom_value TYPE object FLEXIBLE DEFAULT {};
DEFINE FIELD OVERWRITE changed_at ON custom_value TYPE datetime VALUE time::now();
DEFINE FIELD OVERWRITE version ON custom_value TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE custom_value_version_moves ON TABLE custom_value
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"fields.values_stale","field":"version"}' };
DEFINE INDEX OVERWRITE custom_value_record ON custom_value FIELDS kind, record UNIQUE;

DEFINE TABLE OVERWRITE rule_table SCHEMAFULL;
DEFINE FIELD OVERWRITE key ON rule_table TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]{0,39}$/;
DEFINE FIELD OVERWRITE name ON rule_table TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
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

DEFINE TABLE OVERWRITE rule_row SCHEMAFULL;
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

DEFINE FIELD OVERWRITE first_step_from ON approval_policy TYPE option<string>;

DEFINE FIELD OVERWRITE ran ON approval_request TYPE option<string>;

DEFINE TABLE OVERWRITE script SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON script TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE created_by ON script TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON script TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON script TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE script_version_moves ON TABLE script
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"scripts.stale","field":"version"}' };

DEFINE TABLE OVERWRITE script_version SCHEMAFULL;
DEFINE FIELD OVERWRITE script ON script_version TYPE string READONLY;
DEFINE FIELD OVERWRITE n ON script_version TYPE int READONLY;
DEFINE FIELD OVERWRITE text ON script_version TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 20000;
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
DEFINE FIELD OVERWRITE approved_by ON script_version TYPE option<string>;
DEFINE FIELD OVERWRITE approved_at ON script_version TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON script_version TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE script_version_n ON script_version FIELDS script, n UNIQUE;

DEFINE TABLE OVERWRITE script_run SCHEMAFULL;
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

DEFINE TABLE OVERWRITE script_subscription SCHEMAFULL;
DEFINE FIELD OVERWRITE script ON script_subscription TYPE string READONLY;
DEFINE FIELD OVERWRITE event ON script_subscription TYPE string READONLY
    ASSERT $value = /^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$/;
DEFINE FIELD OVERWRITE created_at ON script_subscription TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE script_subscription_once ON script_subscription FIELDS script, event UNIQUE;

DEFINE TABLE OVERWRITE script_claim SCHEMAFULL;
DEFINE FIELD OVERWRITE script ON script_claim TYPE string READONLY;
DEFINE FIELD OVERWRITE event ON script_claim TYPE string READONLY;
DEFINE FIELD OVERWRITE run ON script_claim TYPE option<string>;
DEFINE FIELD OVERWRITE ended ON script_claim TYPE option<string>;
DEFINE FIELD OVERWRITE at ON script_claim TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE script_claim_once ON script_claim FIELDS script, event UNIQUE;

DEFINE TABLE OVERWRITE menu_default SCHEMAFULL;
DEFINE FIELD OVERWRITE mode ON menu_default TYPE string
    ASSERT $value IN ['simple', 'advanced'];

DEFINE TABLE OVERWRITE menu_choice SCHEMAFULL;
DEFINE FIELD OVERWRITE mode ON menu_choice TYPE string
    ASSERT $value IN ['simple', 'advanced'];

DEFINE TABLE OVERWRITE screen_open SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON screen_open TYPE string
    ASSERT string::len($value) = 26;
DEFINE FIELD OVERWRITE screen ON screen_open TYPE string
    ASSERT string::len($value) <= 80
        AND $value = /^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)+$/;
DEFINE FIELD OVERWRITE times ON screen_open TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE screen_open_once ON screen_open FIELDS person, screen UNIQUE;

DEFINE TABLE OVERWRITE menu_star SCHEMAFULL;
DEFINE FIELD OVERWRITE screens ON menu_star TYPE array<string> DEFAULT []
    ASSERT array::len($value) <= 200;
DEFINE FIELD OVERWRITE screens.* ON menu_star TYPE string
    ASSERT $value = /^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)+$/;

DEFINE TABLE OVERWRITE menu_tour SCHEMAFULL;
DEFINE FIELD OVERWRITE seen ON menu_tour TYPE bool DEFAULT true;

-- recompute
DELETE authenticator WHERE confirmed_at = NONE;
DELETE door_count;
DELETE call_count;
UPDATE approval_policy SET version = 1 WHERE version = NONE;
UPDATE number_series SET version = 1, fixed = false WHERE version = NONE;
UPDATE session SET view_only = false WHERE view_only = NONE;
UPDATE app_user SET trying = 0 WHERE trying = NONE;
UPDATE job WHERE next_run_at != NONE AND next_run_ns = NONE;
UPDATE retry_key WHERE at_ns = NONE;
UPDATE webhook_delivery WHERE next_ns = NONE;
UPDATE mail WHERE next_ns = NONE;
UPDATE talk_message WHERE at_ns = NONE;
UPDATE chat_message WHERE at_ns = NONE;
UPDATE report_schedule WHERE next_ns = NONE;

-- @@ departments 2
DEFINE TABLE OVERWRITE departments SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON departments TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;

DEFINE FIELD OVERWRITE name ON departments TYPE string
    ASSERT string::len(string::trim($value)) > 0;

DEFINE FIELD OVERWRITE description ON departments TYPE option<string>;

DEFINE FIELD OVERWRITE archived ON departments TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON departments TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON departments TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON departments TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE departments_version_moves ON TABLE departments
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"departments.stale","field":"version"}' };

DEFINE EVENT OVERWRITE departments_are_never_deleted ON TABLE departments
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"departments.never_deleted"}' };

DEFINE INDEX OVERWRITE departments_code ON departments FIELDS code UNIQUE;

-- @@ partners 4
DEFINE TABLE OVERWRITE partner SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON partner TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 24
    PERMISSIONS FULL;
DEFINE FIELD OVERWRITE name ON partner TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE kind ON partner TYPE string
    ASSERT $value IN ["customer", "supplier", "both"]
    DEFAULT "customer";
DEFINE FIELD OVERWRITE tax_number ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE email ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE phone ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE address ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE city ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE archived ON partner TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON partner TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON partner TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON partner TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE partner_version_moves ON TABLE partner
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"partners.stale","field":"version"}' };

DEFINE EVENT OVERWRITE partner_email_is_an_address ON TABLE partner
    WHEN $event != "DELETE"
    THEN {
        IF $after.email != NONE AND !string::is_email($after.email) {
            THROW '{"code":"field.not_an_email","field":"email"}'
        };
    };

DEFINE INDEX OVERWRITE partner_code_unique ON partner FIELDS code UNIQUE;
DEFINE INDEX OVERWRITE partner_name_search ON partner FIELDS name
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE INDEX OVERWRITE partner_code_search ON partner FIELDS code
    FULLTEXT ANALYZER xlarge_search BM25;

DEFINE EVENT OVERWRITE partner_tax_number_is_one_partner_s ON TABLE partner
    WHEN $event != "DELETE" AND $after.tax_number != NONE
    THEN {
        IF count(SELECT id FROM partner
                 WHERE tax_number = $after.tax_number AND id != $after.id) > 0 {
            THROW '{"code":"partners.tax_number_taken","field":"taxNumber"}'
        };
    };
DEFINE INDEX OVERWRITE partner_tax_number ON partner FIELDS tax_number;

-- @@ uom 3
DEFINE TABLE OVERWRITE uom SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON uom TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 12;
DEFINE FIELD OVERWRITE name ON uom TYPE string
    ASSERT string::len(string::trim($value)) > 0;

DEFINE FIELD OVERWRITE symbol ON uom TYPE option<string>
    ASSERT $value = NONE
        OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 16);

DEFINE FIELD OVERWRITE category ON uom TYPE string READONLY
    ASSERT $value IN ["count", "mass", "volume", "length", "area", "time", "temperature",
                      "acidity", "turbidity", "concentration", "conductivity", "ratio"];

DEFINE FIELD OVERWRITE factor ON uom TYPE decimal
    ASSERT $value > 0dec;

DEFINE FIELD OVERWRITE created_at ON uom TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON uom TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON uom TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE uom_version_moves ON TABLE uom
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"uom.stale","field":"version"}' };

DEFINE INDEX OVERWRITE uom_code ON uom FIELDS code UNIQUE;

DEFINE FIELD OVERWRITE base_key ON uom
    VALUE IF factor = 1dec THEN category ELSE NONE END;
DEFINE INDEX OVERWRITE uom_one_base_per_category ON uom FIELDS base_key UNIQUE;

-- @@ tax 1
DEFINE TABLE OVERWRITE tax SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON tax TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 16
        AND $value = string::uppercase($value);
DEFINE FIELD OVERWRITE name ON tax TYPE string
    ASSERT string::len(string::trim($value)) > 0;

DEFINE FIELD OVERWRITE rate ON tax TYPE decimal READONLY
    ASSERT $value >= 0dec AND $value <= 100dec;

DEFINE FIELD OVERWRITE side ON tax TYPE string READONLY
    ASSERT $value IN ["sale", "purchase"];

DEFINE FIELD OVERWRITE created_at ON tax TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON tax TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON tax TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON tax TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE tax_version_moves ON TABLE tax
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"tax.stale","field":"version"}' };

DEFINE INDEX OVERWRITE tax_code ON tax FIELDS code UNIQUE;

-- @@ currency 2
DEFINE TABLE OVERWRITE currency SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON currency TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE name ON currency TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE places ON currency TYPE int READONLY
    ASSERT $value >= 0 AND $value <= 4;
DEFINE FIELD OVERWRITE in_use ON currency TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON currency TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE currency_version_moves ON TABLE currency
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"currency.stale","field":"version"}' };

DEFINE INDEX OVERWRITE currency_code ON currency FIELDS code UNIQUE;

DEFINE TABLE OVERWRITE exchange_rate SCHEMAFULL;

DEFINE FIELD OVERWRITE currency ON exchange_rate TYPE record<currency> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON exchange_rate TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE rate ON exchange_rate TYPE decimal
    ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE source ON exchange_rate TYPE string DEFAULT 'manual'
    ASSERT $value IN ['manual', 'tcmb'];
DEFINE FIELD OVERWRITE selling ON exchange_rate TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE entered_by ON exchange_rate TYPE string;
DEFINE FIELD OVERWRITE entered_at ON exchange_rate TYPE datetime
    VALUE time::now();

DEFINE INDEX OVERWRITE exchange_rate_day ON exchange_rate FIELDS day;

DEFINE TABLE OVERWRITE rate_source SCHEMAFULL;
DEFINE FIELD OVERWRITE url ON rate_source TYPE option<string>
    ASSERT $value = NONE OR string::starts_with($value, 'https://');
DEFINE FIELD OVERWRITE set_by ON rate_source TYPE string;
DEFINE FIELD OVERWRITE last_day ON rate_source TYPE option<string>;
DEFINE FIELD OVERWRITE read_at ON rate_source TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_error ON rate_source TYPE option<string>
    ASSERT $value = NONE OR $value IN ['unreachable', 'unreadable'];

-- @@ products 2
DEFINE TABLE OVERWRITE product SCHEMAFULL;

DEFINE FIELD OVERWRITE sku ON product TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;

DEFINE FIELD OVERWRITE sku_key ON product VALUE fn::fold_key(sku);
DEFINE INDEX OVERWRITE product_sku ON product FIELDS sku_key UNIQUE;
DEFINE INDEX OVERWRITE product_sku_search ON product FIELDS sku_key
    FULLTEXT ANALYZER xlarge_search BM25;

DEFINE FIELD OVERWRITE name ON product TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;
DEFINE INDEX OVERWRITE product_name_search ON product FIELDS name
    FULLTEXT ANALYZER xlarge_search BM25;

DEFINE FIELD OVERWRITE barcode ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE barcode_key ON product
    VALUE IF barcode = NONE THEN NONE ELSE fn::fold_key(barcode) END;
DEFINE INDEX OVERWRITE product_barcode ON product FIELDS barcode_key UNIQUE;

DEFINE FIELD OVERWRITE customs_code ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{12}$');

DEFINE FIELD OVERWRITE unit ON product TYPE option<record<uom>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE EVENT OVERWRITE product_is_counted_in_something ON TABLE product
    WHEN $event != "DELETE" AND $after.unit = NONE
    THEN { THROW '{"code":"products.no_such_unit","field":"unit"}' };

DEFINE EVENT OVERWRITE product_code_is_spelt_one_way ON TABLE product
    WHEN $event != "DELETE"
         AND (string::matches($after.sku, '\\p{Mn}')
              OR ($after.barcode != NONE AND string::matches($after.barcode, '\\p{Mn}')))
    THEN { THROW '{"code":"products.code_not_normalised","field":"sku"}' };

DEFINE FIELD OVERWRITE conversion_unit ON product TYPE option<record<uom>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE conversion_formula ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE
        OR (string::len($value) <= 500 AND string::matches($value, '^[0-9. ()+*/-]+$'));

DEFINE EVENT OVERWRITE product_conversion_is_whole ON TABLE product
    WHEN $event != "DELETE"
         AND (($after.conversion_unit = NONE) != ($after.conversion_formula = NONE))
    THEN { THROW '{"code":"products.conversion_incomplete","field":"conversion"}' };

DEFINE EVENT OVERWRITE product_conversion_crosses_a_kind ON TABLE product
    WHEN $event != "DELETE" AND $after.conversion_unit != NONE
         AND $after.conversion_unit.category = $after.unit.category
    THEN { THROW '{"code":"products.conversion_within_one_kind","field":"conversion"}' };

DEFINE EVENT OVERWRITE product_conversion_names_the_unit_it_was_written_in ON TABLE product
    WHEN $event = "UPDATE" AND $after.unit != $before.unit
         AND $after.conversion_unit != NONE
         AND $after.conversion_formula = $before.conversion_formula
         AND $after.conversion_unit = $before.conversion_unit
    THEN { THROW '{"code":"products.conversion_names_the_old_unit","field":"conversion"}' };

DEFINE FIELD OVERWRITE kind ON product TYPE string DEFAULT 'stocked'
    ASSERT $value IN ['stocked', 'consumable', 'service'];

DEFINE FIELD OVERWRITE archived ON product TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON product TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON product TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON product TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE product_version_moves ON TABLE product
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };

-- recompute
-- turkish-on-purpose: the dotted capital I is the defect, not a message.
UPDATE product SET version = version + 1
    WHERE sku_key != fn::fold_key(sku)
       OR barcode_key != (IF barcode = NONE THEN NONE ELSE fn::fold_key(barcode) END);

-- @@ employees 3
DEFINE TABLE OVERWRITE positions SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON positions TYPE string READONLY
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 24;

DEFINE FIELD OVERWRITE name ON positions TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;

DEFINE FIELD OVERWRITE collar ON positions TYPE string
    ASSERT $value IN ['white', 'blue', 'other'];

DEFINE FIELD OVERWRITE sort_order ON positions TYPE int DEFAULT 0;

DEFINE FIELD OVERWRITE archived ON positions TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON positions TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON positions TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON positions TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE positions_version_moves ON TABLE positions
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.position_stale","field":"version"}' };

DEFINE EVENT OVERWRITE positions_are_never_deleted ON TABLE positions
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

DEFINE INDEX OVERWRITE positions_code ON positions FIELDS code UNIQUE;

DEFINE TABLE OVERWRITE employees SCHEMAFULL;

DEFINE FIELD OVERWRITE name ON employees TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;

DEFINE FIELD OVERWRITE phone ON employees TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE OR string::matches($value, '^[0-9+() .-]{3,32}$');

DEFINE FIELD OVERWRITE position ON employees TYPE option<record<positions>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE department ON employees TYPE option<record<departments>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE manager ON employees TYPE option<record<employees>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE FIELD OVERWRITE heads ON employees TYPE option<record<departments>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE employees_heads ON employees FIELDS heads UNIQUE;

DEFINE FIELD OVERWRITE hired_at ON employees TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE left_at ON employees TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

DEFINE FIELD OVERWRITE user ON employees TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE employees_user ON employees FIELDS user UNIQUE;

DEFINE EVENT OVERWRITE employees_account_is_linked_by_its_own_act ON TABLE employees
    WHEN $event = "CREATE" AND $after.user != NONE
    THEN { THROW '{"code":"employees.account_linked_separately","field":"user"}' };

DEFINE FIELD OVERWRITE created_by ON employees TYPE record<app_user> READONLY;

DEFINE FIELD OVERWRITE archived ON employees TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON employees TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON employees TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON employees TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE employees_version_moves ON TABLE employees
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };

DEFINE EVENT OVERWRITE employees_are_never_deleted ON TABLE employees
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

DEFINE EVENT OVERWRITE employees_leaving_is_one_act ON TABLE employees
    WHEN $event != "DELETE"
    THEN {
        IF ($after.left_at != NONE) != $after.archived {
            THROW '{"code":"employees.leaving_is_one_act","field":"leftAt"}'
        };
        IF $after.archived AND $after.phone != NONE {
            THROW '{"code":"employees.left_without_a_phone","field":"phone"}'
        };
        IF $after.archived AND $after.heads != NONE {
            THROW '{"code":"employees.left_heads_nothing","field":"heads"}'
        };
        IF $after.left_at != NONE AND $after.hired_at != NONE
            AND $after.left_at < $after.hired_at {
            THROW '{"code":"employees.left_before_hired","field":"leftAt"}'
        };
    };

DEFINE EVENT OVERWRITE employees_reporting_line_has_no_loop ON TABLE employees
    WHEN $event != "DELETE" AND $after.manager != NONE
         AND ($event = "CREATE" OR $after.manager != $before.manager)
    THEN {
        IF $after.manager = $after.id {
            THROW '{"code":"employees.own_manager","field":"manager"}'
        };
        LET $above = array::complement(
            $after.manager.{..64+collect+inclusive}.manager, [NONE]);
        IF $after.id IN $above {
            THROW '{"code":"employees.manager_loop","field":"manager"}'
        };
        IF array::len($above) > 64 {
            THROW '{"code":"employees.chain_too_deep","field":"manager"}'
        };
        UPSERT employees_reporting_line:only SET at = time::now();
    };

DEFINE TABLE OVERWRITE employees_reporting_line SCHEMAFULL;
DEFINE FIELD OVERWRITE at ON employees_reporting_line TYPE datetime DEFAULT time::now();

DEFINE EVENT OVERWRITE employees_reporting_line_stays ON TABLE employees_reporting_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"employees.never_deleted"}' };

DEFINE TABLE OVERWRITE employees_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE leaving_needs_two ON employees_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON employees_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE employees_settings_version_moves ON TABLE employees_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"employees.stale","field":"version"}' };

-- @@ equipment 5
DEFINE TABLE OVERWRITE equipment SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON equipment TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;
DEFINE FIELD OVERWRITE code_key ON equipment VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE equipment_code ON equipment FIELDS code_key UNIQUE;
DEFINE EVENT OVERWRITE equipment_code_is_spelt_one_way ON TABLE equipment
    WHEN $event != "DELETE" AND string::matches($after.code, '\\p{Mn}')
    THEN { THROW '{"code":"equipment.code_not_normalised","field":"code"}' };

DEFINE FIELD OVERWRITE name ON equipment TYPE string
    VALUE string::trim($value) ASSERT string::len($value) > 0;

DEFINE FIELD OVERWRITE category ON equipment TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE serial_no ON equipment TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE location ON equipment TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;

DEFINE FIELD OVERWRITE parent ON equipment TYPE option<record<equipment>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE FIELD OVERWRITE archived ON equipment TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE meter_unit ON equipment TYPE option<string>
    ASSERT $value = NONE OR $value IN ['hours', 'cycles', 'km', 'kwh', 'gas_m3', 'water_m3'];
DEFINE FIELD OVERWRITE created_at ON equipment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON equipment TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE FIELD OVERWRITE version ON equipment TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE equipment_version_moves ON TABLE equipment
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"equipment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE equipment_is_never_deleted ON TABLE equipment
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE EVENT OVERWRITE equipment_tree_has_no_loop ON TABLE equipment
    WHEN $event != "DELETE" AND $after.parent != NONE
         AND ($event = "CREATE" OR $after.parent != $before.parent)
    THEN {
        IF $after.parent = $after.id {
            THROW '{"code":"equipment.own_parent","field":"parent"}'
        };
        LET $above = array::complement(
            $after.parent.{..64+collect+inclusive}.parent, [NONE]);
        IF $after.id IN $above {
            THROW '{"code":"equipment.parent_loop","field":"parent"}'
        };
        IF array::len($above) > 64 {
            THROW '{"code":"equipment.tree_too_deep","field":"parent"}'
        };
        UPSERT equipment_tree:only SET at = time::now();
    };
DEFINE TABLE OVERWRITE equipment_tree SCHEMAFULL;
DEFINE FIELD OVERWRITE at ON equipment_tree TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE equipment_tree_stays ON TABLE equipment_tree
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE TABLE OVERWRITE maintenance_plan SCHEMAFULL;
DEFINE FIELD OVERWRITE equipment ON maintenance_plan TYPE option<record<equipment>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE title ON maintenance_plan TYPE string
    VALUE string::trim($value) ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE interval_days ON maintenance_plan TYPE int;
DEFINE FIELD OVERWRITE next_due_on ON maintenance_plan TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE interval_meter ON maintenance_plan TYPE option<decimal>;
DEFINE FIELD OVERWRITE next_meter_due ON maintenance_plan TYPE option<decimal>;
DEFINE FIELD OVERWRITE archived ON maintenance_plan TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON maintenance_plan TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON maintenance_plan TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE FIELD OVERWRITE version ON maintenance_plan TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE maintenance_plan_due ON maintenance_plan FIELDS next_due_on;

DEFINE EVENT OVERWRITE maintenance_plan_is_whole ON TABLE maintenance_plan
    WHEN $event != "DELETE"
    THEN {
        IF $after.equipment = NONE {
            THROW '{"code":"equipment.no_such_equipment","field":"equipment"}' };
        IF $after.interval_days <= 0 {
            THROW '{"code":"equipment.interval_not_positive","field":"intervalDays"}' };
        IF $after.next_due_on = NONE {
            THROW '{"code":"equipment.day_required","field":"nextDueOn"}' };
        IF $after.interval_meter != NONE AND $after.interval_meter <= 0dec {
            THROW '{"code":"equipment.meter_interval_not_positive","field":"intervalMeter"}' };
        IF $after.interval_meter != NONE AND $after.equipment.meter_unit = NONE {
            THROW '{"code":"equipment.meter_unit_needed","field":"intervalMeter"}' };
    };
DEFINE EVENT OVERWRITE maintenance_plan_version_moves ON TABLE maintenance_plan
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"equipment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE maintenance_plan_is_never_deleted ON TABLE maintenance_plan
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE TABLE OVERWRITE maintenance_request SCHEMAFULL;
DEFINE FIELD OVERWRITE equipment ON maintenance_request TYPE option<record<equipment>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE title ON maintenance_request TYPE string
    VALUE string::trim($value) ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE description ON maintenance_request TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE priority ON maintenance_request TYPE option<string>
    ASSERT $value = NONE OR $value IN ['low', 'normal', 'high', 'urgent'];
DEFINE FIELD OVERWRITE kind ON maintenance_request TYPE string DEFAULT 'corrective' READONLY
    ASSERT $value IN ['corrective', 'preventive'];
DEFINE FIELD OVERWRITE state ON maintenance_request TYPE string DEFAULT 'new'
    ASSERT $value IN ['new', 'in_progress', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE assignee ON maintenance_request TYPE option<record<employees>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE plan ON maintenance_request TYPE option<record<maintenance_plan>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE due_on ON maintenance_request TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE due_meter ON maintenance_request TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE cost ON maintenance_request TYPE option<decimal>;
DEFINE EVENT OVERWRITE maintenance_request_cost_is_for_work ON TABLE maintenance_request
    WHEN $event != "DELETE"
    THEN {
        IF $after.cost != NONE AND $after.cost < 0dec {
            THROW '{"code":"equipment.cost_negative","field":"cost"}' };
        IF ($event = "CREATE" AND $after.cost != NONE)
            OR ($event = "UPDATE" AND $after.cost != $before.cost
                AND !($after.state IN ['in_progress', 'done'])) {
            THROW '{"code":"equipment.cost_not_now","field":"cost"}' };
    };
DEFINE FIELD OVERWRITE open_plan ON maintenance_request
    VALUE IF state IN ['new', 'in_progress'] THEN plan ELSE NONE END;
DEFINE INDEX OVERWRITE maintenance_request_open_per_plan ON maintenance_request FIELDS open_plan UNIQUE;
DEFINE FIELD OVERWRITE started_on ON maintenance_request TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE done_on ON maintenance_request TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_at ON maintenance_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON maintenance_request TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE FIELD OVERWRITE version ON maintenance_request TYPE int DEFAULT 1;

DEFINE INDEX OVERWRITE maintenance_request_once_per_due ON maintenance_request FIELDS plan, due_on UNIQUE;
DEFINE INDEX OVERWRITE maintenance_request_of ON maintenance_request FIELDS equipment;

DEFINE EVENT OVERWRITE maintenance_request_version_moves ON TABLE maintenance_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"equipment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE maintenance_request_is_never_deleted ON TABLE maintenance_request
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE EVENT OVERWRITE maintenance_request_is_whole ON TABLE maintenance_request
    WHEN $event != "DELETE"
    THEN {
        IF $after.equipment = NONE {
            THROW '{"code":"equipment.no_such_equipment","field":"equipment"}' };
        IF $event = "CREATE" AND $after.equipment.archived = true {
            THROW '{"code":"equipment.instrument_archived","field":"equipment"}' };
        IF $after.plan != NONE AND ($after.kind != 'preventive' OR $after.due_on = NONE) {
            THROW '{"code":"equipment.plan_request_is_preventive","field":"plan"}' };
        IF $after.plan != NONE AND $after.plan.equipment != $after.equipment {
            THROW '{"code":"equipment.plan_of_another_instrument","field":"plan"}' };
    };

DEFINE EVENT OVERWRITE maintenance_request_is_born_new ON TABLE maintenance_request
    WHEN $event = "CREATE" AND $after.state != 'new'
    THEN { THROW '{"code":"equipment.request_born_new","field":"state"}' };
DEFINE EVENT OVERWRITE maintenance_request_moves_along_its_transitions ON TABLE maintenance_request
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            new: ['in_progress', 'cancelled'],
            in_progress: ['done', 'cancelled'],
            done: [],
            cancelled: []
        };
        -- turkish-on-purpose: the half-English sentence is the defect itself.
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"equipment.illegal_transition","field":"state","params":{"from":"'
                + 'equipment.state.' + $before.state
                + '","to":"' + 'equipment.state.' + $after.state + '"}}'
        };
    };

DEFINE EVENT OVERWRITE maintenance_request_steps_carry_their_day ON TABLE maintenance_request
    WHEN $event != "DELETE"
    THEN {
        LET $s = $after.state;
        IF ($s = 'new' AND ($after.started_on != NONE OR $after.done_on != NONE))
            OR ($s = 'in_progress' AND ($after.started_on = NONE OR $after.done_on != NONE))
            OR ($s = 'done' AND ($after.started_on = NONE OR $after.done_on = NONE))
            OR ($s = 'cancelled' AND $after.done_on != NONE) {
            THROW '{"code":"equipment.step_without_its_day","field":"state"}'
        };
        IF $after.done_on != NONE AND $after.done_on < $after.started_on {
            THROW '{"code":"equipment.done_before_started","field":"doneOn"}'
        };
        IF $event = "UPDATE"
            AND (($before.started_on != NONE AND $after.started_on != $before.started_on)
              OR ($before.done_on != NONE AND $after.done_on != $before.done_on)
              OR ($before.state IN ['done', 'cancelled']
                  AND ($after.started_on != $before.started_on
                       OR $after.done_on != $before.done_on))) {
            THROW '{"code":"equipment.stamp_is_fixed","field":"state"}'
        };
    };

DEFINE TABLE OVERWRITE equipment_fault SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON equipment_fault TYPE string
    VALUE string::trim($value) ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE description ON equipment_fault TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE location ON equipment_fault TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE equipment ON equipment_fault TYPE option<record<equipment>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE severity ON equipment_fault TYPE string DEFAULT 'medium'
    ASSERT $value IN ['low', 'medium', 'high', 'critical'];
DEFINE FIELD OVERWRITE stops_use ON equipment_fault TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE state ON equipment_fault TYPE string DEFAULT 'reported'
    ASSERT $value IN ['reported', 'acknowledged', 'in_progress', 'resolved'];
DEFINE FIELD OVERWRITE reporter ON equipment_fault TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE request ON equipment_fault TYPE option<record<maintenance_request>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE resolved_at ON equipment_fault TYPE option<datetime>;
DEFINE FIELD OVERWRITE resolution ON equipment_fault TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE created_at ON equipment_fault TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON equipment_fault TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE FIELD OVERWRITE version ON equipment_fault TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE list_key ON equipment_fault
    VALUE string::concat(
        IF state = 'resolved' THEN '0' ELSE '1' END,
        <string> ({ critical: 3, high: 2, medium: 1, low: 0 }[severity] ?? 1),
        time::format(created_at, '%Y-%m-%dT%H:%M:%S%.9f'));
DEFINE INDEX OVERWRITE equipment_fault_of ON equipment_fault FIELDS equipment, state;
DEFINE INDEX OVERWRITE equipment_fault_list ON equipment_fault FIELDS list_key;
DEFINE INDEX OVERWRITE equipment_fault_request ON equipment_fault FIELDS request;
DEFINE INDEX OVERWRITE equipment_fault_reporter ON equipment_fault FIELDS reporter;

DEFINE EVENT OVERWRITE equipment_fault_version_moves ON TABLE equipment_fault
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"equipment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE equipment_fault_is_never_deleted ON TABLE equipment_fault
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE EVENT OVERWRITE equipment_fault_is_born_reported ON TABLE equipment_fault
    WHEN $event = "CREATE"
         AND ($after.state != 'reported' OR $after.request != NONE
              OR $after.resolved_at != NONE OR $after.resolution != NONE)
    THEN { THROW '{"code":"equipment.fault_born_reported","field":"state"}' };

DEFINE EVENT OVERWRITE equipment_fault_moves_along_its_transitions ON TABLE equipment_fault
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            reported: ['acknowledged', 'resolved'],
            acknowledged: ['in_progress', 'resolved'],
            in_progress: ['resolved'],
            resolved: []
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"equipment.fault_cannot_move","field":"state","params":{"from":"'
                + 'equipment.fault_state.' + $before.state
                + '","to":"' + 'equipment.fault_state.' + $after.state + '"}}'
        };
    };
DEFINE EVENT OVERWRITE equipment_fault_resolving_stamps_once ON TABLE equipment_fault
    WHEN $event = "UPDATE"
    THEN {
        IF ($after.state = 'resolved') != ($after.resolved_at != NONE) {
            THROW '{"code":"equipment.fault_stamp","field":"state"}'
        };
        IF $before.state = 'resolved' {
            THROW '{"code":"equipment.fault_closed","field":"state"}'
        };
    };

DEFINE EVENT OVERWRITE equipment_fault_names_what_it_may ON TABLE equipment_fault
    WHEN $event != "DELETE"
    THEN {
        IF $after.equipment != NONE
            AND ($event = "CREATE" OR $after.equipment != $before.equipment)
            AND $after.equipment.archived = true {
            THROW '{"code":"equipment.instrument_archived","field":"equipment"}'
        };
        IF $after.request != NONE AND $after.equipment = NONE {
            THROW '{"code":"equipment.fault_needs_an_instrument","field":"request"}'
        };
        IF $after.request != NONE AND $after.request.equipment != $after.equipment {
            THROW '{"code":"equipment.fault_request_of_another_instrument","field":"request"}'
        };
        IF $after.request != NONE AND $after.request != $before.request
            AND !($after.request.state IN ['new', 'in_progress']) {
            THROW '{"code":"equipment.fault_request_closed","field":"request"}'
        };
        IF $event = "UPDATE" AND $before.request != NONE
            AND $after.request != $before.request {
            THROW '{"code":"equipment.fault_linked_already","field":"request"}'
        };
    };

DEFINE TABLE OVERWRITE equipment_key SCHEMAFULL;
DEFINE FIELD OVERWRITE at ON equipment_key TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE equipment_key_stays ON TABLE equipment_key
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE TABLE OVERWRITE equipment_reading SCHEMAFULL;
DEFINE FIELD OVERWRITE equipment ON equipment_reading TYPE record<equipment> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE value ON equipment_reading TYPE decimal READONLY;
DEFINE FIELD OVERWRITE read_at ON equipment_reading TYPE datetime
    VALUE $before ?? time::now() READONLY;
DEFINE FIELD OVERWRITE recorded_by ON equipment_reading TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE struck_at ON equipment_reading TYPE option<datetime>;
DEFINE FIELD OVERWRITE struck_by ON equipment_reading TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE struck_why ON equipment_reading TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE version ON equipment_reading TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE equipment_reading_of ON equipment_reading FIELDS equipment, read_at;

DEFINE EVENT OVERWRITE equipment_reading_is_never_deleted ON TABLE equipment_reading
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };
DEFINE EVENT OVERWRITE equipment_reading_counts_up ON TABLE equipment_reading
    WHEN $event = "CREATE"
    THEN {
        IF $after.equipment.meter_unit = NONE {
            THROW '{"code":"equipment.meter_unit_needed","field":"value"}' };
        IF $after.equipment.archived = true {
            THROW '{"code":"equipment.instrument_archived","field":"equipment"}' };
        IF $after.value < 0dec {
            THROW '{"code":"equipment.reading_negative","field":"value"}' };
        LET $last = (SELECT VALUE value FROM equipment_reading
            WHERE equipment = $after.equipment AND struck_at = NONE AND id != $after.id ORDER BY value DESC LIMIT 1)[0];
        IF $last != NONE AND $after.value < $last {
            THROW '{"code":"equipment.reading_below_last","field":"value","params":{"last":"'
                + <string> $last + '"}}' };
        UPSERT type::record('equipment_key', record::id($after.equipment)) SET at = time::now();
    };
DEFINE EVENT OVERWRITE equipment_reading_is_struck_once ON TABLE equipment_reading
    WHEN $event = "UPDATE"
    THEN {
        IF $before.struck_at != NONE {
            THROW '{"code":"equipment.reading_struck_already","field":"struckWhy"}' };
        IF $after.struck_at = NONE OR $after.struck_by = NONE OR $after.struck_why = NONE {
            THROW '{"code":"equipment.reading_strike_needs_why","field":"struckWhy"}' };
        IF $after.version != $before.version + 1 {
            THROW '{"code":"equipment.stale","field":"version"}' };
        UPSERT type::record('equipment_key', record::id($after.equipment)) SET at = time::now();
    };

DEFINE EVENT OVERWRITE equipment_meter_is_fixed ON TABLE equipment
    WHEN $event = "UPDATE" AND $after.meter_unit != $before.meter_unit
    THEN {
        IF count(SELECT id FROM equipment_reading WHERE equipment = $after.id LIMIT 1) > 0 {
            THROW '{"code":"equipment.meter_unit_fixed","field":"meterUnit"}' };
    };

DEFINE TABLE OVERWRITE equipment_booking SCHEMAFULL;
DEFINE FIELD OVERWRITE equipment ON equipment_booking TYPE record<equipment> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE purpose ON equipment_booking TYPE string READONLY
    VALUE string::trim($value) ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE note ON equipment_booking TYPE option<string> READONLY
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE starts_at ON equipment_booking TYPE datetime READONLY;
DEFINE FIELD OVERWRITE starts_ns ON equipment_booking TYPE int VALUE fn::at_ns(starts_at);
DEFINE FIELD OVERWRITE ends_at ON equipment_booking TYPE datetime READONLY;
DEFINE FIELD OVERWRITE booked_by ON equipment_booking TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE state ON equipment_booking TYPE string DEFAULT 'booked'
    ASSERT $value IN ['booked', 'cancelled'];
DEFINE FIELD OVERWRITE cancelled_at ON equipment_booking TYPE option<datetime>;
DEFINE FIELD OVERWRITE cancelled_by ON equipment_booking TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE created_at ON equipment_booking TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON equipment_booking TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE equipment_booking_of ON equipment_booking FIELDS equipment, starts_ns;
DEFINE INDEX OVERWRITE equipment_booking_starts ON equipment_booking FIELDS starts_ns;

DEFINE EVENT OVERWRITE equipment_booking_is_never_deleted ON TABLE equipment_booking
    WHEN $event = "DELETE" THEN { THROW '{"code":"equipment.never_deleted"}' };

DEFINE EVENT OVERWRITE equipment_booking_fits ON TABLE equipment_booking
    WHEN $event = "CREATE"
    THEN {
        IF $after.state != 'booked' OR $after.cancelled_at != NONE OR $after.cancelled_by != NONE {
            THROW '{"code":"equipment.booking_born_booked","field":"state"}' };
        IF $after.ends_at <= $after.starts_at {
            THROW '{"code":"equipment.booking_ends_before_it_starts","field":"endsAt"}' };
        IF $after.equipment.archived = true {
            THROW '{"code":"equipment.instrument_archived","field":"equipment"}' };
        UPSERT type::record('equipment_key', record::id($after.equipment)) SET at = time::now();
        IF count(SELECT id FROM equipment_fault
                 WHERE equipment = $after.equipment AND stops_use = true
                       AND state != 'resolved' LIMIT 1) > 0 {
            THROW '{"code":"equipment.out_of_service","field":"equipment"}' };
        IF count(SELECT id FROM equipment_booking
                 WHERE equipment = $after.equipment AND state = 'booked' AND id != $after.id
                       AND starts_ns < fn::at_ns($after.ends_at) AND ends_at > $after.starts_at
                 LIMIT 1) > 0 {
            THROW '{"code":"equipment.booking_overlaps","field":"startsAt"}' };
    };

DEFINE EVENT OVERWRITE equipment_booking_is_cancelled_once ON TABLE equipment_booking
    WHEN $event = "UPDATE" AND $before.starts_ns != NONE
    THEN {
        IF $before.state = 'cancelled' {
            THROW '{"code":"equipment.booking_cancelled_already","field":"state"}' };
        IF $after.state != 'cancelled' OR $after.cancelled_at = NONE OR $after.cancelled_by = NONE {
            THROW '{"code":"equipment.booking_only_cancelled","field":"state"}' };
        IF $after.version != $before.version + 1 {
            THROW '{"code":"equipment.stale","field":"version"}' };
    };

DEFINE EVENT OVERWRITE equipment_fault_stopping_meets_on_the_key ON TABLE equipment_fault
    WHEN $event != "DELETE"
    THEN {
        LET $was = $event = "UPDATE" AND $before.stops_use = true
            AND $before.state != 'resolved' AND $before.equipment != NONE;
        LET $is = $after.stops_use = true AND $after.state != 'resolved'
            AND $after.equipment != NONE;
        IF $was AND (!$is OR $before.equipment != $after.equipment) {
            UPSERT type::record('equipment_key', record::id($before.equipment)) SET at = time::now();
        };
        IF $is AND (!$was OR $before.equipment != $after.equipment) {
            UPSERT type::record('equipment_key', record::id($after.equipment)) SET at = time::now();
        };
    };

UPDATE maintenance_request SET version = version + 1
    WHERE state IN ['new', 'in_progress'] AND plan != NONE AND open_plan = NONE;

-- recompute
UPDATE equipment_booking WHERE starts_ns = NONE;

-- @@ calibration 1
DEFINE TABLE OVERWRITE calibration SCHEMAFULL;

DEFINE FIELD OVERWRITE equipment ON calibration TYPE option<record<equipment>> READONLY
    ASSERT $value = NONE OR record::exists($value);

DEFINE FIELD OVERWRITE interval_days ON calibration TYPE int;
DEFINE FIELD OVERWRITE note ON calibration TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;

DEFINE FIELD OVERWRITE state ON calibration TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'retired'];

DEFINE FIELD OVERWRITE current ON calibration TYPE option<record<calibration_record>>;

DEFINE FIELD OVERWRITE created_by ON calibration TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON calibration TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON calibration TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE FIELD OVERWRITE version ON calibration TYPE int DEFAULT 1;

DEFINE FIELD OVERWRITE active_key ON calibration
    VALUE IF (state ?? 'active') = 'active' THEN equipment ELSE NONE END;
DEFINE INDEX OVERWRITE calibration_one_active ON calibration FIELDS active_key UNIQUE;
DEFINE INDEX OVERWRITE calibration_of ON calibration FIELDS equipment;

DEFINE EVENT OVERWRITE calibration_version_moves ON TABLE calibration
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"calibration.stale","field":"version"}' };
DEFINE EVENT OVERWRITE calibration_is_never_deleted ON TABLE calibration
    WHEN $event = "DELETE" THEN { THROW '{"code":"calibration.never_deleted"}' };

DEFINE EVENT OVERWRITE calibration_is_whole ON TABLE calibration
    WHEN $event != "DELETE"
    THEN {
        IF $after.equipment = NONE {
            THROW '{"code":"calibration.no_such_equipment","field":"equipment"}' };
        IF $after.interval_days <= 0 {
            THROW '{"code":"calibration.interval_not_positive","field":"intervalDays"}' };
    };

DEFINE EVENT OVERWRITE calibration_moves_along_its_transitions ON TABLE calibration
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF !($before.state = 'active' AND $after.state = 'retired') {
            THROW '{"code":"calibration.illegal_transition","field":"state","params":{"from":"'
                + 'calibration.state.' + $before.state
                + '","to":"' + 'calibration.state.' + $after.state + '"}}'
        };
    };

DEFINE EVENT OVERWRITE calibration_current_moves_forward ON TABLE calibration
    WHEN $event = "UPDATE" AND $after.current != $before.current
    THEN {
        IF $after.current = NONE {
            THROW '{"code":"calibration.current_is_kept","field":"current"}' };
        IF $after.state != 'active' {
            THROW '{"code":"calibration.retired","field":"current"}' };
        IF $after.current.calibration != $after.id {
            THROW '{"code":"calibration.record_of_another_programme","field":"current"}' };
        IF $before.current != NONE
            AND $after.current.revises != $before.current
            AND $after.current.calibrated_on < $before.current.calibrated_on {
            THROW '{"code":"calibration.older_than_current","field":"calibratedOn"}' };
    };

DEFINE TABLE OVERWRITE calibration_record SCHEMAFULL;

DEFINE FIELD OVERWRITE calibration ON calibration_record TYPE record<calibration> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE calibrated_on ON calibration_record TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE due_on ON calibration_record TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE outcome ON calibration_record TYPE string READONLY
    ASSERT $value IN ['pass', 'fail'];
DEFINE FIELD OVERWRITE certificate_no ON calibration_record TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE note ON calibration_record TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE recorded_on ON calibration_record TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE revision ON calibration_record TYPE int DEFAULT 0 READONLY;
DEFINE FIELD OVERWRITE revises ON calibration_record TYPE option<record<calibration_record>> READONLY;
DEFINE FIELD OVERWRITE reason ON calibration_record TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON calibration_record TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON calibration_record TYPE datetime DEFAULT time::now() READONLY;

DEFINE INDEX OVERWRITE calibration_record_revised_once ON calibration_record FIELDS revises UNIQUE;
DEFINE INDEX OVERWRITE calibration_record_of ON calibration_record FIELDS calibration;

DEFINE EVENT OVERWRITE calibration_record_is_never_rewritten ON TABLE calibration_record
    WHEN $event != "CREATE"
    THEN { THROW '{"code":"calibration.record_issued"}' };

DEFINE EVENT OVERWRITE calibration_record_is_whole ON TABLE calibration_record
    WHEN $event = "CREATE"
    THEN {
        IF $after.calibration.state != 'active' {
            THROW '{"code":"calibration.retired","field":"equipment"}' };
        IF $after.due_on < $after.calibrated_on {
            THROW '{"code":"calibration.due_before_calibrated","field":"dueOn"}' };
        IF $after.calibrated_on > $after.recorded_on {
            THROW '{"code":"calibration.calibrated_in_the_future","field":"calibratedOn"}' };
        IF $after.revision > 0 AND ($after.revises = NONE OR $after.reason = NONE) {
            THROW '{"code":"calibration.reason_required","field":"reason"}' };
        IF $after.revises != NONE AND (
            $after.revises.calibration != $after.calibration
            OR $after.revision != $after.revises.revision + 1) {
            THROW '{"code":"calibration.revision_out_of_line","field":"revises"}' };
    };

-- @@ sales 3
DEFINE TABLE OVERWRITE quote SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON quote TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE revision ON quote TYPE int READONLY DEFAULT 0
    ASSERT $value >= 0;
DEFINE INDEX OVERWRITE quote_code_revision ON quote FIELDS code, revision UNIQUE;

DEFINE FIELD OVERWRITE partner ON quote TYPE record<partner>
    ASSERT record::exists($value) AND $value.kind IN ['customer', 'both'];

DEFINE FIELD OVERWRITE currency ON quote TYPE string
    ASSERT string::matches($value, '^[A-Z]{3}$');

DEFINE FIELD OVERWRITE valid_until ON quote TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON quote TYPE option<string>;

DEFINE FIELD OVERWRITE state ON quote TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sent', 'accepted', 'rejected', 'superseded'];
DEFINE EVENT OVERWRITE quote_state_moves ON TABLE quote
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            draft: ['sent'],
            sent: ['accepted', 'rejected', 'superseded'],
            accepted: [],
            rejected: [],
            superseded: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"sales.quote_cannot_move","field":"state","params":{"from":"'
                + 'sales.quote_state.' + $before.state
                + '","to":"' + 'sales.quote_state.' + $after.state + '"}}'
        };
    };

DEFINE EVENT OVERWRITE quote_frozen_once_sent ON TABLE quote
    WHEN $event = "UPDATE" AND $before.state != 'draft'
        AND ($before.partner != $after.partner OR $before.currency != $after.currency
             OR $before.valid_until != $after.valid_until OR $before.note != $after.note)
    THEN { THROW '{"code":"sales.quote_not_draft","field":"state"}' };

DEFINE FIELD OVERWRITE sent_on ON quote TYPE option<string>;
DEFINE FIELD OVERWRITE decided_on ON quote TYPE option<string>;
DEFINE FIELD OVERWRITE decided_by ON quote TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON quote TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON quote TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON quote TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE quote_version_moves ON TABLE quote
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };

DEFINE INDEX OVERWRITE quote_partner ON quote FIELDS partner;
DEFINE INDEX OVERWRITE quote_state ON quote FIELDS state;

DEFINE TABLE OVERWRITE quote_line SCHEMAFULL;

DEFINE FIELD OVERWRITE quote ON quote_line TYPE record<quote> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON quote_line TYPE int ASSERT $value >= 1;

DEFINE FIELD OVERWRITE panel ON quote_line TYPE option<record<test_panel>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE product ON quote_line TYPE option<record<product>>
    ASSERT $value = NONE OR (record::exists($value) AND $this.panel = NONE);

DEFINE FIELD OVERWRITE description ON quote_line TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE qty ON quote_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 1000000000dec;
DEFINE FIELD OVERWRITE unit ON quote_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON quote_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
DEFINE FIELD OVERWRITE discount ON quote_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat_code ON quote_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE vat_rate ON quote_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE version ON quote_line TYPE int DEFAULT 1;

DEFINE EVENT OVERWRITE quote_line_version_moves ON TABLE quote_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };

DEFINE EVENT OVERWRITE quote_line_only_on_a_draft ON TABLE quote_line
    WHEN (IF $event = "DELETE" THEN $before.quote ELSE $after.quote END).state != 'draft'
    THEN { THROW '{"code":"sales.quote_not_draft","field":"state"}' };

DEFINE INDEX OVERWRITE quote_line_order ON quote_line FIELDS quote, position;

DEFINE TABLE OVERWRITE list_price SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON list_price TYPE option<record<product>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE panel ON list_price TYPE option<record<test_panel>> READONLY
    ASSERT $value = NONE OR (record::exists($value) AND $this.product = NONE);
DEFINE FIELD OVERWRITE price ON list_price TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 1000000000000dec);
DEFINE FIELD OVERWRITE vat ON list_price TYPE option<string>
    ASSERT $value = NONE OR string::len(string::trim($value)) > 0;

DEFINE TABLE OVERWRITE sales_order SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON sales_order TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE sales_order_code ON sales_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON sales_order TYPE record<partner>
    ASSERT record::exists($value) AND $value.kind IN ['customer', 'both'];
DEFINE FIELD OVERWRITE currency ON sales_order TYPE string
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE quote ON sales_order TYPE option<record<quote>> READONLY
    ASSERT $value = NONE OR (record::exists($value) AND $value.state = 'accepted');
DEFINE INDEX OVERWRITE sales_order_quote ON sales_order FIELDS quote;
DEFINE FIELD OVERWRITE note ON sales_order TYPE option<string>;

DEFINE FIELD OVERWRITE state ON sales_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'confirmed', 'cancelled'];
DEFINE EVENT OVERWRITE sales_order_state_moves ON TABLE sales_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            draft: ['confirmed', 'cancelled'],
            confirmed: ['cancelled'],
            cancelled: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"sales.order_cannot_move","field":"state","params":{"from":"'
                + 'sales.order_state.' + $before.state
                + '","to":"' + 'sales.order_state.' + $after.state + '"}}'
        };
    };
DEFINE EVENT OVERWRITE sales_order_frozen_once_confirmed ON TABLE sales_order
    WHEN $event = "UPDATE" AND $before.state != 'draft'
        AND ($before.partner != $after.partner OR $before.currency != $after.currency
             OR $before.note != $after.note)
    THEN { THROW '{"code":"sales.order_not_draft","field":"state"}' };

DEFINE FIELD OVERWRITE confirmed_on ON sales_order TYPE option<string>;
DEFINE FIELD OVERWRITE cancelled_on ON sales_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON sales_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON sales_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON sales_order TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE sales_order_version_moves ON TABLE sales_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE INDEX OVERWRITE sales_order_partner ON sales_order FIELDS partner;
DEFINE INDEX OVERWRITE sales_order_state ON sales_order FIELDS state;

DEFINE TABLE OVERWRITE sales_order_line SCHEMAFULL;

DEFINE FIELD OVERWRITE sales_order ON sales_order_line TYPE record<sales_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON sales_order_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE panel ON sales_order_line TYPE option<record<test_panel>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE product ON sales_order_line TYPE option<record<product>>
    ASSERT $value = NONE OR (record::exists($value) AND $this.panel = NONE);
DEFINE FIELD OVERWRITE description ON sales_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE qty ON sales_order_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 1000000000dec;
DEFINE FIELD OVERWRITE unit ON sales_order_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON sales_order_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
DEFINE FIELD OVERWRITE discount ON sales_order_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat_code ON sales_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE vat_rate ON sales_order_line TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE version ON sales_order_line TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE sales_order_line_version_moves ON TABLE sales_order_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sales_order_line_only_on_a_draft ON TABLE sales_order_line
    WHEN (IF $event = "DELETE" THEN $before.sales_order ELSE $after.sales_order END).state != 'draft'
    THEN { THROW '{"code":"sales.order_not_draft","field":"state"}' };
DEFINE INDEX OVERWRITE sales_order_line_order ON sales_order_line FIELDS sales_order, position;

DEFINE TABLE OVERWRITE sales_subscription SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON sales_subscription TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE sales_subscription_code ON sales_subscription FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON sales_subscription TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON sales_subscription TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE description ON sales_subscription TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE unit ON sales_subscription TYPE option<string>;
DEFINE FIELD OVERWRITE qty ON sales_subscription TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit_price ON sales_subscription TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat_code ON sales_subscription TYPE string;
DEFINE FIELD OVERWRITE currency ON sales_subscription TYPE string;
DEFINE FIELD OVERWRITE period ON sales_subscription TYPE string
    ASSERT $value IN ['monthly', 'yearly'];
DEFINE FIELD OVERWRITE start_on ON sales_subscription TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE next_on ON sales_subscription TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE periods ON sales_subscription TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE state ON sales_subscription TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'active', 'cancelled'];
DEFINE FIELD OVERWRITE note ON sales_subscription TYPE option<string>;
DEFINE FIELD OVERWRITE salesperson ON sales_subscription TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE created_by ON sales_subscription TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON sales_subscription TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON sales_subscription TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE sales_subscription_due ON sales_subscription FIELDS state, next_on;
DEFINE EVENT OVERWRITE sales_subscription_state_moves ON TABLE sales_subscription
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { draft: ['active', 'cancelled'], active: ['cancelled'], cancelled: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"sales.subscription_cannot_move","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE sales_subscription_ends_cancelled ON TABLE sales_subscription
    WHEN ($event = "UPDATE" AND $before.state = 'cancelled') OR $event = "DELETE"
    THEN { THROW '{"code":"sales.subscription_cancelled","field":"state"}' };
DEFINE EVENT OVERWRITE sales_subscription_version_moves ON TABLE sales_subscription
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"sales.stale","field":"version"}' };

DEFINE FIELD OVERWRITE subscription ON sales_order TYPE option<record<sales_subscription>> READONLY;
DEFINE FIELD OVERWRITE period_on ON sales_order TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE sales_order_subscription ON sales_order FIELDS subscription;
DEFINE TABLE OVERWRITE sales_subscription_period SCHEMAFULL;
DEFINE FIELD OVERWRITE sales_order ON sales_subscription_period TYPE record<sales_order> READONLY;
DEFINE EVENT OVERWRITE sales_subscription_period_stays ON TABLE sales_subscription_period
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"sales.period_written"}' };

DEFINE FIELD OVERWRITE salesperson ON sales_order TYPE option<record<app_user>>;
DEFINE INDEX OVERWRITE sales_order_salesperson ON sales_order FIELDS salesperson, confirmed_on;

DEFINE TABLE OVERWRITE sales_target SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON sales_target TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE month ON sales_target TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE amount ON sales_target TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE commission_rate ON sales_target TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 100dec);
DEFINE FIELD OVERWRITE version ON sales_target TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE sales_target_one ON sales_target FIELDS person, month UNIQUE;

-- @@ invoice 5
DEFINE TABLE OVERWRITE invoice_identity SCHEMAFULL;
DEFINE FIELD OVERWRITE legal_name ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE tax_number ON invoice_identity TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{10,11}$');
DEFINE FIELD OVERWRITE tax_office ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE address ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE city ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE efatura_letters ON invoice_identity TYPE string DEFAULT 'EFT'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
DEFINE FIELD OVERWRITE earsiv_letters ON invoice_identity TYPE string DEFAULT 'EAR'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
DEFINE FIELD OVERWRITE export_letters ON invoice_identity TYPE string DEFAULT 'EXP'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
DEFINE FIELD OVERWRITE eirsaliye_letters ON invoice_identity TYPE string DEFAULT 'EIR'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
DEFINE FIELD OVERWRITE e_despatch ON invoice_identity TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON invoice_identity TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE invoice_identity_version_moves ON TABLE invoice_identity
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };

DEFINE TABLE OVERWRITE invoice_partner SCHEMAFULL;
DEFINE FIELD OVERWRITE partner ON invoice_partner TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE e_invoice ON invoice_partner TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE e_despatch ON invoice_partner TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE tax_office ON invoice_partner TYPE option<string>;
DEFINE FIELD OVERWRITE country ON invoice_partner TYPE string DEFAULT 'TR'
    ASSERT string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE version ON invoice_partner TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE invoice_partner_version_moves ON TABLE invoice_partner
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };

DEFINE TABLE OVERWRITE invoice SCHEMAFULL;
DEFINE FIELD OVERWRITE brought ON invoice TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE number ON invoice TYPE option<string>
    ASSERT $value = NONE
        OR string::matches($value, '^[A-Z0-9]{3}[0-9]{4}[0-9]{9}$')
        OR (($this.brought ?? false) = true
            AND string::matches($value, '^[A-Z0-9][A-Z0-9./-]{0,39}$'));
DEFINE INDEX OVERWRITE invoice_number ON invoice FIELDS number UNIQUE;
DEFINE INDEX OVERWRITE invoice_state ON invoice FIELDS state;
DEFINE FIELD OVERWRITE profile ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN ['efatura', 'earsiv', 'export'];
DEFINE FIELD OVERWRITE state ON invoice TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'issued', 'cancelled'];
DEFINE FIELD OVERWRITE kind ON invoice TYPE string DEFAULT 'sale' READONLY
    ASSERT $value IN ['sale', 'return'];
DEFINE FIELD OVERWRITE refers_to_number ON invoice TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE refers_to_date ON invoice TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE sealed ON invoice TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE partner ON invoice TYPE record<partner> ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sales_order ON invoice TYPE option<record<sales_order>> READONLY;
DEFINE FIELD OVERWRITE currency ON invoice TYPE string;
DEFINE FIELD OVERWRITE places ON invoice TYPE int DEFAULT 2
    ASSERT $value >= 0 AND $value <= 4;
DEFINE FIELD OVERWRITE salesperson ON invoice TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE owed ON invoice COMPUTED {
    LET $invoice = $this.id;
    LET $places = $this.places ?? 2;
    LET $gross = <decimal> math::sum(
            SELECT VALUE fn::money_line_gross(qty, unit_price, discount, vat_rate, $places)
            FROM invoice_line WHERE invoice = $invoice);
    LET $withheld = <decimal> math::sum(
            SELECT VALUE fn::money_line_withheld(
                qty, unit_price, discount, vat_rate, withholding_fraction ?? 0dec, $places)
            FROM invoice_line WHERE invoice = $invoice);
    LET $paid = <decimal> math::sum(
            SELECT VALUE amount FROM invoice_payment WHERE invoice = $invoice AND voided_at = NONE);
    LET $returned = <decimal> math::sum(
            SELECT VALUE fn::money_line_gross(qty, line.unit_price, line.discount, line.vat_rate, $places)
            FROM invoice_return_line WHERE invoice = $invoice AND document.voided_at = NONE);
    LET $returned_withheld = <decimal> math::sum(
            SELECT VALUE fn::money_line_withheld(
                qty, line.unit_price, line.discount, line.vat_rate,
                line.withholding_fraction ?? 0dec, $places)
            FROM invoice_return_line WHERE invoice = $invoice AND document.voided_at = NONE);
    LET $open = $gross - $withheld - $paid - ($returned - $returned_withheld);
    LET $by_sale = IF $this.pos_sale = NONE THEN 0dec ELSE $gross - $withheld END;
    RETURN $open - $by_sale;
};
DEFINE FIELD OVERWRITE total ON invoice TYPE decimal COMPUTED {
    LET $invoice = $this.id;
    LET $places = $this.places ?? 2;
    LET $gross = <decimal> math::sum(
            SELECT VALUE fn::money_line_gross(qty, unit_price, discount, vat_rate, $places)
            FROM invoice_line WHERE invoice = $invoice);
    LET $returned = <decimal> math::sum(
            SELECT VALUE fn::money_line_gross(qty, line.unit_price, line.discount, line.vat_rate, $places)
            FROM invoice_return_line WHERE invoice = $invoice AND document.voided_at = NONE);
    RETURN $gross - $returned;
};
DEFINE FIELD OVERWRITE base_currency ON invoice TYPE string READONLY;
DEFINE FIELD OVERWRITE rate ON invoice TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE rate_kind ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN ['tcmb_forex_buying'];
DEFINE FIELD OVERWRITE rate_day ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE issued_on ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE payment_days ON invoice TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE written_on ON invoice TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE due_on ON invoice TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_name ON invoice TYPE string;
DEFINE INDEX OVERWRITE invoice_number_search ON invoice FIELDS number
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE INDEX OVERWRITE invoice_customer_search ON invoice FIELDS customer_name
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE FIELD OVERWRITE customer_tax_number ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_tax_office ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_address ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_city ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_country ON invoice TYPE string DEFAULT 'TR'
    ASSERT string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE customer_e_invoice ON invoice TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE cancelled_on ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON invoice TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON invoice TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE invoice_partner ON invoice FIELDS partner, state;
DEFINE EVENT OVERWRITE invoice_moves_forward ON TABLE invoice
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { draft: ['issued'], issued: ['cancelled'], cancelled: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"invoice.cannot_move","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_is_frozen_once_issued ON TABLE invoice
    WHEN $event = "UPDATE" AND $before.state != 'draft'
         AND ($after.number != $before.number OR $after.profile != $before.profile
              OR $after.partner != $before.partner OR $after.currency != $before.currency
              OR $after.rate != $before.rate OR $after.rate_day != $before.rate_day
              OR $after.issued_on != $before.issued_on OR $after.due_on != $before.due_on
              OR $after.payment_days != $before.payment_days OR $after.note != $before.note
              OR $after.customer_name != $before.customer_name
              OR $after.customer_tax_number != $before.customer_tax_number
              OR $after.customer_address != $before.customer_address
              OR $after.customer_country != $before.customer_country
              OR $after.places != $before.places OR $after.salesperson != $before.salesperson
              OR ($before.state = 'cancelled' AND $after.cancelled_on != $before.cancelled_on))
    THEN { THROW '{"code":"invoice.frozen","field":"state"}' };
DEFINE EVENT OVERWRITE invoice_is_whole_when_issued ON TABLE invoice
    WHEN $event = "UPDATE" AND $after.state = 'issued' AND $before.state = 'draft'
    THEN {
        IF ($after.brought ?? false) = true {
            IF $after.number = NONE OR $after.issued_on = NONE OR $after.profile != NONE {
                THROW '{"code":"invoice.not_numbered"}'
            };
            IF $after.currency != $after.base_currency AND $after.rate = NONE {
                THROW '{"code":"invoice.needs_a_rate","field":"rate"}'
            };
        } ELSE {
            IF $after.number = NONE OR $after.profile = NONE OR $after.issued_on = NONE {
                THROW '{"code":"invoice.not_numbered"}'
            };
            IF $after.currency != $after.base_currency AND $after.rate = NONE {
                THROW '{"code":"invoice.needs_a_rate","field":"rate"}'
            };
            IF ($after.profile = 'export') != ($after.customer_country != 'TR') {
                THROW '{"code":"invoice.export_is_abroad","field":"profile"}'
            };
        };
    };
DEFINE EVENT OVERWRITE invoice_settled_is_not_cancelled ON TABLE invoice
    WHEN $event = "UPDATE" AND $before.state = 'issued' AND $after.state = 'cancelled'
    THEN {
        IF count(SELECT id FROM invoice_payment WHERE invoice = $after.id AND voided_at = NONE) > 0
           OR count(SELECT id FROM invoice_return WHERE invoice = $after.id AND voided_at = NONE) > 0 {
            THROW '{"code":"invoice.has_payments","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_only_a_draft_goes ON TABLE invoice
    WHEN $event = "DELETE" AND $before.state != 'draft'
    THEN { THROW '{"code":"invoice.kept","field":"state"}' };
DEFINE EVENT OVERWRITE invoice_version_moves ON TABLE invoice
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };

DEFINE TABLE OVERWRITE invoice_line SCHEMAFULL;
DEFINE FIELD OVERWRITE invoice ON invoice_line TYPE record<invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON invoice_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON invoice_line TYPE option<record<product>>;
DEFINE FIELD OVERWRITE description ON invoice_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE qty ON invoice_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON invoice_line TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE discount ON invoice_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat_code ON invoice_line TYPE string;
DEFINE FIELD OVERWRITE vat_rate ON invoice_line TYPE decimal;
DEFINE FIELD OVERWRITE exemption_code ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE customs_code ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE withholding_code ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE withholding_fraction ON invoice_line TYPE option<decimal>
    ASSERT $value = NONE OR ($value > 0dec AND $value <= 1dec);
DEFINE INDEX OVERWRITE invoice_line_of ON invoice_line FIELDS invoice, position UNIQUE;

DEFINE TABLE OVERWRITE invoice_withholding SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON invoice_withholding TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON invoice_withholding TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE fraction ON invoice_withholding TYPE decimal
    ASSERT $value > 0dec AND $value <= 1dec;
DEFINE INDEX OVERWRITE invoice_withholding_code ON invoice_withholding FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE invoice_line_of_a_return_is_the_purchase_s ON TABLE invoice_line
    WHEN (IF $event = "DELETE" THEN $before.invoice ELSE $after.invoice END).sealed = true
    THEN {
        IF $event != "UPDATE"
            OR $after.qty != $before.qty OR $after.unit_price != $before.unit_price
            OR $after.discount != $before.discount OR $after.vat_rate != $before.vat_rate
            OR $after.vat_code != $before.vat_code OR $after.description != $before.description
            OR $after.product != $before.product OR $after.position != $before.position
            OR $after.withholding_code != $before.withholding_code
            OR $after.withholding_fraction != $before.withholding_fraction {
            THROW '{"code":"invoice.return_from_the_purchase","field":"lines"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_line_only_on_a_draft ON TABLE invoice_line
    WHEN (IF $event = "DELETE" THEN $before.invoice ELSE $after.invoice END).state != 'draft'
    THEN { THROW '{"code":"invoice.frozen","field":"state"}' };
DEFINE EVENT OVERWRITE invoice_line_withholding_is_known ON TABLE invoice_line
    WHEN $event != "DELETE"
    THEN {
        LET $code = $after.withholding_code ?? NONE;
        LET $fraction = $after.withholding_fraction ?? NONE;
        LET $exemption = $after.exemption_code ?? NONE;
        IF ($code = NONE AND $fraction != NONE) OR ($code != NONE AND $fraction = NONE) {
            THROW '{"code":"invoice.withholding_needs_both","field":"withholdingCode"}'
        };
        IF $code != NONE AND $exemption != NONE {
            THROW '{"code":"invoice.withholding_and_exemption","field":"withholdingCode"}'
        };
        IF $code != NONE {
            LET $known = (SELECT fraction FROM invoice_withholding WHERE code = $code);
            IF array::len($known) != 1 OR $known[0].fraction != $fraction {
                THROW '{"code":"invoice.unknown_withholding","field":"withholdingCode"}'
            };
        };
    };

DEFINE TABLE OVERWRITE invoice_of_order SCHEMAFULL;
DEFINE FIELD OVERWRITE invoice ON invoice_of_order TYPE record<invoice> READONLY;

DEFINE TABLE OVERWRITE invoice_payment SCHEMAFULL;
DEFINE FIELD OVERWRITE invoice ON invoice_payment TYPE record<invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE paid_on ON invoice_payment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON invoice_payment TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE method ON invoice_payment TYPE string READONLY
    ASSERT $value IN ['cash', 'transfer', 'card', 'cheque', 'other'];
DEFINE FIELD OVERWRITE reference ON invoice_payment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON invoice_payment TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice_payment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE voided_at ON invoice_payment TYPE option<datetime>;
DEFINE FIELD OVERWRITE voided_by ON invoice_payment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE void_reason ON invoice_payment TYPE option<string>;
DEFINE FIELD OVERWRITE version ON invoice_payment TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE invoice_payment_of ON invoice_payment FIELDS invoice;
DEFINE EVENT OVERWRITE invoice_payment_within_what_is_open ON TABLE invoice_payment
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.state != 'issued' {
            THROW '{"code":"invoice.not_issued","field":"invoice"}'
        };
        IF $after.invoice.owed < 0dec {
            THROW '{"code":"invoice.pays_more_than_open","field":"amount"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_payment_is_kept ON TABLE invoice_payment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"invoice.payment_kept"}' };
DEFINE EVENT OVERWRITE invoice_payment_is_only_voided ON TABLE invoice_payment
    WHEN $event = "UPDATE"
    THEN {
        IF $after.version != $before.version + 1 {
            THROW '{"code":"invoice.stale","field":"version"}'
        };
        IF $before.voided_at != NONE {
            THROW '{"code":"invoice.already_voided","field":"voidReason"}'
        };
        IF $after.voided_at = NONE OR $after.voided_by = NONE
           OR string::len(string::trim($after.void_reason ?? '')) = 0 {
            THROW '{"code":"invoice.void_needs_a_reason","field":"voidReason"}'
        };
    };

DEFINE TABLE OVERWRITE invoice_return SCHEMAFULL;
DEFINE FIELD OVERWRITE invoice ON invoice_return TYPE record<invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON invoice_return TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE kind ON invoice_return TYPE string READONLY
    ASSERT $value IN ['return_invoice', 'expense_voucher', 'return_form'];
DEFINE FIELD OVERWRITE number ON invoice_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE document_on ON invoice_return TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON invoice_return TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON invoice_return TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice_return TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE voided_at ON invoice_return TYPE option<datetime>;
DEFINE FIELD OVERWRITE voided_by ON invoice_return TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE void_reason ON invoice_return TYPE option<string>;
DEFINE FIELD OVERWRITE version ON invoice_return TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE invoice_return_of ON invoice_return FIELDS invoice;
DEFINE INDEX OVERWRITE invoice_return_number ON invoice_return FIELDS partner, kind, number;
DEFINE EVENT OVERWRITE invoice_return_is_recorded_once ON TABLE invoice_return
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.state != 'issued' {
            THROW '{"code":"invoice.not_issued","field":"invoice"}'
        };
        IF count(SELECT id FROM invoice_return
                 WHERE partner = $after.partner AND kind = $after.kind AND number = $after.number
                   AND voided_at = NONE) > 1 {
            THROW '{"code":"invoice.return_recorded","field":"documentNumber"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_return_is_kept ON TABLE invoice_return
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"invoice.return_kept"}' };
DEFINE EVENT OVERWRITE invoice_return_is_only_voided ON TABLE invoice_return
    WHEN $event = "UPDATE"
    THEN {
        IF $after.version != $before.version + 1 {
            THROW '{"code":"invoice.stale","field":"version"}'
        };
        IF $before.voided_at != NONE {
            THROW '{"code":"invoice.already_voided","field":"voidReason"}'
        };
        IF $after.voided_at = NONE OR $after.voided_by = NONE
           OR string::len(string::trim($after.void_reason ?? '')) = 0 {
            THROW '{"code":"invoice.void_needs_a_reason","field":"voidReason"}'
        };
    };

DEFINE TABLE OVERWRITE invoice_return_line SCHEMAFULL;
DEFINE FIELD OVERWRITE document ON invoice_return_line TYPE record<invoice_return> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE invoice ON invoice_return_line TYPE record<invoice> READONLY;
DEFINE FIELD OVERWRITE line ON invoice_return_line TYPE record<invoice_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON invoice_return_line TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE INDEX OVERWRITE invoice_return_line_of ON invoice_return_line FIELDS document, line UNIQUE;
DEFINE INDEX OVERWRITE invoice_return_line_on ON invoice_return_line FIELDS invoice;
DEFINE EVENT OVERWRITE invoice_return_line_never_more_than_invoiced ON TABLE invoice_return_line
    WHEN $event = "CREATE"
    THEN {
        IF $after.document.voided_at != NONE {
            THROW '{"code":"invoice.already_voided","field":"document"}'
        };
        IF $after.line.invoice != $after.document.invoice OR $after.invoice != $after.document.invoice {
            THROW '{"code":"invoice.not_this_invoice_s_line","field":"position"}'
        };
        IF <decimal> math::sum(SELECT VALUE qty FROM invoice_return_line
                               WHERE line = $after.line AND document.voided_at = NONE)
           > $after.line.qty {
            THROW '{"code":"invoice.returns_more_than_invoiced","field":"qty"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_return_line_is_kept ON TABLE invoice_return_line
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"invoice.return_kept"}' };

DEFINE EVENT OVERWRITE invoice_return_is_the_purchase_s ON TABLE invoice
    WHEN (IF $event = "DELETE" THEN $before.kind ELSE $after.kind END) = 'return'
    THEN {
        IF $event = "DELETE" {
            THROW '{"code":"invoice.return_from_the_purchase","field":"state"}'
        };
        IF $after.refers_to_number = NONE OR $after.refers_to_date = NONE {
            THROW '{"code":"invoice.return_names_an_invoice","field":"refersToNumber"}'
        };
        IF $event = "UPDATE" AND ($after.partner != $before.partner
                                  OR $after.currency != $before.currency
                                  OR ($before.sealed AND !$after.sealed)) {
            THROW '{"code":"invoice.return_from_the_purchase","field":"partner"}'
        };
    };

-- @@ stock 15
DEFINE TABLE OVERWRITE stock_location SCHEMAFULL;

DEFINE FIELD OVERWRITE code ON stock_location TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE code_key ON stock_location VALUE fn::fold_key(code);
DEFINE FIELD OVERWRITE name ON stock_location TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;

DEFINE FIELD OVERWRITE kind ON stock_location TYPE string
    ASSERT $value IN ['internal', 'supplier', 'customer', 'scrap', 'production',
                      'inventory', 'transit'];

DEFINE FIELD OVERWRITE issues_to_work ON stock_location TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE archived ON stock_location TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON stock_location TYPE datetime
    DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON stock_location TYPE int DEFAULT 1;

DEFINE INDEX OVERWRITE stock_location_code ON stock_location FIELDS code_key UNIQUE;

DEFINE EVENT OVERWRITE stock_location_version_moves ON TABLE stock_location
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"stock.stale","field":"version"}' };

DEFINE EVENT OVERWRITE stock_location_of_these_kinds_issues_to_work ON TABLE stock_location
    WHEN $event != "DELETE"
         AND $after.kind IN ['customer', 'production']
         AND $after.issues_to_work != true
    THEN { THROW '{"code":"stock.place_issues_to_work","field":"issuesToWork"}' };

DEFINE TABLE OVERWRITE stock_lot SCHEMAFULL;

DEFINE FIELD OVERWRITE product ON stock_lot TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON stock_lot TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE code_key ON stock_lot VALUE fn::fold_key(code);

DEFINE FIELD OVERWRITE produced_on ON stock_lot TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_on ON stock_lot TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

DEFINE FIELD OVERWRITE created_at ON stock_lot TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON stock_lot TYPE int DEFAULT 1;

DEFINE INDEX OVERWRITE stock_lot_code ON stock_lot FIELDS product, code_key UNIQUE;

DEFINE EVENT OVERWRITE stock_lot_expiry_follows_production ON TABLE stock_lot
    WHEN $event != "DELETE"
         AND $after.expires_on != NONE
         AND $after.produced_on != NONE
         AND $after.expires_on < $after.produced_on
    THEN { THROW '{"code":"stock.expiry_before_production","field":"expiresOn"}' };

DEFINE EVENT OVERWRITE stock_lot_version_moves ON TABLE stock_lot
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"stock.stale","field":"version"}' };

DEFINE TABLE OVERWRITE stock_move SCHEMAFULL;

DEFINE FIELD OVERWRITE product ON stock_move TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lot ON stock_move TYPE option<record<stock_lot>>;
DEFINE FIELD OVERWRITE location ON stock_move TYPE record<stock_location>
    ASSERT record::exists($value);

DEFINE FIELD OVERWRITE qty ON stock_move TYPE decimal
    ASSERT $value != 0dec;

DEFINE FIELD OVERWRITE unit ON stock_move TYPE option<record<uom>> READONLY;

DEFINE FIELD OVERWRITE value ON stock_move TYPE option<decimal>;

DEFINE FIELD OVERWRITE reason ON stock_move TYPE string
    ASSERT $value IN ['receipt', 'issue', 'transfer', 'adjustment', 'scrap', 'return',
                      'transit'];
DEFINE FIELD OVERWRITE reference ON stock_move TYPE option<string>;

DEFINE FIELD OVERWRITE at ON stock_move TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE moved_on ON stock_move TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_move TYPE record<app_user>;

DEFINE INDEX OVERWRITE stock_move_balance ON stock_move FIELDS product, lot, location;
DEFINE INDEX OVERWRITE stock_move_when ON stock_move FIELDS at;

DEFINE EVENT OVERWRITE stock_move_is_append_only ON TABLE stock_move
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.move_immutable"}' };

DEFINE EVENT OVERWRITE stock_move_guard ON TABLE stock_move
    WHEN $event = "CREATE"
    THEN {
        IF $after.product.kind = 'service' {
            THROW '{"code":"stock.service_has_no_stock","field":"product"}'
        };
        IF $after.unit != NONE AND $after.unit != $after.product.unit {
            THROW '{"code":"stock.unit_changed","field":"unit"}'
        };

        IF $after.product.stock_serial_tracked = true AND $after.lot = NONE {
            THROW '{"code":"stock.serials_needed","field":"serials","params":{"qty":"'
                + <string>math::abs($after.qty) + '"}}'
        };
        IF $after.product.stock_lot_tracked = true AND $after.lot = NONE {
            THROW '{"code":"stock.lot_required","field":"lot"}'
        };
        IF $after.product.stock_serial_tracked = true AND $after.location.kind = 'internal'
            AND math::abs($after.qty) != 1dec {
            THROW '{"code":"stock.serial_is_one_unit","field":"qty"}'
        };
        IF $after.lot != NONE AND $after.lot.product != $after.product {
            THROW '{"code":"stock.lot_of_another_product","field":"lot"}'
        };

        IF $after.location.kind = 'inventory' AND $after.reason != 'adjustment' {
            THROW '{"code":"stock.counting_place_moves_only_by_approval","field":"'
                + (IF $after.qty < 0dec THEN 'from' ELSE 'to' END)
                + '","params":{"place":"' + fn::json_text($after.location.code) + '"}}'
        };

        IF $after.location.kind = 'transit' AND $after.reason != 'transit' {
            THROW '{"code":"stock.transit_moves_only_by_a_transfer","field":"'
                + (IF $after.qty < 0dec THEN 'from' ELSE 'to' END) + '"}'
        };
        IF $after.reason = 'transit'
            AND (SELECT VALUE state FROM stock_transfer WHERE code = $after.reference)[0]
                NOT IN ['sent', 'received'] {
            THROW '{"code":"stock.transit_needs_a_transfer"}'
        };

        IF $after.reason = 'adjustment'
            AND fn::approved_for($after.reference, 'stock.adjust') = false {
            THROW '{"code":"stock.adjustment_needs_approval"}'
        };

        IF $after.value != NONE AND $after.location.kind != 'internal' {
            THROW '{"code":"stock.value_belongs_on_a_shelf","field":"value"}'
        };

        LET $balance = (SELECT math::sum(qty) AS q FROM stock_move
                        WHERE product = $after.product
                              AND lot = $after.lot
                              AND location = $after.location
                        GROUP ALL)[0].q ?? 0dec;

        IF $after.product.stock_serial_tracked = true AND $after.location.kind = 'internal' {
            LET $units = (SELECT math::sum(qty) AS q FROM stock_move
                          WHERE product = $after.product AND lot = $after.lot
                                AND location.kind = 'internal'
                          GROUP ALL)[0].q ?? 0dec;
            IF $units > 1dec {
                THROW '{"code":"stock.serial_on_a_shelf","field":"serials","params":{"serial":"'
                    + fn::json_text($after.lot.code) + '"}}'
            };
            UPSERT type::record('stock_serial', record::id($after.lot)) SET units = $units;
        };
        IF $after.location.kind = 'internal' AND $balance < 0dec {
            LET $short = '"asked":"' + <string>math::abs($after.qty)
                + '","available":"' + <string>($balance - $after.qty)
                + '","place":"' + fn::json_text($after.location.code) + '"';
            IF $after.lot = NONE {
                THROW '{"code":"stock.would_go_negative","field":"qty","params":{'
                    + $short + '}}'
            };
            THROW '{"code":"stock.lot_would_go_negative","field":"qty","params":{'
                + $short + ',"lot":"' + fn::json_text($after.lot.code) + '"}}'
        };

        IF $after.qty > 0dec
            AND $after.location.issues_to_work = true
            AND $after.lot != NONE
            AND $after.lot.expires_on != NONE {
            IF $after.moved_on = NONE {
                THROW '{"code":"stock.move_without_a_day","field":"lot"}'
            };
            IF $after.lot.expires_on < $after.moved_on {
                THROW '{"code":"stock.lot_expired","field":"lot","params":{"lot":"'
                    + fn::json_text($after.lot.code)
                    + '","expiredOn":"' + $after.lot.expires_on + '"}}'
            };
        };

        UPSERT type::record('stock_on_hand', [$after.product, $after.lot, $after.location])
            SET product = $after.product, lot = $after.lot,
                location = $after.location, qty = $balance, at = time::now();
    };

DEFINE TABLE OVERWRITE stock_on_hand SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON stock_on_hand TYPE record<product>;
DEFINE FIELD OVERWRITE lot ON stock_on_hand TYPE option<record<stock_lot>>;
DEFINE FIELD OVERWRITE location ON stock_on_hand TYPE record<stock_location>;
DEFINE FIELD OVERWRITE qty ON stock_on_hand TYPE decimal;
DEFINE FIELD OVERWRITE at ON stock_on_hand TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE key ON stock_on_hand TYPE string
    VALUE <string> record::id(product) + '/'
        + (IF lot = NONE THEN '-' ELSE <string> record::id(lot) END) + '/'
        + <string> record::id(location);
DEFINE INDEX OVERWRITE stock_on_hand_key ON stock_on_hand FIELDS key;

DEFINE EVENT OVERWRITE stock_on_hand_is_the_guards_to_write ON TABLE stock_on_hand
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"stock.on_hand_is_derived"}' };

DEFINE TABLE OVERWRITE stock_cost SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON stock_cost TYPE record<product>;
DEFINE FIELD OVERWRITE qty ON stock_cost TYPE decimal;
DEFINE FIELD OVERWRITE value ON stock_cost TYPE decimal;
DEFINE FIELD OVERWRITE unvalued ON stock_cost TYPE decimal DEFAULT 0dec;
DEFINE EVENT OVERWRITE stock_cost_is_the_moves_to_write ON TABLE stock_cost
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"stock.cost_is_derived"}' };

DEFINE TABLE OVERWRITE stock_move_cost SCHEMAFULL;
DEFINE FIELD OVERWRITE move ON stock_move_cost TYPE record<stock_move> READONLY;
DEFINE FIELD OVERWRITE product ON stock_move_cost TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE location ON stock_move_cost TYPE record<stock_location> READONLY;
DEFINE FIELD OVERWRITE reason ON stock_move_cost TYPE string READONLY;
DEFINE FIELD OVERWRITE reference ON stock_move_cost TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE qty ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE value ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE on_hand_qty ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE on_hand_value ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE average ON stock_move_cost TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE unvalued ON stock_move_cost TYPE decimal READONLY;
DEFINE FIELD OVERWRITE at ON stock_move_cost TYPE datetime READONLY;
DEFINE FIELD OVERWRITE moved_on ON stock_move_cost TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE stock_move_cost_move ON stock_move_cost FIELDS move UNIQUE;
DEFINE INDEX OVERWRITE stock_move_cost_product ON stock_move_cost FIELDS product, at;
DEFINE INDEX OVERWRITE stock_move_cost_reference ON stock_move_cost FIELDS reference;
DEFINE EVENT OVERWRITE stock_move_cost_is_written_once ON TABLE stock_move_cost
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.cost_is_derived"}' };

DEFINE EVENT OVERWRITE stock_move_costs ON TABLE stock_move
    WHEN $event = "CREATE" AND $after.location.kind = 'internal'
    THEN {
        LET $m = $after;
        LET $c = type::record('stock_cost', record::id($m.product));
        LET $q = $c.qty ?? 0dec;
        LET $v = $c.value ?? 0dec;
        LET $average = IF $q > ($c.unvalued ?? 0dec) THEN $v / $q ELSE NONE END;
        LET $moved = IF $m.value != NONE THEN <decimal>$m.value
                     ELSE IF $average != NONE THEN $m.qty * $average
                     ELSE 0dec END;
        LET $unpriced = IF $m.value = NONE AND $average = NONE AND $m.qty > 0dec
                        THEN $m.qty ELSE 0dec END;
        LET $nq = $q + $m.qty;
        LET $nv = IF $nq <= 0dec THEN 0dec ELSE $v + $moved END;
        LET $left_unpriced = IF $nq <= 0dec THEN 0dec
                             ELSE ($c.unvalued ?? 0dec) + $unpriced END;
        UPSERT $c SET product = $m.product, qty = $nq, value = $nv, unvalued = $left_unpriced;
        CREATE stock_move_cost SET move = $m.id, product = $m.product, location = $m.location,
            reason = $m.reason, reference = $m.reference, qty = $m.qty, value = $moved,
            on_hand_qty = $nq, on_hand_value = $nv, unvalued = $left_unpriced,
            average = IF $nq > $left_unpriced THEN $nv / $nq
                      ELSE IF $nq <= 0dec THEN $average ELSE NONE END,
            at = $m.at, moved_on = $m.moved_on;
    };

DEFINE TABLE OVERWRITE stock_lot_event SCHEMAFULL;

DEFINE FIELD OVERWRITE lot ON stock_lot_event TYPE record<stock_lot>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE what ON stock_lot_event TYPE string
    ASSERT $value IN ['received', 'produced', 'quarantined', 'released', 'recalled', 'scrapped', 'note'];
DEFINE FIELD OVERWRITE note ON stock_lot_event TYPE option<string>;
DEFINE FIELD OVERWRITE at ON stock_lot_event TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE by ON stock_lot_event TYPE record<app_user>;

DEFINE INDEX OVERWRITE stock_lot_event_order ON stock_lot_event FIELDS lot, at;

DEFINE EVENT OVERWRITE stock_lot_event_is_append_only ON TABLE stock_lot_event
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.lot_event_immutable"}' };

DEFINE FIELD OVERWRITE value_currency ON stock_move TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE value_rate ON stock_move TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE value_rate_day ON stock_move TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

DEFINE TABLE OVERWRITE stock_count SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON stock_count TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_count_code ON stock_count FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE location ON stock_count TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON stock_count TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed', 'cancelled'];
DEFINE FIELD OVERWRITE opened_on ON stock_count TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE closed_on ON stock_count TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_count TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_count TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE stock_count_on_a_shelf ON TABLE stock_count
    WHEN $event = "CREATE" AND $after.location.kind != 'internal'
    THEN { THROW '{"code":"stock.count_on_a_shelf","field":"place"}' };
DEFINE EVENT OVERWRITE stock_count_closes_once ON TABLE stock_count
    WHEN ($event = "UPDATE" AND $before.state != 'open') OR $event = "DELETE"
    THEN { THROW '{"code":"stock.count_is_closed"}' };

DEFINE TABLE OVERWRITE stock_count_line SCHEMAFULL;
DEFINE FIELD OVERWRITE count ON stock_count_line TYPE record<stock_count> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_count_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_count_line TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lot ON stock_count_line TYPE option<record<stock_lot>> READONLY;
DEFINE FIELD OVERWRITE location ON stock_count_line TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE expected ON stock_count_line TYPE decimal READONLY;
DEFINE FIELD OVERWRITE counted ON stock_count_line TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE counted_at ON stock_count_line TYPE option<datetime>;
DEFINE FIELD OVERWRITE book ON stock_count_line TYPE option<decimal>;
DEFINE FIELD OVERWRITE request ON stock_count_line TYPE option<string>;
DEFINE INDEX OVERWRITE stock_count_line_one ON stock_count_line
    FIELDS count, product, lot, location UNIQUE;
DEFINE EVENT OVERWRITE stock_count_line_belongs ON TABLE stock_count_line
    WHEN $event != "DELETE"
    THEN {
        IF $after.count.state != 'open' AND ($event = "CREATE" OR $after.counted != $before.counted) {
            THROW '{"code":"stock.count_is_closed"}'
        };
        IF $after.count.location NOT IN [
            $after.location,
            $after.location.parent,
            $after.location.parent.parent,
            $after.location.parent.parent.parent,
            $after.location.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent.parent.parent,
            $after.location.parent.parent.parent.parent.parent.parent.parent.parent.parent,
        ] {
            THROW '{"code":"stock.place_outside_the_count","field":"place"}'
        };
        IF $after.counted != NONE AND ($after.counted_at = NONE OR $after.book = NONE) {
            THROW '{"code":"stock.count_without_its_book","field":"counted"}'
        };
    };
DEFINE EVENT OVERWRITE stock_count_line_stays ON TABLE stock_count_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"stock.count_is_closed"}' };

DEFINE TABLE OVERWRITE stock_transfer SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON stock_transfer TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_transfer_code ON stock_transfer FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE from_location ON stock_transfer TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE to_location ON stock_transfer TYPE record<stock_location> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON stock_transfer TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sent', 'received', 'cancelled'];
DEFINE FIELD OVERWRITE note ON stock_transfer TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE sent_on ON stock_transfer TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE received_on ON stock_transfer TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_transfer TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_transfer TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE stock_transfer_between_shelves ON TABLE stock_transfer
    WHEN $event = "CREATE"
         AND ($after.from_location.kind != 'internal' OR $after.to_location.kind != 'internal'
              OR $after.from_location = $after.to_location)
    THEN { THROW '{"code":"stock.transfer_between_shelves","field":"to"}' };
DEFINE EVENT OVERWRITE stock_transfer_goes_forward ON TABLE stock_transfer
    WHEN ($event = "UPDATE" AND $after.state != $before.state
          AND [$before.state, $after.state] NOT IN
              [['draft', 'sent'], ['draft', 'cancelled'], ['sent', 'received']])
         OR $event = "DELETE"
    THEN { THROW '{"code":"stock.transfer_cannot","field":"state","params":{"from":"'
                 + ($before.state ?? '') + '"}}' };

DEFINE TABLE OVERWRITE stock_transfer_line SCHEMAFULL;
DEFINE FIELD OVERWRITE transfer ON stock_transfer_line TYPE record<stock_transfer> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON stock_transfer_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_transfer_line TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lot ON stock_transfer_line TYPE option<record<stock_lot>> READONLY;
DEFINE FIELD OVERWRITE qty ON stock_transfer_line TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE INDEX OVERWRITE stock_transfer_line_of ON stock_transfer_line FIELDS transfer;
DEFINE EVENT OVERWRITE stock_transfer_line_is_a_drafts ON TABLE stock_transfer_line
    WHEN ($event = "CREATE" AND $after.transfer.state != 'draft')
         OR $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.transfer_not_a_draft"}' };

DEFINE FIELD OVERWRITE cas ON stock_item TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{2,7}-[0-9]{2}-[0-9]$');
DEFINE FIELD OVERWRITE hazards ON stock_item TYPE option<array<string>>
    ASSERT $value = NONE OR array::all($value, |$h| string::matches($h, '^(H|EUH)[0-9]{3}[A-Za-z]{0,3}$'));
DEFINE FIELD OVERWRITE storage ON stock_item TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE shelf_life_days ON stock_item TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1 AND $value <= 36500);

DEFINE TABLE OVERWRITE stock_item SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON stock_item TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE reorder_point ON stock_item TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE version ON stock_item TYPE int DEFAULT 1;

DEFINE FIELD OVERWRITE parent ON stock_location TYPE option<record<stock_location>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE EVENT OVERWRITE stock_location_nests_among_shelves ON TABLE stock_location
    WHEN $event != "DELETE" AND $after.parent != NONE
    THEN {
        IF $after.kind != 'internal' OR $after.parent.kind != 'internal' {
            THROW '{"code":"stock.only_shelves_nest","field":"parent"}'
        };
        LET $up = [
            $after.parent, $after.parent.parent, $after.parent.parent.parent,
            $after.parent.parent.parent.parent, $after.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent.parent.parent,
            $after.parent.parent.parent.parent.parent.parent.parent.parent.parent.parent,
        ];
        IF $after.id IN $up {
            THROW '{"code":"stock.place_inside_itself","field":"parent"}'
        };
    };

DEFINE TABLE OVERWRITE stock_reservation SCHEMAFULL;
DEFINE FIELD OVERWRITE sales_order ON stock_reservation TYPE record<sales_order> READONLY;
DEFINE FIELD OVERWRITE product ON stock_reservation TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON stock_reservation TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE at ON stock_reservation TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE stock_reservation_product ON stock_reservation FIELDS product;
DEFINE INDEX OVERWRITE stock_reservation_order ON stock_reservation FIELDS sales_order;
DEFINE EVENT OVERWRITE stock_reservation_within_the_shelves ON TABLE stock_reservation
    WHEN $event != "DELETE" AND $after.qty > ($before.qty ?? 0dec)
    THEN {
        LET $held = (SELECT math::sum(qty) AS q FROM stock_reservation
                     WHERE product = $after.product GROUP ALL)[0].q ?? 0dec;
        LET $there = (SELECT math::sum(qty) AS q FROM stock_on_hand
                      WHERE product = $after.product AND location.kind = 'internal'
                      GROUP ALL)[0].q ?? 0dec;
        IF $held > $there {
            THROW '{"code":"stock.over_reserved","field":"qty","params":{"asked":"'
                + <string>($after.qty - ($before.qty ?? 0dec))
                + '","free":"' + <string>($there - $held + $after.qty - ($before.qty ?? 0dec))
                + '"}}'
        };
    };

DEFINE TABLE OVERWRITE stock_delivery SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON stock_delivery TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_delivery_code ON stock_delivery FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE sales_order ON stock_delivery TYPE record<sales_order> READONLY;
DEFINE FIELD OVERWRITE partner_name ON stock_delivery TYPE string READONLY;
DEFINE FIELD OVERWRITE shipped_on ON stock_delivery TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON stock_delivery TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON stock_delivery TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE stock_delivery_order ON stock_delivery FIELDS sales_order;
DEFINE EVENT OVERWRITE stock_delivery_is_written_once ON TABLE stock_delivery
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.delivery_immutable"}' };

DEFINE TABLE OVERWRITE stock_delivery_line SCHEMAFULL;
DEFINE FIELD OVERWRITE delivery ON stock_delivery_line TYPE record<stock_delivery> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE order_line ON stock_delivery_line TYPE string READONLY;
DEFINE FIELD OVERWRITE position ON stock_delivery_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON stock_delivery_line TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE lot ON stock_delivery_line TYPE option<record<stock_lot>> READONLY;
DEFINE FIELD OVERWRITE location ON stock_delivery_line TYPE record<stock_location> READONLY;
DEFINE FIELD OVERWRITE qty ON stock_delivery_line TYPE decimal READONLY
    ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE description ON stock_delivery_line TYPE string READONLY;
DEFINE INDEX OVERWRITE stock_delivery_line_order_line ON stock_delivery_line FIELDS order_line;
DEFINE EVENT OVERWRITE stock_delivery_line_is_written_once ON TABLE stock_delivery_line
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.delivery_immutable"}' };

DEFINE TABLE OVERWRITE stock_despatch_file SCHEMAFULL;
DEFINE FIELD OVERWRITE delivery ON stock_despatch_file TYPE record<stock_delivery> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON stock_despatch_file TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE stock_despatch_file_delivery ON stock_despatch_file FIELDS delivery UNIQUE;
DEFINE EVENT OVERWRITE stock_despatch_file_is_written_once ON TABLE stock_despatch_file
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"stock.despatch_immutable"}' };

DEFINE TABLE OVERWRITE stock_serial SCHEMAFULL;
DEFINE FIELD OVERWRITE units ON stock_serial TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1dec;

DEFINE FIELD OVERWRITE holder ON stock_location TYPE option<string>;
DEFINE INDEX OVERWRITE stock_location_holder ON stock_location FIELDS holder;
DEFINE FIELD OVERWRITE low_since ON stock_item TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- recompute
UPDATE stock_on_hand SET qty = qty WHERE key = NONE;
FOR $m IN (SELECT * FROM stock_move
           WHERE location.kind = 'internal'
             AND { LET $move = $this.id;
                   count(SELECT VALUE id FROM stock_move_cost WHERE move = $move) = 0 }
           ORDER BY at, id) {
        LET $c = type::record('stock_cost', record::id($m.product));
        LET $q = $c.qty ?? 0dec;
        LET $v = $c.value ?? 0dec;
        LET $average = IF $q > ($c.unvalued ?? 0dec) THEN $v / $q ELSE NONE END;
        LET $moved = IF $m.value != NONE THEN <decimal>$m.value
                     ELSE IF $average != NONE THEN $m.qty * $average
                     ELSE 0dec END;
        LET $unpriced = IF $m.value = NONE AND $average = NONE AND $m.qty > 0dec
                        THEN $m.qty ELSE 0dec END;
        LET $nq = $q + $m.qty;
        LET $nv = IF $nq <= 0dec THEN 0dec ELSE $v + $moved END;
        LET $left_unpriced = IF $nq <= 0dec THEN 0dec
                             ELSE ($c.unvalued ?? 0dec) + $unpriced END;
        UPSERT $c SET product = $m.product, qty = $nq, value = $nv, unvalued = $left_unpriced;
        CREATE stock_move_cost SET move = $m.id, product = $m.product, location = $m.location,
            reason = $m.reason, reference = $m.reference, qty = $m.qty, value = $moved,
            on_hand_qty = $nq, on_hand_value = $nv, unvalued = $left_unpriced,
            average = IF $nq > $left_unpriced THEN $nv / $nq
                      ELSE IF $nq <= 0dec THEN $average ELSE NONE END,
            at = $m.at, moved_on = $m.moved_on;
};

-- @@ accounting 13
DEFINE TABLE OVERWRITE account SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON account TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE INDEX OVERWRITE account_code ON account FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE name ON account TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE kind ON account TYPE string READONLY
    ASSERT $value IN ['asset', 'liability', 'equity', 'income', 'expense'];
DEFINE FIELD OVERWRITE archived ON account TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON account TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON account TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE account_version_moves ON TABLE account
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"accounting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE account_is_kept ON TABLE account
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.account_is_kept"}' };

DEFINE TABLE OVERWRITE journal_entry SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON journal_entry TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE journal_entry_number ON journal_entry FIELDS number UNIQUE;
DEFINE FIELD OVERWRITE day ON journal_entry TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE period ON journal_entry TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE description ON journal_entry TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE source ON journal_entry TYPE string READONLY
    ASSERT $value IN ['manual', 'posting', 'reversal'];
DEFINE FIELD OVERWRITE posting ON journal_entry TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE journal_entry_posted_once ON journal_entry FIELDS posting UNIQUE;
DEFINE FIELD OVERWRITE reverses ON journal_entry TYPE option<record<journal_entry>> READONLY;
DEFINE FIELD OVERWRITE document ON journal_entry TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE journal_entry_document ON journal_entry FIELDS document;
DEFINE INDEX OVERWRITE journal_entry_reverses ON journal_entry FIELDS reverses;
DEFINE FIELD OVERWRITE lines ON journal_entry TYPE array<object> READONLY;
DEFINE FIELD OVERWRITE lines.*.account ON journal_entry TYPE record<account> READONLY;
DEFINE FIELD OVERWRITE lines.*.partner ON journal_entry TYPE option<record<partner>> READONLY;
DEFINE FIELD OVERWRITE lines.*.debit ON journal_entry TYPE decimal READONLY;
DEFINE FIELD OVERWRITE lines.*.credit ON journal_entry TYPE decimal READONLY;
DEFINE FIELD OVERWRITE lines.*.note ON journal_entry TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE journal_entry_day ON journal_entry FIELDS day;
DEFINE INDEX OVERWRITE journal_entry_account ON journal_entry FIELDS lines.*.account;
DEFINE INDEX OVERWRITE journal_entry_partner ON journal_entry FIELDS lines.*.partner;
DEFINE FIELD OVERWRITE created_by ON journal_entry TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON journal_entry TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE journal_entry_is_whole_and_balanced ON TABLE journal_entry
    WHEN $event = "CREATE"
    THEN {
        IF array::len($after.lines) < 2 {
            THROW '{"code":"accounting.entry_needs_two_lines","field":"lines"}'
        };
        FOR $line IN $after.lines {
            IF $line.debit < 0dec OR $line.credit < 0dec {
                THROW '{"code":"accounting.amount_below_zero","field":"lines"}'
            };
            IF ($line.debit > 0dec AND $line.credit > 0dec)
                OR ($line.debit = 0dec AND $line.credit = 0dec) {
                THROW '{"code":"accounting.one_side_a_line","field":"lines"}'
            };
            IF !record::exists($line.account) {
                THROW '{"code":"accounting.no_such_account","field":"lines"}'
            };
        };
        IF math::sum($after.lines.debit) != math::sum($after.lines.credit) {
            THROW '{"code":"accounting.unbalanced","field":"lines"}'
        };
        IF $after.period != string::slice($after.day, 0, 7) {
            THROW '{"code":"accounting.period_of_another_day","field":"day"}'
        };
        UPSERT type::record('fiscal_period_key', $after.period) SET at = time::now();
        IF (SELECT VALUE state FROM type::record('fiscal_period', $after.period))[0] = 'closed' {
            THROW '{"code":"accounting.period_closed","field":"day","params":{"period":"' + $after.period + '"}}'
        };
        IF $after.source = 'reversal' AND $after.reverses = NONE {
            THROW '{"code":"accounting.reversal_names_its_entry","field":"reverses"}'
        };
    };
DEFINE EVENT OVERWRITE journal_entry_is_kept ON TABLE journal_entry
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"accounting.entry_is_kept"}' };

DEFINE TABLE OVERWRITE fiscal_period SCHEMAFULL;
DEFINE FIELD OVERWRITE state ON fiscal_period TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed'];
DEFINE FIELD OVERWRITE closed_at ON fiscal_period TYPE option<datetime>;
DEFINE FIELD OVERWRITE closed_by ON fiscal_period TYPE option<string>;
DEFINE FIELD OVERWRITE reopened_at ON fiscal_period TYPE option<datetime>;
DEFINE FIELD OVERWRITE reopened_by ON fiscal_period TYPE option<string>;
DEFINE FIELD OVERWRITE reopen_reason ON fiscal_period TYPE option<string>;
DEFINE FIELD OVERWRITE version ON fiscal_period TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE fiscal_period_reopens_with_a_reason ON TABLE fiscal_period
    WHEN $event = "UPDATE" AND $before.state = 'closed' AND $after.state = 'open'
    THEN {
        IF $after.reopen_reason = NONE OR string::len(string::trim($after.reopen_reason)) = 0 {
            THROW '{"code":"accounting.reopen_needs_a_reason","field":"reason"}'
        };
    };
DEFINE EVENT OVERWRITE fiscal_period_version_moves ON TABLE fiscal_period
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"accounting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE fiscal_period_is_kept ON TABLE fiscal_period
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.period_is_kept"}' };
DEFINE EVENT OVERWRITE fiscal_period_meets_its_entries ON TABLE fiscal_period
    WHEN $event = "CREATE" OR ($event = "UPDATE" AND $before.state != $after.state)
    THEN { UPSERT type::record('fiscal_period_key', record::id($after.id)) SET at = time::now(); };

DEFINE TABLE OVERWRITE fiscal_period_key SCHEMAFULL;
DEFINE FIELD OVERWRITE at ON fiscal_period_key TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE fiscal_period_key_stays ON TABLE fiscal_period_key
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.period_is_kept"}' };

DEFINE TABLE OVERWRITE posting_profile SCHEMAFULL;
DEFINE FIELD OVERWRITE lines ON posting_profile TYPE array<object>;
DEFINE FIELD OVERWRITE lines.*.side ON posting_profile TYPE string
    ASSERT $value IN ['debit', 'credit'];
DEFINE FIELD OVERWRITE lines.*.amount ON posting_profile TYPE string
    ASSERT $value IN ['gross', 'net', 'vat', 'other', 'remainder', 'owed', 'withheld'];
DEFINE FIELD OVERWRITE lines.*.account ON posting_profile TYPE string
    ASSERT $value = '' OR $value IN ['*', '**'] OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE lines.*.partner ON posting_profile TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON posting_profile TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE posting_profile_balances ON TABLE posting_profile
    WHEN $event != "DELETE"
    THEN {
        LET $vat = |$line| IF $line.amount IN ['gross', 'owed', 'vat'] THEN 1 ELSE 0 END;
        LET $other = |$line| IF $line.amount IN ['gross', 'owed', 'net', 'other'] THEN 1 ELSE 0 END;
        LET $remainder = |$line| IF $line.amount IN ['gross', 'owed', 'net', 'remainder'] THEN 1 ELSE 0 END;
        LET $debits = $after.lines[WHERE side = 'debit'];
        LET $credits = $after.lines[WHERE side = 'credit'];
        IF math::sum(array::map($debits, $vat)) != math::sum(array::map($credits, $vat))
            OR math::sum(array::map($debits, $other)) != math::sum(array::map($credits, $other))
            OR math::sum(array::map($debits, $remainder)) != math::sum(array::map($credits, $remainder)) {
            THROW '{"code":"accounting.profile_unbalanced","field":"lines"}'
        };
    };
DEFINE EVENT OVERWRITE posting_profile_version_moves ON TABLE posting_profile
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"accounting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE posting_profile_is_kept ON TABLE posting_profile
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.profile_is_kept"}' };

DEFINE TABLE OVERWRITE posting_intake SCHEMAFULL;
DEFINE FIELD OVERWRITE document ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE profile ON posting_intake TYPE string READONLY
    ASSERT $value IN ['delivery.cost', 'return.cost', 'receipt.stock',
                      'supplier.vat', 'supplier.dearer', 'supplier.cheaper',
                      'counter.cash', 'counter.card', 'counter.cash_back',
                      'counter.card_back', 'service.cost', 'service.cost_back',
                      'service.warranty', 'service.warranty_back',
                      'production.conversion', 'repair.cost', 'repair.cost_back',
                      'repair.warranty', 'repair.warranty_back', 'expense.claim',
                      'expense.paid', 'asset.depreciation', 'subcontract.fee',
                      'payroll.closed',
                      'supplier.payment.cash', 'supplier.payment.transfer',
                      'supplier.payment.card', 'supplier.payment.cheque',
                      'supplier.payment.other',
                      'supplier.payment.cash_back', 'supplier.payment.transfer_back',
                      'supplier.payment.card_back', 'supplier.payment.cheque_back',
                      'supplier.payment.other_back',
                      'supplier.payment.refused',
                      'stocktake.surplus', 'stocktake.shortage', 'stock.scrap'];
DEFINE FIELD OVERWRITE day ON posting_intake TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reference ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE partner ON posting_intake TYPE option<record<partner>> READONLY;
DEFINE FIELD OVERWRITE amount ON posting_intake TYPE decimal READONLY;
DEFINE FIELD OVERWRITE vat ON posting_intake TYPE decimal DEFAULT 0dec READONLY;
DEFINE FIELD OVERWRITE other ON posting_intake TYPE decimal DEFAULT 0dec READONLY;
DEFINE FIELD OVERWRITE account ON posting_intake TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE contra ON posting_intake TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE lines ON posting_intake TYPE array<object> DEFAULT [] READONLY;
DEFINE FIELD OVERWRITE lines.*.product ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.sku ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.name ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.qty ON posting_intake TYPE decimal READONLY;
DEFINE FIELD OVERWRITE lines.*.cost ON posting_intake TYPE decimal READONLY;
DEFINE FIELD OVERWRITE at ON posting_intake TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE posting_intake_day ON posting_intake FIELDS day;
DEFINE INDEX OVERWRITE posting_intake_document ON posting_intake FIELDS document UNIQUE;
DEFINE EVENT OVERWRITE posting_intake_is_kept ON TABLE posting_intake
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"accounting.intake_is_kept"}' };

DEFINE TABLE OVERWRITE kpi SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON kpi TYPE string ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name_key ON kpi TYPE string VALUE fn::fold_key(string::trim($this.name));
DEFINE FIELD OVERWRITE unit ON kpi TYPE string ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE direction ON kpi TYPE string ASSERT $value IN ['up', 'down'];
DEFINE FIELD OVERWRITE created_at ON kpi TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE kpi_name ON kpi FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE kpi_is_kept ON TABLE kpi
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.kpi_is_kept"}' };

DEFINE TABLE OVERWRITE kpi_month SCHEMAFULL;
DEFINE FIELD OVERWRITE kpi ON kpi_month TYPE record<kpi> READONLY ASSERT record::exists($value);
DEFINE FIELD OVERWRITE month ON kpi_month TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE target ON kpi_month TYPE option<decimal>;
DEFINE FIELD OVERWRITE value ON kpi_month TYPE option<decimal>;
DEFINE FIELD OVERWRITE by ON kpi_month TYPE record<app_user>;
DEFINE FIELD OVERWRITE at ON kpi_month TYPE datetime VALUE time::now();
DEFINE INDEX OVERWRITE kpi_month_of ON kpi_month FIELDS kpi, month UNIQUE;

-- @@ purchase 5
DEFINE TABLE OVERWRITE purchase_order SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON purchase_order TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE purchase_order_code ON purchase_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON purchase_order TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE currency ON purchase_order TYPE string;
DEFINE FIELD OVERWRITE note ON purchase_order TYPE option<string>;
DEFINE FIELD OVERWRITE state ON purchase_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'waiting', 'approved', 'partly_received', 'received', 'cancelled'];
DEFINE FIELD OVERWRITE request ON purchase_order TYPE option<string>;
DEFINE FIELD OVERWRITE submitted_at ON purchase_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE approved_at ON purchase_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE approved_by ON purchase_order TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE cancelled_on ON purchase_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON purchase_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON purchase_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON purchase_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_order_state ON purchase_order FIELDS state;
DEFINE EVENT OVERWRITE purchase_order_state_moves ON TABLE purchase_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            draft: ['waiting', 'approved', 'cancelled'],
            waiting: ['approved', 'draft', 'cancelled'],
            approved: ['waiting', 'partly_received', 'received', 'cancelled'],
            partly_received: ['received'],
            received: [],
            cancelled: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.order_cannot_move","field":"state","params":{"from":"'
                + 'purchase.order_state.' + $before.state
                + '","to":"' + 'purchase.order_state.' + $after.state + '"}}'
        };
    };
DEFINE EVENT OVERWRITE purchase_order_version_moves ON TABLE purchase_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE purchase_order_is_kept ON TABLE purchase_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.order_is_kept"}' };

DEFINE TABLE OVERWRITE purchase_order_line SCHEMAFULL;
DEFINE FIELD OVERWRITE purchase_order ON purchase_order_line TYPE record<purchase_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON purchase_order_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE product ON purchase_order_line TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE description ON purchase_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE qty ON purchase_order_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON purchase_order_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON purchase_order_line TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat_code ON purchase_order_line TYPE string;
DEFINE FIELD OVERWRITE vat_rate ON purchase_order_line TYPE decimal;
DEFINE FIELD OVERWRITE version ON purchase_order_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_order_line_of ON purchase_order_line FIELDS purchase_order, position;
DEFINE EVENT OVERWRITE purchase_order_line_only_while_open ON TABLE purchase_order_line
    WHEN (IF $event = "DELETE" THEN $before.purchase_order ELSE $after.purchase_order END).state
         NOT IN ['draft', 'approved']
    THEN { THROW '{"code":"purchase.order_not_open","field":"state"}' };

DEFINE TABLE OVERWRITE purchase_receipt SCHEMAFULL;
DEFINE FIELD OVERWRITE order_line ON purchase_receipt TYPE record<purchase_order_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON purchase_receipt TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE place ON purchase_receipt TYPE string READONLY;
DEFINE FIELD OVERWRITE lot ON purchase_receipt TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE received_on ON purchase_receipt TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE value ON purchase_receipt TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE rate ON purchase_receipt TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE by ON purchase_receipt TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON purchase_receipt TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE purchase_receipt_of ON purchase_receipt FIELDS order_line;
DEFINE EVENT OVERWRITE purchase_receipt_within_the_order ON TABLE purchase_receipt
    WHEN $event = "CREATE"
    THEN {
        LET $taken = math::sum(SELECT VALUE qty FROM purchase_receipt
                               WHERE order_line = $after.order_line);
        IF <decimal> $taken > $after.order_line.qty {
            THROW '{"code":"purchase.receives_more_than_ordered","field":"qty","params":{"ordered":"'
                + <string> $after.order_line.qty + '","received":"'
                + <string> (<decimal> $taken - $after.qty) + '"}}'
        };
        IF $after.order_line.purchase_order.state NOT IN ['approved', 'partly_received'] {
            THROW '{"code":"purchase.order_not_approved","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE purchase_receipt_is_written_once ON TABLE purchase_receipt
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.receipt_is_kept"}' };

DEFINE TABLE OVERWRITE material_request SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON material_request TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE material_request_code ON material_request FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE requester ON material_request TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE product ON material_request TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON material_request TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON material_request TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE note ON material_request TYPE option<string>;
DEFINE FIELD OVERWRITE state ON material_request TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'approved', 'rejected', 'preparing', 'ready', 'delivered'];
DEFINE FIELD OVERWRITE decided_by ON material_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE decided_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE preparing_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE ready_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE delivered_at ON material_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE purchase_order ON material_request TYPE option<record<purchase_order>>;
DEFINE FIELD OVERWRITE created_at ON material_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON material_request TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE material_request_state ON material_request FIELDS state, requester;
DEFINE EVENT OVERWRITE material_request_moves_in_order ON TABLE material_request
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = {
            pending: ['approved', 'rejected'],
            approved: ['preparing'],
            preparing: ['ready'],
            ready: ['delivered'],
            rejected: [],
            delivered: [],
        };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.request_cannot_move","field":"state"}'
        };
        IF $after.state IN ['approved', 'rejected'] AND $after.decided_by = $after.requester {
            THROW '{"code":"purchase.own_request","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE material_request_ordered_once ON TABLE material_request
    WHEN $event = "UPDATE" AND $before.purchase_order != NONE
         AND $after.purchase_order != $before.purchase_order
    THEN { THROW '{"code":"purchase.request_ordered","field":"state"}' };
DEFINE EVENT OVERWRITE material_request_version_moves ON TABLE material_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"purchase.stale","field":"version"}' };
DEFINE EVENT OVERWRITE material_request_is_kept ON TABLE material_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.request_is_kept"}' };

DEFINE TABLE OVERWRITE rfq SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON rfq TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE rfq_code ON rfq FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE product ON rfq TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON rfq TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE unit ON rfq TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE currency ON rfq TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE needed_by ON rfq TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON rfq TYPE option<string>;
DEFINE FIELD OVERWRITE state ON rfq TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'open', 'awarded', 'closed'];
DEFINE FIELD OVERWRITE winner ON rfq TYPE option<record<rfq_quote>>;
DEFINE FIELD OVERWRITE purchase_order ON rfq TYPE option<record<purchase_order>>;
DEFINE FIELD OVERWRITE created_by ON rfq TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON rfq TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON rfq TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE rfq_moves_in_order ON TABLE rfq
    WHEN $event = "UPDATE"
    THEN {
        LET $allowed = {
            draft: ['open', 'closed'],
            open: ['awarded', 'closed'],
            awarded: ['closed'],
            closed: [],
        };
        IF $before.state != $after.state AND !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"purchase.rfq_cannot_move","field":"state"}'
        };
        IF $after.winner != NONE {
            IF $after.state != 'awarded' AND !($before.state = 'awarded' AND $after.state = 'closed') {
                THROW '{"code":"purchase.rfq_not_open","field":"state"}'
            };
            IF $after.winner.rfq != $after.id {
                THROW '{"code":"purchase.offer_of_another_request","field":"quote"}'
            };
        };
        IF $after.state = 'awarded' AND $after.winner = NONE {
            THROW '{"code":"purchase.rfq_needs_a_winner","field":"quote"}'
        };
        IF $before.purchase_order != NONE AND ($after.purchase_order != $before.purchase_order
                                              OR $after.winner != $before.winner) {
            THROW '{"code":"purchase.rfq_ordered","field":"state"}'
        };
        IF $after.version != $before.version + 1 {
            THROW '{"code":"purchase.stale","field":"version"}'
        };
    };
DEFINE EVENT OVERWRITE rfq_is_kept ON TABLE rfq
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.rfq_is_kept"}' };

DEFINE TABLE OVERWRITE rfq_quote SCHEMAFULL;
DEFINE FIELD OVERWRITE rfq ON rfq_quote TYPE record<rfq> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON rfq_quote TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE unit_price ON rfq_quote TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE lead_days ON rfq_quote TYPE option<int> READONLY
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE note ON rfq_quote TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON rfq_quote TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON rfq_quote TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE rfq_quote_rfq ON rfq_quote FIELDS rfq;
DEFINE EVENT OVERWRITE rfq_quote_from_a_supplier_while_open ON TABLE rfq_quote
    WHEN $event = "CREATE"
    THEN {
        IF !($after.partner.kind IN ['supplier', 'both']) {
            THROW '{"code":"purchase.not_a_supplier","field":"partner"}'
        };
        IF $after.rfq.state != 'open' {
            THROW '{"code":"purchase.rfq_not_open","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE rfq_quote_is_kept ON TABLE rfq_quote
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.offer_is_kept"}' };

DEFINE TABLE OVERWRITE supplier_evaluation SCHEMAFULL;
DEFINE FIELD OVERWRITE partner ON supplier_evaluation TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE period ON supplier_evaluation TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-Q[1-4]$');
DEFINE FIELD OVERWRITE quality ON supplier_evaluation TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE delivery ON supplier_evaluation TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE price ON supplier_evaluation TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE note ON supplier_evaluation TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE by ON supplier_evaluation TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON supplier_evaluation TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE supplier_evaluation_once ON supplier_evaluation FIELDS partner, period UNIQUE;
DEFINE EVENT OVERWRITE supplier_evaluation_of_a_supplier ON TABLE supplier_evaluation
    WHEN $event = "CREATE"
    THEN {
        IF !($after.partner.kind IN ['supplier', 'both']) {
            THROW '{"code":"purchase.not_a_supplier","field":"partner"}'
        };
    };
DEFINE EVENT OVERWRITE supplier_evaluation_is_kept ON TABLE supplier_evaluation
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.evaluation_is_kept"}' };

DEFINE TABLE OVERWRITE purchase_return SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON purchase_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE purchase_return_code ON purchase_return FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE receipt ON purchase_return TYPE record<purchase_receipt> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON purchase_return TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE reason ON purchase_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE supplier_invoice_number ON purchase_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE supplier_invoice_date ON purchase_return TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE value ON purchase_return TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE invoice ON purchase_return TYPE option<record<invoice>>;
DEFINE FIELD OVERWRITE returned_on ON purchase_return TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON purchase_return TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON purchase_return TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE purchase_return_of ON purchase_return FIELDS receipt;
DEFINE EVENT OVERWRITE purchase_return_within_the_receipt ON TABLE purchase_return
    WHEN $event = "CREATE"
    THEN {
        LET $back = math::sum((SELECT VALUE qty FROM purchase_return WHERE receipt = $after.receipt));
        IF $back > $after.receipt.qty {
            THROW '{"code":"purchase.returns_more_than_received","field":"qty"}'
        };
    };
DEFINE EVENT OVERWRITE purchase_return_is_kept ON TABLE purchase_return
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.invoice != NONE
                               AND $after.invoice != $before.invoice)
    THEN { THROW '{"code":"purchase.return_is_kept"}' };

DEFINE TABLE OVERWRITE purchase_invoice SCHEMAFULL;
DEFINE FIELD OVERWRITE purchase_order ON purchase_invoice TYPE record<purchase_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON purchase_invoice TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE number ON purchase_invoice TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE number_key ON purchase_invoice TYPE string READONLY
    VALUE fn::fold_key(string::replace(string::trim($this.number), ' ', ''));
DEFINE FIELD OVERWRITE day ON purchase_invoice TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE currency ON purchase_invoice TYPE string READONLY;
DEFINE FIELD OVERWRITE net ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE rate ON purchase_invoice TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE net_base ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE vat_base ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE received ON purchase_invoice TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE by ON purchase_invoice TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON purchase_invoice TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON purchase_invoice TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_invoice_number ON purchase_invoice FIELDS partner, number_key UNIQUE;
DEFINE INDEX OVERWRITE purchase_invoice_of ON purchase_invoice FIELDS purchase_order;
DEFINE EVENT OVERWRITE purchase_invoice_is_kept ON TABLE purchase_invoice
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND (
        $after.purchase_order != $before.purchase_order
        OR $after.partner != $before.partner OR $after.number != $before.number
        OR $after.day != $before.day OR $after.currency != $before.currency
        OR $after.net != $before.net OR $after.vat != $before.vat
        OR $after.rate != $before.rate OR $after.net_base != $before.net_base
        OR $after.vat_base != $before.vat_base OR $after.received != $before.received
        OR $after.by != $before.by OR $after.at != $before.at
        OR $after.version != $before.version + 1))
    THEN { THROW '{"code":"purchase.invoice_is_kept"}' };

DEFINE TABLE OVERWRITE purchase_invoice_receipt SCHEMAFULL;
DEFINE FIELD OVERWRITE invoice ON purchase_invoice_receipt TYPE record<purchase_invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE receipt ON purchase_invoice_receipt TYPE record<purchase_receipt> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE purchase_invoice_receipt_once ON purchase_invoice_receipt FIELDS receipt UNIQUE;
DEFINE INDEX OVERWRITE purchase_invoice_receipt_of ON purchase_invoice_receipt FIELDS invoice;
DEFINE EVENT OVERWRITE purchase_invoice_receipt_is_kept ON TABLE purchase_invoice_receipt
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"purchase.invoice_is_kept"}' };

DEFINE TABLE OVERWRITE purchase_payment SCHEMAFULL;
DEFINE FIELD OVERWRITE invoice ON purchase_payment TYPE record<purchase_invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE paid_on ON purchase_payment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON purchase_payment TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE method ON purchase_payment TYPE string READONLY
    ASSERT $value IN ['cash', 'transfer', 'card', 'cheque', 'other'];
DEFINE FIELD OVERWRITE reference ON purchase_payment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON purchase_payment TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON purchase_payment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE voided_at ON purchase_payment TYPE option<datetime>;
DEFINE FIELD OVERWRITE voided_by ON purchase_payment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE void_reason ON purchase_payment TYPE option<string>;
DEFINE FIELD OVERWRITE version ON purchase_payment TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE purchase_payment_of ON purchase_payment FIELDS invoice;
DEFINE EVENT OVERWRITE purchase_payment_within_what_is_open ON TABLE purchase_payment
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.owed < 0dec {
            THROW '{"code":"purchase.pays_more_than_open","field":"amount"}'
        };
    };
DEFINE EVENT OVERWRITE purchase_payment_is_kept ON TABLE purchase_payment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"purchase.payment_kept"}' };
DEFINE EVENT OVERWRITE purchase_payment_is_only_voided ON TABLE purchase_payment
    WHEN $event = "UPDATE"
    THEN {
        IF $after.version != $before.version + 1 {
            THROW '{"code":"purchase.stale","field":"version"}'
        };
        IF $before.voided_at != NONE {
            THROW '{"code":"purchase.already_voided","field":"voidReason"}'
        };
        IF $after.voided_at = NONE OR $after.voided_by = NONE
           OR string::len(string::trim($after.void_reason ?? '')) = 0 {
            THROW '{"code":"purchase.void_needs_a_reason","field":"voidReason"}'
        };
    };

DEFINE FIELD OVERWRITE owed ON purchase_invoice COMPUTED {
    LET $invoice = $this.id;
    LET $key = $this.number_key;
    LET $supplier = $this.partner;
    LET $gross = <decimal> $this.net + <decimal> $this.vat;
    LET $paid = <decimal> math::sum(
        SELECT VALUE amount FROM purchase_payment
        WHERE invoice = $invoice AND voided_at = NONE);
    LET $returned = <decimal> math::sum(
        SELECT VALUE fn::money_line_gross(
            qty, receipt.order_line.unit_price, 0dec, receipt.order_line.vat_rate,
            invoice.places ?? 2)
        FROM purchase_return
        WHERE fn::fold_key(string::replace(string::trim(supplier_invoice_number), ' ', '')) = $key
          AND receipt.order_line.purchase_order.partner = $supplier);
    RETURN $gross - $paid - $returned;
};

DEFINE FIELD OVERWRITE needed_by ON material_request TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- @@ documents 1
DEFINE TABLE OVERWRITE document SCHEMAFULL;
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
DEFINE EVENT OVERWRITE document_is_recalled_once ON TABLE document
    WHEN $event = "UPDATE" AND $before.state = 'recalled'
    THEN { THROW '{"code":"documents.recalled","field":"state"}' };
DEFINE EVENT OVERWRITE document_recalled_with_a_reason ON TABLE document
    WHEN $event = "UPDATE" AND $after.state = 'recalled'
         AND ($after.recalled_at = NONE OR $after.recalled_by = NONE
              OR string::len(string::trim($after.recall_reason ?? '')) = 0)
    THEN { THROW '{"code":"documents.recall_needs_a_reason","field":"reason"}' };
DEFINE EVENT OVERWRITE document_changes_by_a_new_version ON TABLE document
    WHEN $event = "UPDATE"
         AND ($after.title != $before.title OR $after.file != $before.file
              OR $after.reference != $before.reference OR $after.revision != $before.revision)
    THEN {
        IF $after.revision != $before.revision + 1 {
            THROW '{"code":"documents.publish_a_version","field":"title"}'
        };
        IF count(SELECT id FROM document_revision
                 WHERE document = $after.id AND revision = $before.revision
                   AND title = $before.title AND file = $before.file
                   AND reference = $before.reference) != 1 {
            THROW '{"code":"documents.history_first","field":"revision"}'
        };
    };

DEFINE TABLE OVERWRITE document_revision SCHEMAFULL;
DEFINE FIELD OVERWRITE document ON document_revision TYPE record<document> READONLY;
DEFINE FIELD OVERWRITE revision ON document_revision TYPE int READONLY;
DEFINE FIELD OVERWRITE title ON document_revision TYPE string READONLY;
DEFINE FIELD OVERWRITE reference ON document_revision TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE file ON document_revision TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE file_name ON document_revision TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE published_at ON document_revision TYPE datetime READONLY;
DEFINE FIELD OVERWRITE published_by ON document_revision TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE replaced_at ON document_revision TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE document_revision_of ON document_revision FIELDS document, revision UNIQUE;
DEFINE EVENT OVERWRITE document_revision_is_kept ON TABLE document_revision
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"documents.revision_kept"}' };

DEFINE TABLE OVERWRITE document_folder SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON document_folder TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE parent ON document_folder TYPE option<record<document_folder>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE version ON document_folder TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE document_folder_parent ON document_folder FIELDS parent;
DEFINE EVENT OVERWRITE document_folder_version_moves ON TABLE document_folder
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"documents.stale","field":"version"}' };
DEFINE EVENT OVERWRITE document_folder_is_not_its_own_parent ON TABLE document_folder
    WHEN $event != "DELETE" AND $after.parent = $after.id
    THEN { THROW '{"code":"documents.folder_in_itself","field":"parent"}' };
DEFINE EVENT OVERWRITE document_folder_leaves_its_children ON TABLE document_folder
    WHEN $event = "DELETE"
    THEN {
        UPDATE document_folder SET parent = NONE, version = version + 1
            WHERE parent = $before.id;
        DELETE document_in_folder WHERE folder = $before.id;
    };

DEFINE TABLE OVERWRITE document_in_folder SCHEMAFULL;
DEFINE FIELD OVERWRITE document ON document_in_folder TYPE record<document> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE folder ON document_in_folder TYPE record<document_folder> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE document_in_folder_once ON document_in_folder FIELDS folder, document UNIQUE;
DEFINE INDEX OVERWRITE document_in_folder_of ON document_in_folder FIELDS document;

DEFINE TABLE OVERWRITE document_reading SCHEMAFULL;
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

DEFINE TABLE OVERWRITE signature_request SCHEMAFULL;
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

DEFINE TABLE OVERWRITE contract SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON contract TYPE string READONLY
    ASSERT string::matches($value, '^SZL-[0-9]{4}-[0-9]{4,}$');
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
           OR $after.currency != $before.currency OR $after.renewal != $before.renewal
           OR $after.document != $before.document OR $after.note != $before.note {
            THROW '{"code":"documents.a_step_moves_alone","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE contract_keeps_its_amendments ON TABLE contract
    WHEN $event = "UPDATE" AND $before.state = $after.state AND $before.state != 'draft'
         AND ($after.title != $before.title OR $after.partner != $before.partner
              OR $after.kind != $before.kind OR $after.starts_on != $before.starts_on
              OR $after.ends_on != $before.ends_on OR $after.value != $before.value
              OR $after.currency != $before.currency OR $after.renewal != $before.renewal
              OR $after.document != $before.document OR $after.note != $before.note)
    THEN {
        IF $before.state = 'terminated' {
            THROW '{"code":"documents.contract_closed","field":"state"}'
        };
        CREATE contract_amendment SET contract = $before.id, title = $before.title,
            partner = $before.partner, kind = $before.kind, starts_on = $before.starts_on,
            ends_on = $before.ends_on, value = $before.value, currency = $before.currency,
            renewal = $before.renewal, document = $before.document, note = $before.note,
            replaced_in_version = $before.version;
    };
DEFINE EVENT OVERWRITE contract_only_a_draft_goes ON TABLE contract
    WHEN $event = "DELETE" AND $before.state != 'draft'
    THEN { THROW '{"code":"documents.contract_kept","field":"state"}' };

DEFINE TABLE OVERWRITE contract_amendment SCHEMAFULL;
DEFINE FIELD OVERWRITE contract ON contract_amendment TYPE record<contract> READONLY;
DEFINE FIELD OVERWRITE title ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE partner ON contract_amendment TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE kind ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE starts_on ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE ends_on ON contract_amendment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE value ON contract_amendment TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE currency ON contract_amendment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE renewal ON contract_amendment TYPE string READONLY;
DEFINE FIELD OVERWRITE document ON contract_amendment TYPE option<record<document>> READONLY;
DEFINE FIELD OVERWRITE note ON contract_amendment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE replaced_in_version ON contract_amendment TYPE int READONLY;
DEFINE FIELD OVERWRITE replaced_at ON contract_amendment TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE contract_amendment_of ON contract_amendment FIELDS contract;
DEFINE EVENT OVERWRITE contract_amendment_is_kept ON TABLE contract_amendment
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"documents.amendment_kept"}' };

-- @@ customer_portal 2
DEFINE TABLE OVERWRITE portal_link SCHEMAFULL;

DEFINE FIELD OVERWRITE partner ON portal_link TYPE record<partner>
    ASSERT record::exists($value) READONLY;
DEFINE FIELD OVERWRITE secret_hash ON portal_link TYPE string
    ASSERT string::len($value) = 64 READONLY;
DEFINE INDEX OVERWRITE portal_link_secret ON portal_link FIELDS secret_hash UNIQUE;
DEFINE FIELD OVERWRITE expires_at ON portal_link TYPE datetime READONLY;
DEFINE FIELD OVERWRITE withdrawn_at ON portal_link TYPE option<datetime>;
DEFINE EVENT OVERWRITE portal_link_is_withdrawn_once ON TABLE portal_link
    WHEN $event = "UPDATE" AND $before.withdrawn_at != NONE
        AND $after.withdrawn_at != $before.withdrawn_at
    THEN { THROW '{"code":"customer_portal.already_withdrawn"}' };
DEFINE FIELD OVERWRITE live_key ON portal_link
    VALUE IF withdrawn_at = NONE THEN record::id(partner) ELSE NONE END;
DEFINE INDEX OVERWRITE portal_link_one_live ON portal_link FIELDS live_key UNIQUE;
DEFINE FIELD OVERWRITE issued_by ON portal_link TYPE record<app_user>
    ASSERT record::exists($value) READONLY;
DEFINE FIELD OVERWRITE issued_at ON portal_link TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE last_opened_at ON portal_link TYPE option<datetime>;
DEFINE EVENT OVERWRITE portal_link_is_kept ON TABLE portal_link
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"customer_portal.link_is_kept"}' };

DEFINE TABLE OVERWRITE portal_code SCHEMAFULL;
DEFINE FIELD OVERWRITE link ON portal_code TYPE record<portal_link> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE quote ON portal_code TYPE string READONLY;
DEFINE FIELD OVERWRITE email ON portal_code TYPE string READONLY;
DEFINE FIELD OVERWRITE code_hash ON portal_code TYPE string READONLY
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE requested_at ON portal_code TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE requested_ns ON portal_code TYPE int VALUE fn::at_ns(requested_at);
DEFINE FIELD OVERWRITE expires_at ON portal_code TYPE datetime;
DEFINE FIELD OVERWRITE tries ON portal_code TYPE int DEFAULT 0 ASSERT $value >= 0 AND $value <= 5;
DEFINE FIELD OVERWRITE used_at ON portal_code TYPE option<datetime>;
DEFINE FIELD OVERWRITE locked_until ON portal_code TYPE option<datetime>;
DEFINE INDEX OVERWRITE portal_code_of_link ON portal_code FIELDS link, requested_ns;
DEFINE EVENT OVERWRITE portal_code_is_spent_once ON TABLE portal_code
    WHEN $event = "UPDATE" AND ($before.used_at != NONE OR $before.tries >= 5)
         AND ($after.used_at != $before.used_at OR $after.tries != $before.tries)
    THEN { THROW '{"code":"customer_portal.code_expired","field":"oneTimeCode"}' };
DEFINE EVENT OVERWRITE portal_code_is_kept ON TABLE portal_code
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"customer_portal.code_expired"}' };

-- recompute
UPDATE portal_code WHERE requested_ns = NONE;

-- @@ quality 3
DEFINE TABLE OVERWRITE check_point SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON check_point TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE unit ON check_point TYPE option<string>;
DEFINE FIELD OVERWRITE min_value ON check_point TYPE option<decimal>;
DEFINE FIELD OVERWRITE max_value ON check_point TYPE option<decimal>;
DEFINE FIELD OVERWRITE note ON check_point TYPE option<string>;
DEFINE FIELD OVERWRITE scope ON check_point TYPE option<string>;
DEFINE FIELD OVERWRITE active ON check_point TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON check_point TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE check_point_version_moves ON TABLE check_point
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"quality.stale","field":"version"}' };
DEFINE EVENT OVERWRITE check_point_has_a_tolerance ON TABLE check_point
    WHEN $event != "DELETE"
    THEN {
        IF $after.min_value = NONE AND $after.max_value = NONE {
            THROW '{"code":"quality.no_tolerance","field":"minValue"}'
        };
        IF $after.min_value != NONE AND $after.max_value != NONE
           AND $after.min_value > $after.max_value {
            THROW '{"code":"quality.min_above_max","field":"minValue"}'
        };
    };

DEFINE TABLE OVERWRITE quality_check SCHEMAFULL;
DEFINE FIELD OVERWRITE point ON quality_check TYPE record<check_point> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE value ON quality_check TYPE decimal READONLY;
DEFINE FIELD OVERWRITE min_value ON quality_check TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE max_value ON quality_check TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE passed ON quality_check TYPE bool READONLY;
DEFINE FIELD OVERWRITE made_on ON quality_check TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE note ON quality_check TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE checked_by ON quality_check TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE checked_at ON quality_check TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE quality_check_of ON quality_check FIELDS point, checked_at;
DEFINE EVENT OVERWRITE quality_check_is_judged_by_its_tolerance ON TABLE quality_check
    WHEN $event = "CREATE"
    THEN {
        IF $after.point.active = false {
            THROW '{"code":"quality.point_put_away","field":"point"}'
        };
        IF $after.min_value != $after.point.min_value OR $after.max_value != $after.point.max_value {
            THROW '{"code":"quality.tolerance_as_it_is","field":"point"}'
        };
        LET $passes = ($after.min_value = NONE OR $after.value >= $after.min_value)
                  AND ($after.max_value = NONE OR $after.value <= $after.max_value);
        IF $after.passed != $passes {
            THROW '{"code":"quality.verdict_is_the_server_s","field":"value"}'
        };
    };
DEFINE EVENT OVERWRITE quality_check_is_kept ON TABLE quality_check
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"quality.check_kept"}' };

DEFINE TABLE OVERWRITE nonconformity SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON nonconformity TYPE string READONLY
    ASSERT string::matches($value, '^UYG-[0-9]{4}-[0-9]{4,}$');
DEFINE INDEX OVERWRITE nonconformity_number ON nonconformity FIELDS number UNIQUE;
DEFINE FIELD OVERWRITE title ON nonconformity TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE description ON nonconformity TYPE option<string>;
DEFINE FIELD OVERWRITE source ON nonconformity TYPE string READONLY
    ASSERT $value IN ['manual', 'check', 'result', 'incident'];
DEFINE FIELD OVERWRITE severity ON nonconformity TYPE string DEFAULT 'minor'
    ASSERT $value IN ['minor', 'major', 'critical'];
DEFINE FIELD OVERWRITE state ON nonconformity TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'investigating', 'closed', 'cancelled'];
DEFINE FIELD OVERWRITE owner ON nonconformity TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE from_check ON nonconformity TYPE option<record<quality_check>> READONLY;
DEFINE FIELD OVERWRITE from_result ON nonconformity TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE from_incident ON nonconformity TYPE option<record<incident>> READONLY;
DEFINE FIELD OVERWRITE capa_opened ON nonconformity TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE closing_note ON nonconformity TYPE option<string>;
DEFINE FIELD OVERWRITE closed_at ON nonconformity TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_by ON nonconformity TYPE option<record<app_user>> READONLY;
DEFINE FIELD OVERWRITE created_at ON nonconformity TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON nonconformity TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE work_order ON nonconformity TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE INDEX OVERWRITE nonconformity_work_order ON nonconformity FIELDS work_order;
DEFINE INDEX OVERWRITE nonconformity_from_check ON nonconformity FIELDS from_check UNIQUE;
DEFINE INDEX OVERWRITE nonconformity_from_result ON nonconformity FIELDS from_result UNIQUE;
DEFINE INDEX OVERWRITE nonconformity_from_incident ON nonconformity FIELDS from_incident UNIQUE;
DEFINE EVENT OVERWRITE nonconformity_version_moves ON TABLE nonconformity
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"quality.stale","field":"version"}' };
DEFINE EVENT OVERWRITE nonconformity_moves_one_step ON TABLE nonconformity
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { open: ['investigating', 'cancelled'],
                         investigating: ['closed', 'cancelled'], closed: [], cancelled: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"quality.cannot_move","field":"state"}'
        };
        IF $after.state IN ['closed', 'cancelled']
           AND string::len(string::trim($after.closing_note ?? '')) = 0 {
            THROW '{"code":"quality.closing_needs_a_note","field":"closingNote"}'
        };
    };
DEFINE EVENT OVERWRITE nonconformity_closed_is_kept ON TABLE nonconformity
    WHEN $event = "UPDATE" AND $before.state IN ['closed', 'cancelled']
    THEN { THROW '{"code":"quality.closed","field":"state"}' };
DEFINE EVENT OVERWRITE nonconformity_is_kept ON TABLE nonconformity
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"quality.kept"}' };

DEFINE TABLE OVERWRITE incident SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON incident TYPE string READONLY
    ASSERT string::matches($value, '^OLY-[0-9]{4}-[0-9]{4,}$');
DEFINE INDEX OVERWRITE incident_number ON incident FIELDS number UNIQUE;
DEFINE FIELD OVERWRITE title ON incident TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE description ON incident TYPE option<string>;
DEFINE FIELD OVERWRITE severity ON incident TYPE string DEFAULT 'minor'
    ASSERT $value IN ['minor', 'major', 'critical'];
DEFINE FIELD OVERWRITE state ON incident TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed', 'escalated'];
DEFINE FIELD OVERWRITE happened_on ON incident TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE closing_note ON incident TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON incident TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON incident TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON incident TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE work_order ON incident TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE INDEX OVERWRITE incident_work_order ON incident FIELDS work_order;
DEFINE EVENT OVERWRITE incident_version_moves ON TABLE incident
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"quality.stale","field":"version"}' };
DEFINE EVENT OVERWRITE incident_moves_one_step ON TABLE incident
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { open: ['closed', 'escalated'], closed: [], escalated: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"quality.cannot_move","field":"state"}'
        };
        IF $after.state = 'escalated'
           AND count(SELECT id FROM nonconformity WHERE from_incident = $after.id) != 1 {
            THROW '{"code":"quality.escalated_once","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE incident_closed_is_kept ON TABLE incident
    WHEN $event = "UPDATE" AND $before.state IN ['closed', 'escalated']
    THEN { THROW '{"code":"quality.closed","field":"state"}' };
DEFINE EVENT OVERWRITE incident_is_kept ON TABLE incident
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"quality.kept"}' };

DEFINE TABLE OVERWRITE complaint SCHEMAFULL;
DEFINE FIELD OVERWRITE number ON complaint TYPE string READONLY
    ASSERT string::matches($value, '^SK-[0-9]{4}-[0-9]{4,}$');
DEFINE INDEX OVERWRITE complaint_number ON complaint FIELDS number UNIQUE;
DEFINE FIELD OVERWRITE partner ON complaint TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE customer_name ON complaint TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE title ON complaint TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE description ON complaint TYPE option<string>;
DEFINE FIELD OVERWRITE about ON complaint TYPE option<string>;
DEFINE FIELD OVERWRITE received_on ON complaint TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON complaint TYPE string DEFAULT 'new'
    ASSERT $value IN ['new', 'in_review', 'investigating', 'action', 'resolved', 'closed', 'rejected'];
DEFINE FIELD OVERWRITE answer ON complaint TYPE option<string>;
DEFINE FIELD OVERWRITE reject_reason ON complaint TYPE option<string>;
DEFINE FIELD OVERWRITE capa_opened ON complaint TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON complaint TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON complaint TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON complaint TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE work_order ON complaint TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE INDEX OVERWRITE complaint_work_order ON complaint FIELDS work_order;
DEFINE INDEX OVERWRITE complaint_partner ON complaint FIELDS partner;
DEFINE EVENT OVERWRITE complaint_version_moves ON TABLE complaint
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"quality.stale","field":"version"}' };
DEFINE EVENT OVERWRITE complaint_moves_one_step ON TABLE complaint
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $next = { new: 'in_review', in_review: 'investigating', investigating: 'action',
                      action: 'resolved', resolved: 'closed' };
        IF $after.state = 'rejected' {
            IF string::len(string::trim($after.reject_reason ?? '')) = 0 {
                THROW '{"code":"quality.reject_needs_a_reason","field":"rejectReason"}'
            };
        } ELSE IF $after.state != ($next[$before.state] ?? '') {
            THROW '{"code":"quality.cannot_move","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE complaint_closed_is_kept ON TABLE complaint
    WHEN $event = "UPDATE" AND $before.state IN ['closed', 'rejected']
    THEN { THROW '{"code":"quality.closed","field":"state"}' };
DEFINE EVENT OVERWRITE complaint_is_kept ON TABLE complaint
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"quality.kept"}' };

DEFINE TABLE OVERWRITE complaint_message SCHEMAFULL;
DEFINE FIELD OVERWRITE complaint ON complaint_message TYPE record<complaint> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE happened_on ON complaint_message TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE direction ON complaint_message TYPE string READONLY
    ASSERT $value IN ['from_customer', 'to_customer'];
DEFINE FIELD OVERWRITE channel ON complaint_message TYPE string READONLY
    ASSERT $value IN ['phone', 'email', 'letter', 'meeting', 'other'];
DEFINE FIELD OVERWRITE text ON complaint_message TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE recorded_by ON complaint_message TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE recorded_at ON complaint_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE complaint_message_of ON complaint_message FIELDS complaint, recorded_at;
DEFINE EVENT OVERWRITE complaint_message_on_an_open_complaint ON TABLE complaint_message
    WHEN $event = "CREATE" AND $after.complaint.state IN ['closed', 'rejected']
    THEN { THROW '{"code":"quality.closed","field":"complaint"}' };
DEFINE EVENT OVERWRITE complaint_message_is_kept ON TABLE complaint_message
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"quality.message_kept"}' };

DEFINE TABLE OVERWRITE checklist_template SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON checklist_template TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE description ON checklist_template TYPE option<string>;
DEFINE FIELD OVERWRITE active ON checklist_template TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON checklist_template TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE checklist_template_version_moves ON TABLE checklist_template
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"quality.stale","field":"version"}' };

DEFINE TABLE OVERWRITE checklist_item SCHEMAFULL;
DEFINE FIELD OVERWRITE template ON checklist_item TYPE record<checklist_template> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON checklist_item TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE text ON checklist_item TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE required ON checklist_item TYPE bool DEFAULT true;
DEFINE INDEX OVERWRITE checklist_item_of ON checklist_item FIELDS template, position UNIQUE;

DEFINE TABLE OVERWRITE checklist_run SCHEMAFULL;
DEFINE FIELD OVERWRITE template ON checklist_run TYPE record<checklist_template> READONLY;
DEFINE FIELD OVERWRITE template_name ON checklist_run TYPE string READONLY;
DEFINE FIELD OVERWRITE state ON checklist_run TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'completed'];
DEFINE FIELD OVERWRITE note ON checklist_run TYPE option<string>;
DEFINE FIELD OVERWRITE started_by ON checklist_run TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE started_at ON checklist_run TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE completed_by ON checklist_run TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE completed_at ON checklist_run TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON checklist_run TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE checklist_run_version_moves ON TABLE checklist_run
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"quality.stale","field":"version"}' };
DEFINE EVENT OVERWRITE checklist_run_starts_from_a_template_in_use ON TABLE checklist_run
    WHEN $event = "CREATE" AND $after.template.active = false
    THEN { THROW '{"code":"quality.template_put_away","field":"template"}' };
DEFINE EVENT OVERWRITE checklist_run_is_completed_once ON TABLE checklist_run
    WHEN $event = "UPDATE"
    THEN {
        IF $before.state = 'completed' {
            THROW '{"code":"quality.run_completed","field":"state"}'
        };
        IF $after.state = 'completed' {
            IF $after.completed_at = NONE OR $after.completed_by = NONE {
                THROW '{"code":"quality.run_completed","field":"state"}'
            };
            IF count(SELECT id FROM checklist_run_item
                     WHERE run = $after.id AND required = true AND ticked = false) > 0 {
                THROW '{"code":"quality.required_items_left","field":"state"}'
            };
        };
    };

DEFINE TABLE OVERWRITE checklist_run_item SCHEMAFULL;
DEFINE FIELD OVERWRITE run ON checklist_run_item TYPE record<checklist_run> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON checklist_run_item TYPE int READONLY;
DEFINE FIELD OVERWRITE text ON checklist_run_item TYPE string READONLY;
DEFINE FIELD OVERWRITE required ON checklist_run_item TYPE bool READONLY;
DEFINE FIELD OVERWRITE ticked ON checklist_run_item TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE note ON checklist_run_item TYPE option<string>;
DEFINE FIELD OVERWRITE ticked_by ON checklist_run_item TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE ticked_at ON checklist_run_item TYPE option<datetime>;
DEFINE INDEX OVERWRITE checklist_run_item_of ON checklist_run_item FIELDS run, position UNIQUE;
DEFINE EVENT OVERWRITE checklist_run_item_on_an_open_run ON TABLE checklist_run_item
    WHEN $event = "UPDATE" AND $after.run.state != 'open'
    THEN { THROW '{"code":"quality.run_completed","field":"run"}' };
DEFINE EVENT OVERWRITE checklist_run_item_is_kept ON TABLE checklist_run_item
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"quality.run_item_kept"}' };

-- @@ bank 1
DEFINE TABLE OVERWRITE bank_account SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON bank_account TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE bank ON bank_account TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE iban ON bank_account TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z]{2}[0-9]{2}[A-Z0-9]{11,30}$');
DEFINE INDEX OVERWRITE bank_account_iban ON bank_account FIELDS iban UNIQUE;
DEFINE FIELD OVERWRITE currency ON bank_account TYPE string READONLY DEFAULT 'TRY'
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE ledger_account ON bank_account TYPE string
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE archived ON bank_account TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON bank_account TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON bank_account TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE bank_account_version_moves ON TABLE bank_account
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"bank.stale","field":"version"}' };
DEFINE EVENT OVERWRITE bank_account_is_kept ON TABLE bank_account
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"bank.account_is_kept"}' };

DEFINE TABLE OVERWRITE bank_line SCHEMAFULL;
DEFINE FIELD OVERWRITE account ON bank_line TYPE record<bank_account> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE bank_id ON bank_line TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE day ON bank_line TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON bank_line TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE direction ON bank_line TYPE string READONLY
    ASSERT $value IN ['in', 'out'];
DEFINE FIELD OVERWRITE description ON bank_line TYPE string READONLY;
DEFINE FIELD OVERWRITE counterparty ON bank_line TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE balance ON bank_line TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE fingerprint ON bank_line TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE bank_line_once ON bank_line FIELDS account, bank_id UNIQUE;
DEFINE INDEX OVERWRITE bank_line_told_apart ON bank_line FIELDS account, fingerprint UNIQUE;
DEFINE FIELD OVERWRITE state ON bank_line TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'matched', 'ignored'];
DEFINE FIELD OVERWRITE invoice ON bank_line TYPE option<string>;
DEFINE FIELD OVERWRITE payment ON bank_line TYPE option<string>;
DEFINE FIELD OVERWRITE decided_by ON bank_line TYPE option<string>;
DEFINE FIELD OVERWRITE decided_at ON bank_line TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON bank_line TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON bank_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE bank_line_state ON bank_line FIELDS account, state;
DEFINE EVENT OVERWRITE bank_line_moves_in_order ON TABLE bank_line
    WHEN $event = "UPDATE"
    THEN {
        LET $allowed = {
            open: ['matched', 'ignored'],
            matched: ['open'],
            ignored: ['open'],
        };
        IF $before.state != $after.state AND !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"bank.line_cannot_move","field":"state"}'
        };
        IF $after.state = 'matched' AND ($after.payment = NONE OR $after.invoice = NONE) {
            THROW '{"code":"bank.match_names_its_payment","field":"invoice"}'
        };
        IF $after.state != 'matched' AND $after.payment != NONE {
            THROW '{"code":"bank.match_names_its_payment","field":"invoice"}'
        };
        IF $after.version != $before.version + 1 {
            THROW '{"code":"bank.stale","field":"version"}'
        };
    };
DEFINE EVENT OVERWRITE bank_line_is_kept ON TABLE bank_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"bank.line_is_kept"}' };

DEFINE TABLE OVERWRITE cheque SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON cheque TYPE string READONLY
    ASSERT $value IN ['received', 'issued'];
DEFINE FIELD OVERWRITE partner ON cheque TYPE option<record<partner>> READONLY;
DEFINE FIELD OVERWRITE bank ON cheque TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE number ON cheque TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE amount ON cheque TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE currency ON cheque TYPE string READONLY DEFAULT 'TRY'
    ASSERT string::matches($value, '^[A-Z]{3}$');
DEFINE FIELD OVERWRITE due_on ON cheque TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON cheque TYPE string
    ASSERT $value IN ['portfolio', 'deposited', 'issued', 'cleared', 'bounced', 'endorsed', 'returned'];
DEFINE FIELD OVERWRITE note ON cheque TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON cheque TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON cheque TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON cheque TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE cheque_number ON cheque FIELDS kind, bank, number UNIQUE;
DEFINE INDEX OVERWRITE cheque_state ON cheque FIELDS state, due_on;
DEFINE EVENT OVERWRITE cheque_starts_where_its_kind_says ON TABLE cheque
    WHEN $event = "CREATE"
    THEN {
        IF $after.state != (IF $after.kind = 'received' THEN 'portfolio' ELSE 'issued' END) {
            THROW '{"code":"bank.cheque_starts_by_its_kind","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE cheque_moves_along_its_ways ON TABLE cheque
    WHEN $event = "UPDATE"
    THEN {
        LET $ways = {
            portfolio: ['deposited', 'endorsed', 'returned'],
            deposited: ['cleared', 'bounced'],
            issued: ['cleared', 'bounced'],
            cleared: [], bounced: [], endorsed: [], returned: [],
        };
        IF $before.state != $after.state AND !($after.state IN ($ways[$before.state] ?? [])) {
            THROW '{"code":"bank.cheque_cannot_move","field":"state"}'
        };
        IF $after.version != $before.version + 1 {
            THROW '{"code":"bank.stale","field":"version"}'
        };
    };
DEFINE EVENT OVERWRITE cheque_is_kept ON TABLE cheque
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"bank.cheque_is_kept"}' };

-- @@ dealers 1
DEFINE TABLE OVERWRITE dealer SCHEMAFULL;
DEFINE FIELD OVERWRITE partner ON dealer TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE territory ON dealer TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE tier ON dealer TYPE string DEFAULT 'standard'
    ASSERT $value IN ['standard', 'silver', 'gold', 'platinum'];
DEFINE FIELD OVERWRITE credit_limit ON dealer TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value <= 1000000000000dec);
DEFINE FIELD OVERWRITE note ON dealer TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE active ON dealer TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_by ON dealer TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON dealer TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON dealer TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE dealer_partner ON dealer FIELDS partner UNIQUE;
DEFINE EVENT OVERWRITE dealer_version_moves ON TABLE dealer
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"dealers.stale","field":"version"}' };

DEFINE TABLE OVERWRITE dealer_turn SCHEMAFULL;
DEFINE FIELD OVERWRITE turns ON dealer_turn TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE dealer_tier SCHEMAFULL;
DEFINE FIELD OVERWRITE discount ON dealer_tier TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE version ON dealer_tier TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE dealer_price SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON dealer_price TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE price ON dealer_price TYPE decimal
    ASSERT $value >= 0dec AND $value <= 1000000000000dec;
DEFINE FIELD OVERWRITE vat ON dealer_price TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE active ON dealer_price TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON dealer_price TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE dealer_price_version_moves ON TABLE dealer_price
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"dealers.stale","field":"version"}' };

DEFINE TABLE OVERWRITE dealer_brand SCHEMAFULL;
DEFINE FIELD OVERWRITE text ON dealer_brand TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE version ON dealer_brand TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE dealer_link SCHEMAFULL;
DEFINE FIELD OVERWRITE dealer ON dealer_link TYPE record<dealer> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON dealer_link TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'active', 'revoked'];
DEFINE FIELD OVERWRITE business_id ON dealer_link TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 64;
DEFINE FIELD OVERWRITE business_name ON dealer_link TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE invited_by ON dealer_link TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE invited_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE code_until ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE claimed_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE revoked_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE last_call_at ON dealer_link TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON dealer_link TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE dealer_code SCHEMAFULL;
DEFINE FIELD OVERWRITE link ON dealer_code TYPE record<dealer_link> READONLY;
DEFINE FIELD OVERWRITE until ON dealer_code TYPE datetime READONLY;

DEFINE TABLE OVERWRITE dealer_key SCHEMAFULL;
DEFINE FIELD OVERWRITE link ON dealer_key TYPE record<dealer_link> READONLY;

DEFINE TABLE OVERWRITE dealer_business SCHEMAFULL;
DEFINE FIELD OVERWRITE link ON dealer_business TYPE record<dealer_link> READONLY;

DEFINE TABLE OVERWRITE dealer_order SCHEMAFULL;
DEFINE FIELD OVERWRITE dealer ON dealer_order TYPE record<dealer> READONLY;
DEFINE FIELD OVERWRITE link ON dealer_order TYPE record<dealer_link> READONLY;
DEFINE FIELD OVERWRITE reference ON dealer_order TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 100;
DEFINE FIELD OVERWRITE note ON dealer_order TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE amount ON dealer_order TYPE decimal READONLY
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE currency ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered ON dealer_order TYPE array<object> READONLY;
DEFINE FIELD OVERWRITE ordered.*.product ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered.*.sku ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered.*.qty ON dealer_order TYPE decimal READONLY;
DEFINE FIELD OVERWRITE ordered.*.price ON dealer_order TYPE decimal READONLY;
DEFINE FIELD OVERWRITE ordered.*.vat ON dealer_order TYPE string READONLY;
DEFINE FIELD OVERWRITE ordered.*.rate ON dealer_order TYPE decimal READONLY;
DEFINE FIELD OVERWRITE state ON dealer_order TYPE string DEFAULT 'held'
    ASSERT $value IN ['held', 'released', 'failed'];
DEFINE FIELD OVERWRITE sales_order ON dealer_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON dealer_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE dealer_order_by_dealer ON dealer_order FIELDS dealer, state;
DEFINE INDEX OVERWRITE dealer_order_by_link ON dealer_order FIELDS link, created_at;
DEFINE EVENT OVERWRITE dealer_order_once_ordered ON TABLE dealer_order
    WHEN $event = "UPDATE" AND $before.sales_order != NONE
         AND $after.sales_order != $before.sales_order
    THEN { THROW '{"code":"dealers.already_ordered"}' };

-- @@ pos 1
DEFINE TABLE OVERWRITE pos_till SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON pos_till TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 100;
DEFINE FIELD OVERWRITE name_key ON pos_till VALUE fn::fold_key(name);
DEFINE FIELD OVERWRITE shelf ON pos_till TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE active ON pos_till TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_at ON pos_till TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON pos_till TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_till_name ON pos_till FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE pos_till_version_moves ON TABLE pos_till
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };

DEFINE TABLE OVERWRITE pos_sale SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON pos_sale TYPE option<string>;
DEFINE FIELD OVERWRITE till ON pos_sale TYPE record<pos_till> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON pos_sale TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE state ON pos_sale TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'completing', 'completed', 'failed', 'reversed'];
DEFINE FIELD OVERWRITE sold ON pos_sale TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE sold.*.product ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.sku ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.name ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.qty ON pos_sale TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE sold.*.list_price ON pos_sale TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE sold.*.price ON pos_sale TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE sold.*.vat ON pos_sale TYPE string;
DEFINE FIELD OVERWRITE sold.*.rate ON pos_sale TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE cash ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE card ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE change ON pos_sale TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE reason ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE by ON pos_sale TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON pos_sale TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE completed_at ON pos_sale TYPE option<datetime>;
DEFINE FIELD OVERWRITE completed_on ON pos_sale TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reversed_at ON pos_sale TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON pos_sale TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE pos_sale_code ON pos_sale FIELDS code UNIQUE;
DEFINE INDEX OVERWRITE pos_sale_day ON pos_sale FIELDS till, completed_on;
DEFINE EVENT OVERWRITE pos_sale_version_moves ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"pos.stale","field":"version"}' };
DEFINE EVENT OVERWRITE pos_sale_lines_are_kept ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $before.state != 'draft' AND $after.sold != $before.sold
    THEN { THROW '{"code":"pos.not_a_draft"}' };
DEFINE EVENT OVERWRITE pos_sale_completed_is_final ON TABLE pos_sale
    WHEN $event = "UPDATE" AND $before.state = 'completed' AND $after.state != 'reversed'
    THEN { THROW '{"code":"pos.completed"}' };
DEFINE EVENT OVERWRITE pos_sale_is_kept ON TABLE pos_sale
    WHEN $event = "DELETE" AND $before.state != 'draft'
    THEN { THROW '{"code":"pos.kept"}' };

-- @@ project 1
DEFINE TABLE OVERWRITE project SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON project TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE partner ON project TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE manager ON project TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE state ON project TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'closed'];
DEFINE FIELD OVERWRITE starts_on ON project TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE deadline ON project TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON project TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE rate ON project TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE service ON project TYPE option<record<product>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE created_at ON project TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE project_closes_with_no_task_in_progress ON TABLE project
    WHEN $event = "UPDATE" AND $before.state = 'active' AND $after.state = 'closed'
         AND array::len(SELECT VALUE id FROM project_task WHERE project = $after.id AND state = 'doing') > 0
    THEN { THROW '{"code":"project.task_in_progress","field":"state"}' };
DEFINE EVENT OVERWRITE project_version_moves ON TABLE project
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };

DEFINE TABLE OVERWRITE project_task SCHEMAFULL;
DEFINE FIELD OVERWRITE project ON project_task TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON project_task TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE assignee ON project_task TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE state ON project_task TYPE string DEFAULT 'todo'
    ASSERT $value IN ['todo', 'doing', 'done'];
DEFINE FIELD OVERWRITE priority ON project_task TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 3;
DEFINE FIELD OVERWRITE planned_hours ON project_task TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100000dec;
DEFINE FIELD OVERWRITE deadline ON project_task TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON project_task TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE created_at ON project_task TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project_task TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_task_project ON project_task FIELDS project;
DEFINE EVENT OVERWRITE project_task_version_moves ON TABLE project_task
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_task_in_an_active_project ON TABLE project_task
    WHEN $event = "CREATE" AND $after.project.state != 'active'
    THEN { THROW '{"code":"project.closed"}' };

DEFINE TABLE OVERWRITE project_hours SCHEMAFULL;
DEFINE FIELD OVERWRITE task ON project_hours TYPE record<project_task> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE project ON project_hours TYPE record<project> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON project_hours TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON project_hours TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE hours ON project_hours TYPE decimal
    ASSERT $value >= 0.25dec AND $value <= 24dec AND $value * 4dec = math::floor($value * 4dec);
DEFINE FIELD OVERWRITE text ON project_hours TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE written_by ON project_hours TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE written_on ON project_hours TYPE string READONLY;
DEFINE FIELD OVERWRITE billed_by ON project_hours TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON project_hours TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON project_hours TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE project_hours_project ON project_hours FIELDS project, billed_by;
DEFINE INDEX OVERWRITE project_hours_person ON project_hours FIELDS person, day;
DEFINE EVENT OVERWRITE project_hours_version_moves ON TABLE project_hours
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"project.stale","field":"version"}' };
DEFINE EVENT OVERWRITE project_hours_in_an_active_project ON TABLE project_hours
    WHEN $event = "CREATE" AND $after.project.state != 'active'
    THEN { THROW '{"code":"project.closed"}' };
DEFINE EVENT OVERWRITE project_hours_billed_are_kept ON TABLE project_hours
    WHEN ($event = "UPDATE" AND $before.billed_by != NONE AND $after.billed_by != NONE
             AND ($after.hours != $before.hours OR $after.text != $before.text))
         OR ($event = "DELETE" AND $before.billed_by != NONE)
    THEN { THROW '{"code":"project.billed"}' };

DEFINE TABLE OVERWRITE project_day SCHEMAFULL;
DEFINE FIELD OVERWRITE hours ON project_day TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 24dec;

-- @@ service 1
DEFINE TABLE OVERWRITE service_job SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON service_job TYPE string READONLY;
DEFINE INDEX OVERWRITE service_job_code ON service_job FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON service_job TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE site ON service_job TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE technician ON service_job TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE planned_at ON service_job TYPE datetime;
DEFINE FIELD OVERWRITE planned_on ON service_job TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE shelf ON service_job TYPE string;
DEFINE FIELD OVERWRITE description ON service_job TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE state ON service_job TYPE string DEFAULT 'planned'
    ASSERT $value IN ['planned', 'in_progress', 'completing', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE used ON service_job TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE used.* ON service_job TYPE object;
DEFINE FIELD OVERWRITE used.*.kind ON service_job TYPE string ASSERT $value IN ['part', 'labour'];
DEFINE FIELD OVERWRITE used.*.product ON service_job TYPE option<string>;
DEFINE FIELD OVERWRITE used.*.sku ON service_job TYPE option<string>;
DEFINE FIELD OVERWRITE used.*.name ON service_job TYPE string;
DEFINE FIELD OVERWRITE used.*.qty ON service_job TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE used.*.price ON service_job TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE used.*.vat ON service_job TYPE string;
DEFINE FIELD OVERWRITE used.*.rate ON service_job TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE used.*.chargeable ON service_job TYPE bool;
DEFINE FIELD OVERWRITE note ON service_job TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE reason ON service_job TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE started_at ON service_job TYPE option<datetime>;
DEFINE FIELD OVERWRITE done_at ON service_job TYPE option<datetime>;
DEFINE FIELD OVERWRITE done_on ON service_job TYPE option<string>;
DEFINE FIELD OVERWRITE cancelled_at ON service_job TYPE option<datetime>;
DEFINE FIELD OVERWRITE invoice ON service_job TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON service_job TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON service_job TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE service_job_day ON service_job FIELDS planned_on, technician;
DEFINE EVENT OVERWRITE service_job_a_move_is_one_of_its_ways ON TABLE service_job
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['planned', 'in_progress'], ['planned', 'cancelled'],
             ['in_progress', 'completing'], ['in_progress', 'cancelled'],
             ['completing', 'done'], ['completing', 'in_progress']]
    THEN { THROW '{"code":"service.cannot_move","field":"state"}' };
DEFINE EVENT OVERWRITE service_job_done_is_final ON TABLE service_job
    WHEN $event = "UPDATE" AND $before.state IN ['done', 'cancelled']
         AND ($after.state != $before.state OR $after.used != $before.used
              OR $after.technician != $before.technician OR $after.planned_at != $before.planned_at
              OR $after.site != $before.site OR $after.description != $before.description
              OR $after.note != $before.note OR $after.shelf != $before.shelf
              OR ($before.invoice != NONE AND $after.invoice != $before.invoice))
    THEN { THROW '{"code":"service.done","field":"state"}' };
DEFINE EVENT OVERWRITE service_job_lines_while_open ON TABLE service_job
    WHEN $event = "UPDATE" AND $after.used != $before.used
         AND $before.state NOTINSIDE ['planned', 'in_progress']
    THEN { THROW '{"code":"service.not_open","field":"used"}' };
DEFINE EVENT OVERWRITE service_job_version_moves ON TABLE service_job
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"service.stale","field":"version"}' };
DEFINE EVENT OVERWRITE service_job_is_never_deleted ON TABLE service_job
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"service.kept"}' };
DEFINE EVENT OVERWRITE service_job_completes_with_a_note ON TABLE service_job
    WHEN $event = "UPDATE" AND $after.state = 'completing' AND $before.state = 'in_progress'
         AND string::len(string::trim($after.note ?? '')) = 0
    THEN { THROW '{"code":"service.note_needed","field":"note"}' };

-- @@ inspection 1
DEFINE TABLE OVERWRITE inspection_region SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON inspection_region TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name_key ON inspection_region TYPE string;
DEFINE FIELD OVERWRITE version ON inspection_region TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE inspection_region_name ON inspection_region FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE inspection_region_version_moves ON TABLE inspection_region
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"inspection.stale","field":"version"}' };
DEFINE EVENT OVERWRITE inspection_region_is_kept ON TABLE inspection_region
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.region_kept"}' };

DEFINE TABLE OVERWRITE inspection_scheme SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON inspection_scheme TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name_key ON inspection_scheme TYPE string;
DEFINE FIELD OVERWRITE active ON inspection_scheme TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON inspection_scheme TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE inspection_scheme_name ON inspection_scheme FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE inspection_scheme_version_moves ON TABLE inspection_scheme
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"inspection.stale","field":"version"}' };
DEFINE EVENT OVERWRITE inspection_scheme_is_kept ON TABLE inspection_scheme
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.scheme_kept"}' };

DEFINE TABLE OVERWRITE inspection_authorisation SCHEMAFULL;
DEFINE FIELD OVERWRITE employee ON inspection_authorisation TYPE record<employees>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE scheme ON inspection_authorisation TYPE record<inspection_scheme>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE regions ON inspection_authorisation TYPE array<record<inspection_region>>
    ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE basis ON inspection_authorisation TYPE option<string>;
DEFINE FIELD OVERWRITE authorised_by ON inspection_authorisation TYPE record<app_user>;
DEFINE FIELD OVERWRITE authorised_at ON inspection_authorisation TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE withdrawn ON inspection_authorisation TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON inspection_authorisation TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE inspection_authorisation_of ON inspection_authorisation
    FIELDS employee, scheme UNIQUE;
DEFINE EVENT OVERWRITE inspection_authorisation_version_moves ON TABLE inspection_authorisation
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"inspection.stale","field":"version"}' };
DEFINE EVENT OVERWRITE inspection_authorisation_is_kept ON TABLE inspection_authorisation
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.authorisation_kept"}' };

DEFINE TABLE OVERWRITE inspection_template SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON inspection_template TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name_key ON inspection_template TYPE string;
DEFINE FIELD OVERWRITE active ON inspection_template TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON inspection_template TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE inspection_template_name ON inspection_template FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE inspection_template_version_moves ON TABLE inspection_template
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"inspection.stale","field":"version"}' };
DEFINE EVENT OVERWRITE inspection_template_is_kept ON TABLE inspection_template
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.template_kept"}' };

DEFINE TABLE OVERWRITE inspection_template_item SCHEMAFULL;
DEFINE FIELD OVERWRITE template ON inspection_template_item TYPE record<inspection_template>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON inspection_template_item TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE text ON inspection_template_item TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE required ON inspection_template_item TYPE bool DEFAULT true;
DEFINE INDEX OVERWRITE inspection_template_item_of ON inspection_template_item
    FIELDS template, position UNIQUE;

DEFINE TABLE OVERWRITE inspection SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON inspection TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE partner ON inspection TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE item ON inspection TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE site ON inspection TYPE option<string>;
DEFINE FIELD OVERWRITE region ON inspection TYPE record<inspection_region>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE scheme ON inspection TYPE record<inspection_scheme> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE template ON inspection TYPE record<inspection_template> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE inspector ON inspection TYPE option<record<employees>>;
DEFINE FIELD OVERWRITE planned_on ON inspection TYPE string
    ASSERT string::len($value) = 10;
DEFINE FIELD OVERWRITE state ON inspection TYPE string DEFAULT 'planned'
    ASSERT $value IN ['planned', 'in_progress', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE conclusion ON inspection TYPE option<string>;
DEFINE FIELD OVERWRITE started_at ON inspection TYPE option<datetime>;
DEFINE FIELD OVERWRITE completed_at ON inspection TYPE option<datetime>;
DEFINE FIELD OVERWRITE reason ON inspection TYPE option<string>;
DEFINE FIELD OVERWRITE version ON inspection TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE inspection_code ON inspection FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE inspection_version_moves ON TABLE inspection
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"inspection.stale","field":"version"}' };
DEFINE EVENT OVERWRITE inspection_is_kept ON TABLE inspection
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.kept"}' };
DEFINE EVENT OVERWRITE inspection_names_a_scheme_in_use ON TABLE inspection
    WHEN $event = "CREATE" AND $after.scheme.active = false
    THEN { THROW '{"code":"inspection.scheme_put_away","field":"scheme"}' };
DEFINE EVENT OVERWRITE inspection_names_a_template_in_use ON TABLE inspection
    WHEN $event = "CREATE" AND $after.template.active = false
    THEN { THROW '{"code":"inspection.template_put_away","field":"template"}' };
DEFINE EVENT OVERWRITE inspection_moves_one_step ON TABLE inspection
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF $before.state = 'planned' AND $after.state NOT IN ['in_progress', 'cancelled'] {
            THROW '{"code":"inspection.not_now","field":"state"}';
        };
        IF $before.state = 'in_progress' AND $after.state NOT IN ['done', 'cancelled'] {
            THROW '{"code":"inspection.not_now","field":"state"}';
        };
        IF $before.state IN ['done', 'cancelled'] {
            THROW '{"code":"inspection.not_now","field":"state"}';
        };
        IF $after.state = 'done' AND count(SELECT id FROM inspection_line
                WHERE inspection = $after.id AND required = true AND verdict = NONE) > 0 {
            THROW '{"code":"inspection.required_left","field":"state"}';
        };
    };
DEFINE EVENT OVERWRITE inspection_is_closed ON TABLE inspection
    WHEN $event = "UPDATE" AND $before.state IN ['done', 'cancelled']
    THEN {
        IF $before.state != $after.state
            OR $before.code != $after.code
            OR $before.partner != $after.partner
            OR $before.item != $after.item
            OR $before.site != $after.site
            OR $before.region != $after.region
            OR $before.scheme != $after.scheme
            OR $before.template != $after.template
            OR $before.inspector != $after.inspector
            OR $before.planned_on != $after.planned_on
            OR $before.started_at != $after.started_at
            OR $before.completed_at != $after.completed_at
            OR $before.reason != $after.reason {
            THROW '{"code":"inspection.not_open","field":"state"}';
        };
        IF $before.conclusion != $after.conclusion
            AND count(SELECT id FROM inspection_report WHERE inspection = $after.id) > 0 {
            THROW '{"code":"inspection.issued","field":"conclusion"}';
        };
    };
DEFINE EVENT OVERWRITE inspection_inspector_is_authorised ON TABLE inspection
    WHEN ($event = "CREATE" AND $after.inspector != NONE)
        OR ($event = "UPDATE" AND $after.inspector != NONE
            AND ($before.inspector != $after.inspector
                OR $before.region != $after.region
                OR $before.scheme != $after.scheme))
    THEN {
        IF $after.inspector.user = NONE {
            THROW '{"code":"inspection.no_account","field":"inspector"}';
        };
        IF count(SELECT id FROM inspection_authorisation
                WHERE employee = $after.inspector
                    AND scheme = $after.scheme
                    AND withdrawn = false) = 0 {
            THROW '{"code":"inspection.not_authorised","field":"inspector"}';
        };
        IF count(SELECT id FROM inspection_authorisation
                WHERE employee = $after.inspector
                    AND scheme = $after.scheme
                    AND withdrawn = false
                    AND $after.region IN regions) = 0 {
            THROW '{"code":"inspection.outside_region","field":"region"}';
        };
    };

DEFINE TABLE OVERWRITE inspection_line SCHEMAFULL;
DEFINE FIELD OVERWRITE inspection ON inspection_line TYPE record<inspection> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON inspection_line TYPE int READONLY ASSERT $value >= 1;
DEFINE FIELD OVERWRITE text ON inspection_line TYPE string READONLY;
DEFINE FIELD OVERWRITE required ON inspection_line TYPE bool READONLY;
DEFINE FIELD OVERWRITE verdict ON inspection_line TYPE option<string>
    ASSERT $value = NONE OR $value IN ['in_order', 'not_in_order', 'not_applicable'];
DEFINE FIELD OVERWRITE note ON inspection_line TYPE option<string>;
DEFINE FIELD OVERWRITE ticked_by ON inspection_line TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE ticked_at ON inspection_line TYPE option<datetime>;
DEFINE INDEX OVERWRITE inspection_line_of ON inspection_line FIELDS inspection, position UNIQUE;
DEFINE EVENT OVERWRITE inspection_line_is_copied_while_under_way ON TABLE inspection_line
    WHEN $event = "CREATE" AND $after.inspection.state != 'in_progress'
    THEN { THROW '{"code":"inspection.not_open","field":"inspection"}' };
DEFINE EVENT OVERWRITE inspection_line_while_under_way ON TABLE inspection_line
    WHEN $event = "UPDATE" AND $after.inspection.state != 'in_progress'
    THEN { THROW '{"code":"inspection.not_open","field":"verdict"}' };
DEFINE EVENT OVERWRITE inspection_line_is_kept ON TABLE inspection_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.line_kept"}' };

DEFINE TABLE OVERWRITE inspection_photo SCHEMAFULL;
DEFINE FIELD OVERWRITE line ON inspection_photo TYPE record<inspection_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE inspection ON inspection_photo TYPE record<inspection> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE file ON inspection_photo TYPE string READONLY;
DEFINE FIELD OVERWRITE name ON inspection_photo TYPE string READONLY;
DEFINE FIELD OVERWRITE checksum ON inspection_photo TYPE string READONLY;
DEFINE FIELD OVERWRITE taken_by ON inspection_photo TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE taken_at ON inspection_photo TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE inspection_photo_while_under_way ON TABLE inspection_photo
    WHEN $event = "CREATE" AND $after.inspection.state != 'in_progress'
    THEN { THROW '{"code":"inspection.not_open","field":"line"}' };
DEFINE EVENT OVERWRITE inspection_photo_stays_once_issued ON TABLE inspection_photo
    WHEN $event = "DELETE"
        AND count(SELECT id FROM inspection_report WHERE inspection = $before.inspection) > 0
    THEN { THROW '{"code":"inspection.photo_kept"}' };

DEFINE TABLE OVERWRITE inspection_report SCHEMAFULL;
DEFINE FIELD OVERWRITE inspection ON inspection_report TYPE record<inspection> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON inspection_report TYPE string READONLY;
DEFINE FIELD OVERWRITE revision ON inspection_report TYPE int READONLY;
DEFINE FIELD OVERWRITE file ON inspection_report TYPE string READONLY;
DEFINE FIELD OVERWRITE digest ON inspection_report TYPE string READONLY;
DEFINE FIELD OVERWRITE amends ON inspection_report TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE reason ON inspection_report TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE issued_by ON inspection_report TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE issued_at ON inspection_report TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE replaced_by ON inspection_report TYPE option<record<inspection_report>>;
DEFINE FIELD OVERWRITE signature ON inspection_report TYPE option<string>;
DEFINE EVENT OVERWRITE inspection_report_is_kept ON TABLE inspection_report
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"inspection.report_kept"}' };
DEFINE EVENT OVERWRITE inspection_report_changes_only_its_mark ON TABLE inspection_report
    WHEN $event = "UPDATE" AND (
        $before.number != $after.number
        OR $before.revision != $after.revision
        OR $before.file != $after.file
        OR $before.digest != $after.digest
        OR $before.amends != $after.amends
        OR $before.reason != $after.reason
        OR $before.issued_by != $after.issued_by
        OR $before.inspection != $after.inspection
    )
    THEN { THROW '{"code":"inspection.report_kept"}' };
DEFINE EVENT OVERWRITE inspection_report_names_a_finished_inspection ON TABLE inspection_report
    WHEN $event = "CREATE" AND $after.inspection.state != 'done'
    THEN { THROW '{"code":"inspection.not_done","field":"state"}' };
DEFINE EVENT OVERWRITE inspection_report_names_a_conclusion ON TABLE inspection_report
    WHEN $event = "CREATE" AND (
        $after.inspection.conclusion = NONE
        OR string::len(string::trim($after.inspection.conclusion ?? '')) = 0
    )
    THEN { THROW '{"code":"inspection.no_conclusion","field":"conclusion"}' };
DEFINE EVENT OVERWRITE inspection_report_says_why_it_amends ON TABLE inspection_report
    WHEN $event = "CREATE" AND $after.revision > 0 AND (
        $after.reason = NONE OR string::len(string::trim($after.reason ?? '')) = 0
    )
    THEN { THROW '{"code":"inspection.say_why","field":"reason"}' };

-- @@ crm 5
DEFINE TABLE OVERWRITE crm_stage SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON crm_stage TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE position ON crm_stage TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON crm_stage TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_stage TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_stage_version_moves ON TABLE crm_stage
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };
DEFINE EVENT OVERWRITE crm_stage_with_leads_stays ON TABLE crm_stage
    WHEN $event = "DELETE"
         AND array::len(SELECT VALUE id FROM crm_lead WHERE stage = $before.id LIMIT 1) > 0
    THEN { THROW '{"code":"crm.stage_in_use"}' };

DEFINE TABLE OVERWRITE crm_reason SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON crm_reason TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE archived ON crm_reason TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_reason TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_reason_version_moves ON TABLE crm_reason
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_lead SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON crm_lead TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE company ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE contact ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE email ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 254;
DEFINE FIELD OVERWRITE phone ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE FIELD OVERWRITE message ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE source ON crm_lead TYPE string DEFAULT 'manual'
    ASSERT $value IN ['manual', 'website', 'referral', 'event', 'phone', 'other', 'whatsapp'];
DEFINE FIELD OVERWRITE salesperson ON crm_lead TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE worth ON crm_lead TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE likelihood ON crm_lead TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 100;
DEFINE FIELD OVERWRITE closes_on ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE partner ON crm_lead TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE stage ON crm_lead TYPE record<crm_stage>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE state ON crm_lead TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'won', 'lost'];
DEFINE FIELD OVERWRITE lost_reason ON crm_lead TYPE option<record<crm_reason>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE lost_note ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE decided_on ON crm_lead TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON crm_lead TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON crm_lead TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_lead_stage ON crm_lead FIELDS stage, state;
DEFINE INDEX OVERWRITE crm_lead_partner ON crm_lead FIELDS partner;
DEFINE EVENT OVERWRITE crm_lead_a_move_is_one_of_its_ways ON TABLE crm_lead
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'won'], ['active', 'lost'], ['won', 'active'], ['lost', 'active']]
    THEN { THROW '{"code":"crm.cannot_move","field":"state"}' };
DEFINE EVENT OVERWRITE crm_lead_lost_says_why ON TABLE crm_lead
    WHEN $event = "UPDATE" AND $after.state = 'lost' AND $before.state != 'lost'
         AND $after.lost_reason = NONE AND string::len(string::trim($after.lost_note ?? '')) = 0
    THEN { THROW '{"code":"crm.reason_needed","field":"reason"}' };
DEFINE EVENT OVERWRITE crm_lead_into_an_open_stage ON TABLE crm_lead
    WHEN ($event = "CREATE" OR ($event = "UPDATE" AND $after.stage != $before.stage))
         AND $after.stage.archived = true
    THEN { THROW '{"code":"crm.stage_archived","field":"stage"}' };
DEFINE EVENT OVERWRITE crm_lead_version_moves ON TABLE crm_lead
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_activity SCHEMAFULL;
DEFINE FIELD OVERWRITE lead ON crm_activity TYPE option<record<crm_lead>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE kind ON crm_activity TYPE string
    ASSERT $value IN ['call', 'meeting', 'email', 'note', 'todo'];
DEFINE FIELD OVERWRITE text ON crm_activity TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE by_robot ON crm_activity TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE due_on ON crm_activity TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE person ON crm_activity TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE done ON crm_activity TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE done_at ON crm_activity TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON crm_activity TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON crm_activity TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_activity_lead ON crm_activity FIELDS lead;
DEFINE INDEX OVERWRITE crm_activity_due ON crm_activity FIELDS due_on, done;
DEFINE EVENT OVERWRITE crm_activity_version_moves ON TABLE crm_activity
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_form SCHEMAFULL;
DEFINE FIELD OVERWRITE open ON crm_form TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE sentence ON crm_form TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE ask_phone ON crm_form TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE ask_company ON crm_form TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE ask_message ON crm_form TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON crm_form TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_form_version_moves ON TABLE crm_form
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_form_day SCHEMAFULL;
DEFINE FIELD OVERWRITE taken ON crm_form_day TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 200;

DEFINE TABLE OVERWRITE crm_pipeline SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON crm_pipeline TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE position ON crm_pipeline TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON crm_pipeline TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_pipeline_version_moves ON TABLE crm_pipeline
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE FIELD OVERWRITE pipeline ON crm_stage TYPE option<record<crm_pipeline>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE days ON crm_stage TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE robot ON crm_stage TYPE option<string>
    ASSERT $value = NONE OR $value IN ['remind', 'todo', 'quote'];
DEFINE EVENT OVERWRITE crm_stage_needs_a_pipeline ON TABLE crm_stage
    WHEN $event = "CREATE" AND $after.pipeline = NONE
    THEN { THROW '{"code":"crm.no_pipeline","field":"pipeline"}' };

DEFINE FIELD OVERWRITE won_pipeline ON crm_lead TYPE option<record<crm_pipeline>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE TABLE OVERWRITE crm_deal SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON crm_deal TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE partner ON crm_deal TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE amount ON crm_deal TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE salesperson ON crm_deal TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE stage ON crm_deal TYPE record<crm_stage>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lead ON crm_deal TYPE option<record<crm_lead>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE contact ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE email ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 254;
DEFINE FIELD OVERWRITE phone ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE FIELD OVERWRITE message ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE note ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE entered_on ON crm_deal TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE robot_on ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE quote ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 80;
DEFINE FIELD OVERWRITE state ON crm_deal TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'won', 'lost'];
DEFINE FIELD OVERWRITE lost_reason ON crm_deal TYPE option<record<crm_reason>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE lost_note ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE decided_on ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_at ON crm_deal TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON crm_deal TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_deal_stage ON crm_deal FIELDS stage, state;
DEFINE INDEX OVERWRITE crm_deal_lead ON crm_deal FIELDS lead;
DEFINE EVENT OVERWRITE crm_deal_version_moves ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };
DEFINE EVENT OVERWRITE crm_deal_into_an_open_stage ON TABLE crm_deal
    WHEN ($event = "CREATE" OR ($event = "UPDATE" AND $after.stage != $before.stage))
         AND $after.stage.archived = true
    THEN { THROW '{"code":"crm.stage_archived","field":"stage"}' };
DEFINE EVENT OVERWRITE crm_deal_stays_in_its_pipeline ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $after.stage != $before.stage
         AND $after.stage.pipeline != $before.stage.pipeline
    THEN { THROW '{"code":"crm.stage_other_pipeline","field":"stage"}' };
DEFINE EVENT OVERWRITE crm_deal_a_move_is_one_of_its_ways ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $before.state != NONE AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'won'], ['active', 'lost'], ['won', 'active'], ['lost', 'active']]
    THEN { THROW '{"code":"crm.deal_cannot_move","field":"state"}' };
DEFINE EVENT OVERWRITE crm_deal_lost_says_why ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $after.state = 'lost' AND $before.state != 'lost'
         AND $after.lost_reason = NONE
    THEN { THROW '{"code":"crm.reason_needed","field":"reason"}' };
DEFINE EVENT OVERWRITE crm_deal_a_closed_one_stays ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $before.state != NONE AND $before.state != 'active'
         AND $after.stage != $before.stage
    THEN { THROW '{"code":"crm.closed","field":"stage"}' };

DEFINE FIELD OVERWRITE deal ON crm_activity TYPE option<record<crm_deal>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE crm_activity_deal ON crm_activity FIELDS deal;
DEFINE EVENT OVERWRITE crm_activity_one_subject ON TABLE crm_activity
    WHEN $event = "CREATE"
         AND (($after.lead = NONE AND $after.deal = NONE)
              OR ($after.lead != NONE AND $after.deal != NONE))
    THEN { THROW '{"code":"crm.activity_subject"}' };

DEFINE TABLE OVERWRITE crm_whatsapp SCHEMAFULL;
DEFINE FIELD OVERWRITE open ON crm_whatsapp TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE public_url ON crm_whatsapp TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE phone_number_id ON crm_whatsapp TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 32;
DEFINE FIELD OVERWRITE version ON crm_whatsapp TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_whatsapp_version_moves ON TABLE crm_whatsapp
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_whatsapp_secret SCHEMAFULL;
DEFINE FIELD OVERWRITE sealed_token ON crm_whatsapp_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE sealed_app_secret ON crm_whatsapp_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE sealed_verify ON crm_whatsapp_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON crm_whatsapp_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON crm_whatsapp_secret TYPE datetime;

DEFINE TABLE OVERWRITE crm_whatsapp_thread SCHEMAFULL;
DEFINE FIELD OVERWRITE user_id ON crm_whatsapp_thread TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 128);
DEFINE FIELD OVERWRITE phone ON crm_whatsapp_thread TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) >= 7 AND string::len($value) <= 15);
DEFINE FIELD OVERWRITE profile_name ON crm_whatsapp_thread TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE lead ON crm_whatsapp_thread TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON crm_whatsapp_thread TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON crm_whatsapp_thread TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_whatsapp_thread_user ON crm_whatsapp_thread FIELDS user_id UNIQUE;
DEFINE INDEX OVERWRITE crm_whatsapp_thread_phone ON crm_whatsapp_thread FIELDS phone UNIQUE;
DEFINE EVENT OVERWRITE crm_whatsapp_thread_version_moves ON TABLE crm_whatsapp_thread
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_whatsapp_message SCHEMAFULL;
DEFINE FIELD OVERWRITE meta_id ON crm_whatsapp_message TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE thread ON crm_whatsapp_message TYPE record<crm_whatsapp_thread>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lead ON crm_whatsapp_message TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON crm_whatsapp_message TYPE string
    ASSERT $value IN ['text', 'other'];
DEFINE FIELD OVERWRITE body ON crm_whatsapp_message TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE arrived_at ON crm_whatsapp_message TYPE datetime;
DEFINE INDEX OVERWRITE crm_whatsapp_message_meta ON crm_whatsapp_message FIELDS meta_id UNIQUE;

DEFINE TABLE OVERWRITE crm_whatsapp_reply SCHEMAFULL;
DEFINE FIELD OVERWRITE meta_id ON crm_whatsapp_reply TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE thread ON crm_whatsapp_reply TYPE record<crm_whatsapp_thread>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lead ON crm_whatsapp_reply TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE body ON crm_whatsapp_reply TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE sent_at ON crm_whatsapp_reply TYPE datetime;
DEFINE FIELD OVERWRITE by ON crm_whatsapp_reply TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE crm_whatsapp_reply_meta ON crm_whatsapp_reply FIELDS meta_id UNIQUE;
DEFINE INDEX OVERWRITE crm_whatsapp_reply_thread ON crm_whatsapp_reply FIELDS thread;

DEFINE TABLE OVERWRITE crm_whatsapp_receipt SCHEMAFULL;
DEFINE FIELD OVERWRITE reply ON crm_whatsapp_receipt TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE state ON crm_whatsapp_receipt TYPE string
    ASSERT $value IN ['sent', 'delivered', 'read', 'failed'];
DEFINE FIELD OVERWRITE at ON crm_whatsapp_receipt TYPE datetime;
DEFINE INDEX OVERWRITE crm_whatsapp_receipt_reply ON crm_whatsapp_receipt FIELDS reply UNIQUE;

-- recompute
IF array::len(SELECT VALUE id FROM crm_pipeline WHERE name = 'crm.pipeline.sales' LIMIT 1) = 0 {
    CREATE crm_pipeline SET name = 'crm.pipeline.sales', position = 1;
};
LET $sales = (SELECT VALUE id FROM crm_pipeline WHERE name = 'crm.pipeline.sales' LIMIT 1)[0];
UPDATE crm_stage SET pipeline = $sales, version = version + 1 WHERE pipeline = NONE;
UPDATE crm_deal SET state = 'active', version = version + 1 WHERE state = NONE;

-- @@ manufacturing 5
DEFINE TABLE OVERWRITE mfg_centre SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON mfg_centre TYPE string
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 30;
DEFINE FIELD OVERWRITE code_key ON mfg_centre VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE mfg_centre_code ON mfg_centre FIELDS code_key UNIQUE;
DEFINE FIELD OVERWRITE name ON mfg_centre TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE rate ON mfg_centre TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE minutes_a_day ON mfg_centre TYPE option<int>
    ASSERT $value = NONE OR ($value > 0 AND $value <= 1440);
DEFINE FIELD OVERWRITE active ON mfg_centre TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON mfg_centre TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mfg_centre_version_moves ON TABLE mfg_centre
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };

DEFINE TABLE OVERWRITE mfg_bill SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON mfg_bill TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON mfg_bill TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE yields ON mfg_bill TYPE decimal DEFAULT 1dec ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE active ON mfg_bill TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE parts ON mfg_bill TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE parts.* ON mfg_bill TYPE object;
DEFINE FIELD OVERWRITE parts.*.product ON mfg_bill TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE parts.*.sku ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE parts.*.name ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE parts.*.qty ON mfg_bill TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE steps ON mfg_bill TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE steps.* ON mfg_bill TYPE object;
DEFINE FIELD OVERWRITE steps.*.name ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE steps.*.centre ON mfg_bill TYPE record<mfg_centre>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE steps.*.minutes ON mfg_bill TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE version ON mfg_bill TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE mfg_bill_product ON mfg_bill FIELDS product;
DEFINE EVENT OVERWRITE mfg_bill_makes_nothing_of_itself ON TABLE mfg_bill
    WHEN $event IN ["CREATE", "UPDATE"] AND $after.product IN $after.parts.*.product
    THEN { THROW '{"code":"manufacturing.made_of_itself","field":"product"}' };
DEFINE EVENT OVERWRITE mfg_bill_version_moves ON TABLE mfg_bill
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };

DEFINE TABLE OVERWRITE mfg_order SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON mfg_order TYPE string READONLY;
DEFINE INDEX OVERWRITE mfg_order_code ON mfg_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE bill ON mfg_order TYPE record<mfg_bill> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON mfg_order TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE sku ON mfg_order TYPE string READONLY;
DEFINE FIELD OVERWRITE qty ON mfg_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE planned_on ON mfg_order TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE shelf ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE note ON mfg_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE state ON mfg_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'confirmed', 'in_progress', 'completing', 'done', 'cancelled'];
DEFINE FIELD OVERWRITE copied_parts ON mfg_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE copied_parts.* ON mfg_order TYPE object;
DEFINE FIELD OVERWRITE copied_parts.*.sku ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_parts.*.name ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_parts.*.qty ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_steps ON mfg_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE copied_steps.* ON mfg_order TYPE object;
DEFINE FIELD OVERWRITE copied_steps.*.name ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_steps.*.centre ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_steps.*.centre_name ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_steps.*.rate ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_steps.*.minutes ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_steps.*.state ON mfg_order TYPE string DEFAULT 'planned'
    ASSERT $value IN ['planned', 'started', 'done', 'skipped'];
DEFINE FIELD OVERWRITE copied_steps.*.taken ON mfg_order TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE copied_steps.*.by ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE copied_steps.*.started_at ON mfg_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE copied_steps.*.done_at ON mfg_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE scrap ON mfg_order TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE produced ON mfg_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE operator ON mfg_order TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE team ON mfg_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE lot ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE materials ON mfg_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE conversion ON mfg_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE done_at ON mfg_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE done_on ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON mfg_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON mfg_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE mfg_order_state ON mfg_order FIELDS state, planned_on;
DEFINE EVENT OVERWRITE mfg_order_a_move_is_one_of_its_ways ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'confirmed'], ['confirmed', 'in_progress'],
             ['in_progress', 'completing'], ['completing', 'done'], ['completing', 'in_progress'],
             ['draft', 'cancelled'], ['confirmed', 'cancelled'], ['in_progress', 'cancelled']]
    THEN { THROW '{"code":"manufacturing.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE mfg_order_copy_is_kept ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $before.state != 'draft'
         AND ($after.copied_parts != $before.copied_parts
              OR array::map($after.copied_steps, |$s| [$s.name, $s.centre, $s.rate, $s.minutes])
                 != array::map($before.copied_steps, |$s| [$s.name, $s.centre, $s.rate, $s.minutes]))
    THEN { THROW '{"code":"manufacturing.copy_kept","field":"state"}' };
DEFINE EVENT OVERWRITE mfg_order_done_is_final ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $before.state IN ['done', 'cancelled']
    THEN { THROW '{"code":"manufacturing.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE mfg_order_version_moves ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };
DEFINE EVENT OVERWRITE mfg_order_is_never_deleted ON TABLE mfg_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.kept"}' };

DEFINE FIELD OVERWRITE open_run ON mfg_centre TYPE option<record<mfg_run>>;
DEFINE FIELD OVERWRITE equipment ON mfg_centre TYPE array<string> DEFAULT []
    ASSERT array::len(array::distinct($value)) = array::len($value);
DEFINE FIELD OVERWRITE runs_good ON mfg_order TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE runs_scrap ON mfg_order TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;

DEFINE TABLE OVERWRITE mfg_reason SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON mfg_reason TYPE string READONLY
    ASSERT $value IN ['downtime', 'scrap'];
DEFINE FIELD OVERWRITE name ON mfg_reason TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE mfg_reason_name ON mfg_reason FIELDS kind, name UNIQUE;
DEFINE FIELD OVERWRITE archived ON mfg_reason TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE position ON mfg_reason TYPE int DEFAULT 100;
DEFINE EVENT OVERWRITE mfg_reason_is_kept ON TABLE mfg_reason
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.kept"}' };

DEFINE TABLE OVERWRITE mfg_run SCHEMAFULL;
DEFINE FIELD OVERWRITE of_order ON mfg_run TYPE record<mfg_order> READONLY;
DEFINE FIELD OVERWRITE centre ON mfg_run TYPE record<mfg_centre> READONLY;
DEFINE FIELD OVERWRITE started_at ON mfg_run TYPE datetime READONLY;
DEFINE FIELD OVERWRITE stopped_at ON mfg_run TYPE option<datetime>;
DEFINE FIELD OVERWRITE stopped_ns ON mfg_run TYPE option<int> VALUE fn::at_ns(stopped_at);
DEFINE FIELD OVERWRITE good ON mfg_run TYPE option<decimal> ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE scrap ON mfg_run TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE scrap.* ON mfg_run TYPE object;
DEFINE FIELD OVERWRITE scrap.*.reason ON mfg_run TYPE record<mfg_reason>;
DEFINE FIELD OVERWRITE scrap.*.qty ON mfg_run TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE by ON mfg_run TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE version ON mfg_run TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE mfg_run_centre ON mfg_run FIELDS centre, started_at;
DEFINE INDEX OVERWRITE mfg_run_stopped ON mfg_run FIELDS stopped_ns;
DEFINE EVENT OVERWRITE mfg_run_stopped_is_final ON TABLE mfg_run
    WHEN $event = "UPDATE" AND $before.stopped_at != NONE AND $before.stopped_ns != NONE
    THEN { THROW '{"code":"manufacturing.run_stopped","field":"state"}' };
DEFINE EVENT OVERWRITE mfg_run_is_kept ON TABLE mfg_run
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.kept"}' };

DEFINE TABLE OVERWRITE mfg_state SCHEMAFULL;
DEFINE FIELD OVERWRITE centre ON mfg_state TYPE record<mfg_centre> READONLY;
DEFINE FIELD OVERWRITE state ON mfg_state TYPE string READONLY
    ASSERT $value IN ['running', 'idle', 'down'];
DEFINE FIELD OVERWRITE reason ON mfg_state TYPE option<record<mfg_reason>> READONLY;
DEFINE FIELD OVERWRITE at ON mfg_state TYPE datetime READONLY;
DEFINE FIELD OVERWRITE at_ns ON mfg_state TYPE int VALUE fn::at_ns(at);
DEFINE FIELD OVERWRITE by ON mfg_state TYPE record<app_user> READONLY;
DEFINE INDEX OVERWRITE mfg_state_centre ON mfg_state FIELDS centre, at_ns;
DEFINE EVENT OVERWRITE mfg_state_down_has_a_reason ON TABLE mfg_state
    WHEN $event = "CREATE" AND $after.state = 'down' AND $after.reason = NONE
    THEN { THROW '{"code":"manufacturing.reason_needed","field":"reason"}' };
DEFINE EVENT OVERWRITE mfg_state_is_append_only ON TABLE mfg_state
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.at_ns != NONE)
    THEN { THROW '{"code":"manufacturing.log_kept"}' };

DEFINE TABLE OVERWRITE mfg_plan SCHEMAFULL;
DEFINE FIELD OVERWRITE product ON mfg_plan TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE safety ON mfg_plan TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE multiple ON mfg_plan TYPE decimal DEFAULT 1dec ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE source ON mfg_plan TYPE option<string>
    ASSERT $value = NONE OR $value IN ['make', 'buy'];
DEFINE FIELD OVERWRITE version ON mfg_plan TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE mfg_batch_procedure SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON mfg_batch_procedure TYPE string
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE INDEX OVERWRITE mfg_batch_procedure_code ON mfg_batch_procedure FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE name ON mfg_batch_procedure TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE state ON mfg_batch_procedure TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'released'];
DEFINE FIELD OVERWRITE version ON mfg_batch_procedure TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mfg_batch_procedure_version_moves ON TABLE mfg_batch_procedure
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };
DEFINE EVENT OVERWRITE mfg_batch_procedure_releases_once ON TABLE mfg_batch_procedure
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF $before.state != 'draft' OR $after.state != 'released' {
            THROW '{"code":"manufacturing.procedure_released","field":"state"}'
        };
        LET $steps = array::len(SELECT VALUE id FROM mfg_batch_procedure_step WHERE procedure = $after.id);
        IF $steps = 0 {
            THROW '{"code":"manufacturing.no_steps"}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_procedure_is_kept ON TABLE mfg_batch_procedure
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.batch_kept"}' };

DEFINE TABLE OVERWRITE mfg_batch_procedure_step SCHEMAFULL;
DEFINE FIELD OVERWRITE procedure ON mfg_batch_procedure_step TYPE record<mfg_batch_procedure> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON mfg_batch_procedure_step TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 40;
DEFINE INDEX OVERWRITE mfg_batch_procedure_step_once ON mfg_batch_procedure_step FIELDS procedure, number UNIQUE;
DEFINE FIELD OVERWRITE instruction ON mfg_batch_procedure_step TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE required ON mfg_batch_procedure_step TYPE bool READONLY;
DEFINE FIELD OVERWRITE min_value ON mfg_batch_procedure_step TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE max_value ON mfg_batch_procedure_step TYPE option<decimal> READONLY;
DEFINE EVENT OVERWRITE mfg_batch_procedure_step_only_on_a_draft ON TABLE mfg_batch_procedure_step
    WHEN $event = "CREATE"
    THEN {
        LET $procedure = $after.procedure;
        LET $state = (SELECT VALUE state FROM mfg_batch_procedure WHERE id = $procedure)[0];
        IF $state != 'draft' {
            THROW '{"code":"manufacturing.procedure_released","field":"procedure"}'
        };
        IF $after.min_value != NONE AND $after.max_value != NONE AND $after.min_value > $after.max_value {
            THROW '{"code":"manufacturing.bad_limits","field":"minValue"}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_procedure_step_is_kept ON TABLE mfg_batch_procedure_step
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.batch_kept"}' };
DEFINE EVENT OVERWRITE mfg_batch_procedure_step_freezes ON TABLE mfg_batch_procedure_step
    WHEN $event = "UPDATE"
    THEN {
        LET $procedure = $before.procedure;
        LET $state = (SELECT VALUE state FROM mfg_batch_procedure WHERE id = $procedure)[0];
        IF $state != 'draft' {
            THROW '{"code":"manufacturing.procedure_released"}'
        };
    };

DEFINE TABLE OVERWRITE mfg_batch SCHEMAFULL;
DEFINE FIELD OVERWRITE of_order ON mfg_batch TYPE record<mfg_order> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE procedure ON mfg_batch TYPE record<mfg_batch_procedure> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE procedure_code ON mfg_batch TYPE string READONLY;
DEFINE FIELD OVERWRITE procedure_version ON mfg_batch TYPE int READONLY;
DEFINE FIELD OVERWRITE state ON mfg_batch TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'done'];
DEFINE FIELD OVERWRITE opened_by ON mfg_batch TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON mfg_batch TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON mfg_batch TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE mfg_batch_order ON mfg_batch FIELDS of_order, state;
DEFINE EVENT OVERWRITE mfg_batch_version_moves ON TABLE mfg_batch
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };
DEFINE EVENT OVERWRITE mfg_batch_only_from_a_released_procedure ON TABLE mfg_batch
    WHEN $event = "CREATE"
    THEN {
        LET $procedure = $after.procedure;
        LET $state = (SELECT VALUE state FROM mfg_batch_procedure WHERE id = $procedure)[0];
        IF $state != 'released' {
            THROW '{"code":"manufacturing.procedure_not_released","field":"procedure"}'
        };
        LET $order = $after.of_order;
        LET $order_state = (SELECT VALUE state FROM mfg_order WHERE id = $order)[0];
        IF $order_state = NONE {
            THROW '{"code":"manufacturing.no_such_order","field":"order"}'
        };
        IF $order_state = 'cancelled' {
            THROW '{"code":"manufacturing.order_cancelled","field":"order"}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_finishes_once ON TABLE mfg_batch
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        IF $before.state != 'open' OR $after.state != 'done' {
            THROW '{"code":"manufacturing.batch_done","field":"state"}'
        };
        LET $left = array::len(SELECT VALUE id FROM mfg_batch_step
            WHERE batch = $after.id AND required = true AND value = NONE);
        IF $left > 0 {
            THROW '{"code":"manufacturing.steps_open","field":"step"}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_is_kept ON TABLE mfg_batch
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.batch_kept"}' };

DEFINE TABLE OVERWRITE mfg_batch_step SCHEMAFULL;
DEFINE FIELD OVERWRITE batch ON mfg_batch_step TYPE record<mfg_batch> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON mfg_batch_step TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 40;
DEFINE INDEX OVERWRITE mfg_batch_step_once ON mfg_batch_step FIELDS batch, number UNIQUE;
DEFINE FIELD OVERWRITE instruction ON mfg_batch_step TYPE string READONLY;
DEFINE FIELD OVERWRITE required ON mfg_batch_step TYPE bool READONLY;
DEFINE FIELD OVERWRITE min_value ON mfg_batch_step TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE max_value ON mfg_batch_step TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE value ON mfg_batch_step TYPE option<decimal>;
DEFINE FIELD OVERWRITE out_of_spec ON mfg_batch_step TYPE option<bool>;
DEFINE FIELD OVERWRITE recorded_by ON mfg_batch_step TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE verified ON mfg_batch_step TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE verified_by ON mfg_batch_step TYPE option<record<app_user>>;
DEFINE EVENT OVERWRITE mfg_batch_step_is_judged ON TABLE mfg_batch_step
    WHEN $event = "UPDATE" AND $after.value != NONE AND $before.verified = false
    THEN {
        LET $oos = ($after.min_value != NONE AND $after.value < $after.min_value)
                OR ($after.max_value != NONE AND $after.value > $after.max_value);
        IF $after.out_of_spec != $oos {
            THROW '{"code":"manufacturing.verdict_is_the_server_s","field":"value"}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_step_verified_by_somebody_else ON TABLE mfg_batch_step
    WHEN $event = "UPDATE" AND $after.verified = true AND $before.verified = false
    THEN {
        IF $after.value = NONE OR $after.recorded_by = NONE OR $after.verified_by = NONE
           OR $after.verified_by = $after.recorded_by {
            THROW '{"code":"manufacturing.own_step","field":"step"}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_step_is_kept ON TABLE mfg_batch_step
    WHEN ($event = "UPDATE" AND $before.verified = true) OR $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.step_kept"}' };

-- recompute
UPDATE mfg_state WHERE at_ns = NONE;
UPDATE mfg_run WHERE stopped_at != NONE AND stopped_ns = NONE;

-- @@ repair 1
DEFINE TABLE OVERWRITE repair_order SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON repair_order TYPE string READONLY;
DEFINE INDEX OVERWRITE repair_order_code ON repair_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE product ON repair_order TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sku ON repair_order TYPE string READONLY;
DEFINE FIELD OVERWRITE lot ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE partner ON repair_order TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE priority ON repair_order TYPE int DEFAULT 1
    ASSERT $value >= 0 AND $value <= 3;
DEFINE FIELD OVERWRITE reference ON repair_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 100;
DEFINE FIELD OVERWRITE description ON repair_order TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE planned_at ON repair_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE shelf ON repair_order TYPE string;
DEFINE FIELD OVERWRITE state ON repair_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'confirmed', 'under_repair', 'repairing', 'repaired', 'cancelled'];
DEFINE FIELD OVERWRITE fitted ON repair_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE fitted.* ON repair_order TYPE object;
DEFINE FIELD OVERWRITE fitted.*.kind ON repair_order TYPE string ASSERT $value IN ['part', 'labour'];
DEFINE FIELD OVERWRITE fitted.*.sku ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE fitted.*.lot ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE fitted.*.name ON repair_order TYPE string;
DEFINE FIELD OVERWRITE fitted.*.qty ON repair_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE fitted.*.price ON repair_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE fitted.*.vat ON repair_order TYPE string;
DEFINE FIELD OVERWRITE fitted.*.rate ON repair_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE fitted.*.chargeable ON repair_order TYPE bool;
DEFINE FIELD OVERWRITE parts_cost ON repair_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE repaired_at ON repair_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE repaired_on ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE reason ON repair_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE invoice ON repair_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON repair_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE opened_by ON repair_order TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE version ON repair_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE repair_order_lot ON repair_order FIELDS sku, lot;
DEFINE EVENT OVERWRITE repair_order_a_move_is_one_of_its_ways ON TABLE repair_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'confirmed'], ['confirmed', 'under_repair'],
             ['under_repair', 'repairing'], ['repairing', 'repaired'], ['repairing', 'under_repair'],
             ['draft', 'cancelled'], ['confirmed', 'cancelled'], ['under_repair', 'cancelled']]
    THEN { THROW '{"code":"repair.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE repair_order_repaired_is_final ON TABLE repair_order
    WHEN $event = "UPDATE" AND $before.state IN ['repaired', 'cancelled']
         AND ($after.state != $before.state OR $after.fitted != $before.fitted
              OR $after.description != $before.description OR $after.shelf != $before.shelf
              OR $after.lot != $before.lot OR $after.partner != $before.partner
              OR ($before.invoice != NONE AND $after.invoice != $before.invoice))
    THEN { THROW '{"code":"repair.repaired","field":"state"}' };
DEFINE EVENT OVERWRITE repair_order_lines_while_open ON TABLE repair_order
    WHEN $event = "UPDATE" AND $after.fitted != $before.fitted
         AND $before.state NOTINSIDE ['draft', 'confirmed', 'under_repair']
    THEN { THROW '{"code":"repair.not_open","field":"fitted"}' };
DEFINE EVENT OVERWRITE repair_order_version_moves ON TABLE repair_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"repair.stale","field":"version"}' };
DEFINE EVENT OVERWRITE repair_order_is_never_deleted ON TABLE repair_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"repair.kept"}' };

-- @@ work_orders 1
DEFINE TABLE OVERWRITE work_order SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON work_order TYPE string READONLY;
DEFINE INDEX OVERWRITE work_order_code ON work_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE title ON work_order TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE kind ON work_order TYPE string
    ASSERT $value IN ['general', 'test', 'calibration', 'inspection'];
DEFINE FIELD OVERWRITE priority ON work_order TYPE string DEFAULT 'normal'
    ASSERT $value IN ['low', 'normal', 'high', 'urgent'];
DEFINE FIELD OVERWRITE due_on ON work_order TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE description ON work_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE people ON work_order TYPE array<record<app_user>> DEFAULT []
    ASSERT array::len($value) <= 20 AND array::len(array::distinct($value)) = array::len($value);
DEFINE FIELD OVERWRITE instrument ON work_order TYPE option<string>;
DEFINE FIELD OVERWRITE state ON work_order TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'in_progress', 'waiting', 'closed', 'cancelled'];
DEFINE FIELD OVERWRITE asked_by ON work_order TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE asked_note ON work_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE closed_by ON work_order TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE reason ON work_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE started_at ON work_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE asked_at ON work_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE closed_at ON work_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE cancelled_at ON work_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_by ON work_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON work_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON work_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE work_order_state ON work_order FIELDS state, due_on;
DEFINE INDEX OVERWRITE work_order_people ON work_order FIELDS people;

DEFINE EVENT OVERWRITE work_order_a_move_is_one_of_its_ways ON TABLE work_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['open', 'in_progress'], ['in_progress', 'waiting'],
             ['waiting', 'in_progress'], ['waiting', 'closed'],
             ['open', 'cancelled'], ['in_progress', 'cancelled'], ['waiting', 'cancelled']]
    THEN { THROW '{"code":"work_orders.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE work_order_closed_is_final ON TABLE work_order
    WHEN $event = "UPDATE" AND $before.state IN ['closed', 'cancelled']
    THEN { THROW '{"code":"work_orders.final","field":"state"}' };
DEFINE EVENT OVERWRITE work_order_closed_by_another ON TABLE work_order
    WHEN $event = "UPDATE" AND $after.state = 'closed'
         AND ($after.closed_by = NONE OR $after.closed_by = $after.asked_by)
    THEN { THROW '{"code":"work_orders.needs_another","field":"state"}' };
DEFINE EVENT OVERWRITE work_order_version_moves ON TABLE work_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"work_orders.stale","field":"version"}' };
DEFINE EVENT OVERWRITE work_order_is_never_deleted ON TABLE work_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"work_orders.kept"}' };

-- @@ teams 1
DEFINE TABLE OVERWRITE team SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON team TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE name_key ON team VALUE string::lowercase(string::trim(name));
DEFINE INDEX OVERWRITE team_name ON team FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE lead ON team TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE members ON team TYPE array<record<app_user>> DEFAULT []
    ASSERT array::len($value) <= 200 AND array::len(array::distinct($value)) = array::len($value);
DEFINE FIELD OVERWRITE active ON team TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_at ON team TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON team TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE team_version_moves ON TABLE team
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"teams.stale","field":"version"}' };
DEFINE EVENT OVERWRITE team_is_kept ON TABLE team
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"teams.kept"}' };

-- @@ company_events 1
DEFINE TABLE OVERWRITE event SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON event TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE starts_at ON event TYPE datetime;
DEFINE FIELD OVERWRITE ends_at ON event TYPE datetime;
DEFINE FIELD OVERWRITE all_day ON event TYPE bool DEFAULT false;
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
DEFINE FIELD OVERWRITE state ON event TYPE string DEFAULT 'planned'
    ASSERT $value IN ['planned', 'done', 'cancelled'];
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
         AND [$before.state, $after.state] NOTINSIDE [['planned', 'done'], ['planned', 'cancelled']]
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

DEFINE TABLE OVERWRITE event_answer SCHEMAFULL;
DEFINE FIELD OVERWRITE event ON event_answer TYPE record<event> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON event_answer TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE coming ON event_answer TYPE bool;
DEFINE FIELD OVERWRITE at ON event_answer TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE INDEX OVERWRITE event_answer_once ON event_answer FIELDS event, person UNIQUE;

-- @@ attendance 2
DEFINE TABLE OVERWRITE attendance_turn SCHEMAFULL;
DEFINE FIELD OVERWRITE turns ON attendance_turn TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE attendance_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE working_days ON attendance_settings TYPE array<int> DEFAULT [1, 2, 3, 4, 5]
    ASSERT array::len($value) > 0;
DEFINE FIELD OVERWRITE holidays ON attendance_settings TYPE array<string> DEFAULT [];

DEFINE TABLE OVERWRITE leave_request SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON leave_request TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE kind ON leave_request TYPE string READONLY
    ASSERT $value IN ['annual', 'sick', 'unpaid', 'other'];
DEFINE FIELD OVERWRITE from_day ON leave_request TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE to_day ON leave_request TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE half_first ON leave_request TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE half_last ON leave_request TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE days ON leave_request TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE note ON leave_request TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE delegate ON leave_request TYPE option<record<app_user>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE delegation ON leave_request TYPE option<record<approval_delegation>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE state ON leave_request TYPE string DEFAULT 'asked'
    ASSERT $value IN ['asked', 'approved', 'refused', 'withdrawn'];
DEFINE FIELD OVERWRITE reason ON leave_request TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE decided_by ON leave_request TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE decided_at ON leave_request TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON leave_request TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON leave_request TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE leave_request_of ON leave_request FIELDS person, from_day;
DEFINE EVENT OVERWRITE leave_request_ends_after_it_starts ON TABLE leave_request
    WHEN $event = "CREATE" AND $after.to_day < $after.from_day
    THEN { THROW '{"code":"attendance.ends_before_it_starts","field":"to"}' };
DEFINE EVENT OVERWRITE leave_request_decided_once ON TABLE leave_request
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['asked', 'approved'], ['asked', 'refused'], ['asked', 'withdrawn'], ['approved', 'withdrawn']]
    THEN { THROW '{"code":"attendance.decided","field":"state"}' };
DEFINE EVENT OVERWRITE leave_request_shortens_only_before_its_end ON TABLE leave_request
    WHEN $event = "UPDATE" AND ($after.to_day != $before.to_day OR $after.days != $before.days)
    THEN {
        IF $after.to_day = $before.to_day {
            THROW '{"code":"attendance.not_shorter","field":"to"}'
        };
        IF $before.state != "approved" OR $after.state != "approved" {
            THROW '{"code":"attendance.not_approved","field":"state"}'
        };
        IF $after.to_day >= $before.to_day {
            THROW '{"code":"attendance.not_shorter","field":"to"}'
        };
        IF $after.to_day < $after.from_day {
            THROW '{"code":"attendance.ends_before_it_starts","field":"to"}'
        };
        IF $after.days >= $before.days OR $after.days <= 0dec {
            THROW '{"code":"attendance.not_shorter","field":"to"}'
        };
    };
DEFINE EVENT OVERWRITE leave_request_version_moves ON TABLE leave_request
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"attendance.stale","field":"version"}' };
DEFINE EVENT OVERWRITE leave_request_is_kept ON TABLE leave_request
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"attendance.kept"}' };

DEFINE TABLE OVERWRITE leave_balance SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON leave_balance TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE year ON leave_balance TYPE int READONLY ASSERT $value >= 2000 AND $value <= 2100;
DEFINE FIELD OVERWRITE days ON leave_balance TYPE decimal ASSERT $value >= 0dec AND $value <= 366dec;

DEFINE TABLE OVERWRITE shift SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON shift TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON shift VALUE string::lowercase(string::trim(name));
DEFINE INDEX OVERWRITE shift_name ON shift FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE starts ON shift TYPE string ASSERT string::matches($value, '^[0-2][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE ends ON shift TYPE string ASSERT string::matches($value, '^[0-2][0-9]:[0-5][0-9]$');
DEFINE FIELD OVERWRITE active ON shift TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON shift TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE roster SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON roster TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE day ON roster TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE shift ON roster TYPE record<shift> ASSERT record::exists($value);
DEFINE FIELD OVERWRITE by ON roster TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON roster TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE roster_day ON roster FIELDS day, shift;

DEFINE TABLE OVERWRITE handover SCHEMAFULL;
DEFINE FIELD OVERWRITE shift ON handover TYPE record<shift> READONLY ASSERT record::exists($value);
DEFINE FIELD OVERWRITE day ON handover TYPE string READONLY;
DEFINE FIELD OVERWRITE note ON handover TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE by ON handover TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON handover TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE acknowledged_by ON handover TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE acknowledged_at ON handover TYPE option<datetime>;
DEFINE INDEX OVERWRITE handover_at ON handover FIELDS at;
DEFINE EVENT OVERWRITE handover_acknowledged_once ON TABLE handover
    WHEN $event = "UPDATE" AND $before.acknowledged_by != NONE
    THEN { THROW '{"code":"attendance.acknowledged","field":"id"}' };

DEFINE TABLE OVERWRITE clock_line SCHEMAFULL;
DEFINE FIELD OVERWRITE person ON clock_line TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE kind ON clock_line TYPE string READONLY
    ASSERT $value IN ['in', 'break', 'back', 'out'];
DEFINE FIELD OVERWRITE at ON clock_line TYPE datetime READONLY;
DEFINE FIELD OVERWRITE at_ns ON clock_line TYPE int VALUE fn::at_ns(at);
DEFINE FIELD OVERWRITE day ON clock_line TYPE string READONLY;
DEFINE FIELD OVERWRITE by ON clock_line TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE corrects ON clock_line TYPE option<record<clock_line>> READONLY;
DEFINE INDEX OVERWRITE clock_line_corrected_once ON clock_line FIELDS corrects UNIQUE;
DEFINE FIELD OVERWRITE reason ON clock_line TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE INDEX OVERWRITE clock_line_of ON clock_line FIELDS person, at_ns;
DEFINE EVENT OVERWRITE clock_line_is_kept ON TABLE clock_line
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.at_ns != NONE)
    THEN { THROW '{"code":"attendance.line_is_kept"}' };

-- recompute
UPDATE clock_line WHERE at_ns = NONE;

-- @@ expense 1
DEFINE TABLE OVERWRITE expense_category SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON expense_category TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE expense_category_name ON expense_category FIELDS name UNIQUE;
DEFINE FIELD OVERWRITE account ON expense_category TYPE string DEFAULT '770'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE position ON expense_category TYPE int DEFAULT 100;
DEFINE FIELD OVERWRITE archived ON expense_category TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON expense_category TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE expense_category_version_moves ON TABLE expense_category
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };
DEFINE EVENT OVERWRITE expense_category_is_kept ON TABLE expense_category
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"expense.category_kept"}' };

DEFINE TABLE OVERWRITE expense_claim SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON expense_claim TYPE string READONLY;
DEFINE INDEX OVERWRITE expense_claim_code ON expense_claim FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE person ON expense_claim TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE title ON expense_claim TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE period ON expense_claim TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE currency ON expense_claim TYPE string READONLY;
DEFINE FIELD OVERWRITE state ON expense_claim TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'submitted', 'approved', 'paid'];
DEFINE FIELD OVERWRITE asked ON expense_claim TYPE option<decimal>;
DEFINE FIELD OVERWRITE submitted_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE reason ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE refused_by ON expense_claim TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE refused_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE approved_by ON expense_claim TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE approved_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE approved_on ON expense_claim TYPE option<string>;
DEFINE FIELD OVERWRITE paid_by ON expense_claim TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE paid_at ON expense_claim TYPE option<datetime>;
DEFINE FIELD OVERWRITE paid_on ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE paid_from ON expense_claim TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE created_at ON expense_claim TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON expense_claim TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE expense_claim_person ON expense_claim FIELDS person, state;
DEFINE INDEX OVERWRITE expense_claim_state ON expense_claim FIELDS state;

DEFINE EVENT OVERWRITE expense_claim_a_move_is_one_of_its_ways ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'submitted'], ['submitted', 'draft'],
             ['submitted', 'approved'], ['approved', 'paid']]
    THEN { THROW '{"code":"expense.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE expense_claim_paid_is_final ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $before.state = 'paid'
    THEN { THROW '{"code":"expense.final","field":"state"}' };
DEFINE EVENT OVERWRITE expense_claim_approved_by_another ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $after.state = 'approved' AND $before.state = 'submitted'
         AND ($after.approved_by = NONE OR $after.approved_by = $after.person)
    THEN { THROW '{"code":"expense.needs_another","field":"state"}' };
DEFINE EVENT OVERWRITE expense_claim_only_a_draft_changes ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $before.state != 'draft'
         AND ($after.title != $before.title OR $after.period != $before.period)
    THEN { THROW '{"code":"expense.not_a_draft","field":"state"}' };
DEFINE EVENT OVERWRITE expense_claim_version_moves ON TABLE expense_claim
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"expense.stale","field":"version"}' };
DEFINE EVENT OVERWRITE expense_claim_is_never_deleted ON TABLE expense_claim
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"expense.kept"}' };

DEFINE TABLE OVERWRITE expense_line SCHEMAFULL;
DEFINE FIELD OVERWRITE claim ON expense_line TYPE record<expense_claim> READONLY;
DEFINE FIELD OVERWRITE day ON expense_line TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE category ON expense_line TYPE record<expense_category>;
DEFINE FIELD OVERWRITE gross ON expense_line TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE vat_code ON expense_line TYPE option<string>;
DEFINE FIELD OVERWRITE vat_rate ON expense_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat ON expense_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE net ON expense_line TYPE decimal;
DEFINE FIELD OVERWRITE note ON expense_line TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE file ON expense_line TYPE option<string>;
DEFINE FIELD OVERWRITE file_name ON expense_line TYPE option<string>;
DEFINE FIELD OVERWRITE read ON expense_line TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON expense_line TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE expense_line_claim ON expense_line FIELDS claim, day;
DEFINE EVENT OVERWRITE expense_line_adds_up ON TABLE expense_line
    WHEN $event != "DELETE" AND $after.net + $after.vat != $after.gross
    THEN { THROW '{"code":"expense.does_not_add_up","field":"gross"}' };
DEFINE EVENT OVERWRITE expense_line_only_on_a_draft ON TABLE expense_line
    WHEN (IF $event = "DELETE" THEN $before.claim.state ELSE $after.claim.state END) != 'draft'
    THEN { THROW '{"code":"expense.not_a_draft","field":"state"}' };

-- @@ assets 1
DEFINE TABLE OVERWRITE asset_category SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON asset_category TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE asset_category_name ON asset_category FIELDS name UNIQUE;
DEFINE FIELD OVERWRITE asset_account ON asset_category TYPE string DEFAULT '255'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE depreciation_account ON asset_category TYPE string DEFAULT '257'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE expense_account ON asset_category TYPE string DEFAULT '770'
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE position ON asset_category TYPE int DEFAULT 100;
DEFINE FIELD OVERWRITE archived ON asset_category TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON asset_category TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE asset_category_version_moves ON TABLE asset_category
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"assets.stale","field":"version"}' };
DEFINE EVENT OVERWRITE asset_category_is_kept ON TABLE asset_category
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"assets.category_kept"}' };

DEFINE TABLE OVERWRITE fixed_asset SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON fixed_asset TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE code_key ON fixed_asset VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE fixed_asset_code ON fixed_asset FIELDS code_key UNIQUE;
DEFINE FIELD OVERWRITE name ON fixed_asset TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE category ON fixed_asset TYPE record<asset_category>;
DEFINE FIELD OVERWRITE acquired_on ON fixed_asset TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE cost ON fixed_asset TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE salvage ON fixed_asset TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE life_months ON fixed_asset TYPE int
    ASSERT $value > 0 AND $value <= 1200;
DEFINE FIELD OVERWRITE state ON fixed_asset TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'in_repair', 'retired'];
DEFINE FIELD OVERWRITE retired_on ON fixed_asset TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE holder ON fixed_asset TYPE option<string>;
DEFINE FIELD OVERWRITE note ON fixed_asset TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE created_by ON fixed_asset TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON fixed_asset TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON fixed_asset TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE fixed_asset_state ON fixed_asset FIELDS state;

DEFINE EVENT OVERWRITE fixed_asset_salvage_below_cost ON TABLE fixed_asset
    WHEN $event != "DELETE" AND $after.salvage >= $after.cost
    THEN { THROW '{"code":"assets.salvage_below_cost","field":"salvage"}' };
DEFINE EVENT OVERWRITE fixed_asset_a_move_is_one_of_its_ways ON TABLE fixed_asset
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'in_repair'], ['in_repair', 'active'],
             ['active', 'retired'], ['in_repair', 'retired']]
    THEN { THROW '{"code":"assets.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE fixed_asset_retired_is_final ON TABLE fixed_asset
    WHEN $event = "UPDATE" AND $before.state = 'retired'
    THEN { THROW '{"code":"assets.final","field":"state"}' };
DEFINE EVENT OVERWRITE fixed_asset_plan_kept_once_posted ON TABLE fixed_asset
    WHEN $event = "UPDATE"
         AND ($after.cost != $before.cost OR $after.salvage != $before.salvage
              OR $after.life_months != $before.life_months
              OR $after.acquired_on != $before.acquired_on
              OR $after.category != $before.category)
         AND array::len(SELECT VALUE id FROM asset_depreciation WHERE asset = $after.id LIMIT 1) > 0
    THEN { THROW '{"code":"assets.posted_already","field":"cost"}' };
DEFINE EVENT OVERWRITE fixed_asset_version_moves ON TABLE fixed_asset
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"assets.stale","field":"version"}' };
DEFINE EVENT OVERWRITE fixed_asset_is_never_deleted ON TABLE fixed_asset
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"assets.kept"}' };

DEFINE TABLE OVERWRITE asset_custody SCHEMAFULL;
DEFINE FIELD OVERWRITE asset ON asset_custody TYPE record<fixed_asset> READONLY;
DEFINE FIELD OVERWRITE employee ON asset_custody TYPE string READONLY;
DEFINE FIELD OVERWRITE from_day ON asset_custody TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE until_day ON asset_custody TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON asset_custody TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE by ON asset_custody TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON asset_custody TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE asset_custody_asset ON asset_custody FIELDS asset, from_day;
DEFINE EVENT OVERWRITE asset_custody_ends_after_it_starts ON TABLE asset_custody
    WHEN $event != "DELETE" AND $after.until_day != NONE AND $after.until_day < $after.from_day
    THEN { THROW '{"code":"assets.back_before_given","field":"day"}' };
DEFINE EVENT OVERWRITE asset_custody_ends_once ON TABLE asset_custody
    WHEN $event = "UPDATE" AND $before.until_day != NONE
    THEN { THROW '{"code":"assets.ended","field":"day"}' };
DEFINE EVENT OVERWRITE asset_custody_is_kept ON TABLE asset_custody
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"assets.kept"}' };

DEFINE TABLE OVERWRITE asset_depreciation SCHEMAFULL;
DEFINE FIELD OVERWRITE asset ON asset_depreciation TYPE record<fixed_asset> READONLY;
DEFINE FIELD OVERWRITE month ON asset_depreciation TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE amount ON asset_depreciation TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE at ON asset_depreciation TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE asset_depreciation_once ON asset_depreciation FIELDS asset, month UNIQUE;
DEFINE EVENT OVERWRITE asset_depreciation_is_kept ON TABLE asset_depreciation
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"assets.posted_kept"}' };

-- @@ vehicles 1
DEFINE TABLE OVERWRITE vehicle SCHEMAFULL;
DEFINE FIELD OVERWRITE plate ON vehicle TYPE string
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 20;
DEFINE FIELD OVERWRITE plate_key ON vehicle VALUE fn::fold_key(string::replace(plate, ' ', ''));
DEFINE INDEX OVERWRITE vehicle_plate ON vehicle FIELDS plate_key UNIQUE;
DEFINE FIELD OVERWRITE make ON vehicle TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE model ON vehicle TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE year ON vehicle TYPE int ASSERT $value >= 1900 AND $value <= 2100;
DEFINE FIELD OVERWRITE state ON vehicle TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'in_service', 'retired'];
DEFINE FIELD OVERWRITE driver ON vehicle TYPE option<string>;
DEFINE FIELD OVERWRITE asset ON vehicle TYPE option<string>;
DEFINE FIELD OVERWRITE manager ON vehicle TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE odometer ON vehicle TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE next_inspection ON vehicle TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON vehicle TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE created_by ON vehicle TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON vehicle TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON vehicle TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE vehicle_state ON vehicle FIELDS state, next_inspection;

DEFINE EVENT OVERWRITE vehicle_odometer_never_goes_back ON TABLE vehicle
    WHEN $event = "UPDATE" AND $after.odometer < $before.odometer
    THEN { THROW '{"code":"vehicles.odometer_back","field":"odometer"}' };
DEFINE EVENT OVERWRITE vehicle_a_move_is_one_of_its_ways ON TABLE vehicle
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'in_service'], ['in_service', 'active'],
             ['active', 'retired'], ['in_service', 'retired']]
    THEN { THROW '{"code":"vehicles.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE vehicle_retired_is_final ON TABLE vehicle
    WHEN $event = "UPDATE" AND $before.state = 'retired'
    THEN { THROW '{"code":"vehicles.final","field":"state"}' };
DEFINE EVENT OVERWRITE vehicle_version_moves ON TABLE vehicle
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"vehicles.stale","field":"version"}' };
DEFINE EVENT OVERWRITE vehicle_is_never_deleted ON TABLE vehicle
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"vehicles.kept"}' };

DEFINE TABLE OVERWRITE vehicle_driver SCHEMAFULL;
DEFINE FIELD OVERWRITE vehicle ON vehicle_driver TYPE record<vehicle> READONLY;
DEFINE FIELD OVERWRITE employee ON vehicle_driver TYPE string READONLY;
DEFINE FIELD OVERWRITE from_day ON vehicle_driver TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE until_day ON vehicle_driver TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON vehicle_driver TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON vehicle_driver TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE vehicle_driver_vehicle ON vehicle_driver FIELDS vehicle, from_day;
DEFINE EVENT OVERWRITE vehicle_driver_ends_after_it_starts ON TABLE vehicle_driver
    WHEN $event != "DELETE" AND $after.until_day != NONE AND $after.until_day < $after.from_day
    THEN { THROW '{"code":"vehicles.ends_before_start","field":"day"}' };
DEFINE EVENT OVERWRITE vehicle_driver_ends_once ON TABLE vehicle_driver
    WHEN $event = "UPDATE" AND $before.until_day != NONE
    THEN { THROW '{"code":"vehicles.ended","field":"day"}' };
DEFINE EVENT OVERWRITE vehicle_driver_is_kept ON TABLE vehicle_driver
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"vehicles.kept"}' };

DEFINE TABLE OVERWRITE vehicle_log SCHEMAFULL;
DEFINE FIELD OVERWRITE vehicle ON vehicle_log TYPE record<vehicle> READONLY;
DEFINE FIELD OVERWRITE day ON vehicle_log TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE kind ON vehicle_log TYPE string READONLY
    ASSERT $value IN ['fuel', 'maintenance', 'inspection'];
DEFINE FIELD OVERWRITE odometer ON vehicle_log TYPE int READONLY ASSERT $value >= 0;
DEFINE FIELD OVERWRITE litres ON vehicle_log TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE amount ON vehicle_log TYPE option<decimal> READONLY
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE note ON vehicle_log TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE next_due ON vehicle_log TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE by ON vehicle_log TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON vehicle_log TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE vehicle_log_vehicle ON vehicle_log FIELDS vehicle, day;
DEFINE EVENT OVERWRITE vehicle_log_fuel_has_litres ON TABLE vehicle_log
    WHEN $event = "CREATE" AND $after.kind = 'fuel' AND $after.litres = NONE
    THEN { THROW '{"code":"vehicles.litres_needed","field":"litres"}' };
DEFINE EVENT OVERWRITE vehicle_log_is_kept ON TABLE vehicle_log
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"vehicles.log_kept"}' };

-- @@ ohs 2
DEFINE TABLE OVERWRITE ohs_incident SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON ohs_incident TYPE string READONLY;
DEFINE INDEX OVERWRITE ohs_incident_code ON ohs_incident FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE kind ON ohs_incident TYPE string
    ASSERT $value IN ['injury', 'near_miss', 'damage'];
DEFINE FIELD OVERWRITE occurred_at ON ohs_incident TYPE datetime;
DEFINE FIELD OVERWRITE department ON ohs_incident TYPE option<string>;
DEFINE FIELD OVERWRITE place ON ohs_incident TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE what ON ohs_incident TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE hurt_employee ON ohs_incident TYPE option<record<employees>>;
DEFINE FIELD OVERWRITE hurt_other ON ohs_incident TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE injury ON ohs_incident TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE photo ON ohs_incident TYPE option<string>;
DEFINE FIELD OVERWRITE state ON ohs_incident TYPE string DEFAULT 'reported'
    ASSERT $value IN ['reported', 'investigating', 'actions', 'closed'];
DEFINE FIELD OVERWRITE investigator ON ohs_incident TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE causes ON ohs_incident TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE jobs ON ohs_incident TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE reason ON ohs_incident TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE reported_by ON ohs_incident TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON ohs_incident TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE closed_at ON ohs_incident TYPE option<datetime>;
DEFINE FIELD OVERWRITE version ON ohs_incident TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE ohs_incident_state ON ohs_incident FIELDS state;
DEFINE INDEX OVERWRITE ohs_incident_reported_by ON ohs_incident FIELDS reported_by;

DEFINE EVENT OVERWRITE ohs_incident_a_move_is_one_of_its_ways ON TABLE ohs_incident
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['reported', 'investigating'], ['investigating', 'actions'],
             ['actions', 'closed'], ['closed', 'investigating']]
    THEN { THROW '{"code":"ohs.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE ohs_incident_version_moves ON TABLE ohs_incident
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"ohs.stale","field":"version"}' };
DEFINE EVENT OVERWRITE ohs_incident_is_never_deleted ON TABLE ohs_incident
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"ohs.kept"}' };

DEFINE TABLE OVERWRITE ohs_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE health_readers ON ohs_settings TYPE array<record<app_user>> DEFAULT []
    ASSERT array::len(array::distinct($value)) = array::len($value);
DEFINE FIELD OVERWRITE version ON ohs_settings TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE ohs_health_card SCHEMAFULL;
DEFINE FIELD OVERWRITE employee ON ohs_health_card TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE blood_group ON ohs_health_card TYPE option<string>
    ASSERT $value = NONE OR $value IN ['o_pos', 'o_neg', 'a_pos', 'a_neg', 'b_pos', 'b_neg',
                                       'ab_pos', 'ab_neg'];
DEFINE FIELD OVERWRITE version ON ohs_health_card TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE ohs_health_card_employee ON ohs_health_card FIELDS employee UNIQUE;
DEFINE EVENT OVERWRITE ohs_health_card_version_moves ON TABLE ohs_health_card
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"ohs.stale","field":"version"}' };
DEFINE EVENT OVERWRITE ohs_health_card_is_kept ON TABLE ohs_health_card
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"ohs.kept"}' };

DEFINE TABLE OVERWRITE ohs_risk SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON ohs_risk TYPE string READONLY;
DEFINE INDEX OVERWRITE ohs_risk_code ON ohs_risk FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE hazard ON ohs_risk TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE place ON ohs_risk TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE likelihood_before ON ohs_risk TYPE int ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE severity_before ON ohs_risk TYPE int ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE likelihood_after ON ohs_risk TYPE int ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE severity_after ON ohs_risk TYPE int ASSERT $value >= 1 AND $value <= 5;
DEFINE FIELD OVERWRITE controls ON ohs_risk TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE owner ON ohs_risk TYPE record<app_user>;
DEFINE FIELD OVERWRITE cycle_months ON ohs_risk TYPE int DEFAULT 12
    ASSERT $value >= 1 AND $value <= 120;
DEFINE FIELD OVERWRITE next_review ON ohs_risk TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE archived ON ohs_risk TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON ohs_risk TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON ohs_risk TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE ohs_risk_review ON ohs_risk FIELDS archived, next_review;
DEFINE EVENT OVERWRITE ohs_risk_version_moves ON TABLE ohs_risk
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"ohs.stale","field":"version"}' };
DEFINE EVENT OVERWRITE ohs_risk_is_kept ON TABLE ohs_risk
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"ohs.kept"}' };

DEFINE TABLE OVERWRITE ohs_risk_review SCHEMAFULL;
DEFINE FIELD OVERWRITE risk ON ohs_risk_review TYPE record<ohs_risk> READONLY;
DEFINE FIELD OVERWRITE day ON ohs_risk_review TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON ohs_risk_review TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE by ON ohs_risk_review TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON ohs_risk_review TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE ohs_risk_review_risk ON ohs_risk_review FIELDS risk, day;
DEFINE EVENT OVERWRITE ohs_risk_review_is_kept ON TABLE ohs_risk_review
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"ohs.kept"}' };

-- @@ subcontracting 1
DEFINE TABLE OVERWRITE subcontractor SCHEMAFULL;
DEFINE FIELD OVERWRITE partner ON subcontractor TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE specialty ON subcontractor TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE place ON subcontractor TYPE string READONLY;
DEFINE FIELD OVERWRITE note ON subcontractor TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE archived ON subcontractor TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON subcontractor TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON subcontractor TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON subcontractor TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE subcontractor_partner ON subcontractor FIELDS partner UNIQUE;
DEFINE EVENT OVERWRITE subcontractor_version_moves ON TABLE subcontractor
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"subcontracting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE subcontractor_is_kept ON TABLE subcontractor
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"subcontracting.kept"}' };

DEFINE TABLE OVERWRITE subcontract_order SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON subcontract_order TYPE string READONLY;
DEFINE INDEX OVERWRITE subcontract_order_code ON subcontract_order FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE subcontractor ON subcontract_order TYPE record<subcontractor> READONLY;
DEFINE FIELD OVERWRITE bill ON subcontract_order TYPE string READONLY;
DEFINE FIELD OVERWRITE sku ON subcontract_order TYPE string READONLY;
DEFINE FIELD OVERWRITE qty ON subcontract_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE fee ON subcontract_order TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE shelf ON subcontract_order TYPE string;
DEFINE FIELD OVERWRITE note ON subcontract_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE state ON subcontract_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sending', 'sent', 'receiving', 'received', 'cancelled'];
DEFINE FIELD OVERWRITE parts ON subcontract_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE parts.* ON subcontract_order TYPE object;
DEFINE FIELD OVERWRITE parts.*.sku ON subcontract_order TYPE string;
DEFINE FIELD OVERWRITE parts.*.lot ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE parts.*.qty ON subcontract_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE materials ON subcontract_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE worth ON subcontract_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE lot ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE sent_on ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE received_on ON subcontract_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON subcontract_order TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON subcontract_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON subcontract_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE subcontract_order_state ON subcontract_order FIELDS state;
DEFINE EVENT OVERWRITE subcontract_order_a_move_is_one_of_its_ways ON TABLE subcontract_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'sending'], ['sending', 'sent'], ['sending', 'draft'],
             ['sent', 'receiving'], ['receiving', 'received'], ['receiving', 'sent'],
             ['draft', 'cancelled']]
    THEN { THROW '{"code":"subcontracting.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE subcontract_order_done_is_final ON TABLE subcontract_order
    WHEN $event = "UPDATE" AND $before.state IN ['received', 'cancelled']
    THEN { THROW '{"code":"subcontracting.final","field":"state"}' };
DEFINE EVENT OVERWRITE subcontract_order_version_moves ON TABLE subcontract_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"subcontracting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE subcontract_order_is_never_deleted ON TABLE subcontract_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"subcontracting.kept"}' };

-- @@ personnel 1
DEFINE TABLE OVERWRITE personnel_card SCHEMAFULL;
DEFINE FIELD OVERWRITE employee ON personnel_card TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE work_email ON personnel_card TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) <= 254 AND string::is_email($value));
DEFINE FIELD OVERWRITE birth_day ON personnel_card TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE emergency_name ON personnel_card TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE emergency_relation ON personnel_card TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 100;
DEFINE FIELD OVERWRITE emergency_phone ON personnel_card TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9+() .-]{3,32}$');
DEFINE FIELD OVERWRITE notes ON personnel_card TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE photo ON personnel_card TYPE option<string>;
DEFINE FIELD OVERWRITE updated_at ON personnel_card TYPE datetime DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON personnel_card TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE personnel_card_employee ON personnel_card FIELDS employee UNIQUE;
DEFINE EVENT OVERWRITE personnel_card_version_moves ON TABLE personnel_card
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"personnel.stale","field":"version"}' };
DEFINE EVENT OVERWRITE personnel_card_is_kept ON TABLE personnel_card
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"personnel.kept"}' };

DEFINE TABLE OVERWRITE personnel_school SCHEMAFULL;
DEFINE FIELD OVERWRITE employee ON personnel_school TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE school ON personnel_school TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE field ON personnel_school TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE year ON personnel_school TYPE option<int>
    ASSERT $value = NONE OR ($value >= 1900 AND $value <= 2100);
DEFINE FIELD OVERWRITE created_at ON personnel_school TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE personnel_school_employee ON personnel_school FIELDS employee;

-- @@ recruitment 2
DEFINE TABLE OVERWRITE job_opening SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON job_opening TYPE string READONLY;
DEFINE INDEX OVERWRITE job_opening_code ON job_opening FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE title ON job_opening TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE department ON job_opening TYPE option<string>;
DEFINE FIELD OVERWRITE position ON job_opening TYPE option<string>;
DEFINE FIELD OVERWRITE sought ON job_opening TYPE int ASSERT $value >= 1 AND $value <= 1000;
DEFINE FIELD OVERWRITE hired ON job_opening TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE description ON job_opening TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE state ON job_opening TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed'];
DEFINE FIELD OVERWRITE closed_on ON job_opening TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON job_opening TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON job_opening TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON job_opening TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE job_opening_state ON job_opening FIELDS state;
DEFINE EVENT OVERWRITE job_opening_version_moves ON TABLE job_opening
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"recruitment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE job_opening_is_kept ON TABLE job_opening
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"recruitment.kept"}' };
DEFINE EVENT OVERWRITE job_opening_closing_is_one_act ON TABLE job_opening
    WHEN $event IN ["CREATE", "UPDATE"]
    THEN {
        IF ($after.state = 'closed') != ($after.closed_on != NONE) {
            THROW '{"code":"recruitment.closing_is_one_act","field":"state"}'
        };
        IF $after.hired > $after.sought {
            THROW '{"code":"recruitment.filled","field":"sought"}'
        };
    };

DEFINE TABLE OVERWRITE recruitment_stage SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON recruitment_stage TYPE string READONLY
    ASSERT $value IN ['open', 'hired', 'rejected'];
DEFINE FIELD OVERWRITE name ON recruitment_stage TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 60);
DEFINE FIELD OVERWRITE position ON recruitment_stage TYPE int;
DEFINE FIELD OVERWRITE archived ON recruitment_stage TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON recruitment_stage TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE recruitment_stage_version_moves ON TABLE recruitment_stage
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"recruitment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE recruitment_stage_is_kept ON TABLE recruitment_stage
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"recruitment.kept"}' };

DEFINE TABLE OVERWRITE applicant SCHEMAFULL;
DEFINE FIELD OVERWRITE opening ON applicant TYPE record<job_opening> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON applicant TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE email ON applicant TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) <= 254 AND string::is_email($value));
DEFINE FIELD OVERWRITE phone ON applicant TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9+() .-]{3,32}$');
DEFINE FIELD OVERWRITE notes ON applicant TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE cv ON applicant TYPE option<string>;
DEFINE FIELD OVERWRITE stage ON applicant TYPE record<recruitment_stage>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE reason ON applicant TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE hiring ON applicant TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE card ON applicant TYPE option<string>;
DEFINE FIELD OVERWRITE erased ON applicant TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE rejected_on ON applicant TYPE option<string>;
DEFINE FIELD OVERWRITE pool_consent_on ON applicant TYPE option<string>;
DEFINE FIELD OVERWRITE pool_consent_how ON applicant TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE pool_withdrawn_on ON applicant TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON applicant TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON applicant TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON applicant TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE applicant_opening ON applicant FIELDS opening;
DEFINE EVENT OVERWRITE applicant_version_moves ON TABLE applicant
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"recruitment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE applicant_is_kept ON TABLE applicant
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"recruitment.kept"}' };
DEFINE EVENT OVERWRITE applicant_is_hired_once ON TABLE applicant
    WHEN $event = "UPDATE" AND $before.card != NONE AND $after.card != $before.card
    THEN { THROW '{"code":"recruitment.hired_already","field":"card"}' };

DEFINE TABLE OVERWRITE applicant_move SCHEMAFULL;
DEFINE FIELD OVERWRITE applicant ON applicant_move TYPE record<applicant> READONLY;
DEFINE FIELD OVERWRITE from_stage ON applicant_move TYPE option<record<recruitment_stage>> READONLY;
DEFINE FIELD OVERWRITE to_stage ON applicant_move TYPE record<recruitment_stage> READONLY;
DEFINE FIELD OVERWRITE by ON applicant_move TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON applicant_move TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE applicant_move_applicant ON applicant_move FIELDS applicant;
DEFINE EVENT OVERWRITE applicant_move_is_kept ON TABLE applicant_move
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"recruitment.kept"}' };

DEFINE TABLE OVERWRITE recruitment_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE keep_days ON recruitment_settings TYPE int DEFAULT 30
    ASSERT $value >= 1 AND $value <= 30;
DEFINE FIELD OVERWRITE version ON recruitment_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE recruitment_settings_version_moves ON TABLE recruitment_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"recruitment.stale","field":"version"}' };

-- @@ trainings 2
DEFINE TABLE OVERWRITE training SCHEMAFULL;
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

DEFINE TABLE OVERWRITE training_record SCHEMAFULL;
DEFINE FIELD OVERWRITE employee ON training_record TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE training ON training_record TYPE option<record<training>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE title ON training_record TYPE option<string> READONLY
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE completed_on ON training_record TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE expires_on ON training_record TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE file ON training_record TYPE option<string>;
DEFINE FIELD OVERWRITE corrects ON training_record TYPE option<record<training_record>> READONLY;
DEFINE FIELD OVERWRITE replaced_by ON training_record TYPE option<record<training_record>>;
DEFINE FIELD OVERWRITE created_by ON training_record TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON training_record TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE training_record_employee ON training_record FIELDS employee;
DEFINE INDEX OVERWRITE training_record_expires ON training_record FIELDS expires_on;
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

DEFINE TABLE OVERWRITE badge SCHEMAFULL;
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

DEFINE TABLE OVERWRITE badge_award SCHEMAFULL;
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

DEFINE TABLE OVERWRITE course SCHEMAFULL;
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
DEFINE FIELD OVERWRITE method ON course TYPE option<record<test_method>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE iso ON course TYPE option<string>
    ASSERT $value = NONE OR $value IN ['iso-iec-17025', 'iso-15189'];
DEFINE FIELD OVERWRITE pass_mark ON course TYPE int DEFAULT 80
    ASSERT $value >= 1 AND $value <= 100;
DEFINE FIELD OVERWRITE archived ON course TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON course TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON course TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE course_version_moves ON TABLE course
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"trainings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE course_is_kept ON TABLE course
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"trainings.kept"}' };

DEFINE TABLE OVERWRITE course_revision SCHEMAFULL;
DEFINE FIELD OVERWRITE course ON course_revision TYPE record<course> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE number ON course_revision TYPE int READONLY
    ASSERT $value >= 1;
DEFINE FIELD OVERWRITE published_at ON course_revision TYPE option<datetime>;
DEFINE FIELD OVERWRITE published_by ON course_revision TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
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

DEFINE FIELD OVERWRITE draft ON course TYPE record<course_revision>;
DEFINE FIELD OVERWRITE published ON course TYPE option<record<course_revision>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE TABLE OVERWRITE lesson SCHEMAFULL;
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

DEFINE TABLE OVERWRITE question SCHEMAFULL;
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

DEFINE TABLE OVERWRITE attempt SCHEMAFULL;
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

DEFINE FIELD OVERWRITE course_revision ON training_record TYPE option<record<course_revision>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE attempt ON training_record TYPE option<record<attempt>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE course_pass ON training_record
    VALUE IF course_revision = NONE OR replaced_by != NONE THEN NONE
        ELSE string::concat(record::id(employee), ':', record::id(course_revision)) END;
DEFINE INDEX OVERWRITE training_record_one_course_pass ON training_record FIELDS course_pass UNIQUE;

DEFINE TABLE OVERWRITE competence_record SCHEMAFULL;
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

DEFINE TABLE OVERWRITE course_assignment SCHEMAFULL;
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
DEFINE FIELD OVERWRITE skipped ON course_assignment TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON course_assignment TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON course_assignment TYPE record<app_user> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON course_assignment TYPE datetime DEFAULT time::now() READONLY;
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

DEFINE TABLE OVERWRITE course_enrolment SCHEMAFULL;
DEFINE FIELD OVERWRITE assignment ON course_enrolment TYPE record<course_assignment> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE employee ON course_enrolment TYPE record<employees> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE enrolled_at ON course_enrolment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE seat ON course_enrolment
    VALUE string::concat(record::id(assignment), ':', record::id(employee));
DEFINE INDEX OVERWRITE enrolment_one_seat ON course_enrolment FIELDS seat UNIQUE;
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

-- @@ helpdesk 1
DEFINE TABLE OVERWRITE ticket SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON ticket TYPE string READONLY;
DEFINE INDEX OVERWRITE ticket_code ON ticket FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE partner ON ticket TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE title ON ticket TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE priority ON ticket TYPE string DEFAULT 'normal'
    ASSERT $value IN ['low', 'normal', 'high', 'urgent'];
DEFINE FIELD OVERWRITE due_on ON ticket TYPE string;
DEFINE FIELD OVERWRITE assignee ON ticket TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE state ON ticket TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'in_progress', 'waiting', 'solved', 'closed'];
DEFINE FIELD OVERWRITE settled_on ON ticket TYPE option<string>;
DEFINE FIELD OVERWRITE articles ON ticket TYPE array<record<kb_article>> DEFAULT [];
DEFINE FIELD OVERWRITE from_portal ON ticket TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE created_by ON ticket TYPE option<record<app_user>> READONLY;
DEFINE FIELD OVERWRITE created_at ON ticket TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON ticket TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE ticket_partner ON ticket FIELDS partner;
DEFINE INDEX OVERWRITE ticket_state ON ticket FIELDS state;
DEFINE EVENT OVERWRITE ticket_version_moves ON TABLE ticket
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"helpdesk.stale","field":"version"}' };
DEFINE EVENT OVERWRITE ticket_is_kept ON TABLE ticket
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"helpdesk.kept"}' };
DEFINE EVENT OVERWRITE ticket_a_move_is_one_of_its_ways ON TABLE ticket
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['open', 'in_progress'], ['open', 'waiting'], ['open', 'solved'],
             ['in_progress', 'waiting'], ['in_progress', 'solved'],
             ['waiting', 'in_progress'], ['waiting', 'solved'],
             ['solved', 'closed'], ['solved', 'open'], ['closed', 'open']]
    THEN { THROW '{"code":"helpdesk.not_now","field":"state"}' };

DEFINE TABLE OVERWRITE ticket_message SCHEMAFULL;
DEFINE FIELD OVERWRITE ticket ON ticket_message TYPE record<ticket> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON ticket_message TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE body ON ticket_message TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 8000;
DEFINE FIELD OVERWRITE internal ON ticket_message TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE from_portal ON ticket_message TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE author ON ticket_message TYPE option<record<app_user>> READONLY;
DEFINE FIELD OVERWRITE files ON ticket_message TYPE array<string> DEFAULT [] READONLY;
DEFINE FIELD OVERWRITE created_at ON ticket_message TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE ticket_message_ticket ON ticket_message FIELDS ticket;
DEFINE EVENT OVERWRITE ticket_message_is_one_or_the_other ON TABLE ticket_message
    WHEN $event = "CREATE" AND $after.internal AND $after.from_portal
    THEN { THROW '{"code":"helpdesk.not_internal","field":"internal"}' };
DEFINE EVENT OVERWRITE ticket_message_is_kept ON TABLE ticket_message
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"helpdesk.kept"}' };

DEFINE TABLE OVERWRITE kb_article SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON kb_article TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE category ON kb_article TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 60;
DEFINE FIELD OVERWRITE tags ON kb_article TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE tags.* ON kb_article TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE body ON kb_article TYPE string DEFAULT ''
    ASSERT string::len($value) <= 40000;
DEFINE FIELD OVERWRITE published_title ON kb_article TYPE option<string>;
DEFINE FIELD OVERWRITE published_body ON kb_article TYPE option<string>;
DEFINE FIELD OVERWRITE revision ON kb_article TYPE int DEFAULT 0;
DEFINE FIELD OVERWRITE published_on ON kb_article TYPE option<string>;
DEFINE FIELD OVERWRITE archived ON kb_article TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON kb_article TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON kb_article TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE kb_article_version_moves ON TABLE kb_article
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"helpdesk.stale","field":"version"}' };
DEFINE EVENT OVERWRITE kb_article_is_kept ON TABLE kb_article
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"helpdesk.kept"}' };

DEFINE TABLE OVERWRITE kb_revision SCHEMAFULL;
DEFINE FIELD OVERWRITE article ON kb_revision TYPE record<kb_article> READONLY;
DEFINE FIELD OVERWRITE revision ON kb_revision TYPE int READONLY;
DEFINE FIELD OVERWRITE title ON kb_revision TYPE string READONLY;
DEFINE FIELD OVERWRITE body ON kb_revision TYPE string READONLY;
DEFINE FIELD OVERWRITE by ON kb_revision TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON kb_revision TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE kb_revision_number ON kb_revision FIELDS article, revision UNIQUE;
DEFINE EVENT OVERWRITE kb_revision_is_kept ON TABLE kb_revision
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"helpdesk.kept"}' };

DEFINE TABLE OVERWRITE helpdesk_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE hours_low ON helpdesk_settings TYPE int DEFAULT 120 ASSERT $value >= 1;
DEFINE FIELD OVERWRITE hours_normal ON helpdesk_settings TYPE int DEFAULT 48 ASSERT $value >= 1;
DEFINE FIELD OVERWRITE hours_high ON helpdesk_settings TYPE int DEFAULT 24 ASSERT $value >= 1;
DEFINE FIELD OVERWRITE hours_urgent ON helpdesk_settings TYPE int DEFAULT 4 ASSERT $value >= 1;
DEFINE FIELD OVERWRITE reopen_days ON helpdesk_settings TYPE int DEFAULT 14
    ASSERT $value >= 1 AND $value <= 365;
DEFINE FIELD OVERWRITE portal_articles ON helpdesk_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON helpdesk_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE helpdesk_settings_version_moves ON TABLE helpdesk_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"helpdesk.stale","field":"version"}' };

-- @@ content_templates 1
DEFINE TABLE OVERWRITE ready_text SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON ready_text TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE category ON ready_text TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 60;
DEFINE FIELD OVERWRITE language ON ready_text TYPE string
    ASSERT $value IN ['en', 'tr', 'de'];
DEFINE FIELD OVERWRITE kind ON ready_text TYPE string
    ASSERT $value IN ['partner', 'quote', 'order', 'invoice', 'sample', 'person'];
DEFINE FIELD OVERWRITE body ON ready_text TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 8000;
DEFINE FIELD OVERWRITE archived ON ready_text TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON ready_text TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON ready_text TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE ready_text_kind ON ready_text FIELDS kind, language;
DEFINE EVENT OVERWRITE ready_text_version_moves ON TABLE ready_text
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"content_templates.stale","field":"version"}' };
DEFINE EVENT OVERWRITE ready_text_is_kept ON TABLE ready_text
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"content_templates.kept"}' };

-- @@ campaigns 1
DEFINE TABLE OVERWRITE campaign SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON campaign TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE subject ON campaign TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON campaign TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 20000;
DEFINE FIELD OVERWRITE state ON campaign TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'scheduled', 'sending', 'sent', 'cancelled'];
DEFINE FIELD OVERWRITE send_at ON campaign TYPE option<datetime>;
DEFINE FIELD OVERWRITE cost ON campaign TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE created_by ON campaign TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON campaign TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON campaign TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE campaign_state ON campaign FIELDS state;
DEFINE EVENT OVERWRITE campaign_version_moves ON TABLE campaign
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };
DEFINE EVENT OVERWRITE campaign_is_kept ON TABLE campaign
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"campaigns.kept"}' };
DEFINE EVENT OVERWRITE campaign_a_move_is_one_of_its_ways ON TABLE campaign
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'scheduled'], ['scheduled', 'draft'], ['scheduled', 'sending'],
             ['sending', 'sent'], ['draft', 'cancelled'], ['scheduled', 'cancelled']]
    THEN { THROW '{"code":"campaigns.not_now","field":"state"}' };

DEFINE TABLE OVERWRITE campaign_recipient SCHEMAFULL;
DEFINE FIELD OVERWRITE campaign ON campaign_recipient TYPE record<campaign> READONLY;
DEFINE FIELD OVERWRITE address ON campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE partner ON campaign_recipient TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE name ON campaign_recipient TYPE option<string>;
DEFINE FIELD OVERWRITE state ON campaign_recipient TYPE string DEFAULT 'waiting'
    ASSERT $value IN ['waiting', 'queued', 'skipped'];
DEFINE FIELD OVERWRITE reason ON campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR $value IN ['no_consent', 'withdrawn'];
DEFINE FIELD OVERWRITE queued_on ON campaign_recipient TYPE option<string>;
DEFINE FIELD OVERWRITE token_hash ON campaign_recipient TYPE option<string>;
DEFINE INDEX OVERWRITE campaign_recipient_address ON campaign_recipient FIELDS campaign, address;
DEFINE INDEX OVERWRITE campaign_recipient_token ON campaign_recipient FIELDS token_hash;
DEFINE INDEX OVERWRITE campaign_recipient_queued ON campaign_recipient FIELDS queued_on;

DEFINE TABLE OVERWRITE campaign_day SCHEMAFULL;
DEFINE FIELD OVERWRITE queued ON campaign_day TYPE int DEFAULT 0 ASSERT $value >= 0;

DEFINE TABLE OVERWRITE contact_consent SCHEMAFULL;
DEFINE FIELD OVERWRITE address ON contact_consent TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE INDEX OVERWRITE contact_consent_address ON contact_consent FIELDS address UNIQUE;
DEFINE FIELD OVERWRITE partner ON contact_consent TYPE option<string>;
DEFINE FIELD OVERWRITE given_on ON contact_consent TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE how ON contact_consent TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE withdrawn_on ON contact_consent TYPE option<string>;
DEFINE FIELD OVERWRITE version ON contact_consent TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE contact_consent_version_moves ON TABLE contact_consent
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };

DEFINE TABLE OVERWRITE campaign_return SCHEMAFULL;
DEFINE FIELD OVERWRITE campaign ON campaign_return TYPE record<campaign> READONLY;
DEFINE FIELD OVERWRITE kind ON campaign_return TYPE string READONLY
    ASSERT $value IN ['lead', 'order'];
DEFINE FIELD OVERWRITE ref ON campaign_return TYPE string READONLY;
DEFINE INDEX OVERWRITE campaign_return_once ON campaign_return FIELDS kind, ref UNIQUE;

DEFINE TABLE OVERWRITE campaigns_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE sending_on ON campaigns_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON campaigns_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE campaigns_settings_version_moves ON TABLE campaigns_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };

-- @@ meetings 1
DEFINE TABLE OVERWRITE meeting SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON meeting TYPE string READONLY;
DEFINE INDEX OVERWRITE meeting_code ON meeting FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE title ON meeting TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE starts_at ON meeting TYPE datetime;
DEFINE FIELD OVERWRITE ends_at ON meeting TYPE datetime;
DEFINE FIELD OVERWRITE day ON meeting TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE place ON meeting TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE agenda ON meeting TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 5000;
DEFINE FIELD OVERWRITE minutes ON meeting TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 20000;
DEFINE FIELD OVERWRITE attendees ON meeting TYPE array<record<app_user>> DEFAULT []
    VALUE array::distinct($value);
DEFINE FIELD OVERWRITE organiser ON meeting TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE state ON meeting TYPE string DEFAULT 'planned'
    ASSERT $value IN ['planned', 'held', 'cancelled'];
DEFINE FIELD OVERWRITE reason ON meeting TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE created_at ON meeting TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON meeting TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE meeting_day ON meeting FIELDS day;
DEFINE EVENT OVERWRITE meeting_ends_after_it_starts ON TABLE meeting
    WHEN $after.ends_at < $after.starts_at
    THEN { THROW '{"code":"meetings.ends_before_it_starts","field":"endsAt"}' };
DEFINE EVENT OVERWRITE meeting_a_move_is_one_of_its_ways ON TABLE meeting
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [['planned', 'held'], ['planned', 'cancelled']]
    THEN { THROW '{"code":"meetings.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE meeting_held_has_its_minutes ON TABLE meeting
    WHEN $after.state = 'held' AND string::len($after.minutes ?? '') = 0
    THEN { THROW '{"code":"meetings.minutes_needed","field":"minutes"}' };
DEFINE EVENT OVERWRITE meeting_cancelled_is_final ON TABLE meeting
    WHEN $event = "UPDATE" AND $before.state = 'cancelled'
    THEN { THROW '{"code":"meetings.cancelled","field":"state"}' };
DEFINE EVENT OVERWRITE meeting_version_moves ON TABLE meeting
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"meetings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE meeting_is_kept ON TABLE meeting
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"meetings.kept"}' };

DEFINE TABLE OVERWRITE meeting_action SCHEMAFULL;
DEFINE FIELD OVERWRITE meeting ON meeting_action TYPE record<meeting> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE person ON meeting_action TYPE record<app_user>;
DEFINE FIELD OVERWRITE due_on ON meeting_action TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE text ON meeting_action TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 1000;
DEFINE FIELD OVERWRITE state ON meeting_action TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'closed'];
DEFINE FIELD OVERWRITE closed_on ON meeting_action TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON meeting_action TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON meeting_action TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON meeting_action TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE meeting_action_meeting ON meeting_action FIELDS meeting;
DEFINE INDEX OVERWRITE meeting_action_open ON meeting_action FIELDS state, due_on;
DEFINE EVENT OVERWRITE meeting_action_closed_has_its_day ON TABLE meeting_action
    WHEN ($after.state = 'closed') != ($after.closed_on != NONE)
    THEN { THROW '{"code":"meetings.closed_day","field":"state"}' };
DEFINE EVENT OVERWRITE meeting_action_version_moves ON TABLE meeting_action
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"meetings.stale","field":"version"}' };
DEFINE EVENT OVERWRITE meeting_action_deleted_while_open ON TABLE meeting_action
    WHEN $event = "DELETE" AND $before.state != 'open'
    THEN { THROW '{"code":"meetings.closed_is_kept"}' };

-- @@ okr 1
DEFINE TABLE OVERWRITE objective SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON objective TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE description ON objective TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE period ON objective TYPE string
    ASSERT string::matches($value, '^[0-9]{4}(-Q[1-4])?$');
DEFINE FIELD OVERWRITE owner ON objective TYPE option<string>;
DEFINE FIELD OVERWRITE state ON objective TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'achieved', 'archived'];
DEFINE FIELD OVERWRITE created_by ON objective TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON objective TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON objective TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE objective_period ON objective FIELDS period;
DEFINE EVENT OVERWRITE objective_starts_active ON TABLE objective
    WHEN $event = "CREATE" AND $after.state != 'active'
    THEN { THROW '{"code":"okr.starts_active","field":"state"}' };
DEFINE EVENT OVERWRITE objective_a_move_is_one_of_its_ways ON TABLE objective
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'achieved'], ['achieved', 'active'], ['active', 'archived']]
    THEN { THROW '{"code":"okr.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE objective_version_moves ON TABLE objective
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"okr.stale","field":"version"}' };
DEFINE EVENT OVERWRITE objective_is_kept ON TABLE objective
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"okr.kept"}' };

DEFINE TABLE OVERWRITE key_result SCHEMAFULL;
DEFINE FIELD OVERWRITE objective ON key_result TYPE record<objective> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE title ON key_result TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE unit ON key_result TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE FIELD OVERWRITE start_value ON key_result TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE target_value ON key_result TYPE decimal;
DEFINE FIELD OVERWRITE current_value ON key_result TYPE decimal;
DEFINE FIELD OVERWRITE current_on ON key_result TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON key_result TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON key_result TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE key_result_objective ON key_result FIELDS objective;
DEFINE EVENT OVERWRITE key_result_moves_somewhere ON TABLE key_result
    WHEN $event != "DELETE" AND $after.target_value = $after.start_value
    THEN { THROW '{"code":"okr.target_is_the_start","field":"target"}' };
DEFINE EVENT OVERWRITE key_result_version_moves ON TABLE key_result
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"okr.stale","field":"version"}' };

DEFINE TABLE OVERWRITE key_result_value SCHEMAFULL;
DEFINE FIELD OVERWRITE key_result ON key_result_value TYPE record<key_result> READONLY;
DEFINE FIELD OVERWRITE value ON key_result_value TYPE decimal READONLY;
DEFINE FIELD OVERWRITE measured_on ON key_result_value TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE written_by ON key_result_value TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON key_result_value TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE key_result_value_of ON key_result_value FIELDS key_result;
DEFINE EVENT OVERWRITE key_result_value_is_as_written ON TABLE key_result_value
    WHEN $event = "UPDATE"
    THEN { THROW '{"code":"okr.as_written"}' };

-- @@ appointment 1
DEFINE TABLE OVERWRITE appointment_type SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON appointment_type TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE minutes ON appointment_type TYPE int ASSERT $value >= 5 AND $value <= 480;
DEFINE FIELD OVERWRITE capacity ON appointment_type TYPE int ASSERT $value >= 1 AND $value <= 100;
DEFINE FIELD OVERWRITE bookable ON appointment_type TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE days ON appointment_type TYPE array<int> DEFAULT [1, 2, 3, 4, 5]
    ASSERT array::all($value, |$d| $d >= 1 AND $d <= 7);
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

DEFINE TABLE OVERWRITE appointment SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON appointment TYPE record<appointment_type> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON appointment TYPE string READONLY;
DEFINE FIELD OVERWRITE starts_at ON appointment TYPE datetime READONLY;
DEFINE FIELD OVERWRITE ends_at ON appointment TYPE datetime READONLY;
DEFINE FIELD OVERWRITE day ON appointment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE taker ON appointment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE note ON appointment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE state ON appointment TYPE string DEFAULT 'booked'
    ASSERT $value IN ['booked', 'done', 'cancelled', 'no_show'];
DEFINE FIELD OVERWRITE cancelled_by ON appointment TYPE option<string>
    ASSERT $value = NONE OR $value IN ['customer', 'staff'];
DEFINE FIELD OVERWRITE cancelled_by_user ON appointment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE reason ON appointment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE from_portal ON appointment TYPE bool DEFAULT false READONLY;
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

DEFINE TABLE OVERWRITE appointment_slot SCHEMAFULL;
DEFINE FIELD OVERWRITE taken ON appointment_slot TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE TABLE OVERWRITE appointment_taker_day SCHEMAFULL;
DEFINE FIELD OVERWRITE touched ON appointment_taker_day TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE appointment_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE portal_on ON appointment_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE cancel_hours ON appointment_settings TYPE int DEFAULT 24
    ASSERT $value >= 0 AND $value <= 720;
DEFINE FIELD OVERWRITE version ON appointment_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE appointment_settings_version_moves ON TABLE appointment_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"appointment.stale","field":"version"}' };

-- @@ emergency 1
DEFINE TABLE OVERWRITE emergency_plan SCHEMAFULL;
DEFINE FIELD OVERWRITE hazard ON emergency_plan TYPE string
    ASSERT $value IN ['fire', 'earthquake', 'flood', 'chemical_spill', 'gas_leak', 'power_cut', 'other'];
DEFINE FIELD OVERWRITE title ON emergency_plan TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE steps ON emergency_plan TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 20000;
DEFINE FIELD OVERWRITE assembly_point ON emergency_plan TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE leader ON emergency_plan TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE interval_months ON emergency_plan TYPE int DEFAULT 12
    ASSERT $value >= 1 AND $value <= 60;
DEFINE FIELD OVERWRITE due_on ON emergency_plan TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE written_on ON emergency_plan TYPE string READONLY;
DEFINE FIELD OVERWRITE active ON emergency_plan TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE created_by ON emergency_plan TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON emergency_plan TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON emergency_plan TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE emergency_plan_due ON emergency_plan FIELDS active, due_on;
DEFINE EVENT OVERWRITE emergency_plan_version_moves ON TABLE emergency_plan
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"emergency.stale","field":"version"}' };
DEFINE EVENT OVERWRITE emergency_plan_is_kept ON TABLE emergency_plan
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"emergency.kept"}' };

DEFINE TABLE OVERWRITE emergency_drill SCHEMAFULL;
DEFINE FIELD OVERWRITE plan ON emergency_drill TYPE record<emergency_plan> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE held_on ON emergency_drill TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE participants ON emergency_drill TYPE int DEFAULT 0 READONLY
    ASSERT $value >= 0 AND $value <= 100000;
DEFINE FIELD OVERWRITE learnt ON emergency_drill TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 5000;
DEFINE FIELD OVERWRITE created_by ON emergency_drill TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON emergency_drill TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE emergency_drill_plan ON emergency_drill FIELDS plan, held_on;
DEFINE EVENT OVERWRITE emergency_drill_is_as_written ON TABLE emergency_drill
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"emergency.as_written"}' };

DEFINE TABLE OVERWRITE emergency_contact SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON emergency_contact TYPE string
    ASSERT $value IN ['fire_brigade', 'ambulance', 'police', 'gas', 'electricity', 'water', 'doctor', 'internal', 'other'];
DEFINE FIELD OVERWRITE name ON emergency_contact TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE phone ON emergency_contact TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE note ON emergency_contact TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE plan ON emergency_contact TYPE option<record<emergency_plan>>;
DEFINE FIELD OVERWRITE archived ON emergency_contact TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON emergency_contact TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE emergency_contact_version_moves ON TABLE emergency_contact
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"emergency.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crisis_threshold SCHEMAFULL;
DEFINE FIELD OVERWRITE amber ON crisis_threshold TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE red ON crisis_threshold TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON crisis_threshold TYPE int DEFAULT 1;
DEFINE TABLE OVERWRITE crisis_board SCHEMAFULL;
DEFINE FIELD OVERWRITE figures ON crisis_board TYPE string;
DEFINE FIELD OVERWRITE at ON crisis_board TYPE datetime DEFAULT time::now() VALUE time::now();

-- @@ visitors 1
DEFINE TABLE OVERWRITE visit SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON visit TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE company ON visit TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE purpose ON visit TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE host ON visit TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE note ON visit TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE expected_on ON visit TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON visit TYPE string DEFAULT 'expected'
    ASSERT $value IN ['expected', 'in', 'out', 'cancelled'];
DEFINE FIELD OVERWRITE in_at ON visit TYPE option<datetime>;
DEFINE FIELD OVERWRITE out_at ON visit TYPE option<datetime>;
DEFINE FIELD OVERWRITE erased ON visit TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_by ON visit TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON visit TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON visit TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE visit_day ON visit FIELDS expected_on;
DEFINE INDEX OVERWRITE visit_state ON visit FIELDS state;
DEFINE EVENT OVERWRITE visit_a_move_is_one_of_its_ways ON TABLE visit
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['expected', 'in'], ['in', 'out'], ['expected', 'cancelled']]
    THEN { THROW '{"code":"visitors.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE visit_version_moves ON TABLE visit
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"visitors.stale","field":"version"}' };
DEFINE EVENT OVERWRITE visit_is_kept ON TABLE visit
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"visitors.kept"}' };

DEFINE TABLE OVERWRITE visitors_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE keep_days ON visitors_settings TYPE int DEFAULT 90
    ASSERT $value >= 1 AND $value <= 180;
DEFINE FIELD OVERWRITE version ON visitors_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE visitors_settings_version_moves ON TABLE visitors_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"visitors.stale","field":"version"}' };

-- @@ weighbridge 1
DEFINE TABLE OVERWRITE weighing SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON weighing TYPE string READONLY;
DEFINE INDEX OVERWRITE weighing_code ON weighing FIELDS code UNIQUE;
DEFINE FIELD OVERWRITE plate ON weighing TYPE string
    VALUE string::uppercase(string::replace(string::trim($value), ' ', ''))
    ASSERT string::len($value) > 0 AND string::len($value) <= 20;
DEFINE FIELD OVERWRITE partner ON weighing TYPE option<string>;
DEFINE FIELD OVERWRITE product ON weighing TYPE option<string>;
DEFINE FIELD OVERWRITE direction ON weighing TYPE string DEFAULT 'in'
    ASSERT $value IN ['in', 'out'];
DEFINE FIELD OVERWRITE first_kg ON weighing TYPE int READONLY
    ASSERT $value > 0 AND $value <= 200000;
DEFINE FIELD OVERWRITE second_kg ON weighing TYPE option<int>
    ASSERT $value = NONE OR ($value > 0 AND $value <= 200000);
DEFINE FIELD OVERWRITE note ON weighing TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE deleted_at ON weighing TYPE option<datetime>;
DEFINE FIELD OVERWRITE deleted_by ON weighing TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE reason ON weighing TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE created_by ON weighing TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON weighing TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON weighing TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE weighing_plate ON weighing FIELDS plate;
DEFINE EVENT OVERWRITE weighing_second_once ON TABLE weighing
    WHEN $event = "UPDATE" AND $before.second_kg != NONE AND $after.second_kg != $before.second_kg
    THEN { THROW '{"code":"weighbridge.second_once","field":"secondKg"}' };
DEFINE EVENT OVERWRITE weighing_deleted_is_final ON TABLE weighing
    WHEN $event = "UPDATE" AND $before.deleted_at != NONE
    THEN { THROW '{"code":"weighbridge.deleted","field":"state"}' };
DEFINE EVENT OVERWRITE weighing_deleted_has_why ON TABLE weighing
    WHEN $event != "DELETE" AND $after.deleted_at != NONE
         AND ($after.deleted_by = NONE OR string::len($after.reason ?? '') = 0)
    THEN { THROW '{"code":"weighbridge.say_why","field":"reason"}' };
DEFINE EVENT OVERWRITE weighing_version_moves ON TABLE weighing
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"weighbridge.stale","field":"version"}' };
DEFINE EVENT OVERWRITE weighing_is_kept ON TABLE weighing
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"weighbridge.kept"}' };

-- @@ communication 1
DEFINE TABLE OVERWRITE announcement SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON announcement TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON announcement TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 20000;
DEFINE FIELD OVERWRITE audience ON announcement TYPE string DEFAULT 'all'
    ASSERT $value IN ['all', 'department', 'team'];
DEFINE FIELD OVERWRITE target ON announcement TYPE option<string>;
DEFINE FIELD OVERWRITE from_on ON announcement TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE until_on ON announcement TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE pinned ON announcement TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE withdrawn_on ON announcement TYPE option<string>;
DEFINE FIELD OVERWRITE told ON announcement TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE written_by ON announcement TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON announcement TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON announcement TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE announcement_days ON announcement FIELDS from_on, until_on;
DEFINE EVENT OVERWRITE announcement_for_all_names_nobody ON TABLE announcement
    WHEN $event != "DELETE" AND (($after.audience = 'all') != ($after.target = NONE))
    THEN { THROW '{"code":"communication.audience","field":"target"}' };
DEFINE EVENT OVERWRITE announcement_ends_after_it_begins ON TABLE announcement
    WHEN $event != "DELETE" AND $after.until_on != NONE AND $after.until_on < $after.from_on
    THEN { THROW '{"code":"communication.ends_before_it_begins","field":"untilOn"}' };
DEFINE EVENT OVERWRITE announcement_version_moves ON TABLE announcement
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
         AND $before.told = $after.told
    THEN { THROW '{"code":"communication.stale","field":"version"}' };
DEFINE EVENT OVERWRITE announcement_is_kept ON TABLE announcement
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"communication.kept"}' };

DEFINE TABLE OVERWRITE announcement_read SCHEMAFULL;
DEFINE FIELD OVERWRITE announcement ON announcement_read TYPE record<announcement> READONLY;
DEFINE FIELD OVERWRITE reader ON announcement_read TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE at ON announcement_read TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE announcement_read_of ON announcement_read FIELDS announcement;

-- @@ workplace 1
DEFINE TABLE OVERWRITE menu_day SCHEMAFULL;
DEFINE FIELD OVERWRITE day ON menu_day TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE meal ON menu_day TYPE string READONLY
    ASSERT $value IN ['breakfast', 'lunch', 'dinner'];
DEFINE FIELD OVERWRITE soup ON menu_day TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE main_course ON menu_day TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE side ON menu_day TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE dessert ON menu_day TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE note ON menu_day TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE version ON menu_day TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE menu_day_once ON menu_day FIELDS day, meal UNIQUE;
DEFINE EVENT OVERWRITE menu_day_version_moves ON TABLE menu_day
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"workplace.stale","field":"version"}' };

DEFINE TABLE OVERWRITE meal_mark SCHEMAFULL;
DEFINE FIELD OVERWRITE menu ON meal_mark TYPE record<menu_day> READONLY;
DEFINE FIELD OVERWRITE person ON meal_mark TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE eats ON meal_mark TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE changed_at ON meal_mark TYPE datetime VALUE time::now();
DEFINE INDEX OVERWRITE meal_mark_once ON meal_mark FIELDS menu, person UNIQUE;
DEFINE INDEX OVERWRITE meal_mark_of ON meal_mark FIELDS menu, eats;

DEFINE TABLE OVERWRITE workplace_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE cutoff_hour ON workplace_settings TYPE int DEFAULT 10
    ASSERT $value >= 0 AND $value <= 23;
DEFINE FIELD OVERWRITE version ON workplace_settings TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE catering SCHEMAFULL;
DEFINE FIELD OVERWRITE day ON catering TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE what ON catering TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE supplier ON catering TYPE option<string>;
DEFINE FIELD OVERWRITE headcount ON catering TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE unit_cost ON catering TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE note ON catering TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE created_by ON catering TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE version ON catering TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE catering_of_day ON catering FIELDS day;
DEFINE EVENT OVERWRITE catering_version_moves ON TABLE catering
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"workplace.stale","field":"version"}' };

DEFINE TABLE OVERWRITE cleaning_area SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON cleaning_area TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
DEFINE FIELD OVERWRITE archived ON cleaning_area TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON cleaning_area TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE cleaning_task SCHEMAFULL;
DEFINE FIELD OVERWRITE area ON cleaning_task TYPE record<cleaning_area>;
DEFINE FIELD OVERWRITE title ON cleaning_task TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE every ON cleaning_task TYPE string
    ASSERT $value IN ['once', 'daily', 'weekly', 'monthly'];
DEFINE FIELD OVERWRITE assignee ON cleaning_task TYPE option<string>;
DEFINE FIELD OVERWRITE created_on ON cleaning_task TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE archived ON cleaning_task TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON cleaning_task TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE cleaning_task_of ON cleaning_task FIELDS area;
DEFINE EVENT OVERWRITE cleaning_task_version_moves ON TABLE cleaning_task
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"workplace.stale","field":"version"}' };

DEFINE TABLE OVERWRITE cleaning_done SCHEMAFULL;
DEFINE FIELD OVERWRITE task ON cleaning_done TYPE record<cleaning_task> READONLY;
DEFINE FIELD OVERWRITE day ON cleaning_done TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE done_by ON cleaning_done TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE note ON cleaning_done TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE at ON cleaning_done TYPE datetime VALUE time::now() READONLY;
DEFINE INDEX OVERWRITE cleaning_done_of ON cleaning_done FIELDS task, day;
DEFINE EVENT OVERWRITE cleaning_done_is_as_done ON TABLE cleaning_done
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"workplace.as_done"}' };

-- @@ feedback 1
DEFINE TABLE OVERWRITE suggestion SCHEMAFULL;
DEFINE FIELD OVERWRITE text ON suggestion TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 5000;
DEFINE FIELD OVERWRITE writer ON suggestion TYPE option<record<app_user>> READONLY;
DEFINE FIELD OVERWRITE received_on ON suggestion TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON suggestion TYPE string DEFAULT 'received'
    ASSERT $value IN ['received', 'under_review', 'accepted', 'declined'];
DEFINE FIELD OVERWRITE reason ON suggestion TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE reviewed_by ON suggestion TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE reviewed_on ON suggestion TYPE option<string>;
DEFINE FIELD OVERWRITE version ON suggestion TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE suggestion_a_move_is_one_of_its_ways ON TABLE suggestion
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['received', 'under_review'], ['under_review', 'accepted'], ['under_review', 'declined']]
    THEN { THROW '{"code":"feedback.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE suggestion_declined_says_why ON TABLE suggestion
    WHEN $event != "DELETE" AND $after.state = 'declined' AND string::len($after.reason ?? '') = 0
    THEN { THROW '{"code":"feedback.say_why","field":"reason"}' };
DEFINE EVENT OVERWRITE suggestion_version_moves ON TABLE suggestion
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"feedback.stale","field":"version"}' };

DEFINE TABLE OVERWRITE survey SCHEMAFULL;
DEFINE FIELD OVERWRITE title ON survey TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE questions ON survey TYPE array<object> DEFAULT []
    ASSERT array::len($value) > 0 AND array::len($value) <= 12;
DEFINE FIELD OVERWRITE questions.*.id ON survey TYPE string;
DEFINE FIELD OVERWRITE questions.*.kind ON survey TYPE string
    ASSERT $value IN ['scale', 'choice', 'text'];
DEFINE FIELD OVERWRITE questions.*.text ON survey TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE questions.*.options ON survey TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE opens_on ON survey TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE closes_on ON survey TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_by ON survey TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE version ON survey TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE survey_closes_after_it_opens ON TABLE survey
    WHEN $event != "DELETE" AND $after.closes_on < $after.opens_on
    THEN { THROW '{"code":"feedback.closes_before_it_opens","field":"closesOn"}' };
DEFINE EVENT OVERWRITE survey_version_moves ON TABLE survey
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"feedback.stale","field":"version"}' };

DEFINE TABLE OVERWRITE survey_answer SCHEMAFULL;
DEFINE FIELD OVERWRITE survey ON survey_answer TYPE record<survey> READONLY;
DEFINE FIELD OVERWRITE answers ON survey_answer TYPE object FLEXIBLE READONLY;
DEFINE INDEX OVERWRITE survey_answer_of ON survey_answer FIELDS survey;
DEFINE EVENT OVERWRITE survey_answer_is_as_given ON TABLE survey_answer
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"feedback.as_given"}' };

DEFINE TABLE OVERWRITE survey_answered SCHEMAFULL;
DEFINE FIELD OVERWRITE survey ON survey_answered TYPE record<survey> READONLY;

DEFINE TABLE OVERWRITE feedback_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE reviewers ON feedback_settings TYPE array<record<app_user>> DEFAULT []
    VALUE array::distinct($value);
DEFINE FIELD OVERWRITE version ON feedback_settings TYPE int DEFAULT 1;

-- @@ payroll 1
DEFINE TABLE OVERWRITE payroll_parameter SCHEMAFULL;
DEFINE FIELD OVERWRITE key ON payroll_parameter TYPE string READONLY
    ASSERT string::matches($value, '^[a-z][a-z0-9_]{1,60}$');
DEFINE FIELD OVERWRITE value ON payroll_parameter TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE first_day ON payroll_parameter TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE last_day ON payroll_parameter TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE kind ON payroll_parameter TYPE string READONLY
    ASSERT $value IN ['yearly', 'half_yearly', 'by_law'];
DEFINE FIELD OVERWRITE source ON payroll_parameter TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE secondary ON payroll_parameter TYPE bool DEFAULT false READONLY;
DEFINE FIELD OVERWRITE file ON payroll_parameter TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE note ON payroll_parameter TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE accepted_by ON payroll_parameter TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE accepted_at ON payroll_parameter TYPE option<datetime>;
DEFINE INDEX OVERWRITE payroll_parameter_of ON payroll_parameter FIELDS key, first_day UNIQUE;
DEFINE EVENT OVERWRITE payroll_parameter_ends_after_it_begins ON TABLE payroll_parameter
    WHEN $event != "DELETE" AND $after.last_day != NONE AND $after.last_day < $after.first_day
    THEN { THROW '{"code":"payroll.ends_before_it_begins","field":"lastDay"}' };
DEFINE EVENT OVERWRITE payroll_parameter_accepted_once ON TABLE payroll_parameter
    WHEN $event = "UPDATE" AND $before.accepted_by != NONE
    THEN { THROW '{"code":"payroll.accepted","field":"id"}' };

DEFINE TABLE OVERWRITE payroll_key SCHEMAFULL;
DEFINE FIELD OVERWRITE writes ON payroll_key TYPE int DEFAULT 0;

DEFINE TABLE OVERWRITE payroll_settings SCHEMAFULL;
DEFINE FIELD OVERWRITE treasury_discount ON payroll_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE manufacturing ON payroll_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON payroll_settings TYPE int DEFAULT 1;

DEFINE TABLE OVERWRITE payroll_card SCHEMAFULL;
DEFINE FIELD OVERWRITE employee ON payroll_card TYPE record<employees> READONLY;
DEFINE FIELD OVERWRITE from_on ON payroll_card TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE gross ON payroll_card TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE meal_daily ON payroll_card TYPE decimal DEFAULT 0dec READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE travel_daily ON payroll_card TYPE decimal DEFAULT 0dec READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE disability ON payroll_card TYPE int DEFAULT 0 READONLY
    ASSERT $value >= 0 AND $value <= 3;
DEFINE FIELD OVERWRITE note ON payroll_card TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE created_by ON payroll_card TYPE record<app_user> READONLY;
DEFINE INDEX OVERWRITE payroll_card_once ON payroll_card FIELDS employee, from_on UNIQUE;
DEFINE EVENT OVERWRITE payroll_card_is_kept ON TABLE payroll_card
    WHEN $event IN ["UPDATE", "DELETE"]
    THEN { THROW '{"code":"payroll.card_kept"}' };

DEFINE TABLE OVERWRITE payroll_run SCHEMAFULL;
DEFINE FIELD OVERWRITE month ON payroll_run TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON payroll_run TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'reviewed', 'closed', 'cancelled'];
DEFINE FIELD OVERWRITE worked_at ON payroll_run TYPE option<datetime>;
DEFINE FIELD OVERWRITE closed_on ON payroll_run TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON payroll_run TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE version ON payroll_run TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE payroll_run_of ON payroll_run FIELDS month;
DEFINE EVENT OVERWRITE payroll_run_moves_its_ways ON TABLE payroll_run
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'reviewed'], ['reviewed', 'draft'], ['reviewed', 'closed'],
             ['draft', 'cancelled'], ['reviewed', 'cancelled']]
    THEN { THROW '{"code":"payroll.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE payroll_run_closed_stays ON TABLE payroll_run
    WHEN ($event = "UPDATE" AND $before.state IN ['closed', 'cancelled']) OR $event = "DELETE"
    THEN { THROW '{"code":"payroll.closed","field":"state"}' };
DEFINE EVENT OVERWRITE payroll_run_version_moves ON TABLE payroll_run
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"payroll.stale","field":"version"}' };

DEFINE TABLE OVERWRITE payroll_month SCHEMAFULL;
DEFINE FIELD OVERWRITE run ON payroll_month TYPE record<payroll_run> READONLY;

DEFINE TABLE OVERWRITE payroll_line SCHEMAFULL;
DEFINE FIELD OVERWRITE run ON payroll_line TYPE record<payroll_run> READONLY;
DEFINE FIELD OVERWRITE employee ON payroll_line TYPE record<employees> READONLY;
DEFINE FIELD OVERWRITE employee_name ON payroll_line TYPE string;
DEFINE FIELD OVERWRITE paid_on ON payroll_line TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE days ON payroll_line TYPE int DEFAULT 30 ASSERT $value >= 0 AND $value <= 30;
DEFINE FIELD OVERWRITE meal_days ON payroll_line TYPE int DEFAULT 0 ASSERT $value >= 0 AND $value <= 31;
DEFINE FIELD OVERWRITE extra ON payroll_line TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE gross ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE meal_cash ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE travel_cash ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE total_pay ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE sgk_base ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE employee_sgk ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE employee_unemployment ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE employer_sgk ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE employer_unemployment ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE treasury_discount ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE tax_exempt_allowances ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE disability_deduction ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE tax_base ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE cumulative_before ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE income_tax_worked ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE min_wage_tax_exemption ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE income_tax ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE stamp_tax_worked ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE stamp_tax_exemption ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE stamp_tax ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE net ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE employer_cost ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE INDEX OVERWRITE payroll_line_once ON payroll_line FIELDS run, employee UNIQUE;
DEFINE INDEX OVERWRITE payroll_line_of ON payroll_line FIELDS employee;
DEFINE EVENT OVERWRITE payroll_line_frozen ON TABLE payroll_line
    WHEN ($event = "DELETE" AND $before.run.state != 'draft')
         OR ($event != "DELETE" AND $after.run.state != 'draft')
    THEN { THROW '{"code":"payroll.frozen","field":"run"}' };

-- @@ erp_import 1
DEFINE TABLE OVERWRITE erp_import_link SCHEMAFULL;
DEFINE FIELD OVERWRITE kind ON erp_import_link TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE external_id ON erp_import_link TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE record_id ON erp_import_link TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE fingerprint ON erp_import_link TYPE string;
DEFINE FIELD OVERWRITE version ON erp_import_link TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE erp_import_link_key ON erp_import_link FIELDS kind, external_id UNIQUE;

DEFINE EVENT OVERWRITE erp_import_link_version_moves ON TABLE erp_import_link
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"erp_import.stale","field":"version"}' };

DEFINE TABLE OVERWRITE erp_import_preview SCHEMAFULL;
DEFINE FIELD OVERWRITE role ON erp_import_preview TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE digest ON erp_import_preview TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE version ON erp_import_preview TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE erp_import_preview_role ON erp_import_preview FIELDS role UNIQUE;

DEFINE EVENT OVERWRITE erp_import_preview_version_moves ON TABLE erp_import_preview
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"erp_import.stale","field":"version"}' };

DEFINE TABLE OVERWRITE erp_import_screen SCHEMAFULL;
DEFINE FIELD OVERWRITE role ON erp_import_screen TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE file ON erp_import_screen TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE day ON erp_import_screen TYPE option<string>;
DEFINE INDEX OVERWRITE erp_import_screen_role ON erp_import_screen FIELDS role UNIQUE;

DEFINE TABLE OVERWRITE erp_import_report SCHEMAFULL;
DEFINE FIELD OVERWRITE role ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE file ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE line ON erp_import_report TYPE int;
DEFINE FIELD OVERWRITE external_id ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE outcome ON erp_import_report TYPE string;
DEFINE FIELD OVERWRITE code ON erp_import_report TYPE option<string>;

-- @@ stock__extends 0
DEFINE FIELD OVERWRITE stock_lot_tracked ON product TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE stock_serial_tracked ON product TYPE bool DEFAULT false;

DEFINE EVENT OVERWRITE stock_product_unit_is_frozen_once_it_has_moved ON TABLE product
    WHEN $event = "UPDATE" AND $after.unit != $before.unit
    THEN {
        LET $moved = (SELECT count() AS n FROM stock_move
                      WHERE product = $after.id GROUP ALL)[0].n ?? 0;
        IF $moved > 0 {
            THROW '{"code":"stock.unit_is_frozen_once_it_has_moved","field":"unit"}'
        };
    };

DEFINE EVENT OVERWRITE stock_batches_are_decided_before_the_first_move ON TABLE product
    WHEN $event = "UPDATE" AND $after.stock_lot_tracked != $before.stock_lot_tracked
    THEN {
        LET $moved = (SELECT count() AS n FROM stock_move
                      WHERE product = $after.id GROUP ALL)[0].n ?? 0;
        IF $moved > 0 {
            THROW '{"code":"stock.batches_are_decided_before_the_first_move","field":"batches"}'
        };
    };

DEFINE EVENT OVERWRITE stock_serials_only_over_units_on_serials ON TABLE product
    WHEN $event = "UPDATE" AND $after.stock_serial_tracked = true AND $before.stock_serial_tracked != true
    THEN {
        IF $after.stock_lot_tracked != true {
            THROW '{"code":"stock.serials_need_batches","field":"serials"}'
        };
        LET $loose = (SELECT VALUE qty FROM stock_on_hand
                      WHERE product = $after.id AND location.kind = 'internal'
                        AND qty != 0dec AND (lot = NONE OR qty > 1dec OR qty < 0dec));
        IF array::len($loose) > 0 {
            THROW '{"code":"stock.serials_need_units_on_serials","field":"serials"}'
        };
    };

-- @@ accounting__extends 0
DEFINE FIELD OVERWRITE accounting_account ON tax COMPUTED
    IF side = 'sale' THEN '391' ELSE '191' END;

-- @@ pos__extends 0
DEFINE FIELD OVERWRITE pos_sale ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE pos_invoice_of_sale ON invoice FIELDS pos_sale UNIQUE;

-- @@ repair__extends 0
DEFINE FIELD OVERWRITE repair_warranty_months ON product TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 120);
