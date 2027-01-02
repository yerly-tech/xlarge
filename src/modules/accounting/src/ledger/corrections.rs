use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, series};

use crate::model::{AdjustmentLine, Entry, LedgerKind, NewAdjustment, Reversing};

use super::entries::entry_for_reversal;
use super::entries::entry_in_ledger;
use super::journal::ensure_postable_in;
use super::journal::{NUMBERED, the_series, write_company_and_head};
use super::{AnalyticBit, Draft, DraftLine, JOURNALS, a_day, by_code, scope, tidy, write};

#[derive(Deserialize, SurrealValue)]
struct AdjustmentBase {
    year_end: Option<String>,
    id: String,
    company: String,
    document: Option<String>,
    journal: String,
}

async fn adjustment_base(handle: &Handle, id: &str) -> Result<AdjustmentBase> {
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(company) AS company, year_end, document,
                    journal ?? 'general' AS journal
             FROM type::record('journal_entry', $id)
             WHERE {READ_IN} AND (ledger ?? 'VUK') = 'VUK'
               AND base = NONE AND source != 'adjustment'"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<AdjustmentBase> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("accounting.no_such_base_entry").on_field("id"))
}

async fn adjustment_by_key(
    handle: &Handle,
    posting: &str,
    ledger: LedgerKind,
) -> Result<Option<String>> {
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE posting = $posting AND (ledger ?? 'VUK') = $ledger
               AND source = 'adjustment' {READ_AND}
             ORDER BY id LIMIT 1"
        ))
        .bind(("posting", posting.to_string()))
        .bind(("ledger", ledger.as_str().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

struct LedgerAdjustment {
    year_end: Option<String>,
    day: String,
    description: String,
    reason: String,
    posting: String,
    adjusts: Option<String>,
    reverses: Option<String>,
    document: Option<String>,
    journal: String,
    company: String,
    ledger: LedgerKind,
    lines: Vec<DraftLine>,
}

async fn write_ledger_adjustment(
    handle: &Handle,
    by: &str,
    draft: LedgerAdjustment,
) -> Result<String> {
    // An adjustment is a post to the ledger too.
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
    ensure_postable_in(handle, &draft.day, by, draft.ledger).await?;
    let journal = if JOURNALS.contains(&draft.journal.as_str()) {
        draft.journal.clone()
    } else {
        "general".into()
    };
    let (company, previous) = write_company_and_head(handle, Some(&draft.company))?;
    let year = &draft.day[..4];
    let _one_at_a_time = series::hold(handle).await;
    let (key, recovery) = the_series(handle, &journal, &company, draft.ledger).await?;
    let take = series::taking(&key, year, "number")?;
    let id = ids::new_id();
    let period = draft.day[..7].to_string();
    let source = if draft.adjusts.is_some() {
        "adjustment"
    } else {
        "reversal"
    };
    // The tail is the one seal no later entry cites. A date, a number
    // and even a shared transaction timestamp can all sort out of order.
    let seal_amount = debit.normalize().to_string();
    handle
        .guarded(format!(
            "{take}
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
             CREATE type::record('journal_entry', $id) SET ledger = $ledger,
                 number = $number, day = $day, period = $period,
                 year_end = $year_end ?? NONE, description = $description, source = $source, journal = $journal,
                 company = type::record('company', $company), reason = $reason,
                 posting = $posting,
                 adjusts = IF ($adjusts ?? NONE) = NONE THEN NONE
                           ELSE type::record('journal_entry', $adjusts) END,
                 reverses = IF ($reverses ?? NONE) = NONE THEN NONE
                            ELSE type::record('journal_entry', $reverses) END,
                 document = $document ?? NONE, lines = $written, created_by = $by,
                 created_at = <datetime> $created_at, seal = $seal, seal_previous = $seal_previous;
             {NUMBERED};"
        ))
        .bind("recovery", recovery)
        .bind("company", company)
        .bind("seal_amount", seal_amount)
        .bind("id", id.clone())
        .bind("day", draft.day)
        .bind("year_end", draft.year_end)
        .bind("period", period)
        .bind("description", draft.description)
        .bind("reason", draft.reason)
        .bind("source", source)
        .bind("journal", journal)
        .bind("ledger", draft.ledger.as_str())
        .bind("posting", draft.posting)
        .bind("adjusts", draft.adjusts)
        .bind("reverses", draft.reverses)
        .bind("document", draft.document)
        .bind(
            "lines",
            draft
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
                .collect::<Vec<_>>(),
        )
        .bind("by", by.to_string())
        .run_with_now("created_at")
        .await?;
    Ok(id)
}

async fn adjustment_places(ctx: &Ctx) -> Result<u32> {
    let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
    let currency = xlarge_module_currency::published::by_code(ctx.handle(), &tenant.base_currency)
        .await?
        .ok_or_else(|| AppError::internal("accounting.no_base_currency"))?;
    u32::try_from(currency.places).map_err(|_| AppError::internal("accounting.bad_currency_places"))
}

async fn adjustment_lines(
    ctx: &Ctx,
    input: Vec<AdjustmentLine>,
    places: u32,
) -> Result<Vec<DraftLine>> {
    let handle = ctx.handle();
    let mut lines = Vec::new();
    let mut debit_minor = 0_i64;
    let mut credit_minor = 0_i64;
    for line in input {
        let account = by_code(handle, &line.account).await?.ok_or_else(|| {
            AppError::not_found("accounting.no_such_account")
                .with("code", line.account.trim())
                .on_field("lines")
        })?;
        if account.archived {
            return Err(AppError::new("accounting.account_archived")
                .with("code", account.code)
                .on_field("lines"));
        }
        let partner = match tidy(line.partner) {
            Some(partner) => {
                if xlarge_module_partners::published::kind_of(handle, &partner)
                    .await?
                    .is_none()
                {
                    return Err(AppError::not_found("accounting.no_such_partner").on_field("lines"));
                }
                Some(partner)
            }
            None => None,
        };
        let debit = line.debit_minor.unwrap_or_default();
        let credit = line.credit_minor.unwrap_or_default();
        if debit < 0 || credit < 0 {
            return Err(AppError::new("accounting.amount_below_zero").on_field("lines"));
        }
        if (debit > 0) == (credit > 0) {
            return Err(AppError::new("accounting.one_side_a_line").on_field("lines"));
        }
        debit_minor = debit_minor
            .checked_add(debit)
            .ok_or_else(|| AppError::new("accounting.amount_out_of_range").on_field("lines"))?;
        credit_minor = credit_minor
            .checked_add(credit)
            .ok_or_else(|| AppError::new("accounting.amount_out_of_range").on_field("lines"))?;
        lines.push(DraftLine {
            account: account.id,
            partner,
            debit: Decimal::new(debit, places),
            credit: Decimal::new(credit, places),
            note: tidy(line.note),
            analytic: Vec::new(),
        });
    }
    if debit_minor != credit_minor {
        return Err(AppError::new("accounting.unbalanced")
            .with("debitMinor", debit_minor)
            .with("creditMinor", credit_minor)
            .on_field("lines"));
    }
    Ok(lines)
}

/// A balanced adjustment linked to one base entry and written to one ledger.
pub async fn adjust(ctx: &Ctx, input: NewAdjustment) -> Result<Entry> {
    let handle = ctx.handle();
    let base = adjustment_base(handle, &input.id).await?;
    let key =
        tidy(Some(input.key)).ok_or_else(|| AppError::new("field.required").on_field("key"))?;
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("field.required").on_field("reason"))?;
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => ctx.today().to_string(),
    };
    let places = adjustment_places(ctx).await?;
    let lines = adjustment_lines(ctx, input.lines, places).await?;
    let posting = format!("adjustment:{key}");
    if let Some(id) = adjustment_by_key(handle, &posting, input.ledger).await? {
        return entry_in_ledger(handle, &id, input.ledger).await;
    }
    let written = write_ledger_adjustment(
        handle,
        &ctx.principal().user,
        LedgerAdjustment {
            day,
            description: reason.clone(),
            reason,
            posting: posting.clone(),
            year_end: base.year_end,
            adjusts: Some(base.id),
            reverses: None,
            document: base.document,
            journal: base.journal,
            company: base.company,
            ledger: input.ledger,
            lines,
        },
    )
    .await;
    let id = match written {
        Ok(id) => id,
        Err(err) if err.code == "db.duplicate" => adjustment_by_key(handle, &posting, input.ledger)
            .await?
            .ok_or(err)?,
        Err(err) => return Err(err),
    };
    entry_in_ledger(handle, &id, input.ledger).await
}

