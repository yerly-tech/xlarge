-- campaigns, schema version 11. An SMS recipient stays unconfirmed until the send succeeds.
--
-- campaigns, schema version 10: withdraw consent by the erased record id.
--
-- campaigns, schema version 9 (comments only): a note names the rule it
-- keeps, not an internal review id. Versions 1 to 8 stay.
--
-- campaigns, schema version 8 (spec 123, spec 178 B43, spec 199, spec 201): e-mail campaigns to
-- the partners and addresses whose consent to be written to is recorded, sent
-- once, held to the mail limits and to a company's share of the day; the lists and saved
-- segments they are chosen from; an open and a click counted once a recipient;
-- a hard bounce that marks the address and a soft one that counts; who
-- withdrew; and what a campaign cost and brought back.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── campaigns ─────────────────────────────
DEFINE TABLE OVERWRITE campaign SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON campaign TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE title ON campaign TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE subject ON campaign TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON campaign TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 20000;
DEFINE FIELD OVERWRITE state ON campaign TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'scheduled', 'sending', 'sent', 'cancelled'];
DEFINE FIELD OVERWRITE send_at ON campaign TYPE option<datetime>;
-- What it cost, typed, in the workspace's currency.
DEFINE FIELD OVERWRITE cost ON campaign TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE created_by ON campaign TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON campaign TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON campaign TYPE int DEFAULT 1;
-- Personal content has a named purpose, action readers and a finite expiry.
DEFINE FIELD OVERWRITE readers ON campaign TYPE string DEFAULT 'campaigns.read'
    ASSERT $value = 'campaigns.read';
DEFINE FIELD OVERWRITE purpose ON campaign TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE retention_until ON campaign TYPE option<datetime>;
DEFINE EVENT OVERWRITE campaign_has_a_finite_purpose ON TABLE campaign
    WHEN $event = "CREATE" AND (
        $after.purpose = NONE
        OR string::len(string::trim($after.purpose ?? '')) = 0
        OR $after.retention_until = NONE
        OR $after.readers != 'campaigns.read'
    )
    THEN { THROW '{"code":"campaigns.retention_required","field":"retentionUntil"}' };
DEFINE INDEX OVERWRITE campaign_state ON campaign FIELDS company, state;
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

-- Who a campaign is for: each address once, a partner's where it is one;
-- waiting until the sending reaches it, then queued with the day, or skipped
-- with why.
-- The application reads recipients through their visible campaign; record
-- sessions keep this personal table at PERMISSIONS NONE.
DEFINE TABLE OVERWRITE campaign_recipient SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON campaign_recipient TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE campaign ON campaign_recipient TYPE record<campaign> READONLY;
-- Optional only so that an erasure leaves a row the schema accepts.
DEFINE FIELD OVERWRITE address ON campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
-- Not READONLY: erasing the person clears it with their address and name.
DEFINE FIELD OVERWRITE partner ON campaign_recipient TYPE option<record<partner>>;
DEFINE FIELD OVERWRITE name ON campaign_recipient TYPE option<string>;
DEFINE FIELD OVERWRITE state ON campaign_recipient TYPE string DEFAULT 'waiting'
    ASSERT $value IN ['waiting', 'queued', 'skipped'];
