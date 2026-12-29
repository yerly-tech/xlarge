-- crm, schema version 15. Keep a credit reservation pending until the wallet pays.
--
-- crm, schema version 14 (spec 091, spec 174, spec 175, spec 178, spec 196, spec 199): leads in the
-- workspace's own pipeline, their activities, the reasons a lead is lost, the
-- website's form, and deals on one or more pipelines. The default pipeline is
-- Sales. A duplicate is merged into the older lead: the newer one stays, marked
-- with the lead it joined, and a merge row keeps the pair (spec 178, A36).
-- A deal is not a lead. Nothing here is invented for a lead already won.
-- A deal is active, won or lost, apart from its stage, the same three a
-- lead already has. A row from before this field reads as active.
--
-- Nothing derivable is stored: a stage's count and expected revenue, and the
-- pipeline's first stage, are read from the leads and the stages' order
-- (docs/invariants.md 342, 343, 347, 348). A lead's state (active, won,
-- lost) is apart from its stage, so a lead reopened is back where it was.
-- A deal's figures count the active ones and sum won and lost apart.

-- A stage of the pipeline: a name the owner types, or a dictionary code for
-- the four sown (`crm.stage.new` …), which every reader reads in their own
-- language; an order; archived, it takes no new lead.
DEFINE TABLE OVERWRITE crm_stage SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE name ON crm_stage TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE position ON crm_stage TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON crm_stage TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_stage TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_stage_version_moves ON TABLE crm_stage
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };
-- A stage a lead is in is archived and never removed. A stage a deal is in
-- stays too: the deal's stage link would otherwise point at a record that
-- is gone. A lead that has already moved does not block the old stage.
-- What "was in" means is not stored, so it is not enforced here.
DEFINE EVENT OVERWRITE crm_stage_with_leads_stays ON TABLE crm_stage
    WHEN $event = "DELETE"
         AND (
             array::len(SELECT VALUE id FROM crm_lead WHERE stage = $before.id LIMIT 1) > 0
             OR array::len(SELECT VALUE id FROM crm_deal WHERE stage = $before.id LIMIT 1) > 0
         )
    THEN { THROW '{"code":"crm.stage_in_use"}' };

-- Why a lead was lost: a short list the owner keeps.
DEFINE TABLE OVERWRITE crm_reason SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE name ON crm_reason TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE archived ON crm_reason TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_reason TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_reason_version_moves ON TABLE crm_reason
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_lead SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE title ON crm_lead TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE company ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
-- The person to talk to, their address and their phone, and what they wrote
-- on the website: somebody's personal data (module.toml's [[personal]]).
DEFINE FIELD OVERWRITE contact ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE email ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 254;
DEFINE FIELD OVERWRITE phone ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE FIELD OVERWRITE message ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE source ON crm_lead TYPE string DEFAULT 'manual'
    ASSERT $value IN ['manual', 'website', 'referral', 'event', 'phone', 'other', 'whatsapp', 'mined', 'revealed'];
DEFINE FIELD OVERWRITE salesperson ON crm_lead TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
-- What it may be worth and how likely, nought when nobody said (367).
DEFINE FIELD OVERWRITE worth ON crm_lead TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE likelihood ON crm_lead TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 100;
-- How hot the lead is. Low is the start; the four steps show as stars
-- (spec 196). A row from before this field is filled below.
DEFINE FIELD OVERWRITE priority ON crm_lead TYPE string DEFAULT 'low'
    ASSERT $value IN ['low', 'medium', 'high', 'very_high'];
-- Who sent this lead. A name, personal, erased with the contact.
DEFINE FIELD OVERWRITE referred_by ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE closes_on ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
-- The region an assignment rule matches. Empty matches only a rule that names none.
DEFINE FIELD OVERWRITE region ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE partner ON crm_lead TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
-- A stage of this workspace's (365).
DEFINE FIELD OVERWRITE stage ON crm_lead TYPE record<crm_stage>
    ASSERT record::exists($value);
