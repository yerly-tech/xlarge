use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::READ_IN;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::ids;

use crate::model::{Closing, Exception, ExceptionGrant, LedgerKind, Period, Reopening};

use super::{a_day, closed, scope, tidy, who_wrote};

const PERIOD_FIELDS: &str = "record::id(id) AS id, state, \
     IF closed_at = NONE THEN NONE ELSE <string> closed_at END AS closed_at, fn::who(closed_by) AS closed_by, \
     IF reopened_at = NONE THEN NONE ELSE <string> reopened_at END AS reopened_at, \
     fn::who(reopened_by) AS reopened_by, reopen_reason, version";

pub async fn period(handle: &Handle, id: &str) -> Result<Period> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PERIOD_FIELDS} FROM type::record('fiscal_period', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Period> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(Period {
        id: id.to_string(),
        state: "open".into(),
        closed_at: None,
        closed_by: None,
        reopened_at: None,
        reopened_by: None,
        reopen_reason: None,
        version: 0,
    }))
}

/// The months that have entries or have been closed, the latest first, and
/// this month.
pub async fn periods(ctx: &Ctx) -> Result<Vec<Period>> {
    let handle = ctx.handle();
    let (open, companies) = scope(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "array::union(
                 (SELECT VALUE period FROM journal_entry WHERE {READ_IN} GROUP BY period),
                 (SELECT VALUE record::id(id) FROM fiscal_period)
             )"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut months: Vec<String> = response.take(0).map_err(AppError::from)?;
    let this = ctx.today().to_string()[..7].to_string();
    if !months.contains(&this) {
        months.push(this);
    }
    months.sort();
    months.reverse();
    let mut out = Vec::new();
    for month in months {
        out.push(period(handle, &month).await?);
    }
    Ok(out)
}

fn a_month(text: &str) -> Result<String> {
    let month = text.trim();
    let valid = month.len() == 7
        && chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").is_ok();
    if valid {
        Ok(month.to_string())
    } else {
        Err(AppError::new("accounting.bad_period").on_field("id"))
    }
}

fn the_owner(ctx: &Ctx) -> Result<()> {
    if ctx.principal().role != Role::Owner {
        return Err(AppError::forbidden("accounting.the_owner_closes"));
    }
    Ok(())
}

