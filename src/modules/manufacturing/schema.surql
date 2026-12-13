-- manufacturing, schema version 12 (spec 092; spec 199): work centres, bills of
-- materials and the orders that make goods by them. Version 3 (spec 116): the
-- shop floor's runs, the state log and the reasons, at the end. Version 6
-- (spec 178): a bill's by-products and the copy an order keeps of them.
-- Version 7: a component's scrap percentage, and an instruction file on an
-- operation. Version 9 (spec 178): an operation may wait for another, and
-- may name an alternative work centre. Version 10 (spec 178): an unbuild
-- puts a done order's goods back into the components, and keeps the batches.
-- The moves carry no value the caller chose: the shelf is costed at the
-- average. Where completing posted an operations cost, unbuild reverses that
-- entry once (`production.conversion_back`).
--
-- A bill is edited freely; an order confirmed keeps its own copy of the bill,
-- scaled to what it makes, and the copy never changes after (docs/
-- invariants.md 293, 294). An order moves draft → confirmed → in progress →
-- completing → done, or is cancelled before it is done (304 to 308).
-- Completing is three writes, each whole: the order out of progress at the
-- version read (so two completions at once leave one), each component off
-- the order's shelf through stock's own move and the goods made onto it
-- carrying what they cost, and the order done with the books told what the
-- operations added. A component short puts back the rest and the order back
-- in progress.

DEFINE TABLE OVERWRITE mfg_centre SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_centre TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON mfg_centre TYPE string
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 30;
DEFINE FIELD OVERWRITE code_key ON mfg_centre VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE mfg_centre_code ON mfg_centre FIELDS company, code_key UNIQUE;
DEFINE FIELD OVERWRITE name ON mfg_centre TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
-- What an hour there costs, in the workspace's currency.
DEFINE FIELD OVERWRITE rate ON mfg_centre TYPE decimal ASSERT $value >= 0dec;
-- No limit until one is set (313).
DEFINE FIELD OVERWRITE minutes_a_day ON mfg_centre TYPE option<int>
    ASSERT $value = NONE OR ($value > 0 AND $value <= 1440);
DEFINE FIELD OVERWRITE active ON mfg_centre TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE version ON mfg_centre TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mfg_centre_version_moves ON TABLE mfg_centre
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };

-- A bill: what a product is made of and how, for a run that yields so many.
DEFINE TABLE OVERWRITE mfg_bill SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_bill TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE product ON mfg_bill TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON mfg_bill TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 120;
-- One unless another is said (316).
DEFINE FIELD OVERWRITE yields ON mfg_bill TYPE decimal DEFAULT 1dec ASSERT $value > 0dec;
-- Active when new (297).
DEFINE FIELD OVERWRITE active ON mfg_bill TYPE bool DEFAULT true;
-- A phantom bill is a kit: it is never made, it explodes into its components.
DEFINE FIELD OVERWRITE kind ON mfg_bill TYPE string DEFAULT 'normal'
    ASSERT $value IN ['normal', 'phantom'];
-- Its components: products of this workspace's (300), other than the one made.
DEFINE FIELD OVERWRITE parts ON mfg_bill TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE parts.* ON mfg_bill TYPE object;
DEFINE FIELD OVERWRITE parts.*.product ON mfg_bill TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE parts.*.sku ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE parts.*.name ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE parts.*.qty ON mfg_bill TYPE decimal ASSERT $value > 0dec;
-- Extra material a run expects to lose, as a percentage of the line (spec 178).
DEFINE FIELD OVERWRITE parts.*.scrap_pct ON mfg_bill TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
-- By-products of a run (spec 178): so many, and the percentage of the order's
-- cost each one takes. The shares add up to 100 at most. The finished goods
-- keep what the shares, cut down to the cent, do not take.
DEFINE FIELD OVERWRITE byproducts ON mfg_bill TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE byproducts.* ON mfg_bill TYPE object;
DEFINE FIELD OVERWRITE byproducts.*.product ON mfg_bill TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE byproducts.*.sku ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE byproducts.*.name ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE byproducts.*.qty ON mfg_bill TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE byproducts.*.share ON mfg_bill TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
-- Its operations, in order, each at a work centre of this workspace's (299).
DEFINE FIELD OVERWRITE steps ON mfg_bill TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE steps.* ON mfg_bill TYPE object;
DEFINE FIELD OVERWRITE steps.*.name ON mfg_bill TYPE string;
DEFINE FIELD OVERWRITE steps.*.centre ON mfg_bill TYPE record<mfg_centre>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE steps.*.minutes ON mfg_bill TYPE decimal ASSERT $value >= 0dec;
-- A PDF or a picture that says how the operation is done, as an attachment id.
DEFINE FIELD OVERWRITE steps.*.instruction ON mfg_bill TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0 AND string::len($value) <= 40;
-- The operation this one waits for, by that operation's name, and the
-- other work centre's id, used when this one has no minutes left that
-- day (spec 178). The write checks the centre exists.
DEFINE FIELD OVERWRITE steps.*.depends_on ON mfg_bill TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE steps.*.alternative ON mfg_bill TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE version ON mfg_bill TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE mfg_bill_product ON mfg_bill FIELDS product;
DEFINE EVENT OVERWRITE mfg_bill_makes_nothing_of_itself ON TABLE mfg_bill
    WHEN $event IN ["CREATE", "UPDATE"]
         AND ($after.product IN $after.parts.*.product
              OR $after.product IN ($after.byproducts ?? []).*.product)
    THEN { THROW '{"code":"manufacturing.made_of_itself","field":"product"}' };