-- A new lead is active (352, 370).
DEFINE FIELD OVERWRITE state ON crm_lead TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'won', 'lost'];
DEFINE FIELD OVERWRITE lost_reason ON crm_lead TYPE option<record<crm_reason>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE lost_note ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- The workspace's day it was won or lost, written by the action (rule 15).
DEFINE FIELD OVERWRITE decided_on ON crm_lead TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON crm_lead TYPE datetime DEFAULT time::now() READONLY;
-- When the card was last written, on the workspace clock. None on a lead
-- written before this field: the merge then treats it as never changed
-- since it was opened.
DEFINE FIELD OVERWRITE updated_at ON crm_lead TYPE option<datetime>;
-- Set when this lead was merged into an older one. The row stays. Lists
-- and the figures skip it. The words a person reads live in the dictionary
-- (`crm.field.merged_into`); this is the id that was kept.
DEFINE FIELD OVERWRITE merged_into ON crm_lead TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE version ON crm_lead TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_lead_stage ON crm_lead FIELDS stage, state;
DEFINE INDEX OVERWRITE crm_lead_partner ON crm_lead FIELDS partner;
-- Active to won or lost, and back to active; nothing else (356).
DEFINE EVENT OVERWRITE crm_lead_a_move_is_one_of_its_ways ON TABLE crm_lead
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'won'], ['active', 'lost'], ['won', 'active'], ['lost', 'active']]
    THEN { THROW '{"code":"crm.cannot_move","field":"state"}' };
-- Lost, it says why: one of the reasons, or words of its own.
DEFINE EVENT OVERWRITE crm_lead_lost_says_why ON TABLE crm_lead
    WHEN $event = "UPDATE" AND $after.state = 'lost' AND $before.state != 'lost'
         AND $after.lost_reason = NONE AND string::len(string::trim($after.lost_note ?? '')) = 0
    THEN { THROW '{"code":"crm.reason_needed","field":"reason"}' };
-- A lead goes into no archived stage.
DEFINE EVENT OVERWRITE crm_lead_into_an_open_stage ON TABLE crm_lead
    WHEN ($event = "CREATE" OR ($event = "UPDATE" AND $after.stage != $before.stage))
         AND $after.stage.archived = true
    THEN { THROW '{"code":"crm.stage_archived","field":"stage"}' };
DEFINE EVENT OVERWRITE crm_lead_version_moves ON TABLE crm_lead
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

-- Something done or to do about a lead, or about a deal, and never both.
DEFINE TABLE OVERWRITE crm_activity SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
-- Only on a lead this workspace has (351). Optional so a deal's to-do,
-- which names the deal instead, can be written. The event below the deal
-- table refuses a row that names neither or both.
DEFINE FIELD OVERWRITE lead ON crm_activity TYPE option<record<crm_lead>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE kind ON crm_activity TYPE string
    ASSERT $value IN ['call', 'meeting', 'email', 'note', 'todo'];
DEFINE FIELD OVERWRITE text ON crm_activity TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
-- The stage robot stores a dictionary code in `text` and sets this, so each
-- reader is shown the words in their own language. A person's to-do leaves
-- this false, and the letters they typed come back even when they are a code.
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

-- The website's inquiry form, one row: switched off until the owner says,
-- with the sentence the owner writes above its button and what it asks.
DEFINE TABLE OVERWRITE crm_form SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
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

-- What the form took on one of the workspace's days, moved in the statement
-- that keeps an inquiry: never past two hundred.
DEFINE TABLE OVERWRITE crm_form_day SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE taken ON crm_form_day TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 200;

-- A pipeline of stages (spec 174). Sales is the default, sown and carried
-- as the dictionary code `crm.pipeline.sales`, read in the reader's language.
DEFINE TABLE OVERWRITE crm_pipeline SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE name ON crm_pipeline TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE position ON crm_pipeline TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON crm_pipeline TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_pipeline_version_moves ON TABLE crm_pipeline
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

