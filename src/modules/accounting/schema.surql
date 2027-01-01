-- accounting, schema version 48: resolve wait alerts with their document.
-- accounting, schema version 47: one workspace limit across companies.
-- accounting, schema version 45: closed posting waits and year-end budget exclusions.
-- accounting, schema version 44: optional closing and opening marks.
--
-- accounting, schema version 42 (spec 189): an analytic distribution belongs to
-- the company of the document it splits. One from before is given it.
--
-- accounting, schema version 41: index the budget check made for each journal line.
--
-- The ledger (spec 027): accounts, the journal, periods and posting profiles.
--
-- Every rule the previous system kept in one Rust function is kept here, so a
-- row written straight to the table meets it too (docs/invariants.md 422, 426,
-- 444, 459).

-- ─────────────────────────── accounts ───────────────────────────
--
-- The chart of accounts: a code from the Turkish uniform chart (`120`, or a
-- sub-account `120.01`), a name, and a kind that says which side its balance
-- normally sits on. Archived rather than deleted: an account a line names is
-- read by every statement that ever added it up.
DEFINE TABLE OVERWRITE account SCHEMAFULL PERMISSIONS FOR select FULL;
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

-- ─────────────────────────── the journal ───────────────────────────
--
-- An entry, YEV-2026-000001, written whole with its lines in one row: a line
-- names an account, maybe a partner, and a debit or a credit — never both,
-- never negative (459) — and the entry is refused unless its debits equal its
-- credits (422, 426). Written, it never changes and is never deleted (444),
-- apart from the schema-30 transaction labelling an old row VUK. A base
-- correction is a paired reversal; a ledger adjustment and its reversal are
-- separate single-ledger entries.
DEFINE TABLE OVERWRITE journal_entry SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE number ON journal_entry TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
-- One number is one entry of one company and ledger (specs 189 and 204).
-- The workspace's first company keeps the VUK series already printed. Another
-- company and TFRS/IFRS count independently. A migrated mirror keeps its number.
DEFINE INDEX OVERWRITE journal_entry_number ON journal_entry FIELDS company, ledger, number UNIQUE;
-- The fixed ledgers. Existing rows are labelled VUK by the migration; new
-- ordinary writes create a linked pair. The kept-entry event refuses later changes.
DEFINE FIELD OVERWRITE ledger ON journal_entry TYPE string DEFAULT 'VUK'
    ASSERT $value IN ['VUK', 'TFRS_IFRS'];
-- A TFRS/IFRS base mirror names its VUK entry. The unique index makes a repeat
-- or a concurrent repair create nothing twice. Other entries have no base.
DEFINE FIELD OVERWRITE base ON journal_entry TYPE option<record<journal_entry>> READONLY
    ASSERT $value = NONE OR (
        record::exists($value) AND ($value.ledger ?? 'VUK') = 'VUK'
        AND ($this.ledger ?? 'VUK') = 'TFRS_IFRS'
    );
DEFINE INDEX OVERWRITE journal_entry_base_once ON journal_entry FIELDS base UNIQUE;
-- The workspace's day it is for, and the month that is its period.
DEFINE FIELD OVERWRITE day ON journal_entry TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE period ON journal_entry TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE year_end ON journal_entry TYPE option<string> READONLY
    ASSERT $value = NONE OR $value IN ['closing', 'opening', 'initial'];
DEFINE FIELD OVERWRITE description ON journal_entry TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
-- Written by hand, posted from a document, adjusted in one ledger, or reversed.
DEFINE FIELD OVERWRITE source ON journal_entry TYPE string READONLY
    ASSERT $value IN ['manual', 'posting', 'adjustment', 'reversal'];
-- Which of the five journals it belongs to. Each numbers its own entries.
-- A row written before journals existed reads as the general journal.
DEFINE FIELD OVERWRITE journal ON journal_entry TYPE string DEFAULT 'general' READONLY
    ASSERT $value IN ['sales', 'purchase', 'bank', 'cash', 'general'];
-- The company whose books this entry is in (spec 189). A row written before
-- this field has none stored, and a read treats that as `company:the`. An
-- entry is never changed (444), so this migration does not rewrite one.
DEFINE FIELD OVERWRITE company ON journal_entry TYPE record<company>
    DEFAULT type::record('company', 'the') READONLY;
-- What it was posted from, once: `invoice:<id>`, `payment:<id>`; a reversal's
-- is `reversal:<entry>`. A manual entry has none.
DEFINE FIELD OVERWRITE posting ON journal_entry TYPE option<string> READONLY;
-- A posting key is one entry in each ledger, never a second base or adjustment.
DEFINE INDEX OVERWRITE journal_entry_posted_once ON journal_entry FIELDS posting, ledger UNIQUE;
DEFINE FIELD OVERWRITE reverses ON journal_entry TYPE option<record<journal_entry>> READONLY;
-- A ledger-specific adjustment changes one VUK base view without editing it.
-- Its own correction is a separate reversal pointing at the adjustment.
DEFINE FIELD OVERWRITE adjusts ON journal_entry TYPE option<record<journal_entry>> READONLY
    ASSERT $value = NONE OR (
        $this.source = 'adjustment' AND $this.base = NONE
        AND record::exists($value) AND ($value.ledger ?? 'VUK') = 'VUK'
        AND $value.base = NONE AND $value.source != 'adjustment'
        AND $value.company = $this.company
    );
