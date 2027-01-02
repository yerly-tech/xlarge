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
    pub year_end: Option<String>,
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

/// What the recovery scan saw before the posting transaction began.
#[derive(Serialize)]
pub(super) struct Recovery {
    prefix: String,
    entries: usize,
}

/// The company's own series for this journal and ledger. The first company and
/// VUK keep the keys the books already count on. TFRS/IFRS counts independently.
pub(super) async fn the_series(
    handle: &Handle,
    journal: &str,
    company: &str,
    ledger: LedgerKind,
) -> Result<(String, Option<Recovery>)> {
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
    // The series keeps earlier periods too. Recover *all* years of this
    // prefix once, so crossing New Year in either direction stays a point read.
    let recovered: Option<String> = handle
        .conn()
        .query(
            "SELECT VALUE numbered FROM type::record('journal_watermark', [$company, $ledger, $journal])",
        )
        .bind(("company", company.to_string()))
        .bind(("ledger", ledger.as_str()))
        .bind(("journal", journal.to_string()))
        .await?
        .take(0)?;
    if recovered.as_deref() == Some(&current.prefix) && !current.period.is_empty() {
        return Ok((key, None));
    }
    let numbers: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE number FROM journal_entry
             WHERE journal = $journal AND company = type::record('company', $company)
               AND (ledger ?? 'VUK') = $ledger",
        )
        .bind(("journal", journal.to_string()))
        .bind(("company", company.to_string()))
        .bind(("ledger", ledger.as_str()))
        .await?
        .take(0)?;
    let mut years = std::collections::BTreeMap::new();
    for number in &numbers {
        if let Some((year, digits)) = number
            .strip_prefix(&current.prefix)
            .and_then(|s| s.split_once('-'))
            && year.len() == 4
            && year.bytes().all(|b| b.is_ascii_digit())
            && let Ok(count) = digits.parse::<i64>()
            && count > 0
        {
            let high = years.entry(year).or_insert(0);
            *high = count.max(*high);
        }
    }
    for (year, highest) in years {
        if current.period != year || current.next < highest {
            series::advance_to_in_period(handle, &key, year, highest).await?;
        }
    }
    Ok((
        key,
        Some(Recovery {
            prefix: current.prefix,
            entries: numbers.len(),
        }),
    ))
}

// Run after taking the number, inside the same guarded transaction. The
// event updates the head even if the stamp is old or another entry in this
// transaction shares it. Only a legacy journal needs the complement.
pub(super) fn write_company_and_head(
    handle: &Handle,
    requested: Option<&str>,
) -> Result<(String, &'static str)> {
    let company = company::write_company(handle, requested)?;
    let previous = "
    LET $mark = (SELECT head, numbered FROM type::record('journal_watermark', [$company, $ledger, $journal]))[0];
    LET $counted = $mark.numbered = $series_row.prefix OR ($recovery != NONE
        AND $recovery.prefix = $series_row.prefix
        AND $recovery.entries = ((SELECT VALUE count() FROM journal_entry
            WHERE journal = $journal AND company = type::record('company', $company)
              AND (ledger ?? 'VUK') = $ledger GROUP ALL)[0] ?? 0));
    LET $head = $mark.head;
    LET $seal_previous = IF $head != NONE THEN $head ELSE {
        LET $links = (SELECT seal, seal_previous FROM journal_entry
            WHERE journal = $journal AND company = type::record('company', $company)
              AND (ledger ?? 'VUK') = $ledger AND seal != NONE);
        array::complement($links.seal, $links.seal_previous)[0] ?? ''
    } END;";
    Ok((company, previous))
}

// The insert clears numbered. Restore it only if it was current when
// this transaction began, or the scan still covers every earlier entry.
// Entries cannot be deleted. A concurrent insert writes this same watermark.
pub(super) const NUMBERED: &str = "
    IF $counted {
        UPDATE type::record('journal_watermark', [$company, $ledger, $journal]) SET numbered = $series_row.prefix
    }";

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
    let _one_at_a_time = series::hold(handle).await;
    let entry = prepare(handle, by, draft).await?;
    let mut transaction = handle.guarded(entry.sql);
    for (key, value) in entry.binds {
        transaction = transaction.bind(key, value);
    }
    transaction
        .bind("by", by.to_string())
        .run_with_now("created_at")
        .await?;
    Ok(entry.id)
}

/// Two logical entries, a reversal and the entry that replaces it, written to
/// both ledgers in one transaction: if either ledger refuses either entry,
/// nothing is written and no number is taken. The second entry's values are
/// bound under their own names and set over the first's before its
/// statements run. The answer is the VUK id of each.
pub(crate) async fn write_together(
    handle: &Handle,
    by: &str,
    first: Draft,
    second: Draft,
) -> Result<(String, String)> {
    let _one_at_a_time = series::hold(handle).await;
    let first = prepare(handle, by, first).await?;
    let second = prepare(handle, by, second).await?;
    let mut transaction = handle.guarded(first.sql);
    for (key, value) in first.binds {
        transaction = transaction.bind(key, value);
    }
    let own = second
        .binds
        .iter()
        .map(|(key, _)| format!("LET ${key} = $second_{key}"))
        .collect::<Vec<_>>()
        .join(";\n");
    transaction = transaction.and(own).and(second.sql);
    for (key, value) in second.binds {
        transaction = transaction.bind(format!("second_{key}"), value);
    }
    transaction
        .bind("by", by.to_string())
        .run_with_now("created_at")
        .await?;
    Ok((first.id, second.id))
}