-- Which pipeline a stage belongs to, how many whole days a deal may sit
-- there, and the one robot action. A stage written after this ships names
-- its pipeline; a stage already stored is attached by the recompute below.
DEFINE FIELD OVERWRITE pipeline ON crm_stage TYPE option<record<crm_pipeline>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE days ON crm_stage TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE robot ON crm_stage TYPE option<string>
    ASSERT $value = NONE OR $value IN ['remind', 'todo', 'quote'];
DEFINE EVENT OVERWRITE crm_stage_needs_a_pipeline ON TABLE crm_stage
    WHEN $event = "CREATE" AND $after.pipeline = NONE
    THEN { THROW '{"code":"crm.no_pipeline","field":"pipeline"}' };

-- The pipeline a won lead's deal opens in, when the salesperson picks one.
-- None on a lead won before this, and no deal is written for that lead.
DEFINE FIELD OVERWRITE won_pipeline ON crm_lead TYPE option<record<crm_pipeline>>
    ASSERT $value = NONE OR record::exists($value);

-- A recurring plan: monthly, yearly or a number of months the owner names
-- (spec 196). The built-in names are dictionary
-- codes; a plan the owner adds keeps the words they typed.
DEFINE TABLE OVERWRITE crm_recurring_plan SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE name ON crm_recurring_plan TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE months ON crm_recurring_plan TYPE int
    ASSERT $value >= 0 AND $value <= 1200;
DEFINE FIELD OVERWRITE position ON crm_recurring_plan TYPE int DEFAULT 10
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON crm_recurring_plan TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_recurring_plan TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_recurring_plan_name ON crm_recurring_plan FIELDS company_ref, name UNIQUE;
DEFINE EVENT OVERWRITE crm_recurring_plan_version_moves ON TABLE crm_recurring_plan
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

-- A deal: the live sale, apart from the lead (spec 174). The pipeline is
-- the stage's, not a second copy. `quote` is the draft's id as text, so
-- this schema does not require the sales tables. Contact, e-mail, phone
-- and message are personal (module.toml).
DEFINE TABLE OVERWRITE crm_deal SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE title ON crm_deal TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE partner ON crm_deal TYPE record<partner>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE amount ON crm_deal TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
-- Monthly recurring revenue, whole minor units of the workspace's currency at
-- `monthly_places`. None: the deal is not recurring.
-- The deal amount is a separate figure and is never divided into this.
DEFINE FIELD OVERWRITE monthly_kurus ON crm_deal TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
-- How many places the monthly figure was counted at. None is two: a figure
-- from before version 14, which is not rewritten.
DEFINE FIELD OVERWRITE monthly_places ON crm_deal TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 4);
-- A recurring plan and the amount one period of it comes to, in whole
-- minor units at `recurring_places` (spec 196). The plan's months turn that into the monthly figure
-- above; the amount is never divided into the deal's own amount.
DEFINE FIELD OVERWRITE recurring_plan ON crm_deal TYPE option<record<crm_recurring_plan>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE recurring_kurus ON crm_deal TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE recurring_places ON crm_deal TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 4);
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
DEFINE FIELD OVERWRITE region ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE entered_on ON crm_deal TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE robot_on ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE quote ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 80;
-- Active, won or lost, apart from the stage (spec 174, decided
-- 2026-11-08). A new deal is active. A row from before the field is filled
-- by the recompute below.
DEFINE FIELD OVERWRITE state ON crm_deal TYPE string DEFAULT 'active'
    ASSERT $value IN ['active', 'won', 'lost'];