DEFINE INDEX OVERWRITE journal_entry_adjusts ON journal_entry FIELDS adjusts;
DEFINE FIELD OVERWRITE reason ON journal_entry TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len(string::trim($value)) > 0;
-- The document a posting is of, and its reversals too: `invoice:<id>`.
DEFINE FIELD OVERWRITE document ON journal_entry TYPE option<string> READONLY;
DEFINE INDEX OVERWRITE journal_entry_document ON journal_entry FIELDS document;
-- Asked for each entry the ledger lists (which entry reverses it?) and by a
-- posting reversed, over the largest table a workspace has (spec 138).
DEFINE INDEX OVERWRITE journal_entry_reverses ON journal_entry FIELDS reverses;
DEFINE FIELD OVERWRITE lines ON journal_entry TYPE array<object> READONLY;
DEFINE FIELD OVERWRITE lines.*.account ON journal_entry TYPE record<account> READONLY;
DEFINE FIELD OVERWRITE lines.*.partner ON journal_entry TYPE option<record<partner>> READONLY;
DEFINE FIELD OVERWRITE lines.*.debit ON journal_entry TYPE decimal READONLY;
DEFINE FIELD OVERWRITE lines.*.credit ON journal_entry TYPE decimal READONLY;
DEFINE FIELD OVERWRITE lines.*.note ON journal_entry TYPE option<string> READONLY;
-- Portions of this line, in whole minor units, when a distribution was set
-- on the document. Absent on a line that carries none. A reversal copies them.
DEFINE FIELD OVERWRITE lines.*.analytic ON journal_entry TYPE option<array<object>> DEFAULT NONE READONLY;
DEFINE FIELD OVERWRITE lines.*.analytic.*.account ON journal_entry TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.analytic.*.kurus ON journal_entry TYPE int READONLY
    ASSERT $value >= 0;
DEFINE INDEX OVERWRITE journal_entry_day ON journal_entry FIELDS day;
DEFINE INDEX OVERWRITE journal_entry_account ON journal_entry FIELDS lines.*.account;
DEFINE INDEX OVERWRITE journal_entry_partner ON journal_entry FIELDS lines.*.partner;
DEFINE FIELD OVERWRITE created_by ON journal_entry TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON journal_entry TYPE datetime DEFAULT time::now() READONLY;
-- The inalterability hash (spec 196). Each entry written from here is chained
-- to the previous sealed entry of the same journal, company and ledger. A row
-- from before this field has none, and an entry is never changed (444), so
-- nothing here rewrites an old number. The chain starts at the first sealed entry.
DEFINE FIELD OVERWRITE seal ON journal_entry TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) = 64;
DEFINE FIELD OVERWRITE seal_previous ON journal_entry TYPE option<string> READONLY
    ASSERT $value = NONE OR string::len($value) = 0 OR string::len($value) = 64;
-- Present only inside one backfill transaction. Ordinary record sessions cannot
-- write this table, and a failed transaction rolls the marker back with its work.
DEFINE TABLE OVERWRITE ledger_backfill_active SCHEMAFULL PERMISSIONS FOR select FULL;
-- One high-water mark per company, ledger and journal. Only the entry
-- event and the upgrade write it, never a record session directly.
DEFINE TABLE OVERWRITE journal_watermark SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE newest ON journal_watermark TYPE datetime;
-- The head moves in posting order, including entries from an older writer.
-- A missing head on upgrade is recovered from the links on the first write.
DEFINE FIELD OVERWRITE head ON journal_watermark TYPE option<string>;
DEFINE FIELD OVERWRITE head_number ON journal_watermark TYPE option<string>;
-- Which prefix has already had its historical counts restored. A write
-- outside the series (including a missing mirror) needs another recovery.
DEFINE FIELD OVERWRITE numbered ON journal_watermark TYPE option<string>;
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
        LET $debit = math::sum($after.lines.debit);
        LET $credit = math::sum($after.lines.credit);
        IF $debit != $credit {
            THROW '{"code":"accounting.unbalanced","field":"lines","params":{"debit":"'
                + <string> $debit + '","credit":"' + <string> $credit + '"}}'
        };
        IF $after.period != string::slice($after.day, 0, 7) {
            THROW '{"code":"accounting.period_of_another_day","field":"day"}'
        };
        -- Nothing new is written into a closed period, whoever writes it; the
        -- historical mirror backfill alone is exempt. The month's key comes
        -- first, so a close written at the same moment collides here and the
        -- one run again sees the other (ADR 0014).
        IF !record::exists(type::record('ledger_backfill_active', 'write')) {
            UPSERT type::record('fiscal_period_key', $after.period) SET at = time::now();
        };
        -- Open months count too. A mirror carries its original stamp, so
        -- repairing an older one cannot move the journal backwards.
        LET $scope = [record::id($after.company ?? company:the),
                      $after.ledger ?? 'VUK', $after.journal ?? 'general'];
        LET $newest = (SELECT VALUE newest FROM type::record('journal_watermark', $scope))[0];
        LET $at = time::max([$newest ?? $after.created_at, $after.created_at]);
        UPSERT type::record('journal_watermark', $scope) SET newest = $at,
            head = $after.seal ?? head,
            head_number = IF $after.seal = NONE THEN head_number ELSE $after.number END,
            numbered = NONE;
        -- A closed month still refuses a posting, unless the owner granted
        -- this writer a lock exception for this month that has not run out
        -- (spec 196). The person is the user id stored on the entry.
        IF (SELECT VALUE state FROM type::record('fiscal_period', $after.period))[0] = 'closed'
            AND !record::exists(type::record('ledger_backfill_active', 'write')) {
            -- Editor writes may commit out of stamp order. Check the later
            -- instant so a clock step back cannot reopen an expired grant.
            -- A record session cannot choose its own check time.
            LET $check_at = IF $auth = NONE { $at } ELSE { time::now() };
            LET $excuse = (SELECT VALUE id FROM period_exception
                WHERE period = $after.period AND person = $after.created_by AND until > $check_at
                  AND (ledger ?? 'VUK') = ($after.ledger ?? 'VUK')
                LIMIT 1)[0];
            IF $excuse = NONE {
                THROW '{"code":"accounting.period_closed","field":"day","params":{"period":"' + $after.period + '"}}'
            };
        };
        IF $after.source = 'reversal' AND $after.reverses = NONE {
            THROW '{"code":"accounting.reversal_names_its_entry","field":"reverses"}'
        };
        IF $after.source = 'adjustment' AND ($after.adjusts = NONE OR $after.reason = NONE) {
            THROW '{"code":"accounting.adjustment_needs_base_and_reason","field":"reason"}'
        };
        IF $after.source != 'adjustment' AND $after.adjusts != NONE {
            THROW '{"code":"accounting.only_adjustment_changes_base","field":"adjusts"}'
        };
        IF $after.source = 'reversal' AND $after.reverses.source = 'adjustment'
            AND (($after.ledger ?? 'VUK') != ($after.reverses.ledger ?? 'VUK')
                OR $after.company != $after.reverses.company OR $after.reason = NONE) {
            THROW '{"code":"accounting.adjustment_reversal_same_ledger","field":"id"}'
        };
    };
