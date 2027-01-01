-- payroll, schema version 10: run warnings and exclusions.
--
-- Payroll schema version 9 records the weekly minutes paid across month
-- boundaries. Closed lines from versions 1 to 8 keep their original figures.
--
-- payroll, schema version 8: a line says which closed months of its person
-- withheld too little income tax and by how much (`tax_short`,
-- `tax_short_months`), and a run keeps the closed months it was worked out on
-- (`closed_before`). Three fields added; no row is rewritten. Versions 1 to 7
-- stay.
--
-- payroll, schema version 7: a company session reads the runs of its
-- companies and writes none. A run is written only by the module's own
-- actions, so it never closes without telling the books. Versions 1 to 6
-- stay.
--
-- payroll, schema version 6 (comments only): a note names the rule it
-- keeps, not an internal review id. Versions 1 to 5 stay.
--
-- payroll, schema version 5: `payroll_year`, the row
-- every create, review and close of a company's year meets on, so the month
-- order is checked inside the transaction that moves a run. Versions 1 to 4
-- stay.
--
-- payroll, schema version 4 (spec 189): one run of a month per company.
-- `payroll_month` is unique on company and month. A lock written when its
-- id was the month belongs to `company:the` and keeps that id. Versions 1
-- to 3 stay.
--
-- payroll, schema version 3 (spec 189): a run carries its company. A line is
-- reached through the run. A row written before the field reads as
-- `company:the` and is not rewritten. Versions 1 and 2 stay. The rates a
-- payroll uses, each a row with the days it is in force and accepted by the
-- workspace's owner; the people's pay cards; a month's run, its lines and
-- each person's payslip.
--
-- No rate is written here or seeded: every value is a row the owner typed or
-- accepted from a file whose every row names its source.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ───────────────────────────── the rates ─────────────────────────────
--
-- One row a rate and the days it is in force, from a first day until a last
-- (none: until another row says otherwise); yearly, half-yearly or by law.
-- Two rows of one rate never overlap. Accepted, a row is a decision kept as
-- it was taken.
DEFINE TABLE OVERWRITE payroll_parameter SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE key ON payroll_parameter TYPE string READONLY
    ASSERT string::matches($value, '^[a-z][a-z0-9_]{1,60}$');
DEFINE FIELD OVERWRITE value ON payroll_parameter TYPE decimal READONLY ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE first_day ON payroll_parameter TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE last_day ON payroll_parameter TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE kind ON payroll_parameter TYPE string READONLY
    ASSERT $value IN ['yearly', 'half_yearly', 'by_law'];
-- Where it was read: an address, and whether only a secondary source said so.
DEFINE FIELD OVERWRITE source ON payroll_parameter TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE secondary ON payroll_parameter TYPE bool DEFAULT false READONLY;
-- The file it came from and its version (`tr-2026@1`), or none when typed.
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

-- What two writers of one rate meet on: each write moves it.
DEFINE TABLE OVERWRITE payroll_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE writes ON payroll_key TYPE int DEFAULT 0;

-- Whether the workspace takes the treasury's discount on the employer's
-- share, and at the manufacturing rate: the owner's to say.
DEFINE TABLE OVERWRITE payroll_settings SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE treasury_discount ON payroll_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE manufacturing ON payroll_settings TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON payroll_settings TYPE int DEFAULT 1;

-- ───────────────────────────── pay cards ─────────────────────────────
--
-- A person's gross monthly wage from a day, and what is paid beside it: meal
-- and travel in cash a working day, and a disability's degree. Never changed:
-- a new card from a later day takes over.
DEFINE TABLE OVERWRITE payroll_card SCHEMAFULL PERMISSIONS FOR select FULL;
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

-- ───────────────────────────── runs ─────────────────────────────
--
-- A month's run: draft, reviewed, closed, or cancelled; each move at the
-- version read. A company session reads it and never writes it: closing tells
-- the books in the same transaction, which a plain change of state would not.
DEFINE TABLE OVERWRITE payroll_run SCHEMAFULL PERMISSIONS FOR select WHERE (company ?? type::record('company', 'the')) IN $auth.companies, FOR create, update, delete NONE;
-- The company this run belongs to (spec 189). Closing posts into this
-- company's books, never the company the runner is working in. A row written
-- before the field has none stored, and a read treats that as `company:the`.
-- The value fills on the next write of that row and then stays.
DEFINE FIELD OVERWRITE company ON payroll_run TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE month ON payroll_run TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE state ON payroll_run TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'reviewed', 'closed', 'cancelled'];
DEFINE FIELD OVERWRITE left_before_month ON payroll_run TYPE option<array<record<employees>>>;
DEFINE FIELD OVERWRITE unavailable ON payroll_run TYPE option<array<record<employees>>>;
DEFINE FIELD OVERWRITE no_pay_card ON payroll_run TYPE option<array<record<employees>>>;
DEFINE FIELD OVERWRITE missing_holiday_year ON payroll_run TYPE option<string>;
DEFINE FIELD OVERWRITE worked_at ON payroll_run TYPE option<datetime>;
DEFINE FIELD OVERWRITE closed_on ON payroll_run TYPE option<string>;
-- Earlier months closed when this run was worked out. A new close can
-- change the tax base or the balance of a week across New Year.
DEFINE FIELD OVERWRITE closed_before ON payroll_run TYPE option<array<string>>;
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