DEFINE FIELD OVERWRITE lost_reason ON crm_deal TYPE option<record<crm_reason>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE lost_note ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
-- The workspace's day it was won or lost. Cleared when it is reopened.
DEFINE FIELD OVERWRITE decided_on ON crm_deal TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE created_at ON crm_deal TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON crm_deal TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_deal_stage ON crm_deal FIELDS stage, state;
-- One deal per lead. A unique index skips NONE, so many deals may name no
-- lead, and two wins cannot insert two deals for the same one.
DEFINE INDEX OVERWRITE crm_deal_lead ON crm_deal FIELDS lead UNIQUE;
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
-- Active to won or lost, and back to active; nothing else. A missing state
-- filled by the recompute is not one of those moves.
DEFINE EVENT OVERWRITE crm_deal_a_move_is_one_of_its_ways ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $before.state != NONE AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['active', 'won'], ['active', 'lost'], ['won', 'active'], ['lost', 'active']]
    THEN { THROW '{"code":"crm.deal_cannot_move","field":"state"}' };
-- Lost, it names one of the reasons spec 091 already keeps. A note alone is not enough.
DEFINE EVENT OVERWRITE crm_deal_lost_says_why ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $after.state = 'lost' AND $before.state != 'lost'
         AND $after.lost_reason = NONE
    THEN { THROW '{"code":"crm.reason_needed","field":"reason"}' };
-- A won or lost deal stays in its stage. Reopening does not change the stage.
DEFINE EVENT OVERWRITE crm_deal_a_closed_one_stays ON TABLE crm_deal
    WHEN $event = "UPDATE" AND $before.state != NONE AND $before.state != 'active'
         AND $after.stage != $before.stage
    THEN { THROW '{"code":"crm.closed","field":"stage"}' };

-- A deal's to-do names the deal. A lead's activity names the lead. One of
-- the two, never both, never neither.
DEFINE FIELD OVERWRITE deal ON crm_activity TYPE option<record<crm_deal>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE crm_activity_deal ON crm_activity FIELDS deal;
DEFINE EVENT OVERWRITE crm_activity_one_subject ON TABLE crm_activity
    WHEN $event = "CREATE"
         AND (($after.lead = NONE AND $after.deal = NONE)
              OR ($after.lead != NONE AND $after.deal != NONE))
    THEN { THROW '{"code":"crm.activity_subject"}' };

-- The owner's WhatsApp channel (spec 175): off until they turn it on. The
-- tokens and the App Secret live in `crm_whatsapp_secret`, sealed, and no
-- takeout carries that row (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE crm_whatsapp SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE open ON crm_whatsapp TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE public_url ON crm_whatsapp TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE phone_number_id ON crm_whatsapp TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 32;
DEFINE FIELD OVERWRITE version ON crm_whatsapp TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_whatsapp_version_moves ON TABLE crm_whatsapp
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_whatsapp_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed_token ON crm_whatsapp_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE sealed_app_secret ON crm_whatsapp_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE sealed_verify ON crm_whatsapp_secret TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON crm_whatsapp_secret TYPE string ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE set_at ON crm_whatsapp_secret TYPE datetime;

-- One conversation. The user id and the digits are each unique when present;
-- a row with neither filled does not collide with another (a unique index
-- skips NONE). The deal is not stored: it is the deal of the lead.
DEFINE TABLE OVERWRITE crm_whatsapp_thread SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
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
DEFINE INDEX OVERWRITE crm_whatsapp_thread_user ON crm_whatsapp_thread FIELDS company_ref, user_id UNIQUE;
DEFINE INDEX OVERWRITE crm_whatsapp_thread_phone ON crm_whatsapp_thread FIELDS company_ref, phone UNIQUE;
DEFINE EVENT OVERWRITE crm_whatsapp_thread_version_moves ON TABLE crm_whatsapp_thread
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

-- One inbound message, kept once by Meta's id. `other` is a marker that
-- something other than text arrived: no content, no media id.
DEFINE TABLE OVERWRITE crm_whatsapp_message SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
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

-- One reply a person sent. The words are optional so a later erasure can
-- empty them; a send only stores a non-empty body. No version of its own:
-- the thread's version is what the open card follows.
DEFINE TABLE OVERWRITE crm_whatsapp_reply SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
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

-- A reply intended before Meta is called. `pending_key` is set while that
-- send has not stored its reply, and a unique index skips NONE, so one text
-- is in flight once. `meta_id` is written when Meta accepts it, before the
-- reply row: a lost reply is stored again and Meta is not posted twice.
-- The body is personal and is erased with the lead.
DEFINE TABLE OVERWRITE crm_whatsapp_intent SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE thread ON crm_whatsapp_intent TYPE record<crm_whatsapp_thread>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE lead ON crm_whatsapp_intent TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE body ON crm_whatsapp_intent TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 2000);
DEFINE FIELD OVERWRITE by ON crm_whatsapp_intent TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE meta_id ON crm_whatsapp_intent TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE pending_key ON crm_whatsapp_intent TYPE option<string>
    ASSERT $value = NONE OR string::len($value) = 64;