DEFINE EVENT OVERWRITE mfg_bill_shares_fit ON TABLE mfg_bill
    WHEN $event IN ["CREATE", "UPDATE"]
         AND math::sum(($after.byproducts ?? []).*.share) > 100dec
    THEN { THROW '{"code":"manufacturing.shares_over","field":"share"}' };
DEFINE EVENT OVERWRITE mfg_bill_version_moves ON TABLE mfg_bill
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };

DEFINE TABLE OVERWRITE mfg_order SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_order TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON mfg_order TYPE string READONLY;
DEFINE INDEX OVERWRITE mfg_order_code ON mfg_order FIELDS company, code UNIQUE;
DEFINE FIELD OVERWRITE bill ON mfg_order TYPE record<mfg_bill> READONLY
    ASSERT record::exists($value);
-- The bill's product, taken from it when the order is made (315).
DEFINE FIELD OVERWRITE product ON mfg_order TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE sku ON mfg_order TYPE string READONLY;
DEFINE FIELD OVERWRITE qty ON mfg_order TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE planned_on ON mfg_order TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- The internal place of stock's the components come from and the goods go to.
DEFINE FIELD OVERWRITE shelf ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE note ON mfg_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 2000;
-- A new order is a draft (308).
DEFINE FIELD OVERWRITE state ON mfg_order TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'confirmed', 'in_progress', 'completing', 'done', 'cancelled'];
-- The bill, copied at confirming and scaled to the quantity.
DEFINE FIELD OVERWRITE copied_parts ON mfg_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE copied_parts.* ON mfg_order TYPE object;
DEFINE FIELD OVERWRITE copied_parts.*.sku ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_parts.*.name ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_parts.*.qty ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_parts.*.scrap_pct ON mfg_order TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
-- The component's id, so a make-to-order rule can open its own order.
DEFINE FIELD OVERWRITE copied_parts.*.product ON mfg_order TYPE option<string>;
-- The by-products, copied with the bill and scaled the same way. The share
-- is a percentage of the order, so it is not scaled.
DEFINE FIELD OVERWRITE copied_byproducts ON mfg_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE copied_byproducts.* ON mfg_order TYPE object;
DEFINE FIELD OVERWRITE copied_byproducts.*.sku ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_byproducts.*.name ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_byproducts.*.qty ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_byproducts.*.share ON mfg_order TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE copied_steps ON mfg_order TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE copied_steps.* ON mfg_order TYPE object;
DEFINE FIELD OVERWRITE copied_steps.*.name ON mfg_order TYPE string;
-- The centre's code, name and rate as they were at confirming (292).
DEFINE FIELD OVERWRITE copied_steps.*.centre ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_steps.*.centre_name ON mfg_order TYPE string;
DEFINE FIELD OVERWRITE copied_steps.*.rate ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_steps.*.minutes ON mfg_order TYPE decimal;
DEFINE FIELD OVERWRITE copied_steps.*.instruction ON mfg_order TYPE option<string>;
-- The operation this one waits for, and the alternative centre's code.
DEFINE FIELD OVERWRITE copied_steps.*.depends_on ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE copied_steps.*.alternative ON mfg_order TYPE option<string>;
-- Each operation recorded where it is done (spec 093): planned, started,
-- done with the minutes it really took and who did it, or skipped.
DEFINE FIELD OVERWRITE copied_steps.*.state ON mfg_order TYPE string DEFAULT 'planned'
    ASSERT $value IN ['planned', 'started', 'done', 'skipped'];