/// The raw lines of an entry, for its mirror.
#[derive(Deserialize, SurrealValue)]
struct RawLine {
    account: String,
    partner: Option<String>,
    debit: Decimal,
    credit: Decimal,
    note: Option<String>,
    #[serde(default)]
    analytic: Vec<AnalyticBit>,
}

/// An entry's reversal: every line mirrored, on a day of an open month, once.
pub(crate) async fn reverse_entry(
    handle: &Handle,
    by: &str,
    id: &str,
    day: &str,
    why: Option<String>,
) -> Result<String> {
    correct_entry(handle, by, id, day, why, None).await
}

/// A posted entry's reversal and the entry that replaces it, written together
/// in one transaction in both ledgers: neither is written without the other.
pub(crate) async fn replace_entry(
    handle: &Handle,
    by: &str,
    id: &str,
    day: &str,
    replacement: Draft,
) -> Result<String> {
    correct_entry(handle, by, id, day, None, Some(replacement)).await
}

impl Entry {
    pub(crate) fn reversal_needs_reason(&self) -> Result<bool> {
        let adjustment = self.source == "adjustment";
        if self.ledger != LedgerKind::VUK && !adjustment {
            return Err(AppError::not_found("accounting.no_such_entry").on_field("id"));
        }
        Ok(adjustment)
    }
    pub(crate) fn ensure_unreversed(&self) -> Result<()> {
        if self.reversed_by.is_some() {
            return Err(AppError::new("accounting.already_reversed").on_field("id"));
        }
        Ok(())
    }
}