DEFINE FIELD OVERWRITE reason ON campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR $value IN ['no_consent', 'withdrawn', 'bounced'];
DEFINE FIELD OVERWRITE queued_on ON campaign_recipient TYPE option<string>;
-- The withdrawal link's key, kept as its digest only.
DEFINE FIELD OVERWRITE token_hash ON campaign_recipient TYPE option<string>;
-- Which subject of a trial this recipient was sent, and whether that mail
-- was opened. Absent when the campaign has no trial. Not part of the
-- recipient the screen reads.
DEFINE FIELD OVERWRITE variant ON campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR $value IN ['a', 'b'];
DEFINE FIELD OVERWRITE opened ON campaign_recipient TYPE bool DEFAULT false;
-- An open and a click, each counted once a recipient whatever a mail program
-- asks for the pixel or the link again (gap B43).
DEFINE FIELD OVERWRITE opened_at ON campaign_recipient TYPE option<datetime>;
DEFINE FIELD OVERWRITE clicked_at ON campaign_recipient TYPE option<datetime>;
-- A bounce of this recipient's mail: hard or soft, and the day it was known.
DEFINE FIELD OVERWRITE bounced_on ON campaign_recipient TYPE option<string>;
DEFINE FIELD OVERWRITE bounce_kind ON campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR $value IN ['hard', 'soft'];
-- Each address once a campaign, kept by the adding statement; the outbox
-- queues one mail a campaign and address whatever happens (its `once`).
DEFINE INDEX OVERWRITE campaign_recipient_address ON campaign_recipient FIELDS campaign, address;
DEFINE INDEX OVERWRITE campaign_recipient_token ON campaign_recipient FIELDS token_hash;
DEFINE INDEX OVERWRITE campaign_recipient_queued ON campaign_recipient FIELDS company, queued_on;

-- How many campaign mails were queued in one company on a day, counted in the
-- statement that claims a recipient, so two sending passes at once meet on
-- this one row and never pass that company's share together.
DEFINE TABLE OVERWRITE campaign_day SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON campaign_day TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE queued ON campaign_day TYPE int DEFAULT 0 ASSERT $value >= 0;

-- ───────────────────────────── consent ─────────────────────────────
--
-- Consent to be written to, as the business recorded it: an address, the
-- partner it is where it is one, the day and how it was given, and the day
-- it was withdrawn. Turkey's commercial message register (IYS) is the
-- morning list's.
DEFINE TABLE OVERWRITE contact_consent SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON contact_consent TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
-- Optional only so that an erasure leaves a row the schema accepts; the
-- unique index skips none.
DEFINE FIELD OVERWRITE address ON contact_consent TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
-- The digest is the only address evidence left after erasure. It lets a later
-- send honour the withdrawal without retaining the address itself.
DEFINE FIELD OVERWRITE address_hash ON contact_consent TYPE option<string>
    ASSERT $value = NONE OR string::len($value) = 64;
DEFINE INDEX OVERWRITE contact_consent_address ON contact_consent FIELDS company, address UNIQUE;
DEFINE INDEX OVERWRITE contact_consent_hash ON contact_consent FIELDS company, address_hash;
DEFINE FIELD OVERWRITE partner ON contact_consent TYPE option<record<partner>>;
DEFINE FIELD OVERWRITE given_on ON contact_consent TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE how ON contact_consent TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 500;
DEFINE FIELD OVERWRITE withdrawn_on ON contact_consent TYPE option<string>;
DEFINE FIELD OVERWRITE version ON contact_consent TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE contact_consent_version_moves ON TABLE contact_consent
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
         AND NOT ($after.address = NONE AND $after.address_hash != NONE
                  AND $before.withdrawn_on = NONE AND $after.withdrawn_on != NONE)
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };
-- Erasure is also an objection: the digest-only evidence expires three years
-- from this withdrawal, not from the date on which consent was first given.
DEFINE EVENT OVERWRITE contact_consent_erasure_withdraws ON TABLE contact_consent
    WHEN $event = "UPDATE" AND $before.address != NONE AND $after.address = NONE
         AND $after.address_hash != NONE AND $after.withdrawn_on = NONE
    THEN {
        UPDATE type::record('contact_consent', record::id($after.id))
            SET withdrawn_on = time::format(time::now(), '%Y-%m-%d');
    };

-- ───────────────────────────── return ─────────────────────────────
--
-- A lead or a sales order naming the campaign that brought it, once.
DEFINE TABLE OVERWRITE campaign_return SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON campaign_return TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE campaign ON campaign_return TYPE record<campaign> READONLY;
DEFINE FIELD OVERWRITE kind ON campaign_return TYPE string READONLY
    ASSERT $value IN ['lead', 'order'];