DEFINE FIELD OVERWRITE at ON crm_whatsapp_intent TYPE datetime;
DEFINE INDEX OVERWRITE crm_whatsapp_intent_pending ON crm_whatsapp_intent FIELDS pending_key UNIQUE;
DEFINE INDEX OVERWRITE crm_whatsapp_intent_meta ON crm_whatsapp_intent FIELDS meta_id UNIQUE;

-- A delivery state for a reply this workspace sent, keyed by Meta's id. No text.
DEFINE TABLE OVERWRITE crm_whatsapp_receipt SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE reply ON crm_whatsapp_receipt TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE state ON crm_whatsapp_receipt TYPE string
    ASSERT $value IN ['sent', 'delivered', 'read', 'failed'];
DEFINE FIELD OVERWRITE at ON crm_whatsapp_receipt TYPE datetime;
DEFINE INDEX OVERWRITE crm_whatsapp_receipt_reply ON crm_whatsapp_receipt FIELDS reply UNIQUE;

-- A short label a person put on a lead (spec 178, A36). Merging joins the
-- names. The same name on one lead is one row.
DEFINE TABLE OVERWRITE crm_lead_tag SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE lead ON crm_lead_tag TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON crm_lead_tag TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE INDEX OVERWRITE crm_lead_tag_once ON crm_lead_tag FIELDS lead, name UNIQUE;

-- One merge: the lead that was kept, the lead that was archived into it,
-- and the two notes in full. The lead's own note holds the join up to its
-- existing limit. `other_state` is set only when the newer lead's state is
-- a move the books refuse, so that state is not thrown away.
DEFINE TABLE OVERWRITE crm_lead_merge SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE kept ON crm_lead_merge TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE merged ON crm_lead_merge TYPE record<crm_lead>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kept_note ON crm_lead_merge TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE merged_note ON crm_lead_merge TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
DEFINE FIELD OVERWRITE other_state ON crm_lead_merge TYPE option<string>
    ASSERT $value = NONE OR $value IN ['active', 'won', 'lost'];
DEFINE FIELD OVERWRITE created_at ON crm_lead_merge TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE crm_lead_merge_once ON crm_lead_merge FIELDS merged UNIQUE;

-- An assignment team and the order its members take turns (spec 178, A36).
-- The turn row's id is the team's id, so a team has one place in the rotation.
DEFINE TABLE OVERWRITE crm_team SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE name ON crm_team TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE archived ON crm_team TYPE bool DEFAULT false;
DEFINE INDEX OVERWRITE crm_team_name ON crm_team FIELDS company_ref, name UNIQUE;

DEFINE TABLE OVERWRITE crm_team_member SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE team ON crm_team_member TYPE record<crm_team>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE user ON crm_team_member TYPE record<app_user>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sequence ON crm_team_member TYPE int DEFAULT 0;
DEFINE INDEX OVERWRITE crm_team_member_once ON crm_team_member FIELDS team, user UNIQUE;

-- The first rule in sequence order that matches the region wins. An empty
-- region matches every lead and deal. A later, more specific rule does not
-- overtake an earlier one.
DEFINE TABLE OVERWRITE crm_assign_rule SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE sequence ON crm_assign_rule TYPE int DEFAULT 10;
DEFINE FIELD OVERWRITE region ON crm_assign_rule TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE team ON crm_assign_rule TYPE record<crm_team>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE archived ON crm_assign_rule TYPE bool DEFAULT false;