DEFINE FIELD OVERWRITE copied_steps.*.taken ON mfg_order TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
-- The account that did it.
DEFINE FIELD OVERWRITE copied_steps.*.by ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE copied_steps.*.started_at ON mfg_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE copied_steps.*.done_at ON mfg_order TYPE option<datetime>;
-- What completing wrote: the scrap counted (informational, 291), what was
-- made, by whom, in which batch, and what the components and the operations
-- cost.
DEFINE FIELD OVERWRITE scrap ON mfg_order TYPE option<decimal>
    ASSERT $value = NONE OR $value >= 0dec;
DEFINE FIELD OVERWRITE produced ON mfg_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE operator ON mfg_order TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE team ON mfg_order TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 200;
DEFINE FIELD OVERWRITE lot ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE materials ON mfg_order TYPE option<decimal>;
DEFINE FIELD OVERWRITE conversion ON mfg_order TYPE option<decimal>;
-- The places of the books' currency both amounts were counted at. None on an
-- order completed before version 12: those were counted at two.
DEFINE FIELD OVERWRITE places ON mfg_order TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 4);
DEFINE FIELD OVERWRITE done_at ON mfg_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE done_on ON mfg_order TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON mfg_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON mfg_order TYPE int DEFAULT 1;
-- The order this one was opened for, when a component is made to order.
DEFINE FIELD OVERWRITE parent ON mfg_order TYPE option<record<mfg_order>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE INDEX OVERWRITE mfg_order_state ON mfg_order FIELDS state, planned_on;
DEFINE EVENT OVERWRITE mfg_order_a_move_is_one_of_its_ways ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND [$before.state, $after.state] NOTINSIDE [
             ['draft', 'confirmed'], ['confirmed', 'in_progress'],
             ['in_progress', 'completing'], ['completing', 'done'], ['completing', 'in_progress'],
             ['draft', 'cancelled'], ['confirmed', 'cancelled'], ['in_progress', 'cancelled']]
    THEN { THROW '{"code":"manufacturing.not_now","field":"state"}' };
-- The copy is written once, as the order is confirmed, and never again.
DEFINE EVENT OVERWRITE mfg_order_copy_is_kept ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $before.state != 'draft'
         AND ($after.copied_parts != $before.copied_parts
              OR ($after.copied_byproducts ?? []) != ($before.copied_byproducts ?? [])
              OR array::map($after.copied_steps, |$s| [$s.name, $s.centre, $s.rate, $s.minutes])
                 != array::map($before.copied_steps, |$s| [$s.name, $s.centre, $s.rate, $s.minutes]))
    THEN { THROW '{"code":"manufacturing.copy_kept","field":"state"}' };
-- Done or cancelled, an order is what it was.
DEFINE EVENT OVERWRITE mfg_order_done_is_final ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $before.state IN ['done', 'cancelled']
    THEN { THROW '{"code":"manufacturing.not_now","field":"state"}' };
DEFINE EVENT OVERWRITE mfg_order_version_moves ON TABLE mfg_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"manufacturing.stale","field":"version"}' };
DEFINE EVENT OVERWRITE mfg_order_is_never_deleted ON TABLE mfg_order
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.kept"}' };

-- ───────────────────────── the shop floor (spec 116) ─────────────────────────
--
-- Schema version 3. A centre has one open run at most: the run it is on is
-- kept on its own row, written by the start in the same transaction as the
-- run, only where none is, and cleared by the stop.
DEFINE FIELD OVERWRITE open_run ON mfg_centre TYPE option<record<mfg_run>>;
-- The equipment kept at a centre, by id, where the workspace keeps equipment
-- (767): each once.
DEFINE FIELD OVERWRITE equipment ON mfg_centre TYPE array<string> DEFAULT []
    ASSERT array::len(array::distinct($value)) = array::len($value);
-- What the order's runs made and scrapped, added by each stop; completing
-- reads the scrap where none is typed.
DEFINE FIELD OVERWRITE runs_good ON mfg_order TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE runs_scrap ON mfg_order TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;

