use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{Entry, LedgerKind, NewEntry};

use super::{
    Draft, DraftLine, ENTRY_FIELDS, EntryRow, a_day, scope, statement_fields, tidy, who_wrote,
    write,
};

// A correlated subquery for each entry scans the whole journal, even
// when returning one new posting. A bound list uses journal_entry_reverses.
const ORIGINALS: &str = "LET $entries = array::map($ids, |$id| type::record('journal_entry', $id))";

fn reversal_query() -> String {
    format!(
        "SELECT id, record::id(reverses) AS original, number FROM journal_entry
             WHERE reverses IN $entries AND (ledger ?? 'VUK') = (reverses.ledger ?? 'VUK')
             {READ_AND} ORDER BY id"
    )
}

async fn reversals(handle: &Handle, rows: &mut [EntryRow]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    #[derive(SurrealValue)]
    struct Reversal {
        original: String,
        number: String,
    }
    let (open, companies) = scope(handle);
    let ids = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    let reversed: Vec<Reversal> = handle
        .company_read()
        .conn()
        .query(format!("{ORIGINALS}; {}", reversal_query()))
        .bind(("ids", ids))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(1)?;
    for row in rows {
        row.reversed_by = reversed
            .iter()
            .find(|r| r.original == row.id)
            .map(|r| r.number.clone());
    }
    Ok(())
}

pub(super) async fn entry_in_ledger(
    handle: &Handle,
    id: &str,
    ledger: LedgerKind,
) -> Result<Entry> {
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ENTRY_FIELDS} FROM type::record('journal_entry', $id)
             WHERE {READ_IN} AND (ledger ?? 'VUK') = $ledger"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("ledger", ledger.as_str().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<EntryRow> = response.take(0).map_err(AppError::from)?;
    let mut found =
        found.ok_or_else(|| AppError::not_found("accounting.no_such_entry").on_field("id"))?;
    reversals(handle, std::slice::from_mut(&mut found)).await?;
    found.created_by = who_wrote(handle, &found.created_by).await;
    Ok(found.into())
}

pub(super) async fn entry_for_reversal(handle: &Handle, id: &str) -> Result<Entry> {
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ENTRY_FIELDS} FROM type::record('journal_entry', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<EntryRow> = response.take(0).map_err(AppError::from)?;
    let mut found =
        found.ok_or_else(|| AppError::not_found("accounting.no_such_entry").on_field("id"))?;
    reversals(handle, std::slice::from_mut(&mut found)).await?;
    found.created_by = who_wrote(handle, &found.created_by).await;
    Ok(found.into())
}

/// One entry by its id, in whichever ledger it belongs to: a row of the
/// journal list opens its own entry whether the list shows VUK or TFRS/IFRS
/// (spec 204).
pub async fn entry(handle: &Handle, id: &str) -> Result<Entry> {
    entry_for_reversal(handle, id).await
}

/// The journal's page and the one ledger it lists (spec 204).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryAsk {
    #[serde(flatten)]
    pub page: Page,
    #[serde(default)]
    pub ledger: LedgerKind,
}

/// A page of entries, newest first, by number or description.
pub async fn entries(handle: &Handle, page: Page) -> Result<Listing<Entry>> {
    entries_page_in_ledger(handle, page, LedgerKind::VUK).await
}

/// The journal as one ledger's list: VUK unless the screen asks for TFRS/IFRS
/// (spec 204).
pub async fn entries_page_in_ledger(
    handle: &Handle,
    page: Page,
    ledger: LedgerKind,
) -> Result<Listing<Entry>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(description) CONTAINS fn::fold_key($query))",
        );
    }
    let mut binds = page.query_binds();
    binds.push(("ledger", serde_json::json!(ledger.as_str())));
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    conditions.push("(ledger ?? 'VUK') = $ledger");
    let listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "journal_entry",
            fields: ENTRY_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &EntryRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let mut rows = listing.rows;
    reversals(handle, &mut rows).await?;
    for row in &mut rows {
        row.created_by = who_wrote(handle, &row.created_by).await;
    }
    Ok(Listing {
        rows: rows.into_iter().map(Entry::from).collect(),
        next_cursor: listing.next_cursor,
    })
}

/// Every entry from `from` (when given) to `to`, by day and then by when it
/// was written. Each journal numbers its own entries, so the number is not
/// one sequence across journals. The id is, and that is what a running
/// balance walks.
pub(crate) async fn entries_in(
    handle: &Handle,
    from: Option<&str>,
    to: &str,
) -> Result<Vec<Entry>> {
    entries_in_ledger(handle, from, to, LedgerKind::VUK).await
}

