//! What keeps one workspace out of another, and what that rests on.
//!
//! ADR 0007 says a tenant is a database, so isolation is structural: there is no
//! filter to forget. That is true of a *handle* — one is opened against one
//! database and cannot name another. It is not true of a query *body*. A single
//! batch may contain `USE DB`, and the user the server signs in as is defined on
//! the namespace, so such a batch reaches another workspace's rows and can write
//! to them. Measured 2026-09-16, and `a_query_body_can_leave_this_workspace`
//! below measures it again on every run rather than asking anyone to take it on
//! trust.
//!
//! So the boundary rests on one property of this repository's Rust: **no text
//! from outside ever reaches a query body**. Values travel as bound parameters;
//! only the code's own constants are interpolated. `no_text_from_outside_
//! reaches_a_query_body` is that property, checked rather than remembered.
//!
//! The stronger fix is a database user per workspace — a `DATABASE`-scoped user
//! is confined, and the same `USE DB` returns nothing for one. That changes how
//! a workspace is created and where its password lives, so it is a decision
//! taken awake, not a test. Until it is taken, this file is the boundary.

use std::path::{Path, PathBuf};

/// Every Rust file of the product: the platform, the modules and the apps.
/// Tests are left out — a test may write whatever query it needs to make a
/// point, including the one below that proves the danger.
fn product_sources() -> Vec<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the source tree is readable") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                // `_template` **is** read, although it does not compile: this
                // scan reads text, and the template's `__KEY__` placeholders
                // are no obstacle to that. It was excluded on the strength of
                // "it does not compile", which is true and beside the point —
                // that file becomes every future module's `actions.rs`, so a
                // leak written into it is a leak written into every module
                // opened after it.
                // `enterprise` is the private checkout (spec 097), not this build.
                if !matches!(
                    name,
                    "target" | "node_modules" | "tests" | "web" | "enterprise"
                ) {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" {
                out.push(path);
            }
        }
    }
    out
}