-- Posted history stays immutable. The sole update exception is the backfill's
-- transaction labelling a previously unlabelled row VUK, with every other field
-- unchanged. Deletion is always refused.
DEFINE EVENT OVERWRITE journal_entry_is_kept ON TABLE journal_entry
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND !(
        record::exists(type::record('ledger_backfill_active', 'write'))
        AND $before.ledger = NONE AND $after.ledger = 'VUK'
        AND $after.number = $before.number
        AND $after.day = $before.day AND $after.period = $before.period
        AND $after.description = $before.description AND $after.source = $before.source
        AND $after.journal = $before.journal AND $after.company = $before.company
        AND $after.posting = $before.posting AND $after.reverses = $before.reverses
        AND $after.document = $before.document AND $after.lines = $before.lines
        AND $after.created_by = $before.created_by AND $after.created_at = $before.created_at
        AND $after.seal = $before.seal AND $after.seal_previous = $before.seal_previous
        AND $after.base = $before.base AND $after.adjusts = $before.adjusts
        AND $after.reason = $before.reason
    ))
    THEN { THROW '{"code":"accounting.entry_is_kept"}' };

-- A blocking budget refuses the entry that would pass it (schema version 33).
-- Only the VUK row of a pair is checked: the TFRS/IFRS mirror is the same
-- money, and counting both would double every figure. For each line, the
-- blocking budget lines on that account whose days hold the entry's day are
-- read; the usage is the signed sum over the journal's VUK rows between the
-- budget's days, this entry's own matching lines added in, an income, a
-- liability or an equity account read credit minus debit, and an analytic
-- budget line reading only its cost centre's portions, whole minor units at
-- the places the line keeps. Each check writes the budget line's key row, so two entries posting
-- to one budget line at the same moment collide on it and the one run again
-- reads the other's write.
DEFINE EVENT OVERWRITE journal_entry_respects_block_budgets ON TABLE journal_entry
    WHEN $event = "CREATE" AND ($after.ledger ?? 'VUK') = 'VUK'
    THEN {
        FOR $line IN $after.lines {
            LET $account = type::record('account', record::id($line.account));
            LET $balance_sheet = $account.kind IN ['asset','liability','equity'];
            IF $balance_sheet AND $after.year_end = 'opening' { CONTINUE };
            LET $sign = IF $account.kind IN ['income', 'liability', 'equity']
                THEN -1dec ELSE 1dec END;
            FOR $hit IN (SELECT id, record::id(budget) AS budget, amount, places,
                                 IF analytic = NONE THEN NONE ELSE record::id(analytic) END AS analytic,
                                 budget.first_day AS first_day, budget.last_day AS last_day
                         FROM budget_line
                         WHERE account = $account
                           AND budget.action = 'block' AND budget.archived = false
                           AND budget.first_day <= $after.day AND budget.last_day >= $after.day) {
                LET $scale = [1dec, 10dec, 100dec, 1000dec, 10000dec][$hit.places ?? 2] ?? 100dec;
                IF $hit.analytic != NONE
                    AND !($hit.analytic IN array::map($line.analytic ?? [], |$p| $p.account)) {
                    CONTINUE
                };
                LET $own = IF $hit.analytic = NONE THEN $line.debit - $line.credit
                    ELSE math::sum(array::map(
                        array::filter($line.analytic ?? [], |$p| <string> $hit.analytic = $p.account),
                        |$p| $p.kurus)) / $scale END;
                -- A transfer out does not replenish the limit. A marked
                -- charge still uses it, and its reversal undoes that charge.
                IF $own = 0dec OR ($after.year_end != NONE AND
                    ($sign * $own > 0dec) != ($after.reverses = NONE)) { CONTINUE };
                -- The block is workspace-wide. Only the aggregate is used.
                LET $flat = array::flatten((SELECT VALUE
                    IF year_end = NONE THEN lines
                    ELSE IF reverses = NONE THEN array::filter(lines, |$l| $sign * ($l.debit - $l.credit) > 0dec)
                    ELSE array::filter(lines, |$l| $sign * ($l.debit - $l.credit) < 0dec) END
                    FROM journal_entry WHERE day >= $hit.first_day AND day <= $hit.last_day
                      AND (!$balance_sheet OR year_end != 'opening')
                      AND (ledger ?? 'VUK') = 'VUK' AND id != $after.id));
                LET $mine = array::filter($flat, |$l| $l.account = $line.account);
                LET $prior_balance = IF $hit.analytic = NONE
                    THEN (math::sum(array::map($mine, |$l| $l.debit)) ?? 0dec)
                         - (math::sum(array::map($mine, |$l| $l.credit)) ?? 0dec)
                    ELSE (math::sum(array::map(array::flatten(array::map($mine, |$l| $l.analytic ?? [])),
                        |$p| IF <string> $hit.analytic = $p.account THEN $p.kurus ELSE 0 END)) ?? 0) / $scale END;
                LET $usage = $sign * ($prior_balance + $own);
                IF $usage > $hit.amount {
                    THROW '{"code":"accounting.budget_exceeded","field":"lines","params":{"budget":"'
                        + $hit.budget + '","amount":"' + <string> $hit.amount
                        + '","usage":"' + <string> $usage + '"}}'
                };
                UPSERT type::record('budget_key', record::id($hit.id)) SET at = time::now();
            };
        };
    };

-- ─────────────────────────── periods ───────────────────────────
--
-- A month of the workspace's calendar, by its id (`2026-10`): open until the
-- owner closes it, reopened only by the owner with a reason. A month with no
-- row is open.
DEFINE TABLE OVERWRITE fiscal_period SCHEMAFULL PERMISSIONS FOR select FULL;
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
-- A month closed or opened writes its key, which every entry for that month
-- writes too: a close and a posting at the same moment collide on it, and the
-- one run again sees the other. Without it the posting read "open", the close
-- wrote "closed", neither wrote what the other read, and both landed.
DEFINE EVENT OVERWRITE fiscal_period_meets_its_entries ON TABLE fiscal_period
    WHEN $event = "CREATE" OR ($event = "UPDATE" AND $before.state != $after.state)
    THEN { UPSERT type::record('fiscal_period_key', record::id($after.id)) SET at = time::now(); };