/// Every entry of one ledger from `from` (when given) to `to`.
pub(crate) async fn entries_in_ledger(
    handle: &Handle,
    from: Option<&str>,
    to: &str,
    ledger: LedgerKind,
) -> Result<Vec<Entry>> {
    let fields = statement_fields();
    let timeout = xlarge_platform::db::read_timeout_clause();
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {fields} FROM journal_entry
             WHERE day <= $to AND (($from ?? NONE) = NONE OR day >= $from)
               AND (ledger ?? 'VUK') = $ledger{READ_AND}
             ORDER BY day, id {timeout}"
        ))
        .bind(("from", from.map(str::to_string)))
        .bind(("to", to.to_string()))
        .bind(("ledger", ledger.as_str().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<EntryRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Every entry to `to` with a line naming the partner, by day and then by
/// when it was written.
pub(crate) async fn entries_of_partner(
    handle: &Handle,
    partner: &str,
    to: &str,
) -> Result<Vec<Entry>> {
    entries_of_partner_in(handle, partner, to, LedgerKind::VUK).await
}

/// Include the ledger's boundary markers even when the opening itself
/// does not name this partner. The report sums only the partner's lines.
pub(crate) async fn entries_of_partner_in(
    handle: &Handle,
    partner: &str,
    to: &str,
    ledger: LedgerKind,
) -> Result<Vec<Entry>> {
    let fields = statement_fields();
    let timeout = xlarge_platform::db::read_timeout_clause();
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {fields} FROM journal_entry
             WHERE day <= $to AND (year_end != NONE OR lines.partner CONTAINS type::record('partner', $partner))
               AND (ledger ?? 'VUK') = $ledger{READ_AND}
             ORDER BY day, id {timeout}"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("to", to.to_string()))
        .bind(("ledger", ledger.as_str().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<EntryRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

#[derive(Deserialize, SurrealValue)]
struct Named {
    id: String,
    archived: bool,
}

/// An entry written by hand: its lines by account code, each a debit or a
/// credit, balanced.
pub async fn add_entry(ctx: &Ctx, input: NewEntry) -> Result<Entry> {
    add_entry_posted(ctx, input, None).await
}

/// The same entry under a posting key another module made from what it
/// posts. The ledger keeps one entry per key, so a second write is refused.
pub(crate) async fn add_entry_posted(
    ctx: &Ctx,
    input: NewEntry,
    posting: Option<String>,
) -> Result<Entry> {
    let handle = ctx.handle();
    let description = tidy(Some(input.description))
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => ctx.today().to_string(),
    };
    let mut lines = Vec::new();
    for line in input.lines {
        let mut response = handle
            .conn()
            .query("SELECT record::id(id) AS id, archived FROM account WHERE code = $code LIMIT 1")
            .bind(("code", line.account.trim().to_ascii_uppercase()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<Named> = response.take(0).map_err(AppError::from)?;
        let found = found.into_iter().next().ok_or_else(|| {
            AppError::not_found("accounting.no_such_account")
                .with("code", line.account.trim())
                .on_field("lines")
        })?;
        if found.archived {
            return Err(AppError::new("accounting.account_archived")
                .with("code", line.account.trim())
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
        let debit = line.debit.unwrap_or_default();
        let credit = line.credit.unwrap_or_default();
        if debit < Decimal::ZERO || credit < Decimal::ZERO {
            return Err(AppError::new("accounting.amount_below_zero").on_field("lines"));
        }
        if (debit > Decimal::ZERO) == (credit > Decimal::ZERO) {
            return Err(AppError::new("accounting.one_side_a_line").on_field("lines"));
        }
        lines.push(DraftLine {
            account: found.id,
            partner,
            debit,
            credit,
            note: tidy(line.note),
            analytic: Vec::new(),
        });
    }
    let id = write(
        handle,
        &ctx.principal().user,
        Draft {
            year_end: super::year_end(input.year_end),
            day,
            description,
            source: "manual",
            posting,
            reverses: None,
            document: None,
            journal: "general".into(),
            company: None,
            lines,
        },
    )
    .await?;
    entry(handle, &id).await
}

/// The VUK entry written under a posting key, if there is one.
pub(crate) async fn posted_under(handle: &Handle, posting: &str) -> Result<Option<String>> {
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE posting = $posting AND (ledger ?? 'VUK') = 'VUK'{READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("posting", posting.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Whether an account is one a partner's balance is kept on: the receivables
/// and payables of the uniform chart (12x, 13x, 32x, 33x, 34x).
fn a_partner_s(code: &str) -> bool {
    ["12", "13", "32", "33", "34"]
        .iter()
        .any(|group| code.trim().starts_with(group))
}

/// An entry of two lines, as a screen writes one: one account debited, one
/// credited, by the same amount; a partner named goes on the line whose
/// account keeps partners' balances.
pub async fn add_simple_entry(ctx: &Ctx, input: crate::model::SimpleEntry) -> Result<Entry> {
    let partner = tidy(input.partner);
    let line =
        |account: &str, debit: Option<Decimal>, credit: Option<Decimal>| crate::model::NewLine {
            account: account.to_string(),
            partner: partner.clone().filter(|_| a_partner_s(account)),
            debit,
            credit,
            note: None,
        };
    add_entry(
        ctx,
        NewEntry {
            year_end: input.year_end,
            day: input.day,
            description: input.description,
            lines: vec![
                line(&input.debit_account, Some(input.amount), None),
                line(&input.credit_account, None, Some(input.amount)),
            ],
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::db::{Db, TenantId};

    #[tokio::test]
    async fn an_entry_and_a_page_find_reversals_by_index() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        crate::migrate(&handle).await?;
        for ids in [vec!["first"], vec!["first", "second"]] {
            let plan: Option<String> = handle
                .conn()
                .query(format!("{ORIGINALS}; EXPLAIN {}", reversal_query()))
                .bind(("ids", ids))
                .bind(("xl_open", true))
                .bind(("xl_companies", Vec::<String>::new()))
                .await?
                .take(1)?;
            let plan = plan.unwrap();
            assert!(
                plan.contains("journal_entry_reverses") && !plan.contains("TableScan"),
                "{plan}"
            );
        }
        Ok(())
    }
}