-- The reasons the owner keeps: why a centre was down, why units were
-- scrapped. Sown ones' names are dictionary codes. Put away, never deleted.
DEFINE TABLE OVERWRITE mfg_reason SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_reason TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE kind ON mfg_reason TYPE string READONLY
    ASSERT $value IN ['downtime', 'scrap'];
DEFINE FIELD OVERWRITE name ON mfg_reason TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE mfg_reason_name ON mfg_reason FIELDS company, kind, name UNIQUE;
DEFINE FIELD OVERWRITE archived ON mfg_reason TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE position ON mfg_reason TYPE int DEFAULT 100;
DEFINE EVENT OVERWRITE mfg_reason_is_kept ON TABLE mfg_reason
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.kept"}' };

-- A run: an order's work on a work centre, started and stopped at the
-- server's instants, with what was made and what was scrapped by reason.
DEFINE TABLE OVERWRITE mfg_run SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_run TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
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
-- Stopped, a run is what it was. Filling `stopped_ns` on a run stopped before
-- the companion existed is the one update still allowed (ADR 0043).
DEFINE EVENT OVERWRITE mfg_run_stopped_is_final ON TABLE mfg_run
    WHEN $event = "UPDATE" AND $before.stopped_at != NONE AND $before.stopped_ns != NONE
    THEN { THROW '{"code":"manufacturing.run_stopped","field":"state"}' };
DEFINE EVENT OVERWRITE mfg_run_is_kept ON TABLE mfg_run
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.kept"}' };

-- The state log: a centre running, idle or down (with a reason), from the
-- instant of each row; append-only, the state now the last row.
DEFINE TABLE OVERWRITE mfg_state SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_state TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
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
-- A row written before the company wall is given the first company once,
-- below; every other field of it is READONLY or computed.
DEFINE EVENT OVERWRITE mfg_state_is_append_only ON TABLE mfg_state
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.at_ns != NONE
        AND !($before.company = NONE AND $after.company = company:the))
    THEN { THROW '{"code":"manufacturing.log_kept"}' };

-- ─────────────────────────── planning (spec 117) ───────────────────────────
--
-- Schema version 4. What planning keeps of a product, keyed by it: the safety
-- stock above its reorder point (stock's), the lot multiple a suggestion is
-- rounded up to, and whether it is made or bought (none: made where it has an
-- active bill). The suggestion itself is read, never kept (288).
DEFINE TABLE OVERWRITE mfg_plan SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_plan TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE product ON mfg_plan TYPE record<product> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE safety ON mfg_plan TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE multiple ON mfg_plan TYPE decimal DEFAULT 1dec ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE source ON mfg_plan TYPE option<string>
    ASSERT $value = NONE OR $value IN ['make', 'buy'];
DEFINE FIELD OVERWRITE version ON mfg_plan TYPE int DEFAULT 1;

-- ─────────────────────────── batch record (spec 144) ───────────────────────────
--
-- Schema version 5. The old procedure execution against a manufacturing
-- order: a released procedure's steps, copied onto one record, kept.

DEFINE TABLE OVERWRITE mfg_batch_procedure SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_batch_procedure TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON mfg_batch_procedure TYPE string
    VALUE string::uppercase(string::trim($value))
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE INDEX OVERWRITE mfg_batch_procedure_code ON mfg_batch_procedure FIELDS company, code UNIQUE;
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

DEFINE TABLE OVERWRITE mfg_batch_procedure_step SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_batch_procedure_step TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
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

DEFINE TABLE OVERWRITE mfg_batch SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_batch TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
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
            THROW '{"code":"manufacturing.steps_open","field":"step","params":{"left":"'
                + <string> $left + '"}}'
        };
    };
DEFINE EVENT OVERWRITE mfg_batch_is_kept ON TABLE mfg_batch
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.batch_kept"}' };

DEFINE TABLE OVERWRITE mfg_batch_step SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_batch_step TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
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