DEFINE FIELD OVERWRITE ref ON campaign_return TYPE string READONLY;
DEFINE INDEX OVERWRITE campaign_return_once ON campaign_return FIELDS company, kind, ref UNIQUE;

-- ───────────────────────────── settings ─────────────────────────────
--
-- Nothing is sent until the owner turns sending on for this company.
DEFINE TABLE OVERWRITE campaigns_settings SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON campaigns_settings TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE sending_on ON campaigns_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON campaigns_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE campaigns_settings_version_moves ON TABLE campaigns_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };

-- A subject trial (gap B35): subject A is the campaign's own subject.
-- `sample` recipients are sent A and B in turn. After `wait_hours` from the
-- first of those, the subject that was opened more goes to the rest; a tie
-- keeps A. One trial a campaign.
DEFINE TABLE OVERWRITE campaign_trial SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON campaign_trial TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE campaign ON campaign_trial TYPE record<campaign> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE subject_b ON campaign_trial TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE sample ON campaign_trial TYPE int
    ASSERT $value >= 2 AND $value <= 10000;
DEFINE FIELD OVERWRITE wait_hours ON campaign_trial TYPE int
    ASSERT $value >= 1 AND $value <= 168;
DEFINE FIELD OVERWRITE started_at ON campaign_trial TYPE option<datetime>;
DEFINE FIELD OVERWRITE taken ON campaign_trial TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE opens_a ON campaign_trial TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE opens_b ON campaign_trial TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE winner ON campaign_trial TYPE option<string>
    ASSERT $value = NONE OR $value IN ['a', 'b'];
DEFINE FIELD OVERWRITE version ON campaign_trial TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE campaign_trial_campaign ON campaign_trial FIELDS campaign UNIQUE;
DEFINE EVENT OVERWRITE campaign_trial_version_moves ON TABLE campaign_trial
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };

-- ───────────────────────────── lists and segments ─────────────────────────────
--
-- A list somebody keeps: a name and the addresses added to it. A segment is a
-- saved filter over the contacts whose consent stands; adding either to a
-- campaign still takes only those who agreed on that day (gap B43).
DEFINE TABLE OVERWRITE mailing_list SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mailing_list TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE name ON mailing_list TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE description ON mailing_list TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 1000;
DEFINE FIELD OVERWRITE created_at ON mailing_list TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON mailing_list TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON mailing_list TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON mailing_list TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mailing_list_version_moves ON TABLE mailing_list
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };

-- One address on a list, once. Its address is a person's, like a recipient's.
DEFINE TABLE OVERWRITE mailing_list_member SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON mailing_list_member TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE list ON mailing_list_member TYPE record<mailing_list> READONLY;
DEFINE FIELD OVERWRITE address ON mailing_list_member TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE partner ON mailing_list_member TYPE option<record<partner>>;
DEFINE FIELD OVERWRITE name ON mailing_list_member TYPE option<string>;
DEFINE FIELD OVERWRITE added_at ON mailing_list_member TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE mailing_list_member_once ON mailing_list_member FIELDS list, address UNIQUE;
DEFINE INDEX OVERWRITE mailing_list_member_address ON mailing_list_member FIELDS company, address;

-- A saved filter over contacts who agreed: a list it starts from, a partner
-- kind and city, and words an address contains.
DEFINE TABLE OVERWRITE mailing_segment SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mailing_segment TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE name ON mailing_segment TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE list ON mailing_segment TYPE option<record<mailing_list>>;
DEFINE FIELD OVERWRITE kind ON mailing_segment TYPE option<string>;
DEFINE FIELD OVERWRITE city ON mailing_segment TYPE option<string>;
DEFINE FIELD OVERWRITE query ON mailing_segment TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE created_at ON mailing_segment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON mailing_segment TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON mailing_segment TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON mailing_segment TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mailing_segment_version_moves ON TABLE mailing_segment
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };

-- ───────────────────────────── opens, clicks and bounces ─────────────────────────────
--
-- One link of a campaign mail, kept by the digest of its address, so the
-- click route moves to it without being able to name anywhere else.
DEFINE TABLE OVERWRITE campaign_link SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON campaign_link TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE campaign ON campaign_link TYPE record<campaign> READONLY;
DEFINE FIELD OVERWRITE digest ON campaign_link TYPE string READONLY
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE url ON campaign_link TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE INDEX OVERWRITE campaign_link_once ON campaign_link FIELDS campaign, digest UNIQUE;

-- A bounce of one campaign mail to one address, once: `hard` is the mail
-- server's permanent refusal, `soft` a temporary one it gave up on.
DEFINE TABLE OVERWRITE campaign_bounce SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON campaign_bounce TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE campaign ON campaign_bounce TYPE record<campaign> READONLY;
DEFINE FIELD OVERWRITE address ON campaign_bounce TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE kind ON campaign_bounce TYPE string READONLY
    ASSERT $value IN ['hard', 'soft'];
DEFINE FIELD OVERWRITE why ON campaign_bounce TYPE option<string>;
DEFINE FIELD OVERWRITE at ON campaign_bounce TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE campaign_bounce_once ON campaign_bounce FIELDS campaign, address UNIQUE;

-- What is known of an address in one company: a hard bounce stops every later
-- mail to it there; a soft one is counted and does not.
DEFINE TABLE OVERWRITE address_bounce SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON address_bounce TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE address ON address_bounce TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE hard ON address_bounce TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE soft ON address_bounce TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE why ON address_bounce TYPE option<string>;
DEFINE FIELD OVERWRITE last_on ON address_bounce TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE INDEX OVERWRITE address_bounce_address ON address_bounce FIELDS company, address UNIQUE;

-- ───────────────────────────── SMS campaigns, schema version 4 (spec 192) ─────────────────────────────
--
-- An SMS campaign is separate from the e-mail one: a phone is not an address,
-- and text costs money. It goes only to a number with current IYS evidence
-- and which is not on the communication module's opt-out list. Nothing is sent
-- until a person sends it.
DEFINE TABLE OVERWRITE sms_campaign SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON sms_campaign TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE title ON sms_campaign TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON sms_campaign TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 1000;
DEFINE FIELD OVERWRITE state ON sms_campaign TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'sent'];
DEFINE FIELD OVERWRITE sent_at ON sms_campaign TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON sms_campaign TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON sms_campaign TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE readers ON sms_campaign TYPE string DEFAULT 'campaigns.read'
    ASSERT $value = 'campaigns.read';
DEFINE FIELD OVERWRITE purpose ON sms_campaign TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 500);
DEFINE FIELD OVERWRITE retention_until ON sms_campaign TYPE option<datetime>;
DEFINE EVENT OVERWRITE sms_campaign_has_a_finite_purpose ON TABLE sms_campaign
    WHEN $event = "CREATE" AND (
        $after.purpose = NONE
        OR string::len(string::trim($after.purpose ?? '')) = 0
        OR $after.retention_until = NONE
        OR $after.readers != 'campaigns.read'
    )
    THEN { THROW '{"code":"campaigns.retention_required","field":"retentionUntil"}' };
DEFINE EVENT OVERWRITE sms_campaign_version_moves ON TABLE sms_campaign
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"campaigns.stale","field":"version"}' };
DEFINE EVENT OVERWRITE sms_campaign_is_kept ON TABLE sms_campaign
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"campaigns.kept"}' };

DEFINE TABLE OVERWRITE sms_campaign_recipient SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON sms_campaign_recipient TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE campaign ON sms_campaign_recipient TYPE record<sms_campaign> READONLY;
DEFINE FIELD OVERWRITE phone ON sms_campaign_recipient TYPE option<string>;
DEFINE FIELD OVERWRITE name ON sms_campaign_recipient TYPE option<string>;
-- A legacy cache only. The evidence table, not this flag, decides a send.
DEFINE FIELD OVERWRITE iys_consent ON sms_campaign_recipient TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE state ON sms_campaign_recipient TYPE string DEFAULT 'waiting'
    ASSERT $value IN ['waiting', 'unconfirmed', 'sent', 'skipped'];