/// Where the bracket opened at `open` closes, read on the blanked code so that
/// a bracket inside a string literal is not taken for one.
///
/// An argument ends somewhere, and until this existed nothing knew where: a
/// call was judged on its first byte and everything after it was nobody's
/// business.
fn closes_at(code: &str, open: usize) -> usize {
    let mut depth = 1usize;
    for (at, byte) in code.bytes().enumerate().skip(open) {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// The text of `format!(…)` starting at `open`, to its closing bracket.
fn call_body(text: &str, open: usize) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 1usize;
    let mut i = open;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    &text[open..i.saturating_sub(1)]
}

/// Names that may be written into a query body although they are not constants.
///
/// Each one is here because the value cannot carry a caller's text, and the
/// reason is written down rather than assumed. A new entry is a decision: it
/// says out loud that somebody checked where that string comes from.
///
/// **Each entry names the file it was vouched for in**, and that is not
/// bookkeeping. A list of bare names vouches for a *name*, and a name is not a
/// provenance: `name` was on this list because `db.rs` builds a database name
/// that `TenantId::parse` has already refused anything odd in — and that made
/// every local called `name`, anywhere in the product, free to be written into
/// a query. `http.rs` takes the surface name off the URL path into a `&str`
/// called `name`. The reasons here are about particular code, so they are held
/// against that code.
///
/// The names are compared whole, too. `starts_with` let `directions`,
/// `names_query`, `name_sql`, `where_clause_from_request` and `tiebreaker`
/// through on the strength of an argument made about something else.
const COMPANY_PREDICATE: &str = "the fixed company predicate in `company::READ_IN` or \
     `company::READ_AND`; its company ids and open flag are bound parameters";

/// New entries go in this order: file path, then name.
const WRITTEN_BY_THE_CODE: &[(&str, &str, &str)] = &[
    (
        "modules/payroll/src/runs.rs",
        "no_later",
        "`check_later`'s own `format!`, which splices only `READ_AND`; the \
         company and the month are bound",
    ),
    (
        "platform/src/db/conn.rs",
        "text",
        "the handle's own `query`, passing on what its caller wrote: every caller \
         is held to this rule where it calls",
    ),
    (
        "platform/src/db/conn.rs",
        "refusal",
        "one THROW built here from an action's name and a module's key, both the \
         build's own",
    ),
    (
        "modules/accounting/src/ledger/journal.rs",
        "previous",
        "write_company_and_head returns the fixed head lookup. The checked company is bound separately.",
    ),
    (
        "modules/accounting/src/ledger/journal.rs",
        "entry.sql",
        "the journal entry's own `format!` in `prepare`, which splices only the \
         series' `taking` statements (a key checked by `series::taking`); every \
         value of the entry is bound",
    ),
    (
        "modules/accounting/src/ledger/journal.rs",
        "first.sql",
        "the same `prepare` body as `entry.sql`, for the first of two entries \
         written together; the second's values are bound under their own names",
    ),
    (
        "platform/src/audit.rs",
        "each",
        "`changes_for`'s two fixed statements, `NEXT_ID` and `BY_SUBJECT`, once \
         for each id asked about; the ids, the kind and the action are bound",
    ),
    (
        "platform/src/audit.rs",
        "statement",
        "the chain's own `CREATE` (its `FIELDS` const), alone or inside one of          two fixed transactions that also close the open write, chosen by          `Closing`; every value is bound (ADR 0011)",
    ),
    (
        "apps/server/src/digest_port.rs",
        "sql",
        "`counted` is handed one of the four `const &str` bodies above it \
         (`SALES`, `COLLECTIONS`, `OPEN_INVOICES`, `STOCK_ALERTS`); the period \
         is bound and no caller reaches the name the mail reads (spec 178)",
    ),
    (
        "apps/server/src/erasure_walks/partners.rs",
        "READ_ERASURES",
        "Harbor's fixed erasure_read.surql compiled into the two-store test by include_str!",
    ),
    (
        "apps/server/src/erasure_walks/partners.rs",
        "WRITE_ERASURES",
        "Harbor's fixed erasure_write.surql compiled by include_str! with the copies bound as data",
    ),
    (
        "apps/server/src/samples.rs",
        "assignments",
        "the column names of an `[[age]]` entry in `samples/*.toml`, kept to \
         small letters, digits and underscores before they are written, and \
         joined with ` = $vN` placeholders; every value is bound (spec 148, \
         test 3)",
    ),
    (
        "door/src/restore.rs",
        "removals.join(\"\\n\")",
        "`REMOVE` statements this function wrote itself, one per event, function \
         or parameter the build does not define, each built from a name that \
         passed `plain` — see the entry for `table` below",
    ),
    (
        "door/src/restore.rs",
        "schema::VERSION_TABLE",
        "the platform's own bookkeeping table, a `pub const &str` in \
         `schema.rs`; nothing a caller sends can become it. Named rather than \
         spelled out so that a restore clears the table the version gate \
         actually reads, whatever it is called",
    ),
    (
        "door/src/restore.rs",
        "table",
        "a table name read back out of the workspace's own `INFO FOR DB` after a \
         restore, spliced into `INFO FOR TABLE` and `REMOVE EVENT … ON TABLE` \
         because neither statement takes a bound name. Every one is checked \
         first by `plain` in `remove_what_this_build_does_not_define` — ASCII \
         letters, digits and underscore — and a workspace carrying any other \
         name is refused whole before anything is spliced. So is every event, \
         function and parameter name that follows it",
    ),
    (
        "platform/src/module_rename.rs",
        "body",
        "one of this file's `const &str` statements (`MOVE_GRANTS`, `MOVE_JOBS`, \
         `MOVE_SEED_NOTE`, `MOVE_SCHEMA_VERSION`) handed to `run`, or the batch \
         `move_table` writes from its own text around `table` and `recode` (see \
         those); every value is bound",
    ),
    (
        "platform/src/module_rename.rs",
        "table",
        "a table name read back out of the workspace's own `INFO FOR DB` that begins \
         with a renamed module's earlier key, a constant in that module's crate, and \
         `_`; spliced into `REMOVE TABLE` because the statement takes no bound name. \
         `plain` (ASCII letters, digits and underscore) checks it first and any other \
         name is refused",
    ),
    (
        "platform/src/module_rename.rs",
        "recode",
        "one `UPDATE $to SET <field> = …` per code field the renamed module names in \
         a constant (`Rename::codes`), run on each copied row; the field is checked \
         by `plain` and refused otherwise, the record and every value are bound",
    ),
    (
        "platform/src/module_rename.rs",
        "MOVE_PLATFORM",
        "this file's own `const &str`; the workspace and both keys are bound",
    ),
    (
        "door/src/restore.rs",
        "what",
        "the argument of `described`, which is called with two things only: \
         the literal `INFO FOR DB`, and `INFO FOR TABLE` followed by a table \
         name that passed `plain` — see the entry for `table` below",
    ),
    (
        "modules/accounting/src/budget.rs",
        "search",
        "one of two fixed `&'static str` literals — an empty string, or the \
         fold-key predicate on the budget's name — chosen by whether the page \
         asked for a search. What was typed travels as the bound `$query`",
    ),
    (
        "modules/attendance/src/accrual.rs",
        "search",
        "one of two fixed `&'static str` literals, an empty string or the fold-key \
         predicate on the person, the giver and the anniversary, chosen by whether the page asked for a search. What was \
         typed travels as the bound `$query`",
    ),
    (
        "modules/recruitment/src/depth.rs",
        "search",
        "one of two fixed `&'static str` literals, an empty string or the fold-key \
         predicate on the entry's name, chosen by whether the page asked for a search. What was \
         typed travels as the bound `$query`",
    ),
    (
        "modules/vehicles/src/fleet/catalogue.rs",
        "search",
        "one of two fixed `&'static str` literals, an empty string or the fold-key \
         predicate on the brand, the model and the category, chosen by whether the page asked for a search. What was \
         typed travels as the bound `$query`",
    ),
    (
        "modules/vehicles/src/fleet/costs.rs",
        "search",
        "an empty string or `MATCHES`, this module's own `const &str` over a vehicle's \
         words, chosen by whether the page asked for a search. What was typed travels \
         as the bound `$query`",
    ),
    (
        "modules/accounting/src/ledger.rs",
        "number",
        "A fixed assignment or series::taking for the checked ledger key and the year of the entry.",
    ),
    (
        "modules/accounting/src/ledger.rs",
        "previous",
        "write_company_and_head returns the fixed head lookup. The checked company is bound separately.",
    ),
    (
        "modules/accounting/src/ledger.rs",
        "base_count",
        "the first fixed SELECT from journal_counts, with no input",
    ),
    (
        "modules/accounting/src/ledger.rs",
        "mirror_count",
        "the second fixed SELECT from journal_counts, with no input",
    ),
    (
        "modules/accounting/src/ledger/corrections.rs",
        "previous",
        "write_company_and_head returns the fixed head lookup. The checked company is bound separately.",
    ),
    (
        "modules/accounting/src/ledger/corrections.rs",
        "take",
        "`series::taking(...)` for a journal entry's number, counted in the year \
         of its day (spec 027)",
    ),
    (
        "modules/accounting/src/ledger/entries.rs",
        "reversal_query()",
        "The fixed reversal lookup with only the platform READ_AND predicate interpolated.",
    ),
    (
        "modules/accounting/src/ledger/entries.rs",
        "fields",
        "`statement_fields()` returns the ledger's fixed column list (spec 189)",
    ),
    (
        "modules/accounting/src/ledger/entries.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant `db::READ_DEADLINE`, which nothing outside the crate sets; a statement carries it so the database cuts a range read itself",
    ),
    (
        "modules/accounting/src/ledger/journal.rs",
        "mirror_take",
        "`series::taking(...)` for the paired TFRS/IFRS number: the key comes \
         from the same fixed journal constants and the checked company, and the \
         period is the validated entry day's year (spec 204)",
    ),
    (
        "modules/accounting/src/ledger/journal.rs",
        "take",
        "`series::taking(...)` for a journal entry's number, counted in the year \
         of its day (spec 027)",
    ),
    (
        "modules/accounting/src/statements.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant `db::READ_DEADLINE`, which nothing outside the crate sets; the chart and the group report carry it",
    ),
    (
        "modules/assets/src/plan.rs",
        "entry",
        "`books::statement()`: the platform's own `&'static str`, every value a bound \
         parameter (spec 114)",
    ),
    (
        "modules/bank/src/banking.rs",
        "recorded.statement",
        "`published::Written::statement`: the invoice module's `PAYMENT_RECORDED`, \
         or the purchase module's recorded statement, both this code's own words; \
         the values travel bound (spec 071, spec 142)",
    ),
    (
        "modules/bank/src/banking.rs",
        "voided.statement",
        "`published::Written::statement`: the invoice module's `PAYMENT_VOIDED`, \
         or the purchase module's voided statement, both this code's own words; \
         the values travel bound (spec 071, spec 142)",
    ),
    (
        "modules/bank/src/cheques.rs",
        "body",
        "a cheque's CREATE, a string literal in the same function, put after the \
         number is taken from the series or bound (spec 178)",
    ),
    (
        "modules/bank/src/cheques.rs",
        "take",
        "`series::taking(...)` for an issued cheque's number: the key is the \
         literal `bank.cheque` and the period `series::period_at`'s, the year of \
         the day (spec 178)",
    ),
    (
        "modules/bank/src/cheques.rs",
        "cheque_ways()",
        "the literal transition map from the cheque movement event in the \
         embedded bank schema. The cheque state is bound",
    ),
    (
        "modules/calibration/src/actions/overview.rs",
        "cursor",
        "one of two literals in `for_each_active`: the comparison with the last \
         id read, or an empty string on the first chunk. The id is bound as \
         `$after`",
    ),
    (
        "modules/campaigns/src/sending/consent.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant \
         `db::READ_DEADLINE`, which nothing outside the crate sets",
    ),
    (
        "modules/campaigns/src/sending/consent.rs",
        "where_clause",
        "assembled a few lines above from a `Vec<&str>` of this function's \
         own literals (`address CONTAINS $query` and the two cursor \
         comparisons). A `String` built from a request cannot be pushed into \
         that vec. The address and the cursor are bound",
    ),
    (
        "modules/crm/src/pipeline/stages.rs",
        "occupied()",
        "the deletion condition in the embedded CRM schema, with the event \
         record replaced by a fixed record expression. The stage ID is bound",
    ),
    (
        "modules/documents/src/contracts.rs",
        "take",
        "`series::taking(...)` for a contract's number: the key is the module's \
         `SERIES` constant and the period `series::period_at`'s (spec 021)",
    ),
    (
        "modules/documents/src/documents.rs",
        "take",
        "`series::taking(...)` for a document's number: the key is the module's \
         `SERIES` constant and the period `series::period_at`'s (spec 021)",
    ),
    (
        "modules/emergency/src/plans.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` from `db::READ_DEADLINE`, \
         which nothing outside the crate sets",
    ),
    (
        "modules/emergency/src/plans.rs",
        "where_clause",
        "`contacts` joins `&'static str` pieces: the archived flag, an optional \
         kind comparison, a fold-key search and a cursor comparison. Kind, the \
         search text, the cursor and the limit are bound",
    ),
    (
        "modules/employees/src/contracts.rs",
        "timeout",
        "`db::read_timeout_clause()`, the platform's fixed TIMEOUT for a list. \
         Nothing a caller typed is in it",
    ),
    (
        "modules/employees/src/contracts.rs",
        "where_clause",
        "the contract list's WHERE, built from two fixed fragments: a folded \
         name search and the cursor comparison on `employee.name`, `starts_on` \
         and the id. The search text, the cursor's name, day and id, and the \
         limit are bound (spec 170)",
    ),
    (
        "modules/expense/src/claims.rs",
        "entry",
        "`books::statement()`: the platform's own `&'static str`, every value a bound \
         parameter or one the same body sets with `LET` (spec 113)",
    ),
    (
        "modules/expense/src/claims.rs",
        "take",
        "`series::taking(...)` for a claim's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 113)",
    ),
    (
        "modules/helpdesk/src/desk.rs",
        "take",
        "`series::taking(...)` for a ticket's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 121)",
    ),
    (
        "modules/inspection/src/reports.rs",
        "take",
        "`series::taking(...)` for an amended report's number: the key is the module's \
         `SERIES` constant and the period `series::period_now`'s, and an issue passes \
         an empty string because the inspection's own number is already taken (spec 158)",
    ),
    (
        "modules/inspection/src/visits.rs",
        "take",
        "`series::taking(...)` for an inspection's number: the key is the module's \
         `SERIES` constant and the period `series::period_now`'s (spec 158)",
    ),
    (
        "modules/invoice/src/collections/payments.rs",
        "PAYMENT_RECORDED",
        "a `const &str` of this file: a payment's CREATE and its invoice's \
         version, every value read from the bound `$invoice_payment` (spec 071)",
    ),
    (
        "modules/invoice/src/collections/payments.rs",
        "PAYMENT_VOIDED",
        "a `const &str` of this file: a payment voided and its invoice's version, \
         every value read from the bound `$voided_payment` (spec 071)",
    ),
    (
        "modules/invoice/src/collections/returns.rs",
        "body",
        "a return's CREATE, a string literal three lines above it in the same \
         function, put after the number is taken or bound (spec 026)",
    ),
    (
        "modules/invoice/src/collections/returns.rs",
        "take",
        "`series::taking(...)` for an expense voucher's or a return form's number: \
         the key is one of two constants `series_of` picks by kind, and the period \
         is `series::period_at`'s, the year of the day (spec 026)",
    ),
    (
        "modules/invoice/src/invoices/drafts.rs",
        "DRAFT_WRITTEN",
        "a `const &str` of this file: a draft's CREATE, every value read from the \
         bound `$invoice_draft`, shared with the return to a supplier (spec 025)",
    ),
    (
        "modules/invoice/src/invoices/drafts.rs",
        "filter",
        "one of two fixed string literals this file wrote: whether the first \
         company also asks about a stored NONE, or the company equality alone. \
         No caller text reaches it; the company and number are bound parameters",
    ),
    (
        "modules/invoice/src/invoices/figures.rs",
        "KEEP_FIGURES",
        "a `const &str` of this file: each line's kept net, VAT and withholding, \
         every value read from the bound `$figures` and the invoice from the \
         bound `$id`",
    ),
    (
        "modules/invoice/src/intercompany.rs",
        "write.statement",
        "`published::Written::statement`, a `&'static str`: the purchase module's \
         `CANCELLED_WITH_THE_INVOICE`; the bill's id travels in the bound \
         `$cancelled_bill` (spec 189, ADR 0050)",
    ),
    (
        "modules/invoice/src/invoices/issuing.rs",
        "bill",
        "empty, or `published::Written::statement`, a `&'static str` of the purchase \
         module: `WRITTEN_WITH_THE_ISSUE` after this module's own const `AS_ISSUED` \
         for an issue, `CANCELLED_WITH_THE_INVOICE` for a cancel. A statement cannot \
         be bound; its values are, in `$company_bill` and `$cancelled_bill` (ADR 0050)",
    ),
    (
        "modules/invoice/src/invoices/issuing.rs",
        "outbox",
        "`event::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of an outbox row whose name, payload and script depth are \
         bound parameters (`$event_name`, `$event_payload` built in the same \
         batch from bound values, and `$script_depth` from the run). Spliced \
         in so an invoice issued and the `invoice.issued` a webhook carries \
         are one transaction (spec 023).",
    ),
    (
        "modules/invoice/src/invoices/issuing.rs",
        "take",
        "`series::taking(...)` for an invoice's number: the key is one of three \
         constants `series_of` picks by profile, and the period is \
         `series::period_at`'s, the year of the issue day (spec 020)",
    ),
    (
        "modules/invoice/src/notes.rs",
        "take",
        "`series::taking(...)` for a price note's number: the key is one of three \
         constants `series_of` picks by the original invoice's profile, and the \
         period is `series::period_at`'s, the year of the day (spec 178). The \
         note's own values are bound.",
    ),
    (
        "modules/loyalty/src/actions/document.rs",
        "discount",
        "one of the three `&'static str` statements \
         `sales::published::loyalty_discount_statement` and \
         `pos::published::loyalty_discount_statement` return: a fixed UPDATE of \
         that module's own draft. Spliced in so the spend of a code and the \
         discount are one transaction; `$document` and `$amount` are bound \
         (spec 178, A54)",
    ),
    (
        "modules/manufacturing/src/making/completing.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, every value a bound \
         parameter (spec 092)",
    ),
    (
        "modules/manufacturing/src/making/ordering.rs",
        "take",
        "`series::taking(...)` for a manufacturing order's number: the key is the \
         module's `SERIES` constant and the period `series::period_now`'s (spec 092)",
    ),
    (
        "modules/manufacturing/src/making/unbuilding.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, every value a bound \
         parameter (spec 092)",
    ),
    (
        "modules/meetings/src/register.rs",
        "take",
        "`series::taking(...)` for a meeting's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 124)",
    ),
    (
        "modules/ohs/src/incidents.rs",
        "set",
        "`step`'s `set`: a `&'static str` each move passes, every value in it a bound \
         parameter (`$said`, `$who`; spec 115)",
    ),
    (
        "modules/ohs/src/incidents.rs",
        "take",
        "`series::taking(...)` for an incident's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 115)",
    ),
    (
        "modules/ohs/src/risks.rs",
        "take",
        "`series::taking(...)` for a risk's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 115)",
    ),
    (
        "modules/okr/src/goals.rs",
        "company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/okr/src/goals.rs",
        "company::READ_IN",
        COMPANY_PREDICATE,
    ),
    (
        "modules/partners/src/actions.rs",
        "assignments.join(\", \")",
        "the SET clauses of `partners.update`, one per field the caller \
         mentioned. `assignments` is a `Vec<&'static str>`, so a condition built \
         from a request cannot be pushed into it — the compiler refuses it, not \
         this list. Every value travels as a bound parameter. This entry exists \
         because the scan could not see a joined list at all until 2026-09-17: \
         it read the format string from the last double quote backwards, so the \
         first argument containing a quote hid every argument before it",
    ),
    (
        "modules/payment/src/engine.rs",
        "written.statement",
        "`published::Written::statement`: the invoice module's `PAYMENT_RECORDED`, \
         this code's own words; the values travel bound, so a settled payment and \
         the transaction that names it are one write (spec 185)",
    ),
    (
        "modules/payment/src/engine/paytr.rs",
        "statement",
        "`published::Written::statement` of the invoice module, this code's own \
         words, or nothing at all; the values travel bound, so PayTR's settlement \
         and the invoice's payment are one write",
    ),
    (
        "modules/payment/src/engine.rs",
        "body",
        "the refund statement this function wrote itself, followed only by the \
         invoice module's `Written.statement` for the same payment; the amounts \
         and ids travel bound, so no caller's text reaches it (spec 185)",
    ),
    (
        "modules/personnel/src/card.rs",
        "sets",
        "`write`'s `sets`: the card's own field names from `WRITTEN` and this file's fixed \
         clauses, joined; every value a bound parameter (spec 118)",
    ),
    (
        "modules/personnel/src/card.rs",
        "then",
        "`write`'s `then`: a `&'static str` statement each caller passes after the card's \
         write, every value in it a bound parameter (spec 118)",
    ),
    (
        "modules/pos/src/counter/completion.rs",
        "card_books",
        "`books::statement()` with its parameters named `$card_`: the platform's own \
         `&'static str`, every value a bound parameter (spec 088)",
    ),
    (
        "modules/pos/src/counter/completion.rs",
        "cash_books",
        "`books::statement()` with its parameters named `$cash_`: the platform's own \
         `&'static str`, every value a bound parameter (spec 088)",
    ),
    (
        "modules/pos/src/counter/completion.rs",
        "outbox",
        "`event::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of an outbox row whose name, payload and script depth are \
         bound. Spliced in so a completed counter sale and `pos.sale_completed` \
         are one transaction (spec 178, A54)",
    ),
    (
        "modules/pos/src/counter/completion.rs",
        "take",
        "`series::taking(...)` for a counter sale's number: the key is the module's \
         `SERIES` constant and the period `series::period_now`'s (spec 088)",
    ),
    (
        "modules/procedures/src/executions.rs",
        "body",
        "`series::taking(...)` for an execution's number (the key is the \
         literal `procedures.execution`, the period `series::period_now`'s), a \
         literal `CREATE`, and one `CREATE procedure_execution_step` per copied \
         step, whose only hole is its index; every value is bound (spec 107)",
    ),
    (
        "modules/procedures/src/executions.rs",
        "by",
        "the field `move_to` signs: `completed_by`, `reviewed_by` or \
         `approved_by`, the literal each of its three callers in this file \
         passes; the states and the person are bound (spec 107)",
    ),
    (
        "modules/procedures/src/procedures.rs",
        "body",
        "a procedure's `CREATE`, a literal, and one `CREATE procedure_step` per \
         step from `write_steps`, whose only hole is the step's index, a \
         number this code counts; the code, name, author and every step's \
         words are bound (spec 107)",
    ),
    (
        "modules/purchase/src/blankets.rs",
        "take",
        "`series::taking(...)` for a blanket order's number: the key is the \
         module's `SERIES` constant and the period `series::period_now`'s \
         (spec 178). The supplier, the currency and the days are bound.",
    ),
    (
        "modules/purchase/src/debit.rs",
        "take",
        "`series::taking(...)` for a supplier debit note's number: the key is \
         `purchase.debit`, the year is the chosen day's, and the prefix and \
         padding are this module's constants. Nothing a caller typed is spliced \
         in (spec 196)",
    ),
    (
        "modules/purchase/src/intercompany_pay.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, a fixed CREATE \
         of a `books.entry_due` outbox row whose every value is a bound parameter \
         or a `LET` of this body. Spliced twice, once for each company, so company \
         A's bank payment and company B's bill are one transaction (spec 189)",
    ),
    (
        "modules/purchase/src/orders/changes.rs",
        "take",
        "`series::taking(...)` for a purchase order's number, as for a sales \
         order's: the platform's SurrealQL in the write's own transaction. The key \
         is the module's `SERIES` constant and the period `series::period_now`'s \
         (spec 019)",
    ),
    (
        "modules/purchase/src/orders/lines.rs",
        "RELEASE_LINE",
        "`blankets::RELEASE_LINE`, a `const &str` of this crate: the SurrealQL that \
         gives a drawn blanket line back and deletes the order line. The line's id \
         is bound. Nothing in the constant comes from a caller (spec 178).",
    ),
    (
        "modules/purchase/src/orders/receiving.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of a `books.entry_due` outbox row whose every value is a bound \
         parameter or a `LET` of this body. Spliced in so a receipt and its value owed to the supplier in the books \
         are one transaction (spec 079)",
    ),
    (
        "modules/pos/src/counter/completion.rs",
        "moves",
        "the statement of stock's `published::sale_moves`, `recorded_sale`, `unsell_moves` or \
         `recorded_return`, which is stock's own: the literal \
         statements of one move run per row of the bound `$moves`; every value is \
         bound, so a sale and its goods are one write",
    ),
    (
        "modules/purchase/src/orders/receiving.rs",
        "moves",
        "`published::receipt_move`'s statement, which is stock's          `actions::moves_statement()`: the literal statements of one move run          per row of the bound `$moves`; every value is bound",
    ),
    (
        "modules/purchase/src/payments.rs",
        "PAYMENT_RECORDED",
        "a `const &str` of this file: a supplier payment's CREATE and its invoice's \
         version, every value read from the bound `$supplier_payment` (spec 142)",
    ),
    (
        "modules/purchase/src/payments.rs",
        "PAYMENT_VOIDED",
        "a `const &str` of this file: a supplier payment voided and its invoice's \
         version, every value read from the bound `$voided_payment` (spec 142)",
    ),
    (
        "modules/purchase/src/payments.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, a fixed CREATE \
         of a `books.entry_due` outbox row whose every value is a bound parameter \
         or a `LET` of this body. Spliced in so a supplier payment, or the refusal \
         of one in a closed month, and what the books are owed are one transaction \
         (spec 142)",
    ),
    (
        "modules/purchase/src/payments.rs",
        "recorded_statement",
        "`PAYMENT_RECORDED` and `books::statement()` joined, both this code's own \
         words, so a payment typed by hand and one an outgoing bank line confirms \
         run the same statement (spec 142)",
    ),
    (
        "modules/purchase/src/payments.rs",
        "voided_statement",
        "`PAYMENT_VOIDED` and `books::statement()` joined, both this code's own \
         words, so a void typed by hand and one that undoes a bank match run the \
         same statement (spec 142)",
    ),
    (
        "modules/purchase/src/requests.rs",
        "take",
        "`series::taking(...)` for a material request's number, as for a purchase \
         order's (spec 019)",
    ),
    (
        "modules/purchase/src/returns.rs",
        "drafted",
        "`published::return_to_supplier`'s statement, which is the invoice \
         module's `return_written()`: this code's own words; every value is read \
         from the bound `$invoice_draft` or a `LET` of this body (spec 025)",
    ),
    (
        "modules/purchase/src/returns.rs",
        "moves",
        "`published::return_move`'s statement, which is stock's \
         `actions::return_moves_statement()`: the literal statements of one move \
         run per row of the bound `$moves`; every value is bound (spec 025)",
    ),
    (
        "modules/purchase/src/returns.rs",
        "take",
        "`series::taking(...)` for a return to a supplier's number, taken first so \
         the stock move and the return invoice can name it (spec 025)",
    ),
    (
        "modules/purchase/src/supplier_invoices.rs",
        "revalued",
        "`published::billed`'s statement, which is stock's `value_share::statement`: \
         this code's own words around the platform's books statement; every value is \
         read from a bound `$value_share…` parameter, the company wall's, or a `LET` of that text. Spliced \
         in so a bill, what it tells the books and what it adds to the stock value \
         are one transaction",
    ),
    (
        "modules/purchase/src/rfqs.rs",
        "take",
        "`series::taking(...)` for a request for quotation's number, as for a \
         material request's (spec 025)",
    ),
    (
        "modules/qms/src/audits.rs",
        "body",
        "one of the two literal `SELECT`s `questions_matching` picks, with or \
         without the search by clause and title; their one hole is the \
         module's `QUESTION_FIELDS` constant and what was typed is bound \
         (spec 101)",
    ),
    (
        "modules/qms/src/audits.rs",
        "stamp",
        "the field `Step::stamp` names: `resolved_at`, `verified_at` or \
         `closed_at`, the three literals of its match; the states and the \
         version are bound (spec 101)",
    ),
    (
        "modules/qms/src/audits.rs",
        "take",
        "`series::taking(...)` for an internal audit's number: the key is the \
         module's `SERIES` constant and the period `series::period_at`'s, the \
         year (spec 101)",
    ),
    (
        "modules/qms/src/capa.rs",
        "take",
        "`series::taking(...)` for a CAPA's number: the key is the module's \
         `SERIES` constant and the period `series::period_at`'s, the year \
         (spec 100)",
    ),
    (
        "modules/qms/src/reviews.rs",
        "take",
        "`series::taking(...)` for a management review's number: the key is \
         the module's `SERIES` constant and the period `series::period_at`'s, \
         the year; the complaint counts quality answered are bound (spec 101)",
    ),
    (
        "modules/quality/src/capa_link.rs",
        "statement",
        "a `&'static str`: one of the two literal `UPDATE`s its match writes, \
         one per kind of record a CAPA marks; the id and the companies are \
         bound (spec 100)",
    ),
    (
        "modules/quality/src/complaints.rs",
        "take",
        "`series::taking(...)` for a complaint's number: the key is the module's \
         `SERIES` constant and the period `series::period_at`'s (spec 022)",
    ),
    (
        "modules/quality/src/issues.rs",
        "body",
        "a check's CREATE, a string literal a few lines above it in the same \
         function, joined to the nonconformity a failing check opens (spec 022)",
    ),
    (
        "modules/quality/src/issues.rs",
        "take",
        "`series::taking(...)` for a nonconformity's or an incident's number: the key \
         is one of the module's two series constants and the period \
         `series::period_at`'s (spec 022)",
    ),
    (
        "modules/quality/src/published.rs",
        "query",
        "a `&'static str`: one of the three literal `SELECT`s `title_of`'s \
         match writes, one per kind of record a CAPA copies its title from; \
         the id and the companies are bound (spec 100)",
    ),
    (
        "modules/recall/src/packs.rs",
        "take",
        "`series::taking(...)` for a pack's number: the key is the module's \
         `SERIES` constant and the period `series::period_now`'s (spec 108)",
    ),
    (
        "modules/recall/src/recalls.rs",
        "body",
        "`series::taking(...)` for a recall's number (the key is the module's \
         `SERIES` constant, the period `series::period_now`'s), a literal \
         `CREATE`, and one `CREATE recall_finding` per frozen row and one \
         `CREATE recall_notice` per customer, whose only hole is an index this \
         code counts; every value the evidence answered is bound (spec 108)",
    ),
    (
        "modules/recruitment/src/hiring/openings.rs",
        "after",
        "one of two literals in this function: the cursor comparison, or an \
         empty string when there is no cursor. The cursor's time and id are \
         bound as `$after` and `$after_id`",
    ),
    (
        "modules/recruitment/src/hiring/openings.rs",
        "take",
        "`series::taking(...)` for an opening's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 119)",
    ),
    (
        "modules/recruitment/src/hiring/openings.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant \
         `db::READ_DEADLINE`, which nothing outside the crate sets",
    ),
    (
        "modules/repair/src/orders.rs",
        "charged_books",
        "`books::statement()` with its parameters named `$charged_`: the platform's own \
         `&'static str`, every value a bound parameter (spec 094)",
    ),
    (
        "modules/repair/src/orders.rs",
        "free_books",
        "`books::statement()` with its parameters named `$free_`: the platform's own \
         `&'static str`, every value a bound parameter (spec 094)",
    ),
    (
        "modules/repair/src/orders.rs",
        "take",
        "`series::taking(...)` for a repair's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 094)",
    ),
    (
        "modules/sales/src/actions/decisions.rs",
        "outbox",
        "`event::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of an outbox row whose name, payload and script depth are \
         bound parameters. Spliced in so a quote's acceptance and the event \
         the laboratory opens its request from are one transaction (spec 013); \
         the one guard around it is on a bound value",
    ),
    (
        "modules/sales/src/actions/decisions.rs",
        "take",
        "`series::taking(...)` for a quote's number, as `lab_samples` takes a \
         request's: the platform's SurrealQL, written in this write's own \
         transaction so a refused quote takes its number back. The key is the \
         module's `SERIES` constant and the period `series::period_now`'s; \
         `taking` refuses anything else before a word is written (spec 013)",
    ),
    (
        "modules/sales/src/actions/draft.rs",
        "take",
        "`series::taking(...)` for a quote's number, as `lab_samples` takes a \
         request's: the platform's SurrealQL, written in this write's own \
         transaction so a refused quote takes its number back. The key is the \
         module's `SERIES` constant and the period `series::period_now`'s; \
         `taking` refuses anything else before a word is written (spec 013)",
    ),
    (
        "modules/sales/src/orders/write.rs",
        "take",
        "`series::taking(...)` for a sales order's number, as for a quote's: \
         the platform's SurrealQL in the write's own transaction, so a refused \
         order takes its number back. The key is the module's `SERIES` constant \
         and the period `series::period_now`'s (spec 015)",
    ),
    (
        "modules/sales/src/subscriptions.rs",
        "take",
        "`series::taking(...)` for a subscription's number and for the order a \
         subscription writes, as for an order's: the platform's SurrealQL in the \
         write's own transaction. The keys are the modules' `SERIES` constants and \
         the period `series::period_now`'s (spec 018)",
    ),
    (
        "modules/service/src/actions.rs",
        "xlarge_platform::company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/service/src/jobs.rs",
        "company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/service/src/jobs.rs",
        "company::READ_IN",
        COMPANY_PREDICATE,
    ),
    (
        "modules/service/src/jobs/completion.rs",
        "set",
        "`completion_write`'s private callers build only field assignments from \
         fixed words and numeric progress already read or computed here; record \
         ids and versions are bound (spec 111)",
    ),
    (
        "modules/service/src/jobs.rs",
        "take",
        "`series::taking(...)` for a service job's number: the key is the module's \
         `SERIES` constant and the period `series::period_now`'s (spec 090)",
    ),
    (
        "modules/service/src/published.rs",
        "company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/stats/src/caps.rs",
        "body",
        "`series::taking(...)` for a capability study's number (the key is the \
         literal `stats.capability`), a literal `CREATE`, and one `CREATE \
         capability_reading` per reading, whose only hole is its index; the \
         limits and every value are bound (spec 109)",
    ),
    (
        "modules/stats/src/experiments.rs",
        "body",
        "`series::taking(...)` for an experiment's number (the key is the \
         literal `stats.experiment`), a literal `CREATE`, and one `CREATE` per \
         factor, run and level, whose only holes are indexes this code counts; \
         the ids, names, responses and levels are bound (spec 109)",
    ),
    (
        "modules/stats/src/studies.rs",
        "body",
        "`series::taking(...)` for a gauge study's number (the key is the \
         literal `stats.msa`), a literal `CREATE`, and one `CREATE msa_reading` \
         per reading, whose only hole is its index; every reading's operator, \
         part, repeat and value is bound (spec 109)",
    ),
    (
        "modules/stock/src/actions.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of a `books.entry_due` outbox row whose every value is a bound \
         parameter or a `LET` of this body. Spliced in so goods moved by hand to a customer or back from one, and \
         their cost in the books, are one transaction (spec 079)",
    ),
    (
        "modules/stock/src/actions/moving.rs",
        "loads",
        "`shelf_loads()` uses only literal statements and the fixed company predicate. \
         The caller binds company ids and destinations.",
    ),
    (
        "modules/stock/src/actions/moving.rs",
        "body",
        "`move_body(books::statement())`: the literal statements of one move, \
         whose only hole is the platform's literal books statement; every \
         value of the move is a parameter `move_stock` binds",
    ),
    (
        "modules/stock/src/counts.rs",
        "take",
        "`series::taking(...)` for a stocktake's number, as for a delivery note's: \
         the platform's SurrealQL in the write's own transaction. The key is the \
         module's `SERIES` constant and the period `series::period_now`'s (spec 017)",
    ),
    (
        "modules/stock/src/delivery/shipping.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of a `books.entry_due` outbox row whose every value is a bound \
         parameter or a `LET` of this body. Spliced in so a delivery note and the cost of its sale the ledger posts \
         are one transaction (spec 079)",
    ),
    (
        "modules/stock/src/delivery/shipping.rs",
        "take",
        "`series::taking(...)` for a delivery note's number, as for a quote's: \
         the platform's SurrealQL in the write's own transaction, so a refused \
         shipment takes its number back. The key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 015)",
    ),
    (
        "modules/stock/src/landed.rs",
        "books",
        "`books::statement()`: the platform's own `&'static str`, a fixed \
         CREATE of a `books.entry_due` outbox row whose every value is a bound \
         parameter or a `LET` of this body. Spliced in so a landed cost and the \
         value it adds to stock reach the books once, in one transaction \
         (spec 178, C15)",
    ),
    (
        "modules/stock/src/picking_batch.rs",
        "take",
        "`series::taking(...)` for a pick list's number: the platform's \
         SurrealQL in the write's own transaction. The key is the module's \
         `SERIES` constant and the period `series::period_now`'s (spec 178)",
    ),
    (
        "modules/stock/src/routes/pickings.rs",
        "closing",
        "a literal `UPDATE` that closes the picking from draft, then \
         `actions::moves_statement()`, the literal statements of one move run \
         per row of the bound `$moves`; every value is bound",
    ),
    (
        "modules/stock/src/transfers.rs",
        "loads",
        "`shelf_loads()` uses only literal statements and the fixed company predicate. \
         The caller binds company ids and destinations.",
    ),
    (
        "modules/stock/src/transfers.rs",
        "settle",
        "`actions::tell_what_was_settled(\"$came\")`: the literal statements that \
         tell the books what arriving goods settled, around the platform's \
         literal books statement and the fixed company predicate. Its one \
         argument is the name of a `LET` of this body",
    ),
    (
        "modules/stock/src/transfers.rs",
        "take",
        "`series::taking(...)` for a transfer's number, as for a delivery note's: \
         the platform's SurrealQL in the write's own transaction. The key is the \
         module's `SERIES` constant and the period `series::period_now`'s (spec 017)",
    ),
    (
        "modules/stock/src/levels.rs",
        "level_queries",
        "Two booleans select fixed stock projections and predicates. The product key is bound.",
    ),
    (
        "modules/stock/src/levels.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant `db::READ_DEADLINE`, which nothing outside the crate sets; each shelf read carries it",
    ),
    (
        "modules/stock/src/worth/checkpoint.rs",
        "timeout",
        "The stock report and its checkpoint both use db::read_timeout_clause(), built solely from db::READ_DEADLINE. Product, company and timestamp are bound.",
    ),
    (
        "modules/stock/src/worth.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant \
         `db::READ_DEADLINE`, which nothing outside the crate sets",
    ),
    (
        "modules/subcontracting/src/orders.rs",
        "set",
        "`mark`'s `set`: each move's own text, the parts' written here of field names and \
         `$` names numbered by the part's place in the list, every value a bound parameter \
         (spec 117)",
    ),
    (
        "modules/subcontracting/src/orders.rs",
        "take",
        "`series::taking(...)` for an order's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 117)",
    ),
    (
        "modules/subcontracting/src/orders.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` from `db::READ_DEADLINE`, \
         which nothing outside the crate sets",
    ),
    (
        "modules/subcontracting/src/orders.rs",
        "where_clause",
        "`subcontractors` joins `&'static str` pieces: a fold-key search and a \
         cursor comparison. The search text, the cursor and the limit are \
         bound, so a request cannot add a word to the statement",
    ),
    (
        "modules/website/src/cart.rs",
        "ORDER",
        "this file's own constant: the shop order of a cart with no code, whole; \
         every value is bound",
    ),
    (
        "modules/website/src/cart.rs",
        "spend",
        "`coupon::spend_extra()`: the host's `&'static str`, empty or the \
         loyalty spend (a single-use `used_on`, a gift card's balance, one \
         history row). Spliced so that spend and the shop order are one \
         transaction; the code, the card, the amount and the order are bound \
         (spec 178, ADR 0050). A caller's text never reaches it",
    ),
    (
        "modules/weighbridge/src/tickets.rs",
        "take",
        "`series::taking(...)` for a weighing ticket's number: the key is the module's \
         `SERIES` constant and the period `series::period_now`'s (spec 127)",
    ),
    (
        "modules/work_orders/src/jobs.rs",
        "people",
        "`people_at`'s `people`: one of two `&'static str` literals its two callers \
         pass, `array::union` or `array::complement` of the bound `$person` (spec 110)",
    ),
    (
        "modules/work_orders/src/jobs.rs",
        "set",
        "`step`'s `set`: a `&'static str` each move passes, every value in it a bound \
         parameter (`$said`, `$me`, `$now`; spec 110)",
    ),
    (
        "modules/work_orders/src/jobs.rs",
        "take",
        "`series::taking(...)` for a job's number: the key is the module's `SERIES` \
         constant and the period `series::period_now`'s (spec 110)",
    ),
    (
        "modules/workplace/src/cafeteria.rs",
        "company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/workplace/src/cafeteria.rs",
        "company::READ_IN",
        COMPANY_PREDICATE,
    ),
    (
        "modules/workplace/src/catering.rs",
        "company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/workplace/src/catering.rs",
        "company::READ_IN",
        COMPANY_PREDICATE,
    ),
    (
        "modules/workplace/src/cleaning.rs",
        "company::READ_AND",
        COMPANY_PREDICATE,
    ),
    (
        "modules/workplace/src/cleaning.rs",
        "company::READ_IN",
        COMPANY_PREDICATE,
    ),
    (
        "platform/benches/over_a_socket.rs",
        "BENCH_SCHEMA",
        "the table the benchmark writes into, a `const &str` a few lines above \
         it. A benchmark has no caller and no request: what it sends is its own \
         source, and it runs against a database `just bench` starts and throws \
         away. It is scanned at all because a benchmark lives in the source \
         tree and the next one may copy this file",
    ),
    (
        "platform/src/agents.rs",
        "body",
        "`write_model`'s statement around one `SET` clause, and the clause is \
         a `&'static str` each of its three callers writes in `agents.rs`; \
         every value it sets is bound (spec 033)",
    ),
    (
        "platform/src/agents/guard/names.rs",
        "reads",
        "one `SELECT` a table, written by `names_in` from four parts: the \
         table's place in a bound list; the display field a module declared in \
         its `module.toml` (`[[similar]] display`, or the literal `name`), of \
         which `plain_ident` keeps only a lowercase identifier (spec 148, part \
         C); `company::wall`, a fixed predicate over a path written in \
         `company.rs`, with company ids and the open flag bound (spec 189); and \
         `db::read_timeout_clause()`. Nothing from a caller is in it",
    ),
    (
        "platform/src/apikeys.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: a key's row \
         and the rule that says whether it still opens anything; its id is bound",
    ),
    (
        "platform/src/approval.rs",
        "WRITE_REQUESTS",
        "a `const &str` of this file: a request's CREATE and its steps', one per \
         row of the bound `$asks`; every value is read from that row. A const \
         because `requests_in` hands the same words to a module's own \
         transaction",
    ),
    (
        "platform/src/approval.rs",
        "body",
        "the decision's transaction, assembled a few lines above from this \
         file's own literal and one `EffectDef.body`. An effect is \
         `&'static str` — a module declares it in its source the way it \
         declares a hook, and a `String` built from a request does not compile \
         into one, so the compiler is what says so rather than this list. It is \
         spliced rather than bound because it *is* statements: the whole point \
         is that the module's work runs inside the decision's transaction, so \
         that a server dying between them leaves neither",
    ),
    (
        "platform/src/automation.rs",
        "body",
        "the fixed rule and action writes above it; `sets` contains only this \
         function's string literals for fields the caller supplied, and every \
         supplied value is bound (spec 178)",
    ),
    (
        "platform/src/automation.rs",
        "field",
        "a column a date rule reads. `word` keeps only a \
         lowercase identifier, so a caller's text cannot ride in the name; a \
         column cannot be bound. The table goes through `type::table($table)` \
         and every value is bound (spec 178)",
    ),
    (
        "platform/src/automation.rs",
        "wall",
        "the company predicate of a table a module opened to rules, or an empty \
         string. It is built at boot from the manifest's own path, each part a \
         plain name; the company ids are bound (spec 178, spec 189)",
    ),
    (
        "platform/src/db.rs",
        "name",
        "a database name, and `TenantId::parse` has already refused anything but \
         lowercase letters, digits and underscore",
    ),
    (
        "platform/src/db.rs",
        "password",
        "the password of a workspace's own request user, in the one statement \
         that defines it. `DEFINE USER` does not take a bound parameter \
         (measured on surrealdb 3.2.4: a parse error), so there is nothing to \
         bind it to. What is written is a SHA-256 digest this file worked out \
         from the server's own password and the database name — hex, with no \
         caller's text anywhere near it — and the statement is sent on a \
         connection already pointed at that one database. This is the door \
         that makes the boundary this scan protects a rule the database keeps \
         rather than one the code remembers",
    ),
    (
        "platform/src/db.rs",
        "statement.clone()",
        "`Handle::guarded`'s own wrapper around a body a module wrote. The body \
         reaches it as Rust, from Rust, and the values in it arrive separately \
         through `bind`; `guarded` also refuses a body that opens a transaction",
    ),
    (
        "platform/src/db.rs",
        "text",
        "`define_again_on_conflict`'s argument, and only ever one of these: \
         `DEFINE DATABASE` with a name `TenantId::parse` has already refused \
         anything odd in, `DEFINE USER` with this product's own hex digest as \
         the password, the alert reader's `DEFINE TABLE` and `DEFINE ACCESS` \
         which are string literals in `db.rs`, the company session's \
         `DEFINE ACCESS` from `company::access_statement` (the same fixed \
         statement identity migrates, spec 189), or `schema::define`'s text \
         above. \
         Sent again when another process was defining at the same moment \
         (Yerly, 2026-10-05)",
    ),
    (
        "platform/src/delegation.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: the rule \
         that says who else may be in the session, and the delegation's row; \
         every value is bound",
    ),
    (
        "platform/src/delegation.rs",
        "body",
        "`ask_for_leave`, `lend_for_leave` and `end_for_leave` each build \
         one batch from their own string literals and the module's leave update, \
         a `&'static str` handed to them like an `EffectDef` body, so it is the build's words and never a caller's; \
         the lender, delegate, days, instants and every value the update reads \
         are bound (spec 167)",
    ),
    (
        "platform/src/entitlement.rs",
        "GIVE",
        "a `concat!` of string literals, the workspace's turn and the give \
         (spec 085); the workspace, the modules, the ones that end, the end and \
         the note are bound",
    ),
    (
        "platform/src/entitlement.rs",
        "SWITCH_OFF",
        "a `concat!` of string literals, the workspace's turn and the switch \
         (spec 081); the workspace, the module and its dependents are bound",
    ),
    (
        "platform/src/entitlement.rs",
        "SWITCH_ON",
        "a `concat!` of string literals, the workspace's turn and the switch \
         (spec 081); the workspace, the modules and the note are bound",
    ),
    (
        "platform/src/erasure/sweep.rs",
        "body",
        "the re-application a restore runs: a constant around `Catalog::erase_one`, \
         which is built from the same checked declarations; each copy is bound as \
         `$copy` (spec 030)",
    ),
    (
        "platform/src/erasure/sweep.rs",
        "day",
        "`day_of(..)`: a declared field's plain name, or that name inside \
         `time::format(…, '%Y-%m-%d')`; the cutoff day itself is bound (spec 030)",
    ),
    (
        "platform/src/erasure/sweep.rs",
        "field",
        "a field the same declarations name, refused unless it is a plain word \
         the schema defines on that table (spec 030)",
    ),
    (
        "platform/src/erasure/sweep.rs",
        "link",
        "a link field a `[[keeps]]` names, refused unless it is a plain word the \
         schema defines as a `record<…>` (spec 030)",
    ),
    (
        "platform/src/erasure/sweep.rs",
        "table",
        "a table a module's `[[personal]]` or `[[keeps]]` names, read from the \
         build's own manifests into the catalog, refused unless it is a plain \
         word and a table that module's schema defines (spec 030)",
    ),
    (
        "platform/src/erasure/work.rs",
        "field",
        "a field the same declarations name, refused unless it is a plain word \
         the schema defines on that table (spec 030)",
    ),
    (
        "platform/src/erasure/work.rs",
        "table",
        "a table a module's `[[personal]]` or `[[keeps]]` names, read from the \
         build's own manifests into the catalog, refused unless it is a plain \
         word and a table that module's schema defines (spec 030)",
    ),
    (
        "platform/src/follow.rs",
        "text",
        "the live queries that follow one record (spec 032): `LIVE SELECT id \
         FROM <table> WHERE <link> = $followed`, each table and link a name a \
         module's `[[follows]]` declares, refused by `follow::catalog` unless it \
         is a plain word; the record itself is bound",
    ),
    (
        "platform/src/gamification.rs",
        "company",
        "the fixed `company::READ_AND` predicate for a tagged model, or an empty \
         string; company ids and the open flag are bound (spec 189)",
    ),
    (
        "platform/src/gamification.rs",
        "measured",
        "the column a sum reads. `word` keeps only a lowercase identifier, so \
         a caller's text cannot ride in the name; a column cannot be bound. \
         The table goes through `type::table($table)` and every value is \
         bound (spec 178)",
    ),
    (
        "platform/src/gamification.rs",
        "narrow",
        "one equality filter, or nothing. `word` keeps only a lowercase \
         identifier; the value compared is a bound parameter (spec 178)",
    ),
    (
        "platform/src/gamification.rs",
        "who_cmp",
        "the comparison of the person column. `word` keeps only a lowercase \
         identifier, then a fixed `= $person` or `type::record` fragment is \
         added; a caller's text cannot ride in the name (spec 178)",
    ),
    (
        "platform/src/gamification.rs",
        "window",
        "the date window, or nothing. `word` keeps only a lowercase identifier \
         for the day column; the bounds are bound parameters (spec 178)",
    ),
    (
        "platform/src/help.rs",
        "lang",
        "one of `i18n::LANGUAGES`, the build's own constant, or the fallback: a \
         caller's language that is not one is never written, and the database \
         is the process's own in memory, holding the build's articles and \
         nobody's workspace (spec 036)",
    ),
    (
        "platform/src/help.rs",
        "schema",
        "the help index's own definitions, built from constants and \
         `i18n::LANGUAGES` alone, run once on the process's own database in \
         memory (spec 036)",
    ),
    (
        "platform/src/identity/companies.rs",
        "crate::company::access_statement(",
        "the company session's `DEFINE ACCESS`, one fixed statement \
         `company::access_statement` builds from the access name and a \
         `SIGNIN` of `company_actor`. No caller's text reaches it. An editor \
         is refused the statement; the server writes the same text when it \
         makes the database (spec 189)",
    ),
    (
        "platform/src/identity/opening.rs",
        "body",
        "one of three `&'static str` literals `done_trying` chooses by how a \
         compare ended; the account and the limit are bound (spec 080)",
    ),
    (
        "platform/src/connector/consent.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: the rule \
         that says who else may be in the session, and the connector's rows; \
         every value is bound",
    ),
    (
        "platform/src/identity/sessions.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: whether a \
         key still opens anything; its id is bound",
    ),
    (
        "platform/src/identity/sign_in.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: the two \
         questions `users.rs` asks about an account; every value is bound",
    ),
    (
        "platform/src/identity/users.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: the same \
         two questions, and what the other owners have to get in with; the \
         account and whether mail is sent are bound",
    ),
    (
        "platform/src/identity/users.rs",
        "ends",
        "a `&'static str` the macros of this file put together from literals: \
         what a change of role or a permission ends; the account, the role and \
         the owners it spares are bound or read there",
    ),
    (
        "platform/src/identity/users.rs",
        "former",
        "a `&'static str` the macros of this file put together from literals: \
         what an owner who is one no more holds of others; the account and \
         whether mail is sent are bound",
    ),
    (
        "platform/src/identity/users.rs",
        "mark",
        "one of three `&'static str` literals that say who else knows a \
         password; the session, the setter and the account are bound",
    ),
    (
        "platform/src/identity/users.rs",
        "set",
        "one of two `&'static str` literals `store_more` is handed: the \
         permissions or the delegation; its value is bound",
    ),
    (
        "platform/src/index_build.rs",
        "start_statement(index)",
        "the complete DEFINE INDEX statement from a compiled schema file, \
         split by surql::overwritten_indexes, with no request values (spec 139)",
    ),
    (
        "platform/src/index_build.rs",
        "questions(index)",
        "`INFO FOR TABLE` and `INFO FOR INDEX` over an index of a schema file \
         compiled into the program (spec 139); `surql::overwritten_indexes` \
         keeps only plain identifiers, and the fingerprint's key is bound",
    ),
    (
        "platform/src/outgoing/retention.rs",
        "forget_person_sql",
        "the fixed statement that clears a person's mail: its only outside value \
         is the person, written as `$person` inside `forget_person` and bound \
         there, or as erasure's own `$t.table + ':' + $t.id`; the rest is this \
         code's words (spec 030, spec 076)",
    ),
    (
        "platform/src/outgoing/limits.rs",
        "statement",
        "a `&'static str`: one of the two literals `Count::take` writes, one per \
         count table, the key and the cap bound (spec 076)",
    ),
    (
        "platform/src/page.rs",
        "id_page",
        "Only the checked source and fixed order, filter and cursor fragments enter the statement. Values are bound.",
    ),
    (
        "platform/src/page.rs",
        "direction",
        "`ASC` or `DESC`, chosen by a bool in `page.rs`",
    ),
    (
        "platform/src/page.rs",
        "source.fields",
        "the projection, from the same `Source` literals",
    ),
    (
        "platform/src/page.rs",
        "source.order_by",
        "the sort column, from the same `Source` literals. The day a list takes \
         its sort field from a request, this entry is what has to be argued with",
    ),
    (
        "platform/src/page.rs",
        "source.table",
        "a field of `page::Source`, and every `Source` in the product is built \
         from string literals",
    ),
    (
        "platform/src/page.rs",
        "tiebreak",
        "either nothing or the literal `, id ASC`/`, id DESC`, chosen in `page.rs` \
         by whether the sort key can repeat. `direction` above is the same two \
         words and the same reasoning",
    ),
    (
        "platform/src/page.rs",
        "timeout",
        "`db::read_timeout_clause()`: `TIMEOUT <n>s` built from the constant \
         `db::READ_DEADLINE`, which nothing outside the crate sets",
    ),
    (
        "platform/src/page.rs",
        "where_clause",
        "assembled a few lines above from `Source.filter`, whose elements are \
         `&'static str` — so a `String` built from a request cannot be one, and \
         the compiler is what says so rather than this list. Every value in the \
         conditions travels as a bound parameter",
    ),
    (
        "platform/src/passkey.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: the rule \
         that says who else may be in the session, and the new passkey's row; \
         every value is bound",
    ),
    (
        "platform/src/pay.rs",
        "body",
        "the fixed payment or transfer claim above it plus `extend_billing`'s \
         fixed statements; the period expression is chosen by this file and \
         every payment, tenant, date and month value is bound",
    ),
    (
        "platform/src/recycle.rs",
        "clause",
        "the time comparison and the optional filter. `word` keeps only a \
         lowercase identifier for the time field and the filter field; the \
         cutoff and the filter value are bound. `PASS` is a constant limit \
         (spec 178)",
    ),
    (
        "platform/src/recycle.rs",
        "sql",
        "one of the two fixed UPDATE or DELETE bodies above it; `predicate` is \
         the already-gated `clause`, `wall` is the fixed company predicate, and \
         the table, id, cutoff and filter value are bound",
    ),
    (
        "platform/src/recycle.rs",
        "table",
        "the table name a rule names, already reduced to a lowercase \
         identifier by `word`; `INFO FOR TABLE` takes no bound name, so it is \
         spliced in to read the field definitions a rule must name",
    ),
    (
        "platform/src/recycle.rs",
        "wall",
        "`company_wall` answers only the fixed `company::READ_AND` predicate or \
         an empty string; company ids and the open flag are bound (spec 189)",
    ),
    (
        "platform/src/report_run.rs",
        "query.body",
        "`Plan::query` builds the body from the manifest's declared table and \
         field names and its own fixed SurrealQL; every value from the caller, \
         including the limit and each filter, is a bound parameter (spec 148, \
         part D)",
    ),
    (
        "platform/src/schema.rs",
        "INVALIDATE",
        "the fixed epoch update shared by import boundaries, expiry and manual repair",
    ),
    (
        "platform/src/schema.rs",
        "checks",
        "fixed INFO statements over compiled schema names that surql::defined_indexes \
         limits to ASCII identifiers. The expected definitions are bound",
    ),
    (
        "platform/src/schema.rs",
        "definitions",
        "the same file down to its `-- recompute` line, split in `schema.rs`. \
         Still the program's own text; the split only says which half is \
         applied to a workspace being born",
    ),
    (
        "platform/src/schema.rs",
        "row_statements",
        "the same file below its `-- recompute` line: what a module says to do \
         about rows written under a rule it has just replaced. The file it \
         comes from is compiled in, so nobody outside can write a word of it",
    ),
    (
        "platform/src/schema.rs",
        "selected",
        "the root columns of stored decimal paths from `stored_decimals`: names \
         in the compiled-in schema, each accepted only by `identifier`; SurrealQL \
         cannot bind a column name",
    ),
    (
        "platform/src/schema.rs",
        "surql",
        "a module's `schema.surql`, read by `include_str!` when the binary is \
         built. It is part of the program, not of a request",
    ),
    (
        "platform/src/schema.rs",
        "table",
        "a table from a `DEFINE FIELD` in the compiled-in schema, accepted only \
         by `identifier` in `stored_decimals`; SurrealQL cannot bind a table name",
    ),
    (
        "platform/src/schema.rs",
        "text",
        "`define`'s argument, and only ever one of two: the version table's own \
         definitions, written in `schema.rs`, or `definitions` above — a \
         module's compiled-in file. `define` is how both are sent again when \
         another process was defining at the same moment",
    ),
    (
        "platform/src/schema/defaults.rs",
        "one",
        "the fill of one row, the same assignments `whole` carries from a schema file compiled into the program; the table and the key are bound",
    ),
    (
        "platform/src/schema/defaults.rs",
        "page",
        "the ids a fill reads a page at a time, with the same condition `whole` carries from a schema file compiled into the program; the table and the last id are bound",
    ),
    (
        "platform/src/schema/defaults.rs",
        "probe",
        "missing-field conditions from the compiled schema, with the table bound as for the fill",
    ),
    (
        "platform/src/schema/defaults.rs",
        "questions",
        "`INFO FOR TABLE` per table the schema step fills, whose names come from the `DEFINE FIELD` statements of a schema file compiled into the program and pass `plain`; the rest of the batch is bound",
    ),
    (
        "platform/src/schema/defaults.rs",
        "table",
        "`INFO FOR TABLE` of a table the schema step fills: a name from a schema file compiled into the program, kept to letters, digits and underscores by `plain`",
    ),
    (
        "platform/src/schema/defaults.rs",
        "whole",
        "the fill's one `UPDATE` per table: field names, defaults and conditions read from the `DEFINE FIELD` statements of a schema file compiled into the program; the table is bound",
    ),
    (
        "platform/src/second_step.rs",
        "body",
        "`format!` of literals alone: the check that the waiting sign-in is \
         open, one of two `&'static str` keeps chosen by whether the account \
         is setting an app up, and `identity::OPEN_SESSION`; the person, the \
         step, the sign-in and the session are bound (spec 080)",
    ),
    (
        "platform/src/second_step.rs",
        "concat",
        "`concat!` takes literals alone, or the compiler refuses it: the rule \
         that says who else may be in the session, and the app's row; every \
         value is bound",
    ),
    (
        "platform/src/series.rs",
        "taking(key, &period, \"code\")?",
        "`next_at` runs the same text a module puts in its own transaction, so \
         the two cannot format a number differently. Its key is a series a \
         module declared, its period is computed here from the clock, and \
         `taking` refuses either one holding anything but letters, digits, \
         dots, dashes and underscores",
    ),
    (
        "platform/src/sign_up.rs",
        "body",
        "one of the two constants `CHECK` and `RESERVE`, `concat!`s of string \
         literals, the server's turn, the limits' checks and the row (spec \
         084); every value of a sign-up and the limits are bound",
    ),
    (
        "platform/src/similar.rs",
        "fields",
        "`Source::fields` is a `format!` of the display and description fields \
         a module declared in its own `module.toml` beside `[[reportable]]`; \
         both are checked against that module's schema when the build is read, \
         and nothing from a caller reaches them (spec 148, part E)",
    ),
    (
        "platform/src/similar.rs",
        "source.table",
        "the table a module declared for its `[[similar]]` source, checked \
         against the schema that module owns when the build is read; the \
         record and every person's value are bound (spec 148, part E)",
    ),
    (
        "platform/src/similar.rs",
        "wall",
        "`company::wall` answers a fixed predicate over a path written in \
         `company.rs`, and `true` stands for a shared table; company ids and \
         the open flag are bound (spec 189)",
    ),
    (
        "platform/src/takeout.rs",
        "asking()",
        "`takeout::asking`, a `format!` of string literals and the module's \
         own `FIELDS` constant: the two checks and the row (spec 082); the \
         workspace, its day, who asked and when are bound",
    ),
    (
        "platform/src/talk.rs",
        "body",
        "`take_back` chooses one of two fixed SurrealQL literals: `$m.talk` \
         for a record's conversation or two people's, `$m.channel` for a \
         group channel (spec 178, B41). The message and its writer are bound, \
         and no caller's text reaches either body",
    ),
    (
        "platform/src/talk.rs",
        "talk_messages",
        "one of the six `&'static str` literals `Family::tables` answers, a \
         record's conversation's tables or two people's (spec 077); every \
         value from a caller is bound",
    ),
    (
        "platform/src/talk.rs",
        "talk_readers",
        "one of the six `&'static str` literals `Family::tables` answers, a \
         record's conversation's tables or two people's (spec 077); every \
         value from a caller is bound",
    ),
    (
        "platform/src/talk.rs",
        "talk_table",
        "one of the six `&'static str` literals `Family::tables` answers, a \
         record's conversation's tables or two people's (spec 077); every \
         value from a caller is bound",
    ),
    (
        "platform/src/talk/channel.rs",
        "NewChannel::STATEMENTS",
        "the literal `CREATE` statements of a channel and its first member, a \
         constant of this file; every value in them is a `$new_channel*` \
         parameter `NewChannel::bound` binds",
    ),
    (
        "platform/src/tenant.rs",
        "id.database()",
        "the same database name as `name` above, spelled as the call that makes \
         it: `TenantId::database` can only return `t_` and what `parse` allowed",
    ),
];

/// The two doors where text that is not this code's own may legitimately reach
/// a query, and the gate each one goes through.
///
/// There are exactly two, and both were built deliberately. A third would be a
/// decision, which is why adding one here means writing down what stops it.
const GATED_DOORS: [(&str, &str); 2] = [
    (
        "single_read",
        "an alert rule is a query somebody typed and the product stores. \
         `surql::single_read` refuses it unless it is one SELECT — no second \
         statement, so no `USE DB` can ride along",
    ),
    (
        "safe_to_replay",
        "a takeout is a whole dump replayed into a fresh workspace. \
         `surql::safe_to_replay` refuses a dump holding anything but the \
         statements an export writes",
    ),
];

/// The arguments of a `format!(…)` body: the template, then each argument after
/// it, split on the commas that are not inside a bracket.
///
/// Read from the front, because the previous version read from the back — it
/// took `body.rfind('"')` to be the end of the template, so the first argument
/// that itself contained a double quote hid every argument before it. A
/// `Vec<&str>` joined with `" AND "` was invisible, which is precisely the shape
/// somebody builds a WHERE clause with.
fn format_arguments(body: &str) -> (&str, Vec<String>) {
    let blanked = xlarge_platform::scan::code_only(body);
    // The template is the first literal; where it ends is where the blanking
    // stops, which is the first top-level comma outside it.
    let mut depth = 0i32;
    let mut cut = None;
    for (at, ch) in blanked.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth <= 0 => {
                cut = Some(at);
                break;
            }
            _ => {}
        }
    }
    let Some(cut) = cut else {
        return (body, Vec::new());
    };
    let (template, rest) = body.split_at(cut);
    let rest = &rest[1..];
    let blanked_rest = &blanked[cut + 1..];

    let mut arguments = Vec::new();
    let mut depth = 0i32;
    let mut from = 0usize;
    for (at, ch) in blanked_rest.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth <= 0 => {
                arguments.push(rest[from..at].trim().to_string());
                from = at + 1;
            }
            _ => {}
        }
    }
    let last = rest[from..].trim();
    if !last.is_empty() {
        arguments.push(last.to_string());
    }
    arguments.retain(|argument| !argument.is_empty());
    (template, arguments)
}