-- One row per month that an entry and a close or reopening of that month both
-- write (ADR 0014, idiom 12).
DEFINE TABLE OVERWRITE fiscal_period_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON fiscal_period_key TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE fiscal_period_key_stays ON TABLE fiscal_period_key
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.period_is_kept"}' };

-- A lock exception (specs 196 and 204): one person, one month and one ledger,
-- until a date, written once and kept. It is the only way a closed month takes
-- an entry, and only for that person and ledger while `until` is still ahead.
DEFINE TABLE OVERWRITE period_exception SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE period ON period_exception TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE ledger ON period_exception TYPE string DEFAULT 'VUK'
    ASSERT $value IN ['VUK', 'TFRS_IFRS'];
DEFINE FIELD OVERWRITE person ON period_exception TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE until ON period_exception TYPE datetime READONLY;
-- The date the owner chose, kept beside the instant so the log shows that day.
DEFINE FIELD OVERWRITE until_on ON period_exception TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reason ON period_exception TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE granted_by ON period_exception TYPE string READONLY;
DEFINE FIELD OVERWRITE granted_at ON period_exception TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE period_exception_once ON period_exception FIELDS period, person, ledger UNIQUE;
DEFINE EVENT OVERWRITE period_exception_is_kept ON TABLE period_exception
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND !(
        record::exists(type::record('ledger_backfill_active', 'write'))
        AND $before.ledger = NONE AND $after.ledger = 'VUK'
        AND $after.period = $before.period AND $after.person = $before.person
        AND $after.until = $before.until AND $after.until_on = $before.until_on
        AND $after.reason = $before.reason AND $after.granted_by = $before.granted_by
        AND $after.granted_at = $before.granted_at
    ))
    THEN { THROW '{"code":"accounting.exception_is_kept"}' };

-- A line spread over months (spec 196). The schedule is kept. Each month
-- that has arrived is one posted entry, and that slice is kept so the month
-- is not posted twice. Revenue moves 380 into the income account; an expense
-- moves the expense account out of 180. The last month takes the minor units the
-- earlier equal shares left, so the months add up to the line.
-- Schema version 29 (spec 189): the schedule is one company's books. A row
-- written before the field stores no company, and a read treats that as
-- `company:the`. The row is kept, so this migration does not rewrite one.
DEFINE TABLE OVERWRITE deferral SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE kind ON deferral TYPE string READONLY
    ASSERT $value IN ['revenue', 'expense'];
DEFINE FIELD OVERWRITE account ON deferral TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE amount ON deferral TYPE decimal READONLY
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE start ON deferral TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE months ON deferral TYPE int READONLY
    ASSERT $value >= 1 AND $value <= 60;
DEFINE FIELD OVERWRITE description ON deferral TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE created_by ON deferral TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON deferral TYPE datetime DEFAULT time::now() READONLY;
-- The company the schedule was recorded in (schema version 29, spec 189).
-- Recognition posts this company, not the company the click is working in.
DEFINE FIELD OVERWRITE company ON deferral TYPE record<company>
    DEFAULT type::record('company', 'the') READONLY;
DEFINE EVENT OVERWRITE deferral_is_kept ON TABLE deferral
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"accounting.deferral_is_kept"}' };

DEFINE TABLE OVERWRITE deferral_slice SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE deferral ON deferral_slice TYPE record<deferral> READONLY;
DEFINE FIELD OVERWRITE period ON deferral_slice TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON deferral_slice TYPE decimal READONLY
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE entry ON deferral_slice TYPE record<journal_entry> READONLY;
DEFINE INDEX OVERWRITE deferral_slice_once ON deferral_slice FIELDS deferral, period UNIQUE;
DEFINE EVENT OVERWRITE deferral_slice_is_kept ON TABLE deferral_slice
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"accounting.deferral_is_kept"}' };

-- ─────────────────────────── posting profiles ───────────────────────────
--
-- Which accounts a document moves, as data the owner sees and changes rather
-- than account codes in code: one row per kind of document, by its key
-- (`sale.home`), each line a side, an amount of the document — its gross,
-- its net or its VAT — the account's code, and whether the line carries the
-- document's partner. The lines balance for any amounts: the nets on the two
-- sides are the same, and so are the VATs.
DEFINE TABLE OVERWRITE posting_profile SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE lines ON posting_profile TYPE array<object>;
DEFINE FIELD OVERWRITE lines.*.side ON posting_profile TYPE string
    ASSERT $value IN ['debit', 'credit'];