DEFINE FIELD OVERWRITE reason ON sms_campaign_recipient TYPE option<string>
    ASSERT $value = NONE OR $value IN ['no_consent', 'no_evidence', 'refused', 'withdrawn', 'stale_evidence', 'opted_out', 'not_configured'];
DEFINE FIELD OVERWRITE sent_at ON sms_campaign_recipient TYPE option<datetime>;
DEFINE INDEX OVERWRITE sms_campaign_recipient_once ON sms_campaign_recipient FIELDS campaign, phone UNIQUE;

-- spec 201 round 4: registry evidence is separate from the recipient's cache.
-- One current answer per company and number, readable only through its action.
DEFINE TABLE OVERWRITE iys_evidence SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE company ON iys_evidence TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE phone ON iys_evidence TYPE option<string>;
DEFINE FIELD OVERWRITE phone_hash ON iys_evidence TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE registry_ref ON iys_evidence TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE status ON iys_evidence TYPE string
    ASSERT $value IN ['approved', 'refused', 'withdrawn'];
DEFINE FIELD OVERWRITE checked_at ON iys_evidence TYPE datetime;
DEFINE FIELD OVERWRITE valid_until ON iys_evidence TYPE option<datetime>;
DEFINE FIELD OVERWRITE withdrawn_at ON iys_evidence TYPE option<datetime>;
DEFINE INDEX OVERWRITE iys_evidence_number ON iys_evidence FIELDS company, phone_hash UNIQUE;
DEFINE EVENT OVERWRITE iys_approval_has_validity ON TABLE iys_evidence
    WHEN ($event = 'CREATE' OR $event = 'UPDATE') AND $after.status = 'approved'
         AND $after.valid_until = NONE
    THEN { THROW '{"code":"campaigns.iys_validity_required","field":"validUntil"}' };
DEFINE EVENT OVERWRITE iys_erasure_withdraws ON TABLE iys_evidence
    WHEN $event = 'UPDATE' AND $before.phone != NONE AND $after.phone = NONE
    THEN {
        UPDATE type::record('iys_evidence', record::id($after.id))
            SET status = 'withdrawn', withdrawn_at = time::now();
    };

-- spec 201: existing campaigns keep their legacy lack of an expiry visible;
-- the send path refuses them until a new campaign with a finite policy is made.
UPDATE campaign SET readers = 'campaigns.read', version = version + 1 WHERE readers = NONE;
UPDATE sms_campaign SET readers = 'campaigns.read', version = version + 1 WHERE readers = NONE;
UPDATE contact_consent SET address_hash = crypto::sha256(string::lowercase(string::trim(address))),
    version = version + 1
    WHERE address != NONE AND address_hash = NONE;

-- spec 199: rows written before the company wall belong to the first company.
UPDATE campaign SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE campaign_recipient SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE campaign_day SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE contact_consent SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE campaign_return SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE campaigns_settings SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE campaign_trial SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE mailing_list SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE mailing_list_member SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE mailing_segment SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE campaign_link SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE campaign_bounce SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE address_bounce SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE sms_campaign SET company = type::record('company', 'the'), version = version + 1 WHERE company = NONE;
UPDATE sms_campaign_recipient SET company = type::record('company', 'the') WHERE company = NONE;
UPDATE iys_evidence SET company = type::record('company', 'the') WHERE company = NONE;

-- 8: the partner on a recipient, a list member and a consent is a link to
-- partners, so erasing that customer clears the copy.
UPDATE campaign_recipient SET partner = type::record('partner', partner)
    WHERE partner != NONE AND type::is_string(partner);
UPDATE mailing_list_member SET partner = type::record('partner', partner)
    WHERE partner != NONE AND type::is_string(partner);
UPDATE contact_consent SET partner = type::record('partner', partner),
    version = version + 1
    WHERE partner != NONE AND type::is_string(partner);