/// Everything in one file that reaches a query body without being this code's
/// own words, as lines a reader can act on. `here` is the path it was read
/// from, because a name is vouched for in the file it was vouched for in.
///
/// The body of the scan below, lifted out so that it can be handed a shape as
/// text. `the_scan_refuses_the_known_bypass_shapes` shows it every way round it
/// anybody has found; a scan that has only ever been run on a tree that passes
/// is a scan nobody knows can fail.
fn scan(here: &str, whole: &str) -> Vec<String> {
    // Keyed on the call itself, not on the shape of its argument. An earlier
    // version of this test looked only for `.query(format!(` and a mutation
    // written as `.query({ … format!(…) })` walked straight past it: the test
    // was green and blind. Every call is judged now, and a shape this does not
    // recognise is a failure rather than a gap.
    //
    // **Two doors, not one.** `.query(` is the driver's, and `guarded(` is
    // ours: `Handle::guarded` takes a body a module wrote and wraps it in a
    // transaction, so what a module passes to it reaches the database exactly
    // as a `.query(` argument does. It was never scanned — `statement.clone()`
    // inside `db.rs` was vouched for and that was the end of it — so a module
    // writing `guarded(format!("… {typed} …"))` put request text into a query
    // body with no `.query(` anywhere in its file, and this test stayed green.
    // The contract now tells modules to write events inside a `guarded` body,
    // so that door is about to be used by every module there is.
    const DOORS: [&str; 2] = [".query(", "guarded("];
    let gates: Vec<&str> = GATED_DOORS.iter().map(|(name, _)| *name).collect();
    let mut smuggled: Vec<String> = Vec::new();

    // A `#[cfg(test)]` module inside a source file is judged by the same
    // rule as a test in `tests/`: it may write whatever query it needs to
    // make a point, including the one three screens down that proves the
    // danger. `product_sources` skips the `tests` folders and could not see
    // these, so a test inside `main.rs` failed this scan for doing what
    // every test in `tests/` is allowed to do.
    let text = xlarge_platform::scan::without_its_tests(whole);
    // Where the compiler would find these calls. Looking in the raw text
    // found `.query(` in prose — the paragraph above would have failed this
    // test — and judged one written inside a string literal as if it were
    // code.
    let code = xlarge_platform::scan::code_only(&text);
    // A name is vouched for in the file it was vouched for in. `name` is a
    // database name in `db.rs`; in `http.rs` it is a surface name off the
    // URL path.
    let allowed: Vec<&str> = WRITTEN_BY_THE_CODE
        .iter()
        .filter(|(file, _, _)| here.ends_with(file))
        .map(|(_, name, _)| *name)
        .collect();
    // As much of something as a reader needs to find it, on one line.
    let shape = |what: &str| {
        what.chars()
            .take(40)
            .collect::<String>()
            .replace('\n', " ")
            .trim()
            .to_string()
    };

    for door in DOORS {
        for (at, _) in code.match_indices(door) {
            // `pub fn guarded(` is where the door is built, not a use of
            // it. A definition is not a call.
            if text[..at].trim_end().ends_with("fn") {
                continue;
            }
            let open = at + door.len();
            // A comment before the argument is not the argument.
            let argument = without_comments(&text[open..]);
            let argument = argument.as_str();
            // Where the argument begins and where it ends. `argument` is the
            // rest of the file from there, so what it is short of is whatever
            // comment was skipped; the end is the bracket this call opened.
            let begins = text.len() - argument.len();
            let ends = closes_at(&code, open);
            let line = text[..at].lines().count();
            let mut say = |what: &str| {
                smuggled.push(format!("{here}:{line} {what}"));
            };
            // What is left of the argument from `from` once this code's own
            // literals and comments are blanked out. Nothing left means
            // nothing in it but them. The comma `rustfmt` puts after an
            // argument that sits on its own line is punctuation, not a second
            // thing being said, so it is not something left over.
            let outside = |from: usize| {
                code[from.min(ends)..ends]
                    .trim()
                    .trim_end_matches(',')
                    .trim()
                    .to_string()
            };

            // A literal is the code's own words, raw or not — as long as it is
            // the whole argument. `"… name = '".to_string() + typed + "'"`
            // starts with a quote too, and the first byte was all this asked
            // for, so a caller's text walked into a query body between two
            // constants of ours and this test stayed green. Found by the phase
            // 2 audit, 2026-09-21.
            if argument.starts_with('"')
                || argument.starts_with("r#\"")
                || argument.starts_with("r\"")
            {
                let rest = outside(begins);
                if rest.is_empty() {
                    continue;
                }
                say(&format!(
                    "starts with this code's own words and then adds to them: {}",
                    shape(&rest)
                ));
                continue;
            }

            if argument.starts_with("format!(") {
                let inside = begins + "format!(".len();
                let body = call_body(&text, inside);
                let (template, arguments) = format_arguments(body);
                let named = interpolations(template);
                for name in named.into_iter().chain(arguments) {
                    let is_constant = name
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                    if !is_constant && !allowed.contains(&name.as_str()) {
                        say(&format!("writes {name} into a query"));
                    }
                }
                // What follows the closing bracket is as much of the query
                // body as what is inside it. This branch read the brackets and
                // stopped, so `format!("… = '") + typed + "'"` was judged on
                // the half of itself that is a constant.
                let rest = outside(closes_at(&code, inside) + 1);
                if !rest.is_empty() {
                    say(&format!("adds to what `format!` built: {}", shape(&rest)));
                }
                continue;
            }

            // A local bound to a literal is a literal: `let statement = "…";`
            // a few lines up is the code's own words, spelled in two steps.
            let bare = argument
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !bare.is_empty() {
                let before = &text[at.saturating_sub(3000)..at];
                if before.contains(&format!("let {bare} = \""))
                    || before.contains(&format!("let {bare}: &str = \""))
                    || before.contains(&format!("let {bare} = r#\""))
                {
                    continue;
                }
            }

            // A name somebody has already vouched for, in this file, with
            // the reason written down beside it. Compared whole: a prefix
            // match let `directions`, `name_sql` and
            // `where_clause_from_request` through on an argument made about
            // something else.
            let named = argument
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
                .next()
                .unwrap_or("")
                .trim_end_matches('.');
            if allowed.iter().any(|name| {
                named == *name || bare == *name || argument.starts_with(&format!("{name})"))
            }) {
                continue;
            }

            // Anything else hands the database a value. That is allowed only
            // through a gate, and the gate has to be visible from here.
            let before = &text[at.saturating_sub(2000)..at];
            if gates
                .iter()
                .any(|gate| before.contains(&format!("{gate}(")))
            {
                continue;
            }
            say(&format!(
                "hands the database a value with no gate above it: {}",
                shape(argument)
            ));
        }
    }
    smuggled
}