-- `other` is a part inside the net, where an entry has one (schema version
-- 10, spec 130: a payroll's social security), and `remainder` what is left
-- of the net after it. `owed` is the gross less the VAT a customer
-- withholds, and `withheld` is that VAT (schema version 13, spec 163).
-- `gain` is what the net has beyond `other`, and `loss` what `other` has
-- beyond the net: what a supplier return in another currency made or lost by
-- the rate (schema version 34).
DEFINE FIELD OVERWRITE lines.*.amount ON posting_profile TYPE string
    ASSERT $value IN ['gross', 'net', 'vat', 'other', 'remainder', 'owed', 'withheld', 'fee', 'gain', 'loss'];
-- `*` is the document's own account (spec 113): an expense category's, or
-- the bank an expense was paid from; `**` its other own account (spec 114):
-- an asset category's accumulated depreciation.
-- An empty account is allowed: the withheld line ships with none, and the
-- owner names one. A posting with a withheld amount and an empty account
-- is refused (spec 163).
DEFINE FIELD OVERWRITE lines.*.account ON posting_profile TYPE string
    ASSERT $value = '' OR $value IN ['*', '**'] OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE lines.*.partner ON posting_profile TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON posting_profile TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE posting_profile_balances ON TABLE posting_profile
    WHEN $event != "DELETE"
    THEN {
        -- `owed` counts as `gross`: it is the gross less what was withheld.
        -- `withheld` counts as nothing, so its own line does not have to be
        -- matched by another. The amounts still have to add up when posted.
        -- `gain` and `loss` are the remainder above nought and below it, one
        -- at a time: `gain` counts as the remainder, `loss` as nothing.
        LET $vat = |$line| IF $line.amount IN ['gross', 'owed', 'vat'] THEN 1 ELSE 0 END;
        LET $other = |$line| IF $line.amount IN ['gross', 'owed', 'net', 'other'] THEN 1 ELSE 0 END;
        LET $remainder = |$line| IF $line.amount IN ['gross', 'owed', 'net', 'remainder', 'gain'] THEN 1 ELSE 0 END;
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

-- ──────────────────── what the books are owed ────────────────────
--
-- accounting, schema version 2 (spec 079). Stock and purchase write
-- `books.entry_due` inside the transaction that moved the goods (the
-- platform's `books`, so this module depends on neither), and this module's
-- subscriber keeps each one here, once per document. The night's posting run
-- posts them beside invoices, by the profile the owner set, so a closed month
-- waits and a changed profile is read when the entry is written. Kept as it
-- came: what a delivery cost at its moment does not change afterwards.
DEFINE TABLE OVERWRITE posting_intake SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE profile ON posting_intake TYPE string READONLY
    ASSERT $value IN ['delivery.cost', 'return.cost', 'receipt.stock',
                      'supplier.vat', 'supplier.dearer', 'supplier.cheaper', 'supplier.debit',
                      'supplier.rounding.up', 'supplier.rounding.down',
                      'counter.cash', 'counter.card', 'counter.transfer',
                      'counter.cash_back', 'counter.card_back', 'counter.transfer_back',
                      'counter.over', 'counter.short', 'service.cost', 'service.cost_back',
                      'service.warranty', 'service.warranty_back',
                      'production.conversion', 'production.conversion_back',
                      'repair.cost', 'repair.cost_back',
                      'repair.warranty', 'repair.warranty_back', 'expense.claim',
                      'expense.paid', 'asset.depreciation', 'subcontract.fee',
                      'dropship.cost', 'payroll.closed',
                      'supplier.payment.cash', 'supplier.payment.transfer',
                      'supplier.payment.card', 'supplier.payment.cheque',
                      'supplier.payment.other',
                      'supplier.payment.cash_back', 'supplier.payment.transfer_back',
                      'supplier.payment.card_back', 'supplier.payment.cheque_back',
                      'supplier.payment.other_back',
                      'supplier.payment.refused',
                      'intercompany.payment.out', 'intercompany.payment.bill',
                      'stocktake.surplus', 'stocktake.shortage', 'stock.scrap'];
-- schema version 40 (spec 189): the cash rounding on a supplier's invoice.
-- schema version 25 (spec 189): both sides of an intercompany supplier payment.
-- The list only grows, so a row already kept still names a profile it may name.
-- schema version 4 (spec 090): a service job's parts, charged or not, and put back.
-- schema version 5 (spec 092): what making goods cost beyond their components.
-- schema version 6 (spec 094): a repair's spare parts, charged or not, and put back.
-- schema version 7 (spec 113): an expense claim, approved and paid; and an
-- entry's own account, which a profile line naming `*` posts to.
-- schema version 8 (spec 114): a fixed asset's month of depreciation; an
-- entry's other own account, which `**` posts to; 253 to 257 in the chart.
-- schema version 9 (spec 117): a subcontractor's fee for goods made.
-- schema version 10 (spec 130): a month's payroll closed, and an entry's
-- third part, `other`.
-- schema version 11 (spec 142): a payment to a supplier, its void, and a
-- payment refused because its month is closed.
-- schema version 12 (spec 143): a stocktake surplus, a shortage, and scrap.
-- schema version 13 (spec 163): a sale and a return post what is owed, and
-- the withheld VAT on its own line. That line ships with no account.
-- schema version 14 (spec 178, C18): a dropship purchase, the supplier's
-- invoice straight to the cost of goods. Account 153 is not in it.
-- schema version 15 (spec 185): a profile line may name `fee`, the
-- provider's fee. The document posting run does not post that word.
-- schema version 16 (spec 178, A46 and A47): a counter sale paid by transfer,
-- and a till session's over or short difference, posted once.
-- schema version 17 (spec 178, C22): taking a finished order apart reverses
-- the operations' cost, 373 against 153.
DEFINE FIELD OVERWRITE day ON posting_intake TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reference ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE partner ON posting_intake TYPE option<record<partner>> READONLY;
-- In the workspace's currency, not rounded: the run rounds it to the
-- currency's places when it writes the entry.
DEFINE FIELD OVERWRITE amount ON posting_intake TYPE decimal READONLY;
-- accounting, schema version 3 (spec 088): the VAT inside the amount, where
-- the entry is a counter sale; nought for what moved goods. The run posts the
-- amount as the gross, this as the VAT and the rest as the net.
DEFINE FIELD OVERWRITE vat ON posting_intake TYPE decimal DEFAULT 0dec READONLY;
-- A part inside the net, where an entry has one (schema version 10, spec
-- 130: a payroll's social security, its tax being in `vat`).
DEFINE FIELD OVERWRITE other ON posting_intake TYPE decimal DEFAULT 0dec READONLY;
DEFINE FIELD OVERWRITE account ON posting_intake TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE contra ON posting_intake TYPE option<string> READONLY;
-- What moved, product by product, where goods did: a profit by product and by
-- customer is read from these, and the run posts the sum of their costs, each
-- rounded, so the two agree to the cent.
DEFINE FIELD OVERWRITE lines ON posting_intake TYPE array<object> DEFAULT [] READONLY;
DEFINE FIELD OVERWRITE lines.*.product ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.sku ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.name ON posting_intake TYPE string READONLY;
DEFINE FIELD OVERWRITE lines.*.qty ON posting_intake TYPE decimal READONLY;
DEFINE FIELD OVERWRITE lines.*.cost ON posting_intake TYPE decimal READONLY;
DEFINE FIELD OVERWRITE at ON posting_intake TYPE datetime DEFAULT time::now() READONLY;
-- accounting, schema version 24 (spec 189): the company whose books this
-- entry belongs in. Set when the row is created; an update is already
-- refused. A row written before the field has none stored. The posting run
-- then uses the company the request is working in. A payload that names a
-- company is kept here, and the run posts that company's journal.
DEFINE FIELD OVERWRITE company ON posting_intake TYPE option<record<company>> READONLY;
DEFINE INDEX OVERWRITE posting_intake_day ON posting_intake FIELDS day;
DEFINE INDEX OVERWRITE posting_intake_document ON posting_intake FIELDS document UNIQUE;
DEFINE EVENT OVERWRITE posting_intake_is_kept ON TABLE posting_intake
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"accounting.intake_is_kept"}' };

-- ───────────────────── the workspace's own figures ─────────────────────
--
-- A KPI (spec 079): a figure a workspace keeps for itself, not one worked
-- out from the books — a name, the unit it is counted in, and whether more
-- or less is better; then, month by month, the target and the value reached,
-- entered by the owner or a manager. One row per figure and month, its id
-- the two together, so two people entering one month write one row.
DEFINE TABLE OVERWRITE kpi SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON kpi TYPE string ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name_key ON kpi TYPE string VALUE fn::fold_key(string::trim($this.name));
DEFINE FIELD OVERWRITE unit ON kpi TYPE string ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE direction ON kpi TYPE string ASSERT $value IN ['up', 'down'];
DEFINE FIELD OVERWRITE created_at ON kpi TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE kpi_name ON kpi FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE kpi_is_kept ON TABLE kpi
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.kpi_is_kept"}' };

DEFINE TABLE OVERWRITE kpi_month SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kpi ON kpi_month TYPE record<kpi> READONLY ASSERT record::exists($value);
DEFINE FIELD OVERWRITE month ON kpi_month TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])$');
DEFINE FIELD OVERWRITE target ON kpi_month TYPE option<decimal>;
DEFINE FIELD OVERWRITE value ON kpi_month TYPE option<decimal>;
DEFINE FIELD OVERWRITE by ON kpi_month TYPE record<app_user>;
DEFINE FIELD OVERWRITE at ON kpi_month TYPE datetime VALUE time::now();
DEFINE INDEX OVERWRITE kpi_month_of ON kpi_month FIELDS kpi, month UNIQUE;

-- ───────────────────────── analytic accounting ─────────────────────────
--
-- A plan (a project, a department) holds analytic accounts. A distribution
-- names one document line and the shares of its base, and the shares add to
-- 100. A model names the same shares for one ledger account, or for every
-- line when its account is none. The posting run copies the portions onto
-- the journal line. The report reads those portions; nothing here stores a
-- total.
DEFINE TABLE OVERWRITE analytic_plan SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON analytic_plan TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z0-9][A-Z0-9._-]{0,31}$');
DEFINE FIELD OVERWRITE name ON analytic_plan TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE analytic_plan_code ON analytic_plan FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE analytic_plan_is_kept ON TABLE analytic_plan
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.analytic_is_kept"}' };

