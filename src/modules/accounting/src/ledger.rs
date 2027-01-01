//! Accounts, the journal and its periods (spec 027).
//!
//! An entry is written whole, its lines in the same row, balanced, and never
//! changed: the database refuses an unbalanced one, a line with both sides or
//! a negative amount, and any change or deletion afterwards
//! (docs/invariants.md 422, 426, 444, 459). Each new logical entry is a linked
//! VUK and TFRS/IFRS pair in one transaction, with independent numbers and
//! seals. The schema-30 migration alone may label an old row VUK. A base
//! correction is a paired reversal; a ledger adjustment and its reversal are
//! separate single-ledger entries. Nothing new is written into a closed month.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Entry, LedgerKind};

mod accounts;
mod corrections;
mod entries;
mod journal;
mod periods;
mod seal;

pub(crate) use accounts::MOVED;
pub use accounts::{account, accounts, add_account, by_code, seed, update_account};
pub use corrections::{adjust, reverse};
pub(crate) use corrections::{replace_entry, reverse_entry};
pub use entries::{EntryAsk, add_entry, add_simple_entry, entries, entries_page_in_ledger, entry};
pub(crate) use entries::{add_entry_posted, posted_under};
pub(crate) use entries::{
    entries_in, entries_in_ledger, entries_of_partner, entries_of_partner_in,
};
pub use journal::closed;
pub(crate) use journal::{AnalyticBit, Draft, DraftLine, ensure_postable, write};
pub use periods::{close, exceptions, grant_exception, period, periods, reopen};
pub use seal::{check_seal, seal_digest};

/// The general journal's series: YEV-2026-000001, counted again each year.
/// A hand-written entry, and a posting the books do not name, stay on it.
pub const SERIES: &str = "accounting.journal";

const SERIES_SALES: &str = "accounting.journal_sales";
const SERIES_PURCHASE: &str = "accounting.journal_purchase";
const SERIES_BANK: &str = "accounting.journal_bank";
const SERIES_CASH: &str = "accounting.journal_cash";

/// The five journals. Each entry belongs to one.
pub(crate) const JOURNALS: [&str; 5] = ["sales", "purchase", "bank", "cash", "general"];

/// The series key and prefix of a journal. An unknown name is the general journal.
pub(crate) fn series_of(journal: &str) -> (&'static str, &'static str) {
    match journal {
        "sales" => (SERIES_SALES, "SAT-"),
        "purchase" => (SERIES_PURCHASE, "ALS-"),
        "bank" => (SERIES_BANK, "BNK-"),
        "cash" => (SERIES_CASH, "NAK-"),
        _ => (SERIES, "YEV-"),
    }
}

const KINDS: [&str; 5] = ["asset", "liability", "equity", "income", "expense"];

const ACCOUNT_FIELDS: &str = "record::id(id) AS id, code, name, kind, archived, version";

const ENTRY_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, number, day, period, year_end, description, source, \
             journal ?? 'general' AS journal, ledger ?? 'VUK' AS ledger, \
             IF base = NONE THEN NONE ELSE record::id(base) END AS base, \
             IF adjusts = NONE THEN NONE ELSE record::id(adjusts) END AS adjusts, posting, \
             IF reverses = NONE THEN NONE ELSE reverses.number END AS reverses, \
             reason, \
             lines.account.code AS accounts, lines.account.name AS account_names, \
             array::map(lines.partner, |$partner| IF $partner = NONE THEN NONE ELSE record::id($partner) END) \
                 AS partners, \
             lines.partner.name AS partner_names, lines.debit AS debits, lines.credit AS credits, \
             lines.note AS notes, fn::who(created_by) AS created_by";