/// No interactive transaction: on 3.3.5 one keeps what a refused statement
/// wrote, and a rule here is often an event that throws
/// (GHSA-623g-mhxq-5hmf). A batch with `BEGIN` and `COMMIT` in it rolls back.
#[test]
fn no_transaction_is_opened_from_rust() {
    let opened: Vec<String> = product_sources()
        .into_iter()
        .filter(|path| {
            let text = std::fs::read_to_string(path).expect("a source file");
            let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            text.contains(".begin().await")
        })
        .map(|path| path.display().to_string())
        .collect();
    assert!(opened.is_empty(), "{}", opened.join("\n"));
}

#[test]
fn no_text_from_outside_reaches_a_query_body() {
    let mut smuggled: Vec<String> = Vec::new();
    for path in product_sources() {
        let whole = std::fs::read_to_string(&path).expect("a source file");
        // The path, so an entry names one file and not every file with that
        // name. `actions.rs` exists in every module; an argument made about
        // one module's is not an argument about the others'.
        let here = path.to_string_lossy().replace('\\', "/");
        smuggled.extend(scan(&here, &whole));
    }

    assert!(
        smuggled.is_empty(),
        "a query body may hold only what this code wrote. Everything else is a \
         bound parameter — not for tidiness, but because a batch that carries a \
         caller's text can carry `USE DB` with it, and the user the server signs \
         in as is defined on the namespace, so that batch reaches another \
         workspace.\n{}\n\n\
         Three ways out, in order of preference: bind the value; add the name to \
         WRITTEN_BY_THE_CODE with why it cannot carry a caller's text; or send it \
         through a gate in GATED_DOORS. Writing the reason is the point — it is \
         what makes somebody look.",
        smuggled.join("\n")
    );
}