DEFINE TABLE OVERWRITE analytic_account SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE plan ON analytic_account TYPE record<analytic_plan> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE code ON analytic_account TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z0-9][A-Z0-9._-]{0,31}$');
DEFINE FIELD OVERWRITE name ON analytic_account TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE INDEX OVERWRITE analytic_account_code ON analytic_account FIELDS plan, code UNIQUE;
DEFINE EVENT OVERWRITE analytic_account_is_kept ON TABLE analytic_account
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.analytic_is_kept"}' };

DEFINE TABLE OVERWRITE analytic_distribution SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON analytic_distribution TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE document ON analytic_distribution TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE line ON analytic_distribution TYPE string
    ASSERT string::len(string::trim($value)) > 0;
-- The line's base, in whole minor units, so a posting does not read another module's line.
DEFINE FIELD OVERWRITE base_kurus ON analytic_distribution TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE shares ON analytic_distribution TYPE array<object>
    ASSERT array::len($value) >= 1;
DEFINE FIELD OVERWRITE shares.*.account ON analytic_distribution TYPE record<analytic_account>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE shares.*.percent ON analytic_distribution TYPE decimal
    ASSERT $value > 0dec AND $value <= 100dec;
-- A row from before version 42 is given its document's by `analytic.rs`.
DEFINE INDEX OVERWRITE analytic_distribution_line ON analytic_distribution
    FIELDS company, document, line UNIQUE;
DEFINE EVENT OVERWRITE analytic_distribution_adds_to_100 ON TABLE analytic_distribution
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        LET $sum = math::sum($after.shares.percent);
        IF $sum != 100dec {
            THROW '{"code":"accounting.analytic_percent","field":"shares"}'
        };
    };
DEFINE EVENT OVERWRITE analytic_distribution_is_kept ON TABLE analytic_distribution
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.analytic_is_kept"}' };

DEFINE TABLE OVERWRITE analytic_model SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON analytic_model TYPE string READONLY
    ASSERT string::matches($value, '^[A-Z0-9][A-Z0-9._-]{0,31}$');
DEFINE FIELD OVERWRITE name ON analytic_model TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE account ON analytic_model TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE shares ON analytic_model TYPE array<object>
    ASSERT array::len($value) >= 1;
DEFINE FIELD OVERWRITE shares.*.account ON analytic_model TYPE record<analytic_account>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE shares.*.percent ON analytic_model TYPE decimal
    ASSERT $value > 0dec AND $value <= 100dec;
DEFINE INDEX OVERWRITE analytic_model_code ON analytic_model FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE analytic_model_adds_to_100 ON TABLE analytic_model
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        LET $sum = math::sum($after.shares.percent);
        IF $sum != 100dec {
            THROW '{"code":"accounting.analytic_percent","field":"shares"}'
        };
    };
DEFINE EVENT OVERWRITE analytic_model_is_kept ON TABLE analytic_model
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.analytic_is_kept"}' };

-- ─────────────────────────── budgets ───────────────────────────
--
-- A period budget, schema version 33: the header names the days it runs
-- between and what exceeding it does — a warning on the budgets screen, or
-- the entry refused by the journal's own event. A line names the chart
-- account, maybe the analytic account (a cost centre) it watches, and the
-- amount. Nothing derived is stored: the actuals are read from the journal
-- when asked, never kept beside the budget.
DEFINE TABLE OVERWRITE budget SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON budget TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name_key ON budget TYPE string
    VALUE fn::fold_key(string::trim($this.name));
DEFINE FIELD OVERWRITE first_day ON budget TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE last_day ON budget TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- `warn` shows the overrun on the budgets screen; `block` refuses the entry.
DEFINE FIELD OVERWRITE action ON budget TYPE string
    ASSERT $value IN ['warn', 'block'];