DEFINE TABLE OVERWRITE crm_assign_turn SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE at ON crm_assign_turn TYPE int DEFAULT 0 ASSERT $value >= 0;

-- A website visitor's company (spec 192, `website_crm_iap_reveal`). The
-- owner's switch is one row; a rule says which country and which page may be
-- revealed. The visitor's address is not one of these fields: it is sent once
-- to the provider and never kept.
DEFINE TABLE OVERWRITE crm_reveal SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE open ON crm_reveal TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_reveal TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_reveal_version_moves ON TABLE crm_reveal
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_reveal_rule SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
-- An empty country matches every country; two letters when it is named.
DEFINE FIELD OVERWRITE country ON crm_reveal_rule TYPE option<string>
    ASSERT $value = NONE OR string::len($value) = 2;
-- An empty page matches every page; otherwise it is the start of the path.
DEFINE FIELD OVERWRITE page ON crm_reveal_rule TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE enabled ON crm_reveal_rule TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON crm_reveal_rule TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE crm_reveal_rule_version_moves ON TABLE crm_reveal_rule
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

-- What one address answered. The address itself is not kept: its SHA-256 is
-- the key, so a visitor is looked up once and the row cannot be read back as
-- a person. No contact, e-mail or phone is part of it.
DEFINE TABLE OVERWRITE crm_reveal_lookup SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE ip_hash ON crm_reveal_lookup TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE company ON crm_reveal_lookup TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE domain ON crm_reveal_lookup TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 254;
DEFINE FIELD OVERWRITE country ON crm_reveal_lookup TYPE option<string>
    ASSERT $value = NONE OR string::len($value) = 2;
DEFINE FIELD OVERWRITE sector ON crm_reveal_lookup TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 120;
DEFINE FIELD OVERWRITE size ON crm_reveal_lookup TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 40;
DEFINE FIELD OVERWRITE business ON crm_reveal_lookup TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE at ON crm_reveal_lookup TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE crm_reveal_lookup_ip ON crm_reveal_lookup FIELDS company_ref, ip_hash UNIQUE;

-- A named list of activities applied to a lead in one step (spec 196). A
-- step says what, how many days after the
-- plan is applied, and who gets it.
DEFINE TABLE OVERWRITE crm_activity_plan SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE name ON crm_activity_plan TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE archived ON crm_activity_plan TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON crm_activity_plan TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_activity_plan_name ON crm_activity_plan FIELDS company_ref, name UNIQUE;
DEFINE EVENT OVERWRITE crm_activity_plan_version_moves ON TABLE crm_activity_plan
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };

DEFINE TABLE OVERWRITE crm_activity_plan_step SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE plan ON crm_activity_plan_step TYPE record<crm_activity_plan>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON crm_activity_plan_step TYPE string
    ASSERT $value IN ['call', 'meeting', 'email', 'note', 'todo'];
DEFINE FIELD OVERWRITE summary ON crm_activity_plan_step TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 2000;
DEFINE FIELD OVERWRITE days_after ON crm_activity_plan_step TYPE int DEFAULT 0
    ASSERT $value >= 0 AND $value <= 3650;
-- `salesperson`: the lead's own person; `person`: the one named below.
DEFINE FIELD OVERWRITE assignee ON crm_activity_plan_step TYPE string DEFAULT 'salesperson'
    ASSERT $value IN ['salesperson', 'person'];
DEFINE FIELD OVERWRITE person ON crm_activity_plan_step TYPE option<record<app_user>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE sequence ON crm_activity_plan_step TYPE int DEFAULT 10;
DEFINE FIELD OVERWRITE version ON crm_activity_plan_step TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE crm_activity_plan_step_plan ON crm_activity_plan_step FIELDS plan, sequence;
DEFINE EVENT OVERWRITE crm_activity_plan_step_version_moves ON TABLE crm_activity_plan_step
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"crm.stale","field":"version"}' };
DEFINE EVENT OVERWRITE crm_activity_plan_step_needs_a_person ON TABLE crm_activity_plan_step
    WHEN ($event = "CREATE" OR $event = "UPDATE")
         AND $after.assignee = 'person' AND $after.person = NONE
    THEN { THROW '{"code":"crm.plan_person","field":"person"}' };

