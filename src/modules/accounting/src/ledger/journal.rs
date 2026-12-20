use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, series};

use crate::model::LedgerKind;

use super::periods::exception_open;
use super::{JOURNALS, series_of};

/// One analytic portion of a line, in whole minor units.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub(crate) struct AnalyticBit {
    pub account: String,
    pub kurus: i64,
}

/// A line to write: the account's id, the partner's id.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DraftLine {
    pub account: String,
    pub partner: Option<String>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub note: Option<String>,
    /// Empty when the line carries no distribution.
    pub analytic: Vec<AnalyticBit>,
}

/// An entry to write.
#[derive(Debug, Clone)]
pub(crate) struct Draft {
    pub day: String,
    pub description: String,
    pub source: &'static str,
    pub posting: Option<String>,
    pub reverses: Option<String>,
    pub document: Option<String>,
    /// One of [`JOURNALS`]. A hand-written entry is `general`.
    pub journal: String,
    /// The company asked for. None is the company the request is working in.
    pub company: Option<String>,
    pub lines: Vec<DraftLine>,
}

/// The company's own series for this journal and ledger. The first company and
/// VUK keep the keys the books already count on. TFRS/IFRS counts independently.
pub(super) async fn the_series(
    handle: &Handle,
    journal: &str,
    company: &str,
    ledger: LedgerKind,
    year: &str,
) -> Result<String> {
    let (base, prefix) = series_of(journal);
    let company = company::write_company(handle, Some(company))?;
    let company_key = company::series_key(base, &company);
    let key = match ledger {
        LedgerKind::VUK => company_key,
        LedgerKind::TfrsIfrs => format!("{company_key}.tfrs_ifrs"),
    };
    let current = series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: prefix.into(),
            padding: 6,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    let number_prefix = [prefix, year, "-"].concat();
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE number FROM journal_entry
             WHERE journal = $journal AND company = type::record('company', $company)
               AND (ledger ?? 'VUK') = $ledger
               AND string::starts_with(number, $prefix)",
        )
        .bind(("journal", journal.to_string()))
        .bind(("company", company.to_string()))
        .bind(("ledger", ledger.as_str().to_string()))
        .bind(("prefix", number_prefix.clone()))
        .await
        .map_err(AppError::from)?;
    let numbers: Vec<String> = response.take(0).map_err(AppError::from)?;
    let highest = numbers
        .iter()
        .filter_map(|number| number.strip_prefix(&number_prefix)?.parse::<i64>().ok())
        .max()
        .unwrap_or(0);
    if current.period.as_str() < year || (current.period == year && current.next < highest) {
        series::advance_to_in_period(handle, &key, year, highest).await?;
    }
    Ok(key)
}

/// Whether a month is closed.
pub async fn closed(handle: &Handle, period: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE state FROM type::record('fiscal_period', $period)")
        .bind(("period", period.to_string()))
        .await
        .map_err(AppError::from)?;
    let state: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(state.as_deref() == Some("closed"))
}

pub(crate) async fn ensure_postable(handle: &Handle, day: &str, by: &str) -> Result<()> {
    ensure_postable_in(handle, day, by, LedgerKind::VUK).await?;
    ensure_postable_in(handle, day, by, LedgerKind::TfrsIfrs).await
}

pub(super) async fn ensure_postable_in(
    handle: &Handle,
    day: &str,
    by: &str,
    ledger: LedgerKind,
) -> Result<()> {
    let period = day[..7].to_string();
    if closed(handle, &period).await? && !exception_open(handle, &period, by, ledger).await? {
        return Err(AppError::new("accounting.period_closed")
            .with("period", &period)
            .with("ledger", ledger.as_str())
            .on_field("day"));
    }
    Ok(())
}

/// One logical entry written to both ledgers in one transaction. Each ledger
/// takes its own number and seal; the TFRS/IFRS row links back to the VUK row.
/// Its checks are the database's; the ones here only say them sooner and on the
/// right field. The answer remains the VUK id for existing callers.
pub(crate) async fn write(handle: &Handle, by: &str, draft: Draft) -> Result<String> {
    write_with_replacement(handle, by, draft, None).await
}

/// Prepare both entries before taking numbers. If either ledger refuses the
/// replacement, the reversal and its numbers roll back with it.
pub(super) async fn write_with_replacement(
    handle: &Handle,
    by: &str,
    draft: Draft,
    replacement: Option<Draft>,
) -> Result<String> {
    let first = prepare(handle, by, draft).await?;
    let mut transaction = handle
        .guarded("LET $entry = $first")
        .bind("first", first.fields)
        .bind("by", by)
        .and(first.sql);
    if let Some(draft) = replacement {
        let next = prepare(handle, by, draft).await?;
        transaction = transaction
            .and("LET $entry = $next")
            .bind("next", next.fields)
            .and(next.sql);
    }
    let _one_at_a_time = series::hold(handle).await;
    transaction.run().await?;
    Ok(first.id)
}

struct Prepared {
    id: String,
    sql: String,
    fields: serde_json::Value,
}