DEFINE FIELD OVERWRITE archived ON budget TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON budget TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON budget TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE budget_name ON budget FIELDS name_key UNIQUE;
DEFINE EVENT OVERWRITE budget_runs_in_order ON TABLE budget
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        IF $after.first_day > $after.last_day {
            THROW '{"code":"accounting.days_backwards","field":"firstDay"}'
        };
    };
DEFINE EVENT OVERWRITE budget_version_moves ON TABLE budget
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"accounting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE budget_is_kept ON TABLE budget
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.budget_is_kept"}' };

-- One budget holds each account and cost centre once. A line with no
-- analytic account watches every posting on the account; one with a cost
-- centre watches that centre's portions. The index catches a repeat that
-- names a cost centre; a repeat with none is caught by the event, because a
-- unique index never sees NONE.
DEFINE TABLE OVERWRITE budget_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE budget ON budget_line TYPE record<budget> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE account ON budget_line TYPE record<account> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE analytic ON budget_line TYPE option<record<analytic_account>> READONLY
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE amount ON budget_line TYPE decimal ASSERT $value > 0dec;
-- The places of the workspace's currency (schema version 39): what the event
-- above divides a cost centre's portions by. The currency lives on the
-- workspace, not in this database, so the line keeps it. None is a line
-- written before it did: two, until the next posting run
-- (`budget::keep_places`).
DEFINE FIELD OVERWRITE places ON budget_line TYPE option<int>
    ASSERT $value = NONE OR ($value >= 0 AND $value <= 4);
DEFINE FIELD OVERWRITE version ON budget_line TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE budget_line_account ON budget_line FIELDS account;
DEFINE INDEX OVERWRITE budget_line_once ON budget_line FIELDS budget, account, analytic UNIQUE;
DEFINE EVENT OVERWRITE budget_line_held_once ON TABLE budget_line
    WHEN $event = "CREATE"
    THEN {
        LET $other = (SELECT VALUE id FROM budget_line
            WHERE budget = $after.budget AND account = $after.account
              AND (analytic ?? 'none') = ($after.analytic ?? 'none')
              AND id != $after.id LIMIT 1)[0];
        IF $other != NONE {
            THROW '{"code":"accounting.budget_line_exists","field":"account"}'
        };
    };
DEFINE EVENT OVERWRITE budget_line_version_moves ON TABLE budget_line
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"accounting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE budget_line_is_kept ON TABLE budget_line
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.budget_line_is_kept"}' };

-- One row per budget line that a blocking entry and the check of another
-- entry both write, so two entries posting to one budget line at the same
-- moment collide here and the one run again reads the other's write (the
-- fiscal_period_key idiom, ADR 0014).
DEFINE TABLE OVERWRITE budget_key SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE at ON budget_key TYPE datetime DEFAULT time::now();
DEFINE EVENT OVERWRITE budget_key_stays ON TABLE budget_key
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"accounting.budget_is_kept"}' };

-- accounting, schema version 28 (spec 196): a journal line that is not an
-- entry yet. A number is given only when the daily job posts it, which is
-- why a resequence wizard has nothing to repair. `at_date` is the document's
-- opt-in. A partner, when one is named, must have opted in as well.
-- Schema version 29 (spec 189): the draft is one company's books, so the
-- company clause is the wall. A row with no company reads as `company:the`.
-- The editor writes it; the record session, including the alert reader, is
-- bound by the clause.
DEFINE TABLE OVERWRITE journal_draft SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE day ON journal_draft TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE year_end ON journal_draft TYPE option<string> READONLY
    ASSERT $value = NONE OR $value IN ['closing', 'opening', 'initial'];
DEFINE FIELD OVERWRITE description ON journal_draft TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE journal ON journal_draft TYPE string DEFAULT 'general'
    ASSERT $value IN ['sales', 'purchase', 'bank', 'cash', 'general'];
DEFINE FIELD OVERWRITE lines ON journal_draft TYPE array<object> ASSERT array::len($value) >= 2;
DEFINE FIELD OVERWRITE lines.*.account ON journal_draft TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE lines.*.partner ON journal_draft TYPE option<string>;
DEFINE FIELD OVERWRITE lines.*.debit ON journal_draft TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE lines.*.credit ON journal_draft TYPE decimal ASSERT $value >= 0dec;
DEFINE FIELD OVERWRITE auto_post ON journal_draft TYPE string DEFAULT 'at_date'
    ASSERT $value IN ['no', 'at_date'];
DEFINE FIELD OVERWRITE partner ON journal_draft TYPE option<record<partner>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE state ON journal_draft TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'posted'];
DEFINE FIELD OVERWRITE entry ON journal_draft TYPE option<record<journal_entry>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE company ON journal_draft TYPE record<company>
    DEFAULT type::record('company', 'the');
DEFINE FIELD OVERWRITE created_by ON journal_draft TYPE string;
DEFINE FIELD OVERWRITE version ON journal_draft TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE journal_draft_version_moves ON TABLE journal_draft
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"accounting.stale","field":"version"}' };
DEFINE EVENT OVERWRITE journal_draft_is_kept ON TABLE journal_draft
    WHEN $event = "DELETE" OR ($event = "UPDATE" AND $before.state = 'posted' AND (
        $after.state != 'posted' OR $after.entry != $before.entry OR $after.day != $before.day
        OR $after.lines != $before.lines))
    THEN { THROW '{"code":"accounting.draft_kept"}' };

-- Schema version 31 (spec 203): an accrued-order posting is a resumable intent.
-- Its lines reserve each source line once for a company, cutoff and direction.
-- The accrual and its next-day reversal are ordinary dual-ledger journal pairs;
-- the VUK ids here make an interrupted outcome visible and let a retry resume it.
DEFINE TABLE OVERWRITE accrual SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE day ON accrual TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE reversal_day ON accrual TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE direction ON accrual TYPE string READONLY
    ASSERT $value IN ['sale', 'purchase'];
DEFINE FIELD OVERWRITE currency ON accrual TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE journal ON accrual TYPE string READONLY
    ASSERT $value IN ['sales', 'purchase', 'bank', 'cash', 'general'];