/// The scan refuses every way round it that has been found, shown to it here as
/// text.
///
/// Three ways round have been found so far, each of them while this scan was
/// green and believed: `.query({ … format!(…) })`, the `guarded(` door, and
/// — the phase 2 audit, 2026-09-21 — a caller's text joined onto the code's own
/// literal, which walked past on the first byte of the argument. The file's own
/// doc calls this property "checked rather than remembered"; a check that has
/// never been seen to fail is remembered too. Known ways round, not every way:
/// the next one is a line here before it is a fix.
#[test]
fn the_scan_refuses_the_known_bypass_shapes() {
    // A file of the partners module, because a caller's text arrives where a
    // caller does. Its one vouched name is exercised below.
    let here = "modules/partners/src/actions.rs";
    let seen = |shape: &str| scan(here, &format!("fn f() {{\n    {shape};\n}}\n"));

    let refused: [(&str, &str); 7] = [
        (
            "a caller's text joined onto the code's own opening literal",
            r#"h.conn().query("SELECT * FROM partner WHERE name = '".to_string() + typed + "'")"#,
        ),
        (
            "the same, spelled `to_owned`",
            r#"h.conn().query("SELECT * FROM partner WHERE name = '".to_owned() + typed + "'")"#,
        ),
        (
            "a caller's text joined on after a `format!`",
            r#"h.conn().query(format!("SELECT {FIELDS} FROM partner WHERE name = '") + typed + "'")"#,
        ),
        (
            "the same, through the other door",
            r#"h.guarded("UPDATE partner SET name = '".to_string() + typed + "'")"#,
        ),
        (
            "a caller's text interpolated, which this has always caught",
            r#"h.conn().query(format!("SELECT * FROM partner WHERE name = '{typed}'"))"#,
        ),
        (
            "a block that hands back a built string",
            r#"h.conn().query({ let q = format!("SELECT * FROM partner WHERE name = '{typed}'"); q })"#,
        ),
        (
            "a `concat!` of the code's words and a caller's",
            r#"h.conn().query(concat!("SELECT * FROM partner WHERE name = '", typed, "'"))"#,
        ),
    ];
    for (what, shape) in refused {
        assert!(
            !seen(shape).is_empty(),
            "the scan let {what} through:\n    {shape}"
        );
    }

    // And the ordinary sentences of this product still pass, because a scan
    // that refuses everything is refused itself, the same afternoon.
    let allowed: [(&str, &str); 7] = [
        (
            "a literal",
            r#"h.conn().query("SELECT * FROM partner ORDER BY name")"#,
        ),
        (
            "a literal on a line of its own, with the comma rustfmt leaves after it",
            "h.conn().query(\n        \"SELECT * FROM partner ORDER BY name\",\n    )",
        ),
        (
            "a raw literal",
            r##"h.conn().query(r#"SELECT * FROM partner WHERE kind = "buyer""#)"##,
        ),
        (
            "a literal with a bracket inside it, which is not the end of the call",
            r#"h.conn().query("SELECT * FROM partner WHERE name = ')'")"#,
        ),
        (
            "a constant interpolated",
            r#"h.conn().query(format!("SELECT {FIELDS} FROM partner LIMIT 20"))"#,
        ),
        (
            "a name vouched for in this file, with the reason beside it",
            r#"h.conn().query(format!("UPDATE partner SET {}", assignments.join(", ")))"#,
        ),
        (
            "a body through the other door, with its values bound",
            r#"h.guarded("UPDATE partner SET name = $name").bind(("name", name))"#,
        ),
    ];
    for (what, shape) in allowed {
        let found = seen(shape);
        assert!(
            found.is_empty(),
            "the scan refused {what}:\n    {shape}\n{}",
            found.join("\n")
        );
    }
}