async fn prepare(handle: &Handle, by: &str, draft: Draft) -> Result<Prepared> {
    // Every entry in the books is written here: a post to the ledger.
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    let debit: Decimal = draft.lines.iter().map(|line| line.debit).sum();
    let credit: Decimal = draft.lines.iter().map(|line| line.credit).sum();
    if draft.lines.len() < 2 {
        return Err(AppError::new("accounting.entry_needs_two_lines").on_field("lines"));
    }
    if debit != credit {
        return Err(AppError::new("accounting.unbalanced")
            .with("debit", debit.normalize().to_string())
            .with("credit", credit.normalize().to_string())
            .on_field("lines"));
    }
    let period = draft.day[..7].to_string();
    ensure_postable(handle, &draft.day, by).await?;
    let journal = if JOURNALS.contains(&draft.journal.as_str()) {
        draft.journal.clone()
    } else {
        "general".into()
    };
    let company = company::write_company(handle, draft.company.as_deref())?;
    let year = &draft.day[..4];
    let key = the_series(handle, &journal, &company, LedgerKind::VUK, year).await?;
    let mirror_key = the_series(handle, &journal, &company, LedgerKind::TfrsIfrs, year).await?;
    let take = series::taking(&key, &draft.day[..4], "number")?;
    let mirror_take = series::taking(&mirror_key, &draft.day[..4], "mirror_number")?;
    let id = ids::new_id();
    let mirror_id = ids::new_id();
    let seal_amount = debit.normalize().to_string();
    let sql = format!(
            "{take}
             LET $seal_previous = (SELECT VALUE seal FROM journal_entry
                 WHERE journal = $entry.journal
                   AND company = type::record('company', $entry.company)
                   AND (ledger ?? 'VUK') = 'VUK'
                   AND seal != NONE
                 ORDER BY number DESC LIMIT 1)[0] ?? '';
             LET $seal = crypto::sha256($seal_previous + '|' + $number + '|' + $entry.day + '|'
                 + $entry.journal + '|' + $entry.seal_amount + '|' + $entry.description);
             LET $written = array::map($entry.lines, |$line| {{
                 account: type::record('account', $line.account),
                 partner: IF $line.partner = NONE OR $line.partner = NULL THEN NONE
                          ELSE type::record('partner', $line.partner) END,
                 debit: <decimal> $line.debit, credit: <decimal> $line.credit,
                 note: IF $line.note = NULL THEN NONE ELSE $line.note END,
                 analytic: IF array::len($line.analytic ?? []) = 0 THEN NONE ELSE array::map($line.analytic, |$part| {{
                     account: <string> $part.account, kurus: <int> $part.kurus
                 }}) END
             }});
             LET $created_at = time::now();
             CREATE type::record('journal_entry', $entry.id) SET ledger = 'VUK',
                 number = $number, day = $entry.day,
                 period = $entry.period, description = $entry.description, source = $entry.source,
                 journal = $entry.journal,
                 company = type::record('company', $entry.company),
                 posting = $entry.posting ?? NONE,
                 reverses = IF ($entry.reverses ?? NONE) = NONE THEN NONE
                            ELSE type::record('journal_entry', $entry.reverses) END,
                 document = $entry.document ?? NONE, lines = $written, created_by = $by,
                 created_at = $created_at, seal = $seal, seal_previous = $seal_previous;
             {mirror_take}
             LET $mirror_seal_previous = (SELECT VALUE seal FROM journal_entry
                 WHERE journal = $entry.journal
                   AND company = type::record('company', $entry.company)
                   AND ledger = 'TFRS_IFRS' AND seal != NONE
                 ORDER BY number DESC LIMIT 1)[0] ?? '';
             LET $mirror_seal = crypto::sha256($mirror_seal_previous + '|' + $mirror_number + '|'
                 + $entry.day + '|' + $entry.journal + '|' + $entry.seal_amount + '|' + $entry.description);
             LET $mirror_reverses = IF ($entry.reverses ?? NONE) = NONE THEN NONE
                 ELSE (SELECT VALUE id FROM journal_entry
                     WHERE ledger = 'TFRS_IFRS'
                       AND base = type::record('journal_entry', $entry.reverses)
                     LIMIT 1)[0] END;
             CREATE type::record('journal_entry', $entry.mirror_id) SET ledger = 'TFRS_IFRS',
                 base = type::record('journal_entry', $entry.id), number = $mirror_number, day = $entry.day,
                 period = $entry.period, description = $entry.description, source = $entry.source,
                 journal = $entry.journal,
                 company = type::record('company', $entry.company),
                 posting = $entry.posting ?? NONE, reverses = $mirror_reverses,
                 document = $entry.document ?? NONE, lines = $written, created_by = $by,
                 created_at = $created_at, seal = $mirror_seal,
                 seal_previous = $mirror_seal_previous"
        );
    let fields = serde_json::json!({
        "company": company,
        "seal_amount": seal_amount,
        "id": id,
        "mirror_id": mirror_id,
        "day": draft.day,
        "period": period,
        "description": draft.description,
        "source": draft.source,
        "journal": journal,
        "posting": draft.posting,
        "reverses": draft.reverses,
        "document": draft.document,
        "lines": draft.lines,
    });
    Ok(Prepared { id, sql, fields })
}