-- manufacturing, schema version 10 (spec 178): taking a done order apart.
--
-- The order stays done. This document is the unbuild: which goods left the
-- shelf and which components came back, each in the batch it was used from.
-- The moves carry no value the caller chose. Stock's own average costs a
-- shelf line. Where completing posted an operations cost, the unbuild
-- reverses that entry once, for the same amount.
DEFINE TABLE OVERWRITE mfg_unbuild SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON mfg_unbuild TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE code ON mfg_unbuild TYPE string READONLY
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE code_key ON mfg_unbuild VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE mfg_unbuild_code ON mfg_unbuild FIELDS company, code_key UNIQUE;
DEFINE FIELD OVERWRITE order ON mfg_unbuild TYPE record<mfg_order> READONLY
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE mfg_unbuild_order ON mfg_unbuild FIELDS order UNIQUE;
DEFINE FIELD OVERWRITE sku ON mfg_unbuild TYPE string READONLY;
DEFINE FIELD OVERWRITE lot ON mfg_unbuild TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE qty ON mfg_unbuild TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE shelf ON mfg_unbuild TYPE string READONLY;
DEFINE FIELD OVERWRITE returned ON mfg_unbuild TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE returned.* ON mfg_unbuild TYPE object;
DEFINE FIELD OVERWRITE returned.*.sku ON mfg_unbuild TYPE string;
DEFINE FIELD OVERWRITE returned.*.name ON mfg_unbuild TYPE string;
DEFINE FIELD OVERWRITE returned.*.qty ON mfg_unbuild TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE returned.*.lot ON mfg_unbuild TYPE option<string>;
DEFINE FIELD OVERWRITE at ON mfg_unbuild TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE by ON mfg_unbuild TYPE record<app_user> READONLY;
DEFINE EVENT OVERWRITE mfg_unbuild_is_kept ON TABLE mfg_unbuild
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"manufacturing.unbuild_kept"}' };

-- spec 199: every child keeps its parent's company, including on a raw write.
DEFINE EVENT OVERWRITE mfg_order_is_in_its_company ON TABLE mfg_order
    WHEN $event != "DELETE" AND (($after.company ?? company:the) != ($after.bill.company ?? company:the)
         OR ($after.parent != NONE AND ($after.company ?? company:the) != ($after.parent.company ?? company:the)))
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"bill"}' };
DEFINE EVENT OVERWRITE mfg_run_is_in_its_company ON TABLE mfg_run
    WHEN $event != "DELETE" AND (($after.company ?? company:the) != ($after.of_order.company ?? company:the)
         OR ($after.company ?? company:the) != ($after.centre.company ?? company:the))
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"order"}' };
DEFINE EVENT OVERWRITE mfg_state_is_in_its_company ON TABLE mfg_state
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.centre.company ?? company:the)
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"centre"}' };
DEFINE EVENT OVERWRITE mfg_procedure_step_is_in_its_company ON TABLE mfg_batch_procedure_step
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.procedure.company ?? company:the)
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"procedure"}' };
DEFINE EVENT OVERWRITE mfg_batch_is_in_its_company ON TABLE mfg_batch
    WHEN $event != "DELETE" AND (($after.company ?? company:the) != ($after.of_order.company ?? company:the)
         OR ($after.company ?? company:the) != ($after.procedure.company ?? company:the))
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"order"}' };
DEFINE EVENT OVERWRITE mfg_batch_step_is_in_its_company ON TABLE mfg_batch_step
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.batch.company ?? company:the)
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"batch"}' };
DEFINE EVENT OVERWRITE mfg_unbuild_is_in_its_company ON TABLE mfg_unbuild
    WHEN $event != "DELETE" AND ($after.company ?? company:the) != ($after.order.company ?? company:the)
    THEN { THROW '{"code":"manufacturing.company_mismatch","field":"order"}' };

-- Rows written before the company wall belong to the first company.
UPDATE mfg_centre SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_bill SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_order SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_reason SET company = company:the WHERE company = NONE;
UPDATE mfg_run SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_state SET company = company:the WHERE company = NONE;
UPDATE mfg_plan SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_batch_procedure SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_batch_procedure_step SET company = company:the WHERE company = NONE;
UPDATE mfg_batch SET company = company:the, version = version + 1 WHERE company = NONE;
UPDATE mfg_batch_step SET company = company:the WHERE company = NONE;
UPDATE mfg_unbuild SET company = company:the WHERE company = NONE;

-- recompute
-- Runs and state rows written before the nanosecond companion (ADR 0043).
UPDATE mfg_state WHERE at_ns = NONE;
UPDATE mfg_run WHERE stopped_at != NONE AND stopped_ns = NONE;