/// The text with any leading comments and whitespace removed.
fn without_comments(text: &str) -> String {
    let mut rest = text.trim_start();
    // bounded: every arm makes `rest` strictly shorter, and the else returns.
    loop {
        if let Some(after) = rest.strip_prefix("//") {
            rest = after
                .find('\n')
                .map_or("", |end| &after[end + 1..])
                .trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .find("*/")
                .map_or("", |end| &after[end + 2..])
                .trim_start();
        } else {
            return rest.to_string();
        }
    }
}

/// Every hole in a `format!`: the named ones and the positional arguments both.
fn interpolations(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        let inside = &rest[start + 1..start + end];
        if !inside.is_empty()
            && inside
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            out.push(inside.to_string());
        }
        rest = &rest[start + end + 1..];
    }
    if let Some(after) = body.rfind('"') {
        let tail = &body[after + 1..];
        let mut depth = 0i32;
        let mut current = String::new();
        let mut arguments: Vec<String> = Vec::new();
        for ch in tail.chars() {
            match ch {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                ',' if depth <= 0 => {
                    arguments.push(std::mem::take(&mut current));
                    continue;
                }
                _ => {}
            }
            current.push(ch);
        }
        arguments.push(current);
        for argument in arguments {
            // Only the bracket that closed `format!` is dropped, never one that
            // belongs to a call: `id.database()` must stay whole.
            let mut argument = argument.trim().to_string();
            while argument.ends_with(')')
                && argument.matches(')').count() > argument.matches('(').count()
            {
                argument.pop();
                argument = argument.trim().to_string();
            }
            if !argument.is_empty() {
                out.push(argument);
            }
        }
    }
    out
}