/// A month closed: nothing more is posted into it.
pub async fn close(ctx: &Ctx, input: Closing) -> Result<Period> {
    the_owner(ctx)?;
    let handle = ctx.handle();
    let month = a_month(&input.id)?;
    if closed(handle, &month).await? {
        return Err(AppError::new("accounting.period_already_closed").on_field("id"));
    }
    handle
        .guarded(
            "UPSERT type::record('fiscal_period', $id) SET state = 'closed',
                 closed_at = time::now(), closed_by = $by, version = (version ?? 0) + 1;",
        )
        .bind("id", month.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    period(handle, &month).await
}

/// A closed month opened again, by the owner, with a reason.
pub async fn reopen(ctx: &Ctx, input: Reopening) -> Result<Period> {
    the_owner(ctx)?;
    let handle = ctx.handle();
    let month = a_month(&input.id)?;
    let reason = tidy(Some(input.reopen_reason))
        .ok_or_else(|| AppError::new("accounting.reopen_needs_a_reason").on_field("reason"))?;
    if !closed(handle, &month).await? {
        return Err(AppError::new("accounting.period_not_closed").on_field("id"));
    }
    handle
        .guarded(
            "UPDATE type::record('fiscal_period', $id) SET state = 'open',
                 reopened_at = time::now(), reopened_by = $by, reopen_reason = $reason,
                 version = version + 1;",
        )
        .bind("id", month.clone())
        .bind("by", ctx.principal().user.clone())
        .bind("reason", reason)
        .run()
        .await?;
    period(handle, &month).await
}

/// Whether this person still has a lock exception for the month.
pub(super) async fn exception_open(
    handle: &Handle,
    period: &str,
    person: &str,
    ledger: LedgerKind,
) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE period FROM period_exception
             WHERE period = $period AND person = $person AND until > time::now()
               AND (ledger ?? 'VUK') = $ledger
             ORDER BY id LIMIT 1",
        )
        .bind(("period", period.to_string()))
        .bind(("person", person.to_string()))
        .bind(("ledger", ledger.as_str().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

const EXCEPTION_FIELDS: &str = "record::id(id) AS id, period, (ledger ?? 'VUK') AS ledger, until_on, reason, person, granted_by";

/// A stored grant, before the date the form sent is copied beside the column.
#[derive(Deserialize, SurrealValue)]
struct ExceptionStored {
    id: String,
    period: String,
    ledger: LedgerKind,
    until_on: String,
    reason: String,
    person: String,
    granted_by: String,
}

/// The lock exceptions, newest first.
pub async fn exceptions(handle: &Handle) -> Result<Vec<Exception>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {EXCEPTION_FIELDS} FROM period_exception ORDER BY granted_at DESC"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ExceptionStored> = response.take(0).map_err(AppError::from)?;
    let mut named = Vec::with_capacity(rows.len());
    for row in rows {
        named.push(Exception {
            id: row.id,
            period: row.period,
            ledger: row.ledger,
            person: who_wrote(handle, &row.person).await,
            until: row.until_on.clone(),
            until_on: row.until_on,
            reason: row.reason,
            granted_by: who_wrote(handle, &row.granted_by).await,
        });
    }
    Ok(named)
}

/// The owner grants one person one month, until a date. The row is the log:
/// it is not changed and not deleted.
pub async fn grant_exception(ctx: &Ctx, input: ExceptionGrant) -> Result<Exception> {
    if ctx.principal().role != Role::Owner {
        return Err(AppError::forbidden("accounting.the_owner_grants"));
    }
    let handle = ctx.handle();
    let period = a_month(&input.period)?;
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("accounting.reopen_needs_a_reason").on_field("reason"))?;
    let day = a_day(input.until.trim(), "until")?;
    let chosen = chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
        .map_err(|_| AppError::new("accounting.bad_day").on_field("until"))?;
    // Holds through the chosen date: the instant is the start of the next day, UTC.
    let end = chosen
        .succ_opt()
        .ok_or_else(|| AppError::new("accounting.bad_day").on_field("until"))?
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::new("accounting.bad_day").on_field("until"))?;
    let until = chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(end, chrono::Utc);
    if until <= chrono::Utc::now() {
        return Err(AppError::new("accounting.exception_until_passed").on_field("until"));
    }
    let named = input.person.trim();
    if named.is_empty() {
        return Err(AppError::new("field.required").on_field("person"));
    }
    let person = if named.contains('@') {
        xlarge_platform::identity::get_user(handle, named)
            .await
            .map_err(|_| AppError::not_found("accounting.no_such_person").on_field("person"))?
            .id
    } else {
        xlarge_platform::identity::get_by_id(handle, named)
            .await
            .map_err(|_| AppError::not_found("accounting.no_such_person").on_field("person"))?
            .id
    };
    let id = ids::new_id();
    if let Err(err) = handle
        .guarded(
            "CREATE type::record('period_exception', $id) SET
                 period = $period, ledger = $ledger, person = $person, until = <datetime> $until,
                 until_on = $until_on, reason = $reason, granted_by = $by;",
        )
        .bind("id", id.clone())
        .bind("period", period.clone())
        .bind("ledger", input.ledger.as_str())
        .bind("person", person.clone())
        .bind("until", until.to_rfc3339())
        .bind("until_on", day.clone())
        .bind("reason", reason.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await
    {
        if err.code == "db.duplicate" {
            return Err(AppError::new("accounting.exception_already_granted").on_field("person"));
        }
        return Err(err);
    }
    let granted_by = who_wrote(handle, &ctx.principal().user).await;
    let person = who_wrote(handle, &person).await;
    Ok(Exception {
        id,
        period,
        ledger: input.ledger,
        person,
        until: day.clone(),
        until_on: day,
        reason,
        granted_by,
    })
}