async fn correct_entry(
    handle: &Handle,
    by: &str,
    id: &str,
    day: &str,
    why: Option<String>,
    replacement: Option<Draft>,
) -> Result<String> {
    let found = entry_for_reversal(handle, id).await?;
    let adjustment = found.reversal_needs_reason()?;
    if adjustment && replacement.is_some() {
        return Err(AppError::internal("accounting.adjustment_not_replaced"));
    }
    let reason = tidy(why);
    if adjustment && reason.is_none() {
        return Err(AppError::new("field.required").on_field("reason"));
    }
    found.ensure_unreversed()?;
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE document FROM type::record('journal_entry', $id) WHERE {READ_IN}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let document: Option<String> = response.take(0).map_err(AppError::from)?;
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE journal FROM type::record('journal_entry', $id) WHERE {READ_IN}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let stored: Option<String> = response.take(0).map_err(AppError::from)?;
    let journal = stored
        .filter(|name| JOURNALS.contains(&name.as_str()))
        .unwrap_or_else(|| "general".into());
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE array::map(lines, |$line| {{
                 account: record::id($line.account),
                 partner: IF $line.partner = NONE THEN NONE ELSE record::id($line.partner) END,
                 debit: $line.debit, credit: $line.credit, note: $line.note,
                 analytic: IF ($line.analytic ?? NONE) = NONE THEN [] ELSE $line.analytic END
             }}) FROM type::record('journal_entry', $id) WHERE {READ_IN}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let raw: Option<Vec<RawLine>> = response.take(0).map_err(AppError::from)?;
    let lines = raw
        .unwrap_or_default()
        .into_iter()
        .map(|line| DraftLine {
            account: line.account,
            partner: line.partner,
            debit: line.credit,
            credit: line.debit,
            note: line.note,
            analytic: line.analytic,
        })
        .collect();
    let description = match reason.as_deref() {
        Some(why) => format!("{} ↩ {why}", found.number),
        None => format!("{} ↩", found.number),
    };
    // The mirror belongs to the entry's company, not the company the request
    // is working in. The night job is open and has no current company, and a
    // person in two companies can reverse one while working in the other.
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company) FROM type::record('journal_entry', $id) WHERE {READ_IN}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let company: Option<String> = response.take(0).map_err(AppError::from)?;
    let company = company.filter(|id| !id.is_empty());
    if adjustment {
        let company =
            company.ok_or_else(|| AppError::internal("accounting.adjustment_without_company"))?;
        write_ledger_adjustment(
            handle,
            by,
            LedgerAdjustment {
                day: day.to_string(),
                description,
                reason: reason.ok_or_else(|| AppError::new("field.required").on_field("reason"))?,
                posting: format!("reversal:{}", found.id),
                year_end: found.year_end,
                adjusts: None,
                reverses: Some(found.id.clone()),
                document,
                journal,
                company,
                ledger: found.ledger,
                lines,
            },
        )
        .await
    } else {
        let reversal = Draft {
            year_end: found.year_end,
            day: day.to_string(),
            description,
            source: "reversal",
            posting: Some(format!("reversal:{}", found.id)),
            reverses: Some(found.id.clone()),
            document,
            journal,
            company,
            lines,
        };
        match replacement {
            Some(replacement) => {
                let (reversed, _) =
                    super::journal::write_together(handle, by, reversal, replacement).await?;
                Ok(reversed)
            }
            None => write(handle, by, reversal).await,
        }
    }
}

/// A person reverses an entry, on a day of an open month.
pub async fn reverse(ctx: &Ctx, input: Reversing) -> Result<Entry> {
    let handle = ctx.handle();
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => ctx.today().to_string(),
    };
    let id = reverse_entry(
        handle,
        &ctx.principal().user,
        &input.id,
        &day,
        tidy(input.reason),
    )
    .await?;
    entry_for_reversal(handle, &id).await
}