-- The month's one run not cancelled, per company (spec 189). Company `the`
-- keeps the id the month already had, so a row written before this field
-- still blocks that company's second run. Another company takes
-- `<company>_<month>`. The unique index is the wall a direct write meets,
-- and a cancelled run gives its own company's month back.
DEFINE TABLE OVERWRITE payroll_month SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE company ON payroll_month TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE month ON payroll_month TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE run ON payroll_month TYPE record<payroll_run> READONLY;
DEFINE INDEX OVERWRITE payroll_month_once ON payroll_month FIELDS company, month UNIQUE;

-- A company's runs meet on one row across years when attendance is in use.
-- Concurrent creates, reviews and closes must agree on the order of months.
-- An array key also makes closes in different companies meet per employee.
DEFINE TABLE OVERWRITE payroll_year SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE writes ON payroll_year TYPE int DEFAULT 0;

-- A person's line of a run, its id the run's and the person's
-- (`<run>_<employee>`): every figure of the working, written when the run is
-- worked out, again on demand while it is a draft, never after it is
-- reviewed. What was typed beside the wage (`extra`) and the days meal and
-- travel were paid for are kept when it is worked out again.
DEFINE TABLE OVERWRITE payroll_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE run ON payroll_line TYPE record<payroll_run> READONLY;
DEFINE FIELD OVERWRITE employee ON payroll_line TYPE record<employees> READONLY;
-- As it is printed on the payslip, kept with it.
DEFINE FIELD OVERWRITE employee_name ON payroll_line TYPE string;
-- The month's last day, which its keeping is counted from.
DEFINE FIELD OVERWRITE paid_on ON payroll_line TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE days ON payroll_line TYPE int DEFAULT 30 ASSERT $value >= 0 AND $value <= 30;
DEFINE FIELD OVERWRITE covered_days ON payroll_line TYPE option<int>;
DEFINE FIELD OVERWRITE paid_through ON payroll_line TYPE option<string>;
DEFINE FIELD OVERWRITE automatic_days ON payroll_line TYPE option<bool>;
DEFINE FIELD OVERWRITE meal_days ON payroll_line TYPE int DEFAULT 0 ASSERT $value >= 0 AND $value <= 31;
DEFINE FIELD OVERWRITE extra ON payroll_line TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
-- The hours attendance counted beyond the daily and weekly minutes (spec 178,
-- C41), and what they came to at the hourly rate and the multiplier. The
-- extra above is what a person typed beside the wage, less what overtime the
-- last working put there, plus this.
DEFINE FIELD OVERWRITE overtime_hours ON payroll_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE overtime_pay ON payroll_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec;
-- The closed lines used in the calculation are private to payroll. A gap
-- can bring two weeks forward, so keep each Sunday's share of the total.
DEFINE FIELD OVERWRITE closed_lines ON payroll_line TYPE option<array<string>> PERMISSIONS NONE;
DEFINE FIELD OVERWRITE carried_weeks ON payroll_line TYPE option<array<object>> PERMISSIONS NONE;
DEFINE FIELD OVERWRITE carried_weeks.*.sunday ON payroll_line TYPE string;
DEFINE FIELD OVERWRITE carried_weeks.*.minutes ON payroll_line TYPE int ASSERT $value >= 0;
-- The minutes paid for the week this month end divides, and those brought
-- forward. Mondays identify the weeks whose old payment needs checking.
DEFINE FIELD OVERWRITE overtime_week ON payroll_line TYPE option<object>;
DEFINE FIELD OVERWRITE overtime_week.paid_minutes ON payroll_line TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE overtime_week.carried_minutes ON payroll_line TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE overtime_week.check_from ON payroll_line TYPE option<array<string>>;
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
-- What closed months withheld too little from this person, said when this
-- month was worked out: the sum, and each month with its amount. The closed
-- months stay as they were closed.
DEFINE FIELD OVERWRITE tax_short ON payroll_line TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE tax_short_months ON payroll_line TYPE option<array<object>>;
DEFINE FIELD OVERWRITE tax_short_months.*.month ON payroll_line TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE tax_short_months.*.amount ON payroll_line TYPE decimal;
DEFINE INDEX OVERWRITE payroll_line_once ON payroll_line FIELDS run, employee UNIQUE;
DEFINE INDEX OVERWRITE payroll_line_of ON payroll_line FIELDS employee;
DEFINE EVENT OVERWRITE payroll_line_frozen ON TABLE payroll_line
    WHEN ($event = "DELETE" AND $before.run.state != 'draft')
         OR ($event != "DELETE" AND $after.run.state != 'draft')
    THEN { THROW '{"code":"payroll.frozen","field":"run"}' };

-- recompute
-- A lock written when its id was the month belongs to company:the. The
-- month is that id. A row that already names both is left as it is.
UPDATE payroll_month SET
    company = company ?? type::record('company', 'the'),
    month = month ?? record::id(id)
WHERE company = NONE OR month = NONE;