/// One entry's statements and the values they read, checked and numbered
/// but not yet run.
struct Prepared {
    id: String,
    sql: String,
    binds: Vec<(&'static str, serde_json::Value)>,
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
    let (company, previous) = write_company_and_head(handle, draft.company.as_deref())?;
    let (key, recovery) = the_series(handle, &journal, &company, LedgerKind::VUK).await?;
    let (mirror_key, mirror_recovery) =
        the_series(handle, &journal, &company, LedgerKind::TfrsIfrs).await?;
    let take = series::taking(&key, &draft.day[..4], "number")?;
    let mirror_take = series::taking(&mirror_key, &draft.day[..4], "mirror_number")?;
    let id = ids::new_id();
    let mirror_id = ids::new_id();
    // The tail is the one seal no later entry cites. A date, a number
    // and even a shared transaction timestamp can all sort out of order.
    let seal_amount = debit.normalize().to_string();
    let sql = format!(
            "{take}
             LET $ledger = 'VUK';
             {previous}
             LET $seal = crypto::sha256($seal_previous + '|' + $number + '|' + $day + '|'
                 + $journal + '|' + $seal_amount + '|' + $description);
             LET $written = array::map($lines, |$line| {{
                 account: type::record('account', $line.account),
                 partner: IF $line.partner = NONE OR $line.partner = NULL THEN NONE
                          ELSE type::record('partner', $line.partner) END,
                 debit: <decimal> $line.debit, credit: <decimal> $line.credit,
                 note: IF $line.note = NULL THEN NONE ELSE $line.note END,
                 analytic: IF array::len($line.analytic ?? []) = 0 THEN NONE ELSE array::map($line.analytic, |$part| {{
                     account: <string> $part.account, kurus: <int> $part.kurus
                 }}) END
             }});
             CREATE type::record('journal_entry', $id) SET ledger = 'VUK',
                 number = $number, day = $day,
                 period = $period, year_end = $year_end ?? NONE, description = $description, source = $source,
                 journal = $journal,
                 company = type::record('company', $company),
                 posting = $posting ?? NONE,
                 reverses = IF ($reverses ?? NONE) = NONE THEN NONE
                            ELSE type::record('journal_entry', $reverses) END,
                 document = $document ?? NONE, lines = $written, created_by = $by,
                 created_at = <datetime> $created_at, seal = $seal, seal_previous = $seal_previous;
             {NUMBERED};
             {mirror_take}
             LET $ledger = 'TFRS_IFRS';
             LET $recovery = $mirror_recovery;
             {previous}
             LET $mirror_seal = crypto::sha256($seal_previous + '|' + $mirror_number + '|'
                 + $day + '|' + $journal + '|' + $seal_amount + '|' + $description);
             LET $mirror_reverses = IF ($reverses ?? NONE) = NONE THEN NONE
                 ELSE (SELECT VALUE id FROM journal_entry
                     WHERE ledger = 'TFRS_IFRS'
                       AND base = type::record('journal_entry', $reverses)
                     LIMIT 1)[0] END;
             CREATE type::record('journal_entry', $mirror_id) SET ledger = 'TFRS_IFRS',
                 base = type::record('journal_entry', $id), number = $mirror_number, day = $day,
                 period = $period, year_end = $year_end ?? NONE, description = $description, source = $source,
                 journal = $journal,
                 company = type::record('company', $company),
                 posting = $posting ?? NONE, reverses = $mirror_reverses,
                 document = $document ?? NONE, lines = $written, created_by = $by,
                 created_at = <datetime> $created_at, seal = $mirror_seal,
                 seal_previous = $seal_previous;
             {NUMBERED};"
        );
    let lines = draft
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "account": line.account,
                "partner": line.partner,
                "debit": line.debit.to_string(),
                "credit": line.credit.to_string(),
                "note": line.note,
                "analytic": line.analytic.iter().map(|part| serde_json::json!({
                    "account": part.account,
                    "kurus": part.kurus,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let binds = vec![
        ("recovery", serde_json::json!(recovery)),
        ("mirror_recovery", serde_json::json!(mirror_recovery)),
        ("company", serde_json::json!(company)),
        ("seal_amount", serde_json::json!(seal_amount)),
        ("id", serde_json::json!(id)),
        ("mirror_id", serde_json::json!(mirror_id)),
        ("day", serde_json::json!(draft.day)),
        ("period", serde_json::json!(period)),
        ("year_end", serde_json::json!(draft.year_end)),
        ("description", serde_json::json!(draft.description)),
        ("source", serde_json::json!(draft.source)),
        ("journal", serde_json::json!(journal)),
        ("posting", serde_json::json!(draft.posting)),
        ("reverses", serde_json::json!(draft.reverses)),
        ("document", serde_json::json!(draft.document)),
        ("lines", serde_json::json!(lines)),
    ];
    // Without its last semicolon, so a second entry can follow it.
    let sql = sql.trim_end().trim_end_matches(';').to_string();
    Ok(Prepared { id, sql, binds })
}