#[tokio::test]
async fn a_query_body_can_leave_this_workspace() {
    // This asserts the DANGER, not the cure — the reason the scan above exists,
    // measured on every run so that it cannot quietly stop being true.
    //
    // One datastore, two databases, one session: a server's shape. `Db` gives
    // each database its own datastore in memory, which makes this look
    // impossible and is why an earlier reading of it was wrong.
    let db = surrealdb::engine::any::connect("mem://")
        .await
        .expect("an in-memory datastore");
    db.use_ns("yerly").await.expect("a namespace");

    db.query("USE DB t_acme; DEFINE TABLE secret SCHEMALESS; CREATE secret:one SET text = 'ACME';")
        .await
        .expect("acme is written")
        .check()
        .expect("acme is written");
    db.use_db("t_globex").await.expect("globex's database");

    // From globex's session, naming acme's database inside the batch.
    let read: Vec<String> = db
        .query("USE DB t_acme; SELECT VALUE text FROM secret;")
        .await
        .expect("the batch runs")
        .take(1)
        .expect("a column");
    assert_eq!(
        read.first().map(String::as_str),
        Some("ACME"),
        "if this ever fails, the database has closed the door by itself and the \
         scan above can be relaxed — check before relaxing it"
    );

    // And the session goes back afterwards, which is what makes it the shape of
    // an injection rather than a lasting mistake: nothing looks wrong after.
    let here: Vec<String> = db
        .query("RETURN session::db()")
        .await
        .expect("the session says where it is")
        .take(0)
        .expect("a column");
    assert_eq!(
        here.first().map(String::as_str),
        Some("t_globex"),
        "the escape lasts one batch, which is why nothing downstream would notice"
    );
}