/// The projection a statement reads: its day and its lines, without the
/// reversal lookup and the address lookup a list needs. A statement reads
/// every entry in a range, so either lookup once per row is the N+1 that
/// takes a large workspace past its deadline.
fn statement_fields() -> &'static str {
    static FIELDS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FIELDS.get_or_init(|| {
        "record::id(id) AS id, record::id(company ?? company:the) AS company, number, day, period, year_end, description, source, \
         journal ?? \"general\" AS journal, ledger ?? \"VUK\" AS ledger, \
         IF base = NONE THEN NONE ELSE record::id(base) END AS base, \
         IF adjusts = NONE THEN NONE ELSE record::id(adjusts) END AS adjusts, posting, \
         IF reverses = NONE THEN NONE ELSE reverses.number END AS reverses, \
         reason, \
         lines.account.code AS accounts, lines.account.name AS account_names, \
         array::map(lines.partner, |$partner| IF $partner = NONE THEN NONE ELSE record::id($partner) END) \
             AS partners, \
         lines.partner.name AS partner_names, lines.debit AS debits, lines.credit AS credits, \
         lines.note AS notes, created_by"
            .to_string()
    })
}

/// `$xl_open` and `$xl_companies` for the query about to run.
fn scope(handle: &Handle) -> (bool, Vec<String>) {
    company::bound(handle)
}

/// The address `fn::who` would have read. On the company session `app_user`
/// grants nothing (spec 177), so the function falls back to the id. An
/// address already read — the editor connection — is left as it is.
async fn who_wrote(handle: &Handle, id: &str) -> String {
    if id.contains('@') {
        return id.to_string();
    }
    xlarge_platform::identity::get_by_id(handle, id)
        .await
        .map(|user| user.email)
        .unwrap_or_else(|_| id.to_string())
}

/// An entry as the database answers it: its lines as columns, zipped into
/// lines here.
#[derive(Deserialize, SurrealValue)]
struct EntryRow {
    company: String,
    id: String,
    number: String,
    day: String,
    period: String,
    year_end: Option<String>,
    description: String,
    source: String,
    journal: String,
    ledger: LedgerKind,
    base: Option<String>,
    adjusts: Option<String>,
    posting: Option<String>,
    reverses: Option<String>,
    #[surreal(default)]
    reversed_by: Option<String>,
    reason: Option<String>,
    accounts: Vec<String>,
    account_names: Vec<String>,
    partners: Vec<Option<String>>,
    partner_names: Vec<Option<String>>,
    debits: Vec<Decimal>,
    credits: Vec<Decimal>,
    notes: Vec<Option<String>>,
    created_by: String,
}

impl From<EntryRow> for Entry {
    fn from(row: EntryRow) -> Self {
        let lines: Vec<crate::model::Line> = (0..row.accounts.len())
            .map(|at| crate::model::Line {
                account: row.accounts[at].clone(),
                account_name: row.account_names.get(at).cloned().unwrap_or_default(),
                partner: row.partners.get(at).cloned().flatten(),
                partner_name: row.partner_names.get(at).cloned().flatten(),
                debit: row.debits.get(at).copied().unwrap_or_default(),
                credit: row.credits.get(at).copied().unwrap_or_default(),
                note: row.notes.get(at).cloned().flatten(),
            })
            .collect();
        Entry {
            debit: lines.iter().map(|line| line.debit).sum(),
            credit: lines.iter().map(|line| line.credit).sum(),
            id: row.id,
            number: row.number,
            day: row.day,
            period: row.period,
            company: row.company,
            year_end: row.year_end,
            description: row.description,
            source: row.source,
            journal: row.journal,
            ledger: row.ledger,
            base: row.base,
            adjusts: row.adjusts,
            posting: row.posting,
            reverses: row.reverses,
            reversed_by: row.reversed_by,
            reason: row.reason,
            lines,
            created_by: row.created_by,
        }
    }
}

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Suggest first balances before the first posting in the company being
/// written to, independently of the journal page, search and cursor.
pub(crate) async fn year_end_choices(
    handle: &Handle,
    ledger: LedgerKind,
) -> Result<Vec<&'static str>> {
    let company = company::write_company(handle, None)?;
    let mut response=handle.company_read().conn().query(
        "SELECT VALUE day FROM journal_entry WHERE (company ?? company:the)=type::record('company',$company) AND (ledger ?? 'VUK')=$ledger LIMIT 1"
    ).bind(("company",company)).bind(("ledger",ledger.as_str().to_owned())).await?;
    let days: Vec<String> = response.take(0)?;
    Ok(if days.is_empty() {
        vec!["ordinary", "closing", "initial"]
    } else {
        vec!["ordinary", "closing", "opening", "initial"]
    })
}