-- One mining or reveal charge for one reference (the provider's id, the
-- company, or the hashed address). The row stays when the lead is not
-- stored, so the next run does not charge that company again.
DEFINE TABLE OVERWRITE crm_credit_once SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE kind ON crm_credit_once TYPE string
    ASSERT $value IN ['mining', 'reveal'];
DEFINE FIELD OVERWRITE reference ON crm_credit_once TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
-- Marks from before this field may already have been charged.
DEFINE FIELD OVERWRITE pending ON crm_credit_once TYPE bool DEFAULT false;
DEFINE INDEX OVERWRITE crm_credit_once_ref ON crm_credit_once FIELDS company_ref, kind, reference UNIQUE;

-- spec 199: every CRM row belongs to one legal company. `company_ref` is
-- separate because a lead's `company` is the prospect's employer and a reveal
-- lookup's `company` is the visitor's company name. Rows written before this
-- field read as the workspace's first company. Children are stamped from their
-- visible lead, deal, thread, team or plan by the application.
DEFINE FIELD OVERWRITE company_ref ON crm_stage TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_reason TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_lead TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_activity TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_form TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_form_day TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_pipeline TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_recurring_plan TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_deal TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp_secret TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp_thread TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp_message TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp_reply TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp_intent TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_whatsapp_receipt TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_lead_tag TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_lead_merge TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_team TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_team_member TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_assign_rule TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_assign_turn TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_reveal TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_reveal_rule TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_reveal_lookup TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_activity_plan TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_activity_plan_step TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE company_ref ON crm_credit_once TYPE record<company> DEFAULT type::record('company', 'the') VALUE $before.company_ref ?? $value ?? type::record('company', 'the');

-- Materialize the fallback once on an upgrade. Exact-company writes and
-- uniqueness checks then see the rows written before this field existed.
UPDATE crm_stage SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_reason SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_lead SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_activity SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_form SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_form_day SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_pipeline SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_recurring_plan SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_deal SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_whatsapp SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_whatsapp_secret SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_whatsapp_thread SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_whatsapp_message SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_whatsapp_reply SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_whatsapp_intent SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_whatsapp_receipt SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_lead_tag SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_lead_merge SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_team SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_team_member SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_assign_rule SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_assign_turn SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_reveal SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_reveal_rule SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_reveal_lookup SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;
UPDATE crm_activity_plan SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_activity_plan_step SET company_ref = type::record('company', 'the'), version = version + 1 WHERE company_ref = NONE;
UPDATE crm_credit_once SET company_ref = type::record('company', 'the') WHERE company_ref = NONE;

-- recompute
-- Existing stages become the default Sales pipeline. No deal is written
-- for a lead already won or lost. A deal written before it could be won or
-- lost reads as active. A second run changes nothing: Sales is created
-- once, only a stage still without a pipeline is attached, and only a deal
-- still without a state is filled. The version moves with that fill because
-- `crm_deal_version_moves` refuses a write that does not.
IF array::len(SELECT VALUE id FROM crm_pipeline WHERE name = 'crm.pipeline.sales' LIMIT 1) = 0 {
    CREATE crm_pipeline SET name = 'crm.pipeline.sales', position = 1;
};
LET $sales = (SELECT VALUE id FROM crm_pipeline WHERE name = 'crm.pipeline.sales' ORDER BY id LIMIT 1)[0];
UPDATE crm_stage SET pipeline = $sales, version = version + 1 WHERE pipeline = NONE;
UPDATE crm_deal SET state = 'active', version = version + 1 WHERE state = NONE;
UPDATE crm_lead SET priority = 'low', version = version + 1 WHERE priority = NONE;