DEFINE FIELD OVERWRITE orders ON accrual TYPE array<string> READONLY;
DEFINE FIELD OVERWRITE company ON accrual TYPE record<company> READONLY;
DEFINE FIELD OVERWRITE entry ON accrual TYPE option<record<journal_entry>>
    ASSERT $value = NONE OR (
        record::exists($value) AND ($value.ledger ?? 'VUK') = 'VUK'
        AND $value.company = $this.company AND $value.day = $this.day
        AND $value.journal = $this.journal
    );
DEFINE FIELD OVERWRITE reversal ON accrual TYPE option<record<journal_entry>>
    ASSERT $value = NONE OR (
        record::exists($value) AND ($value.ledger ?? 'VUK') = 'VUK'
        AND $value.company = $this.company AND $value.day = $this.reversal_day
        AND $value.journal = $this.journal AND $value.reverses = $this.entry
    );
DEFINE FIELD OVERWRITE created_by ON accrual TYPE string READONLY;
DEFINE FIELD OVERWRITE created_at ON accrual TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE accrual_links_stay ON TABLE accrual
    WHEN $event = 'UPDATE' AND (
        ($before.entry != NONE AND $after.entry != $before.entry)
        OR ($before.reversal != NONE AND $after.reversal != $before.reversal)
        OR ($after.reversal != NONE AND $after.entry = NONE)
    )
    THEN { THROW '{"code":"accounting.accrual_links_stay"}' };
DEFINE EVENT OVERWRITE accrual_is_kept ON TABLE accrual
    WHEN $event = 'DELETE'
    THEN { THROW '{"code":"accounting.accrual_is_kept"}' };

DEFINE TABLE OVERWRITE accrual_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE accrual ON accrual_line TYPE record<accrual> READONLY;
DEFINE FIELD OVERWRITE company ON accrual_line TYPE record<company> READONLY;
DEFINE FIELD OVERWRITE line ON accrual_line TYPE string READONLY;
DEFINE FIELD OVERWRITE `order` ON accrual_line TYPE string READONLY;
DEFINE FIELD OVERWRITE cutoff ON accrual_line TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE direction ON accrual_line TYPE string READONLY
    ASSERT $value IN ['sale', 'purchase'];
DEFINE FIELD OVERWRITE source_version ON accrual_line TYPE int READONLY;
DEFINE FIELD OVERWRITE quantity ON accrual_line TYPE decimal READONLY;
DEFINE FIELD OVERWRITE unit_price_minor ON accrual_line TYPE int READONLY;
DEFINE FIELD OVERWRITE amount_minor ON accrual_line TYPE int READONLY ASSERT $value > 0;
DEFINE INDEX OVERWRITE accrual_source_once ON accrual_line
    FIELDS company, line, cutoff, direction UNIQUE;
DEFINE EVENT OVERWRITE accrual_line_is_kept ON TABLE accrual_line
    WHEN $event = 'UPDATE' OR $event = 'DELETE'
    THEN { THROW '{"code":"accounting.accrual_line_is_kept"}' };

-- A producer waiting for a closed period keeps a finding by document,
-- separate from posting_intake until the entry actually becomes due.
DEFINE TABLE OVERWRITE posting_wait SCHEMAFULL PERMISSIONS FOR select WHERE company IN $auth.companies;
DEFINE FIELD OVERWRITE document ON posting_wait TYPE string READONLY;
DEFINE FIELD OVERWRITE reference ON posting_wait TYPE string;
DEFINE FIELD OVERWRITE day ON posting_wait TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON posting_wait TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE company ON posting_wait TYPE record<company> READONLY;
-- Keep the history, release the unique notice key and clear the bell.
-- Repeated retries with identical facts leave even a read notice alone.
DEFINE EVENT OVERWRITE posting_wait_resolved ON TABLE posting_wait
    WHEN $event = 'DELETE' OR ($event = 'UPDATE' AND
        ($before.amount != $after.amount OR $before.day != $after.day OR $before.reference != $after.reference))
    THEN {
        LET $company = record::id($before.company);
        FOR $notice IN (SELECT id, params.active AS pending FROM notification
            WHERE company = $company AND code IN ['accounting.alert.waits', 'accounting.alert.more_waits']
                AND $before.document IN params.active) {
            LET $remaining = array::filter($notice.pending, |$doc| $doc != $before.document);
            LET $count = array::len($remaining);
            IF $count = 0 {
                UPDATE $notice.id SET read_at = read_at ?? time::now(), rule = NONE, params.active = [];
            } ELSE {
                LET $items = (SELECT VALUE string::concat(reference, ' (', string::slice(day, 0, 7), ')')
                    FROM posting_wait WHERE company = $before.company AND document IN $remaining
                    ORDER BY day, document LIMIT 10);
                UPDATE $notice.id SET params.active = $remaining, about = $remaining[0],
                    params.items = array::join($items, ', '),
                    params.more = IF $count > 10 THEN $count - 10 ELSE 0 END,
                    code = IF $count > 10 THEN 'accounting.alert.more_waits' ELSE 'accounting.alert.waits' END;
            };
        };
        -- Release individual notices created by earlier versions too.
        LET $key = string::concat('accounting.wait:', record::id($before.company), ':', $before.document);
        UPDATE notification SET read_at = read_at ?? time::now(), rule = NONE
            WHERE rule = $key AND (company = NONE OR company = record::id($before.company));
    };

-- The last financial year selected for this company's statements.
DEFINE TABLE OVERWRITE statement_year SCHEMAFULL PERMISSIONS FOR select WHERE company IN $auth.companies;
DEFINE FIELD OVERWRITE company ON statement_year TYPE record<company> READONLY
    ASSERT record::id($value) = record::id($this.id);
DEFINE FIELD OVERWRITE first_month ON statement_year TYPE string
    ASSERT string::matches($value, '^(0[1-9]|1[012])$');

-- recompute
-- Seed once on upgrade without modifying history. Legacy groups with
-- missing fields can map to the same key as an explicit default.
FOR $row IN (SELECT company, ledger, journal, time::max(created_at) AS latest
             FROM journal_entry GROUP BY company, ledger, journal) {
    LET $scope = [record::id($row.company ?? company:the),
                  $row.ledger ?? 'VUK', $row.journal ?? 'general'];
    UPSERT type::record('journal_watermark', $scope)
        SET newest = time::max([newest ?? $row.latest, $row.latest]);
};