/// The form offers an explicit way to clear the mark. Ordinary entries keep no mark.
pub(crate) fn year_end(mark: Option<String>) -> Option<String> {
    tidy(mark).filter(|value| value != "ordinary")
}

pub(crate) fn a_day(text: &str, field: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.to_string())
        .map_err(|_| AppError::new("accounting.bad_day").on_field(field))
}

#[derive(Deserialize, SurrealValue)]
struct UnmirroredEntry {
    id: String,
    amount: Decimal,
    company: String,
    journal: String,
    day: String,
    number: String,
}

// The journal is immutable. Each eligible base has at most one mirror.
// An older server can still post one base, even with an old timestamp.
fn journal_counts() -> [&'static str; 2] {
    [
        "SELECT count() FROM journal_entry
         WHERE base = NONE AND source != 'adjustment'
           AND (reverses = NONE OR reverses.source != 'adjustment') GROUP ALL",
        "SELECT count() FROM journal_entry
         WHERE base != NONE AND base.source != 'adjustment'
           AND (base.reverses = NONE OR base.reverses.source != 'adjustment') GROUP ALL",
    ]
}

pub(crate) async fn paired(handle: &Handle) -> Result<bool> {
    // Read both indexes in one snapshot. A pair may commit at any time.
    let [base_count, mirror_count] = journal_counts();
    let mut answer = handle
        .conn()
        .query(format!("BEGIN; {base_count}; {mirror_count}; COMMIT;"))
        .await?
        .check()?;
    let bases: Vec<i64> = answer.take((1, "count"))?;
    let mirrors: Vec<i64> = answer.take((2, "count"))?;
    Ok(bases == mirrors)
}

/// Label the pre-ledger journal VUK and mirror every base into TFRS/IFRS.
/// Adjustments and their reversals deliberately belong to one ledger.
/// Each write is transactional; a repeat selects only work still missing.
pub(crate) async fn backfill_ledgers(handle: &Handle) -> Result<()> {
    handle
        .guarded(
            "CREATE type::record('ledger_backfill_active', 'write');
             UPDATE journal_entry SET ledger = 'VUK' WHERE ledger = NONE;
             UPDATE period_exception SET ledger = 'VUK' WHERE ledger = NONE;
             DELETE type::record('ledger_backfill_active', 'write');",
        )
        .run()
        .await?;

    loop {
        let mut response = handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, math::sum(lines.debit) AS amount,
                        record::id(company ?? company:the) AS company,
                        journal ?? 'general' AS journal, day, number, created_at
                 FROM journal_entry
                 WHERE ledger = 'VUK' AND source != 'adjustment'
                   AND (reverses = NONE OR reverses.source != 'adjustment')
                   AND id NOT IN (SELECT VALUE base FROM journal_entry
                       WHERE ledger = 'TFRS_IFRS' AND base != NONE)
                   AND (reverses = NONE OR reverses IN (SELECT VALUE base FROM journal_entry
                       WHERE ledger = 'TFRS_IFRS' AND base != NONE))
                 ORDER BY created_at, id",
            )
            .await
            .map_err(AppError::from)?;
        let missing: Vec<UnmirroredEntry> = response.take(0).map_err(AppError::from)?;
        if missing.is_empty() {
            break;
        }
        for row in missing {
            let (company, previous) = journal::write_company_and_head(handle, Some(&row.company))?;
            // An independent adjustment can already hold the old base's
            // number. Preserve it whenever it is still available.
            let used: Vec<String> = handle
                .conn()
                .query(
                    "SELECT VALUE number FROM journal_entry WHERE company = type::record('company', $company)
                       AND ledger = 'TFRS_IFRS' AND number = $number LIMIT 1",
                )
                .bind(("company", row.company.clone()))
                .bind(("number", row.number))
                .await?
                .take(0)?;
            let number = if used.is_empty() {
                "LET $number = $source.number;".to_string()
            } else {
                let (key, _) =
                    journal::the_series(handle, &row.journal, &row.company, LedgerKind::TfrsIfrs)
                        .await?;
                xlarge_platform::series::taking(&key, &row.day[..4], "number")?
            };
            handle
                .guarded(format!(
                    "CREATE type::record('ledger_backfill_active', 'write');
                     LET $source = (SELECT * FROM type::record('journal_entry', $id))[0];
                     LET $existing = (SELECT VALUE id FROM journal_entry
                         WHERE ledger = 'TFRS_IFRS' AND base = $source.id LIMIT 1)[0];
                     IF $source != NONE AND $source.ledger = 'VUK' AND $existing = NONE {{
                         {number}
                         LET $ledger = 'TFRS_IFRS';
                         LET $previous = IF $source.seal = NONE THEN NONE ELSE {{
                             {previous}
                             $seal_previous
                         }} END;
                         LET $seal = IF $source.seal = NONE THEN NONE
                             ELSE IF $source.seal_previous = $previous AND $number = $source.number
                             THEN $source.seal
                             ELSE crypto::sha256($previous + '|' + $number + '|' + $source.day + '|'
                                 + $journal + '|' + $amount + '|' + $source.description) END;
                         LET $reverses = IF $source.reverses = NONE THEN NONE
                             ELSE (SELECT VALUE id FROM journal_entry
                                 WHERE ledger = 'TFRS_IFRS' AND base = $source.reverses LIMIT 1)[0]
                             END;
                         CREATE journal_entry SET
                             ledger = 'TFRS_IFRS', base = $source.id,
                             number = $number, day = $source.day, period = $source.period,
                             year_end = $source.year_end,
                             description = $source.description, source = $source.source,
                             journal = $source.journal ?? 'general',
                             company = $source.company ?? type::record('company', 'the'),
                             posting = $source.posting ?? NONE, reverses = $reverses,
                             document = $source.document ?? NONE, lines = $source.lines,
                             created_by = $source.created_by, created_at = $source.created_at,
                             seal = $seal, seal_previous = $previous;
                     }};
                     DELETE type::record('ledger_backfill_active', 'write');"
                ))
                .bind("id", row.id)
                .bind("amount", row.amount.normalize().to_string())
                .bind("company", company)
                .bind("journal", row.journal)
                .run()
                .await?;
        }
    }

    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE ledger = 'VUK' AND source != 'adjustment'
               AND (reverses = NONE OR reverses.source != 'adjustment')
               AND id NOT IN (SELECT VALUE base FROM journal_entry
                   WHERE ledger = 'TFRS_IFRS' AND base != NONE)
             ORDER BY id LIMIT 1",
        )
        .await
        .map_err(AppError::from)?;
    let missing: Option<String> = response.take(0).map_err(AppError::from)?;
    if let Some(row) = missing {
        return Err(AppError::new("accounting.ledger_backfill_stuck").with("entry", row));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::db::{Db, TenantId};

    #[tokio::test]
    async fn both_counts_use_indexes() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        crate::migrate(&handle).await?;
        for count in journal_counts() {
            let plan: Option<String> = handle
                .conn()
                .query(format!("EXPLAIN {count}"))
                .await?
                .take(0)?;
            assert!(
                plan.as_deref()
                    .is_some_and(|text| text.contains("IndexCountScan")),
                "{plan:?}"
            );
        }
        Ok(())
    }
}
